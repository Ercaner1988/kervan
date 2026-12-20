//! Doğrudan REST yukarı akışı ve yukarı akış hatasının HTTP yanıtına çevrilmesi.
//!
//! `server.rs` 1500 satır sınırını aşmasın diye ayrıldı; davranış aynı.

use std::sync::Arc;

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use crate::server::{AppState, hata, kota_goruntusu};

/// Kota defterine olay yazar. REST hedefinin HESABI yoktur: hesap ve sağlayıcı
/// aynı addır (`openrouter`), böylece `/kota` özeti ve tavan hesabı tek anahtarla
/// çalışır ve OpenRouter gibi ücretsiz katmanların 429'ları da öğrenmeye girer.
///
/// NEDEN: tarayıcı yolu her isteği deftere yazıyordu, REST yolu yazmıyordu.
/// Sonuç: REST sağlayıcısının kotası öğrenilmiyor, `/kota` panelinde hiç
/// görünmüyor ve `[kota]` tavanı verilse bile doluluk oranı hesaplanamıyordu.
async fn deftere_yaz(st: &Arc<AppState>, ad: &str, sonuc: crate::kota::Sonuc, not: Option<String>) {
    st.defter.yaz(ad, ad, sonuc, not).await;
}

enum RestKabulu {
    Izinli(Option<Arc<()>>),
    BiletYok,
    KotaDolu,
}

fn done_cercevesi_mi(parca: &str) -> bool {
    parca.lines().any(|satir| {
        satir
            .trim()
            .strip_prefix("data:")
            .is_some_and(|veri| veri.trim() == "[DONE]")
    })
}

async fn rest_kabulu(st: &Arc<AppState>, ad: &str) -> RestKabulu {
    let Some(t) = st.kota_ayar.saglayici_tavan.get(ad) else {
        return RestKabulu::Izinli(None);
    };
    let tavanlar = [t.tavan_5saat_istek, t.tavan_hafta_istek, t.tavan_gun_istek];
    if tavanlar.iter().all(Option::is_none) {
        return RestKabulu::Izinli(None);
    }
    let Some(izin) = st.eklenti_hub.kota_izni_al(ad, ad).await else {
        return RestKabulu::BiletYok;
    };
    let guncel = kota_goruntusu(st, ad, ad, tavanlar).await;
    if kervan_havuz::kota_duyarli::kalan_yuzde(Some(&guncel)) == 0.0 {
        return RestKabulu::KotaDolu;
    }
    RestKabulu::Izinli(Some(izin))
}

/// 429 gövdesini/Retry-After'ı defter notuna çevirir. Not, öğrenilen pencereyi
/// açıklamak için tutulur; karar bu alandan verilmez.
fn kota_notu(govde: &str, retry_after: Option<u64>) -> String {
    let kisa: String = govde.chars().take(160).collect();
    match retry_after {
        Some(sn) => format!("HTTP 429 (Retry-After: {sn}s): {kisa}"),
        None => format!("HTTP 429: {kisa}"),
    }
}

/// Yukarı akış hatası sağlayıcının mı suçu? Yalnız bunlar devre kesiciyi ve
/// LKGP gecikme tablosunu besler. Anahtar eksikliği, istemci JSON hatası ve
/// "devre zaten açık" yanıtı sağlıklı sağlayıcıyı kapatmamalı.
fn saglayici_arizasi(e: &kervan_yukari::YukariHatasi) -> bool {
    use kervan_yukari::YukariHatasi as H;
    matches!(e, H::AgHatasi(_))
        || matches!(e, H::HttpHatasi(429, _, _) | H::HttpHatasi(500..=599, _, _))
}

/// Aynı istek başka bir adayda yeniden denenmeli mi?
fn yeniden_denenebilir(e: &kervan_yukari::YukariHatasi) -> bool {
    use kervan_yukari::YukariHatasi as H;
    match e {
        // İstemcinin isteği bozuk: başka sağlayıcıda da bozuk olur.
        H::Desteklenmiyor(_) | H::JsonHatasi(_) => false,
        H::HttpHatasi(kod, _, _) => *kod == 408 || *kod == 429 || *kod >= 500,
        // Anahtar eksikliği bu hedefin yapılandırma sorunu; sıradaki denenebilir.
        _ => true,
    }
}

/// REST yukarı akışına devret ve sonucu akıllı yönlendiriciye bildir.
///
/// Başarı/hata burada yazılır: devre kesici ve LKGP gecikme tablosu tarayıcı
/// yoluyla aynı adları kullandığı için REST hedefleri de aynı havuzda
/// değerlendirilir. Akışta başarı **akış bittiğinde** yazılır; el sıkışmada
/// değil. Akış ortasında kopma başarı sayılmaz.
#[allow(
    clippy::result_large_err,
    reason = "hata yaniti istemciye aynen doner; Boxing cagri yerlerini karmasiklastirirdi"
)]
pub(crate) async fn rest_denemesi(
    st: &Arc<AppState>,
    hedef: &kervan_yukari::Hedef,
    raw_val: &serde_json::Value,
    alt_model: Option<&str>,
    stream: bool,
) -> Result<Response, (Response, bool)> {
    let izin = match rest_kabulu(st, &hedef.ad).await {
        RestKabulu::Izinli(izin) => izin,
        RestKabulu::BiletYok => {
            return Err((
                hata(
                    StatusCode::SERVICE_UNAVAILABLE,
                    &format!(
                        "REST sağlayıcısı için eşzamanlı istek sürüyor: {}",
                        hedef.ad
                    ),
                ),
                true,
            ));
        }
        RestKabulu::KotaDolu => {
            return Err((
                hata(
                    StatusCode::TOO_MANY_REQUESTS,
                    &format!("REST sağlayıcısı kotası dolu: {}", hedef.ad),
                ),
                true,
            ));
        }
    };
    rest_denemesi_ic(st, hedef, raw_val, alt_model, stream, izin).await
}

/// Auto adayı için kabul denetimli REST denemesi. Bilet alınamazsa ya da kota
/// doluysa `None` döner ve aday atlanır; üst çağrı yapılmaz.
#[allow(clippy::result_large_err, reason = "hata yanıtı aynen döner")]
pub(crate) async fn rest_auto_denemesi(
    st: &Arc<AppState>,
    hedef: &kervan_yukari::Hedef,
    raw_val: &serde_json::Value,
    stream: bool,
) -> Option<Result<Response, (Response, bool)>> {
    let izin = match rest_kabulu(st, &hedef.ad).await {
        RestKabulu::Izinli(izin) => izin,
        RestKabulu::BiletYok | RestKabulu::KotaDolu => return None,
    };
    Some(rest_denemesi_ic(st, hedef, raw_val, None, stream, izin).await)
}

async fn yukari_hatasi_sonucu(
    st: &Arc<AppState>,
    ad: &str,
    e: kervan_yukari::YukariHatasi,
) -> (Response, bool) {
    let yeniden = yeniden_denenebilir(&e);
    if let kervan_yukari::YukariHatasi::HttpHatasi(429, govde, retry) = &e {
        deftere_yaz(
            st,
            ad,
            crate::kota::Sonuc::Kota,
            Some(kota_notu(govde, *retry)),
        )
        .await;
    }
    if saglayici_arizasi(&e) {
        st.router.record_failure(ad).await;
    }
    (yukari_hatasini_don(e), yeniden)
}

#[allow(clippy::result_large_err, reason = "hata yanıtı aynen döner")]
async fn nonstream_denemesi(
    st: &Arc<AppState>,
    hedef: &kervan_yukari::Hedef,
    raw_val: &serde_json::Value,
    alt_model: Option<&str>,
    t: std::time::Instant,
    izin: Option<Arc<()>>,
) -> Result<Response, (Response, bool)> {
    let _izin = izin;
    match st.yukari.gonder(hedef, raw_val, alt_model).await {
        Ok(yanit) => {
            st.router
                .record_success(&hedef.ad, t.elapsed().as_millis() as u64)
                .await;
            deftere_yaz(st, &hedef.ad, crate::kota::Sonuc::Basari, None).await;
            Ok((StatusCode::OK, Json(yanit)).into_response())
        }
        Err(e) => Err(yukari_hatasi_sonucu(st, &hedef.ad, e).await),
    }
}

async fn akis_sonucu_kaydet(
    st: Arc<AppState>,
    ad: String,
    baslangic: std::time::Instant,
    izin: Option<Arc<()>>,
    mut upstream: tokio::sync::mpsc::Receiver<Result<String, kervan_yukari::YukariHatasi>>,
    downstream: tokio::sync::mpsc::Sender<Result<axum::body::Bytes, std::io::Error>>,
) {
    let _izin = izin;
    let mut downstream_open = true;
    let basarili = loop {
        match upstream.recv().await {
            Some(Ok(parca)) => {
                let terminal = done_cercevesi_mi(&parca);
                if downstream_open
                    && downstream
                        .send(Ok(axum::body::Bytes::from(parca)))
                        .await
                        .is_err()
                {
                    downstream_open = false;
                }
                if terminal {
                    break true;
                }
            }
            Some(Err(e)) => {
                if downstream_open {
                    drop(
                        downstream
                            .send(Err(std::io::Error::other(e.to_string())))
                            .await,
                    );
                }
                break false;
            }
            None => break false,
        }
    };
    drop(downstream);
    if basarili {
        st.router
            .record_success(&ad, baslangic.elapsed().as_millis() as u64)
            .await;
        deftere_yaz(&st, &ad, crate::kota::Sonuc::Basari, None).await;
    } else {
        st.router.record_failure(&ad).await;
    }
}

#[allow(
    clippy::result_large_err,
    reason = "hata yaniti istemciye aynen doner; Boxing cagri yerlerini karmasiklastirirdi"
)]
async fn rest_denemesi_ic(
    st: &Arc<AppState>,
    hedef: &kervan_yukari::Hedef,
    raw_val: &serde_json::Value,
    alt_model: Option<&str>,
    stream: bool,
    izin: Option<Arc<()>>,
) -> Result<Response, (Response, bool)> {
    let t = std::time::Instant::now();
    if stream {
        let st2 = st.clone();
        let hedef2 = hedef.clone();
        let raw2 = raw_val.clone();
        let alt2 = alt_model.map(str::to_string);
        tokio::spawn(async move {
            match st2
                .yukari
                .gonder_akis(&hedef2, &raw2, alt2.as_deref())
                .await
            {
                Ok(upstream) => {
                    let (tx_out, rx_out) =
                        tokio::sync::mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(32);
                    tokio::spawn(akis_sonucu_kaydet(
                        st2.clone(),
                        hedef2.ad.clone(),
                        t,
                        izin,
                        upstream,
                        tx_out,
                    ));
                    let mut rx_out = rx_out;
                    let stream = futures_util::stream::poll_fn(move |cx| rx_out.poll_recv(cx));
                    let mut resp = Response::new(axum::body::Body::from_stream(stream));
                    *resp.status_mut() = StatusCode::OK;
                    resp.headers_mut().insert(
                        axum::http::header::CONTENT_TYPE,
                        axum::http::HeaderValue::from_static("text/event-stream"),
                    );
                    resp.headers_mut().insert(
                        axum::http::header::CACHE_CONTROL,
                        axum::http::HeaderValue::from_static("no-cache"),
                    );
                    resp.headers_mut().insert(
                        axum::http::header::CONNECTION,
                        axum::http::HeaderValue::from_static("keep-alive"),
                    );
                    Ok(resp)
                }
                Err(e) => {
                    let _izin = izin;
                    Err(yukari_hatasi_sonucu(&st2, &hedef2.ad, e).await)
                }
            }
        })
        .await
        .unwrap_or_else(|_| {
            Err((
                hata(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "REST akış görevi sonuç üretmeden kapandı",
                ),
                true,
            ))
        })
    } else if izin.is_some() {
        let st2 = st.clone();
        let hedef2 = hedef.clone();
        let raw2 = raw_val.clone();
        let alt2 = alt_model.map(str::to_string);
        tokio::spawn(async move {
            nonstream_denemesi(&st2, &hedef2, &raw2, alt2.as_deref(), t, izin).await
        })
        .await
        .unwrap_or_else(|_| {
            Err((
                hata(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "REST sonuç görevi sonuç üretmeden kapandı",
                ),
                true,
            ))
        })
    } else {
        nonstream_denemesi(st, hedef, raw_val, alt_model, t, None).await
    }
}

fn yukari_hatasini_don(err: kervan_yukari::YukariHatasi) -> Response {
    match err {
        kervan_yukari::YukariHatasi::AnahtarYok(env_ad) => hata(
            StatusCode::SERVICE_UNAVAILABLE,
            &format!(
                "Sağlayıcı API anahtarı bulunamadı: Ortam değişkeni '{}' tanımlı değil",
                env_ad
            ),
        ),
        kervan_yukari::YukariHatasi::Desteklenmiyor(alan) => hata(
            StatusCode::NOT_IMPLEMENTED,
            &format!("desteklenmiyor: {}", alan),
        ),
        kervan_yukari::YukariHatasi::DevreAcik { ad, kalan_sure_ms } => hata(
            StatusCode::SERVICE_UNAVAILABLE,
            &format!(
                "Devre kesici açık: {} ({}ms sonra tekrar denenecek)",
                ad, kalan_sure_ms
            ),
        ),
        kervan_yukari::YukariHatasi::Sogumada {
            ad,
            retry_after_saniye,
        } => {
            let mut resp = hata(
                StatusCode::TOO_MANY_REQUESTS,
                &format!(
                    "Sağlayıcı soğumada: {} (Retry-After: {}s)",
                    ad, retry_after_saniye
                ),
            );
            if let Ok(val) = axum::http::HeaderValue::from_str(&retry_after_saniye.to_string()) {
                resp.headers_mut()
                    .insert(axum::http::header::RETRY_AFTER, val);
            }
            resp
        }
        kervan_yukari::YukariHatasi::HttpHatasi(429, govde, retry_after) => {
            let mut resp = hata(
                StatusCode::TOO_MANY_REQUESTS,
                &format!("Yukarı akış 429 hatası: {}", govde),
            );
            if let Some(sn) = retry_after
                && let Ok(val) = axum::http::HeaderValue::from_str(&sn.to_string())
            {
                resp.headers_mut()
                    .insert(axum::http::header::RETRY_AFTER, val);
            }
            resp
        }
        kervan_yukari::YukariHatasi::HttpHatasi(durum, govde, _) => {
            let status = StatusCode::from_u16(durum).unwrap_or(StatusCode::BAD_GATEWAY);
            hata(
                status,
                &format!("Yukarı akış HTTP hatası ({}): {}", durum, govde),
            )
        }
        kervan_yukari::YukariHatasi::AgHatasi(m) => hata(
            StatusCode::BAD_GATEWAY,
            &format!("Yukarı akış ağ bağlantı hatası: {}", m),
        ),
        kervan_yukari::YukariHatasi::JsonHatasi(m) => hata(
            StatusCode::BAD_GATEWAY,
            &format!("Yukarı akış JSON hatası: {}", m),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Kota, SaglayiciTavan};
    use std::collections::HashMap;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn durum(rest_hedefleri: HashMap<String, kervan_yukari::Hedef>) -> Arc<AppState> {
        let temp_dir =
            std::env::temp_dir().join(format!("kervan_rest_test_{}", rand::random::<u64>()));
        let _ = std::fs::create_dir_all(&temp_dir);
        let defter = kervan_saglayici::kota::Defter::ac(temp_dir.join("defter.log")).unwrap();
        let ortam = kervan_havuz::pool::Ortam {
            profiles_root: temp_dir,
            browser: kervan_tarayici::browser::BrowserBinary(std::path::PathBuf::from(".")),
            geckodriver: std::path::PathBuf::from("."),
            headless: true,
        };
        let pool = kervan_havuz::pool::Pool::new(
            vec![],
            kervan_tarayici::config::Pacing::default(),
            &Default::default(),
            &Default::default(),
            ortam,
        )
        .unwrap();
        let mut saglayici_tavan = HashMap::new();
        saglayici_tavan.insert(
            "mock".to_string(),
            SaglayiciTavan {
                tavan_hafta_istek: Some(1),
                ..Default::default()
            },
        );
        Arc::new(AppState {
            pool,
            defter,
            kota_ayar: Kota {
                saglayici_tavan,
                ..Default::default()
            },
            saglayicilar: Default::default(),
            varsayilan_saglayici: "gemini".into(),
            timeout: Duration::from_secs(5),
            eklenti_hub: crate::eklenti::EklentiHub::new(),
            compressor: crate::compressor::Compressor::new(),
            router: crate::router::SmartRouter::new(crate::router::RoutingStrategy::Lkgp),
            sayaclar: Default::default(),
            rest_hedefleri,
            yukari: kervan_yukari::Yukari::yeni_cozuculu(
                Default::default(),
                Arc::new(|ad| (ad == "TEST_REST_IPTAL_KEY").then(|| "test-key".into())),
            ),
            yedek_deneme: true,
            azami_deneme: 3,
            panel: Default::default(),
        })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn nonstream_iptal_edilse_de_tavan_biletiyle_sonucu_kaydeder() {
        let up = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = up.local_addr().unwrap();
        let (ilk_tx, ilk_rx) = tokio::sync::oneshot::channel();
        let (devam_tx, devam_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut socket, _) = up.accept().await.unwrap();
            let mut alinan = Vec::new();
            let mut tmp = [0u8; 1024];
            loop {
                let n = socket.read(&mut tmp).await.unwrap_or(0);
                if n == 0 {
                    break;
                }
                alinan.extend_from_slice(&tmp[..n]);
                if let Some(pos) = alinan.windows(4).position(|w| w == b"\r\n\r\n") {
                    // HTTP başlık adları protokol gereği ASCII'dir.
                    let baslik = String::from_utf8_lossy(&alinan[..pos]).to_ascii_lowercase();
                    let uzunluk = baslik
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if alinan.len() >= pos + 4 + uzunluk {
                        break;
                    }
                }
            }
            let _ = ilk_tx.send(());
            let _ = devam_rx.await;
            let govde = serde_json::json!({
                "id": "chatcmpl-rest-iptal",
                "object": "chat.completion",
                "created": 1700000000,
                "model": "mock-model",
                "choices": [{
                    "index": 0,
                    "message": {"role": "assistant", "content": "tamam"},
                    "finish_reason": "stop"
                }]
            })
            .to_string();
            let yanit = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                govde.len(),
                govde
            );
            socket.write_all(yanit.as_bytes()).await.unwrap();
            let _ = socket.shutdown().await;
        });

        let mut rest = HashMap::new();
        rest.insert(
            "mock".to_string(),
            kervan_yukari::Hedef {
                ad: "mock".into(),
                bicim: "openai".into(),
                taban_url: format!("http://{up_addr}"),
                anahtar_env: "TEST_REST_IPTAL_KEY".into(),
                model: "mock-model".into(),
                yol: None,
                zaman_asimi: Duration::from_secs(5),
            },
        );
        let st = durum(rest);
        let hedef = st.rest_hedefleri.get("mock").cloned().unwrap();
        let raw = serde_json::json!({
            "model": "mock",
            "messages": [{"role": "user", "content": "merhaba"}]
        });
        let mut deneme = Box::pin(rest_denemesi(&st, &hedef, &raw, None, false));
        tokio::select! {
            _ = &mut deneme => panic!("upstream beklemeden donmemeli"),
            _ = ilk_rx => {}
        }
        drop(deneme);

        devam_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if st.defter.son_izler("mock", "mock", 3600).await.len() == 1 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("iptal edilen istekte de basari deftere yazilmali");
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Some(bilet) = st.eklenti_hub.kota_izni_al("mock", "mock").await {
                    drop(bilet);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("bilet serbest kalmali");
    }
}
