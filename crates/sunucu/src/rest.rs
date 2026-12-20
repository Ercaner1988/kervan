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

fn kayit_gorevi_baslat(
    st: Arc<AppState>,
    ad: String,
    gecen: u64,
    izin: Option<Arc<()>>,
    basarili: bool,
) {
    tokio::spawn(async move {
        let _izin = izin;
        if basarili {
            st.router.record_success(&ad, gecen).await;
            deftere_yaz(&st, &ad, crate::kota::Sonuc::Basari, None).await;
        } else {
            st.router.record_failure(&ad).await;
        }
    });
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
        match st.yukari.gonder_akis(hedef, raw_val, alt_model).await {
            Ok(mut rx) => {
                let st_bitis = st.clone();
                let ad = hedef.ad.clone();
                let baslangic = t;
                let mut izin = izin;
                let mut bitti = false;
                let stream = futures_util::stream::poll_fn(move |cx| {
                    use std::task::Poll;
                    if bitti {
                        return Poll::Ready(None);
                    }
                    let (parca, basarili) = match rx.poll_recv(cx) {
                        Poll::Ready(Some(Ok(parca))) => {
                            let son = done_cercevesi_mi(&parca);
                            let govde = Some(Ok(axum::body::Bytes::from(parca)));
                            if !son {
                                return Poll::Ready(govde);
                            }
                            (govde, true)
                        }
                        Poll::Ready(Some(Err(e))) => {
                            (Some(Err(std::io::Error::other(e.to_string()))), false)
                        }
                        Poll::Ready(None) => (None, false),
                        Poll::Pending => return Poll::Pending,
                    };
                    bitti = true;
                    kayit_gorevi_baslat(
                        st_bitis.clone(),
                        ad.clone(),
                        baslangic.elapsed().as_millis() as u64,
                        izin.take(),
                        basarili,
                    );
                    Poll::Ready(parca)
                });
                let body = axum::body::Body::from_stream(stream);
                let mut resp = Response::new(body);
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
                let yeniden = yeniden_denenebilir(&e);
                // 429 = kotanın gerçekten dolduğu tek kanıt. Tarayıcı yolu bunu
                // deftere yazıyordu, REST yolu yazmıyordu (ücretsiz katmanların
                // limitleri bu yüzden öğrenilmiyordu).
                if let kervan_yukari::YukariHatasi::HttpHatasi(429, govde, retry) = &e {
                    deftere_yaz(
                        st,
                        &hedef.ad,
                        crate::kota::Sonuc::Kota,
                        Some(kota_notu(govde, *retry)),
                    )
                    .await;
                }
                if saglayici_arizasi(&e) {
                    st.router.record_failure(&hedef.ad).await;
                }
                Err((yukari_hatasini_don(e), yeniden))
            }
        }
    } else {
        let _izin = izin;
        match st.yukari.gonder(hedef, raw_val, alt_model).await {
            Ok(yanit) => {
                st.router
                    .record_success(&hedef.ad, t.elapsed().as_millis() as u64)
                    .await;
                deftere_yaz(st, &hedef.ad, crate::kota::Sonuc::Basari, None).await;
                Ok((StatusCode::OK, Json(yanit)).into_response())
            }
            Err(e) => {
                let yeniden = yeniden_denenebilir(&e);
                // 429 = kotanın gerçekten dolduğu tek kanıt. Tarayıcı yolu bunu
                // deftere yazıyordu, REST yolu yazmıyordu (ücretsiz katmanların
                // limitleri bu yüzden öğrenilmiyordu).
                if let kervan_yukari::YukariHatasi::HttpHatasi(429, govde, retry) = &e {
                    deftere_yaz(
                        st,
                        &hedef.ad,
                        crate::kota::Sonuc::Kota,
                        Some(kota_notu(govde, *retry)),
                    )
                    .await;
                }
                if saglayici_arizasi(&e) {
                    st.router.record_failure(&hedef.ad).await;
                }
                Err((yukari_hatasini_don(e), yeniden))
            }
        }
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
