//! `auto` isteğinin REST adayına düşmesi ve `/yonlendirme` uçlarının
//! gerçek seçim listesini göstermesi. `p5_e2e` yalnız `kervan/<ad>` açık adını
//! sınıyordu; burada akıllı yönlendirme yolu sınanır.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use kervan_sunucu::config::{Kota, SaglayiciTavan};
use kervan_sunucu::router::RoutingStrategy;
use kervan_sunucu::server::{self, AppState};

fn durum(rest_hedefleri: std::collections::HashMap<String, kervan_yukari::Hedef>) -> Arc<AppState> {
    durum_kota(rest_hedefleri, Default::default())
}

fn durum_kota(
    rest_hedefleri: std::collections::HashMap<String, kervan_yukari::Hedef>,
    kota_ayar: Kota,
) -> Arc<AppState> {
    let temp_dir = std::env::temp_dir().join(format!("kervan_p9_test_{}", rand::random::<u64>()));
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

    Arc::new(AppState {
        pool,
        defter,
        kota_ayar,
        saglayicilar: Default::default(),
        varsayilan_saglayici: "gemini".into(),
        timeout: Duration::from_secs(5),
        eklenti_hub: kervan_sunucu::eklenti::EklentiHub::new(),
        compressor: kervan_sunucu::compressor::Compressor::new(),
        router: kervan_sunucu::router::SmartRouter::new(RoutingStrategy::Lkgp),
        sayaclar: Default::default(),
        rest_hedefleri,
        yukari: kervan_yukari::Yukari::yeni_cozuculu(
            Default::default(),
            Arc::new(|ad| {
                matches!(ad, "TEST_P9_AUTO_KEY" | "TEST_P9_FAILOVER_KEY").then(|| "test-key".into())
            }),
        ),
        yedek_deneme: true,
        azami_deneme: 3,
        panel: Default::default(),
    })
}

async fn auto_stratejisi(st: &AppState) {
    *st.router.strategy.write().await = RoutingStrategy::Auto;
}

fn istek_govdesi(model: &str, icerik: &str) -> Value {
    json!({
        "model": model,
        "messages": [{"role": "user", "content": icerik}]
    })
}

fn arac_ekle(mut govde: Value) -> Value {
    govde["tools"] = json!([{"type": "function", "function": {"name": "f", "parameters": {}}}]);
    govde
}

fn akis_ekle(mut govde: Value) -> Value {
    govde["stream"] = json!(true);
    govde
}

fn yanit_json(icerik: &str) -> String {
    json!({
        "id": "chatcmpl-p9",
        "object": "chat.completion",
        "created": 1700000000,
        "model": "mock-model",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": icerik},
            "finish_reason": "stop"
        }]
    })
    .to_string()
}

async fn istegi_oku(socket: &mut TcpStream) {
    let mut buffer = Vec::new();
    let mut tmp = [0u8; 1024];
    let mut body_start = None;
    let mut content_length = None;
    loop {
        let n = socket.read(&mut tmp).await.unwrap();
        if n == 0 {
            break;
        }
        buffer.extend_from_slice(&tmp[..n]);
        if body_start.is_none()
            && let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n")
        {
            body_start = Some(pos + 4);
            let header_str = String::from_utf8_lossy(&buffer[..pos]);
            for line in header_str.lines() {
                let lower = line.to_lowercase();
                if lower.starts_with("content-length:")
                    && let Some(val) = line.split(':').nth(1)
                {
                    content_length = val.trim().parse::<usize>().ok();
                }
            }
        }
        if let (Some(start), Some(cl)) = (body_start, content_length)
            && buffer.len() >= start + cl
        {
            break;
        }
    }
}

async fn yanit_yaz(socket: &mut TcpStream, kod: u16, govde: &str) {
    let sebep = if kod == 200 { "OK" } else { "X" };
    let yanit = format!(
        "HTTP/1.1 {kod} {sebep}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{govde}",
        govde.len()
    );
    socket.write_all(yanit.as_bytes()).await.unwrap();
    let _ = socket.shutdown().await;
}

fn sahte_yukari(
    listener: TcpListener,
    sayac: Arc<AtomicUsize>,
    icerik: &'static str,
) -> tokio::task::JoinHandle<()> {
    sahte_yukari_tek(listener, sayac, icerik, 200)
}

fn sahte_yukari_kod(
    listener: TcpListener,
    sayac: Arc<AtomicUsize>,
    kod: u16,
) -> tokio::task::JoinHandle<()> {
    sahte_yukari_tek(listener, sayac, "yedek yanit", kod)
}

fn sahte_yukari_tek(
    listener: TcpListener,
    sayac: Arc<AtomicUsize>,
    icerik: &'static str,
    kod: u16,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        sayac.fetch_add(1, Ordering::SeqCst);
        istegi_oku(&mut socket).await;
        let govde = if kod == 200 {
            yanit_json(icerik)
        } else {
            json!({"error": {"message": "yukari arizasi"}}).to_string()
        };
        yanit_yaz(&mut socket, kod, &govde).await;
    })
}

fn rest_hedefi(ad: &str, addr: SocketAddr, env_key: &str) -> kervan_yukari::Hedef {
    kervan_yukari::Hedef {
        ad: ad.into(),
        bicim: "openai".into(),
        taban_url: format!("http://{addr}"),
        anahtar_env: env_key.into(),
        model: "mock-model".into(),
        yol: None,
        zaman_asimi: Duration::from_secs(5),
    }
}

fn tavan_ayari(ad: &str, tavan: SaglayiciTavan) -> Kota {
    let mut saglayici_tavan = std::collections::HashMap::new();
    saglayici_tavan.insert(ad.to_string(), tavan);
    Kota {
        saglayici_tavan,
        ..Default::default()
    }
}

fn sahte_yukari_kontrollu(
    listener: TcpListener,
    sayac: Arc<AtomicUsize>,
    ilk_geldi: tokio::sync::oneshot::Sender<()>,
    devam: tokio::sync::oneshot::Receiver<()>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ilk = Some((ilk_geldi, devam));
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let sira = sayac.fetch_add(1, Ordering::SeqCst);
            let ilk_bilgi = if sira == 0 { ilk.take() } else { None };
            tokio::spawn(async move {
                istegi_oku(&mut socket).await;
                if let Some((ilk_geldi, devam)) = ilk_bilgi {
                    let _ = ilk_geldi.send(());
                    let _ = devam.await;
                }
                yanit_yaz(&mut socket, 200, &yanit_json("kontrollu yanit")).await;
            });
        }
    })
}

fn sahte_yukari_sse_kontrollu(
    listener: TcpListener,
    sayac: Arc<AtomicUsize>,
    ilk_geldi: tokio::sync::oneshot::Sender<()>,
    done_gonder: tokio::sync::oneshot::Receiver<()>,
    eof_devam: tokio::sync::oneshot::Receiver<()>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ilk = Some((ilk_geldi, done_gonder, eof_devam));
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let sira = sayac.fetch_add(1, Ordering::SeqCst);
            let ilk_bilgi = if sira == 0 { ilk.take() } else { None };
            tokio::spawn(async move {
                istegi_oku(&mut socket).await;
                if let Some((ilk_geldi, done_gonder, eof_devam)) = ilk_bilgi {
                    socket
                        .write_all(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"[DONE]\"}}]}\n\n"
                                .as_bytes(),
                        )
                        .await
                        .unwrap();
                    socket.flush().await.unwrap();
                    let _ = ilk_geldi.send(());
                    let _ = done_gonder.await;
                    socket.write_all(b"data: [DONE]\n\n").await.unwrap();
                    socket.flush().await.unwrap();
                    let _ = eof_devam.await;
                    let _ = socket.shutdown().await;
                } else {
                    yanit_yaz(&mut socket, 200, &yanit_json("ikinci yanit")).await;
                }
            });
        }
    })
}

async fn sunucu_ac(state: Arc<AppState>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, server::router(state)).await.unwrap();
    });
    addr
}

fn istemci() -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::config::Config::builder()
            .timeout_global(Some(Duration::from_secs(5)))
            .build(),
    )
}

fn gonder_kod(addr: SocketAddr, govde: Value) -> u16 {
    match istemci()
        .post(&format!("http://{addr}/v1/chat/completions"))
        .send_json(govde)
    {
        Ok(r) => r.status().as_u16(),
        Err(ureq::Error::StatusCode(k)) => k,
        Err(e) => panic!("beklenmeyen hata: {e}"),
    }
}

async fn kod_iste(addr: SocketAddr, govde: Value) -> u16 {
    tokio::task::spawn_blocking(move || gonder_kod(addr, govde))
        .await
        .unwrap()
}

fn gonder_json(addr: SocketAddr, govde: Value) -> Value {
    istemci()
        .post(&format!("http://{addr}/v1/chat/completions"))
        .send_json(govde)
        .expect("istek kabul edilmeli")
        .body_mut()
        .read_json()
        .expect("gecerli JSON")
}

async fn json_iste(addr: SocketAddr, govde: Value) -> Value {
    tokio::task::spawn_blocking(move || gonder_json(addr, govde))
        .await
        .unwrap()
}

fn sse_ilk_parcayi_oku(
    addr: SocketAddr,
    istek: Value,
    ilk_parca: tokio::sync::oneshot::Sender<()>,
) -> (BufReader<impl std::io::Read>, String) {
    let yanit = istemci()
        .post(&format!("http://{addr}/v1/chat/completions"))
        .send_json(istek)
        .expect("akis istegi kabul edilmeli");
    assert_eq!(yanit.status().as_u16(), 200);
    let mut oku = BufReader::new(yanit.into_body().into_reader());
    let mut okunan = String::new();
    let mut satir = String::new();
    loop {
        satir.clear();
        let n = oku.read_line(&mut satir).expect("akis satiri okunmali");
        assert!(n > 0, "ilk akis parcasi gelmedi");
        okunan.push_str(&satir);
        if satir.contains("data:") {
            break;
        }
    }
    let _ = ilk_parca.send(());
    (oku, okunan)
}

fn sse_terminale_kadar_oku(
    addr: SocketAddr,
    istek: Value,
    ilk_parca: tokio::sync::oneshot::Sender<()>,
    terminal: tokio::sync::oneshot::Sender<()>,
) -> String {
    let (mut oku, mut okunan) = sse_ilk_parcayi_oku(addr, istek, ilk_parca);
    let mut satir = String::new();
    loop {
        satir.clear();
        let n = oku.read_line(&mut satir).expect("terminal satiri okunmali");
        assert!(n > 0, "terminal akis parcasi gelmedi");
        okunan.push_str(&satir);
        if satir.trim() == "data: [DONE]" {
            break;
        }
    }
    let _ = terminal.send(());
    okunan
}

fn sse_ilk_parcayi_oku_ve_birak(
    addr: SocketAddr,
    istek: Value,
    ilk_parca: tokio::sync::oneshot::Sender<()>,
) -> String {
    let (_oku, okunan) = sse_ilk_parcayi_oku(addr, istek, ilk_parca);
    okunan
}

async fn bekle<T>(rx: tokio::sync::oneshot::Receiver<T>, mesaj: &str) -> T {
    tokio::time::timeout(Duration::from_secs(3), rx)
        .await
        .unwrap_or_else(|_| panic!("{mesaj}"))
        .unwrap()
}

async fn defter_yazimini_bekle(st: &AppState, ad: &str) -> usize {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let sayi = st.defter.son_izler(ad, ad, 3600).await.len();
            if sayi > 0 {
                break sayi;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("SSE kayit gorevi deftere yazmadi")
}

async fn bilet_serbest_bekle(st: &AppState, ad: &str) {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(bilet) = st.eklenti_hub.kota_izni_al(ad, ad).await {
                drop(bilet);
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("REST kabul bileti serbest kalmadi")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_istegi_rest_adayina_duser() {
    let up = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_addr = up.local_addr().unwrap();
    let sayac = Arc::new(AtomicUsize::new(0));
    drop(sahte_yukari(up, sayac.clone(), "auto yaniti"));

    let mut rest = std::collections::HashMap::new();
    rest.insert(
        "mock_auto".to_string(),
        rest_hedefi("mock_auto", up_addr, "TEST_P9_AUTO_KEY"),
    );
    let st = durum(rest);
    auto_stratejisi(st.as_ref()).await;
    let addr = sunucu_ac(st).await;

    let yanit = json_iste(addr, arac_ekle(istek_govdesi("auto", "merhaba"))).await;

    assert_eq!(sayac.load(Ordering::SeqCst), 1, "REST adayi denenmedi");
    assert_eq!(
        yanit["choices"][0]["message"]["content"], "auto yaniti",
        "{yanit}"
    );
}

/// İlk aday 500 dönerse `auto` sıradaki adaya geçmeli. Sıra alfabetiktir
/// (`a_bozuk` önce); Auto puanları eşitken kararlı sıralama özgün sırayı korur.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_ilk_aday_bozuksa_yedege_gecer() {
    let bozuk = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bozuk_addr = bozuk.local_addr().unwrap();
    let saglam = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let saglam_addr = saglam.local_addr().unwrap();
    let bozuk_sayac = Arc::new(AtomicUsize::new(0));
    let saglam_sayac = Arc::new(AtomicUsize::new(0));
    drop(sahte_yukari_kod(bozuk, bozuk_sayac.clone(), 500));
    drop(sahte_yukari_kod(saglam, saglam_sayac.clone(), 200));

    let mut rest = std::collections::HashMap::new();
    rest.insert(
        "a_bozuk".to_string(),
        rest_hedefi("a_bozuk", bozuk_addr, "TEST_P9_FAILOVER_KEY"),
    );
    rest.insert(
        "b_saglam".to_string(),
        rest_hedefi("b_saglam", saglam_addr, "TEST_P9_FAILOVER_KEY"),
    );
    let st = durum(rest);
    auto_stratejisi(st.as_ref()).await;
    let addr = sunucu_ac(st).await;

    let yanit = json_iste(addr, istek_govdesi("auto", "merhaba")).await;

    assert_eq!(bozuk_sayac.load(Ordering::SeqCst), 1, "ilk aday denenmedi");
    assert_eq!(saglam_sayac.load(Ordering::SeqCst), 1, "yedege gecilmedi");
    assert_eq!(yanit["choices"][0]["message"]["content"], "yedek yanit");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn acik_ve_auto_rest_ayni_kota_biletini_paylasir() {
    let up = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_addr = up.local_addr().unwrap();
    let sayac = Arc::new(AtomicUsize::new(0));
    let (ilk_tx, ilk_rx) = tokio::sync::oneshot::channel();
    let (devam_tx, devam_rx) = tokio::sync::oneshot::channel();
    drop(sahte_yukari_kontrollu(up, sayac.clone(), ilk_tx, devam_rx));

    let mut rest = std::collections::HashMap::new();
    rest.insert(
        "mock_auto".to_string(),
        rest_hedefi("mock_auto", up_addr, "TEST_P9_AUTO_KEY"),
    );
    let st = durum_kota(
        rest,
        tavan_ayari(
            "mock_auto",
            SaglayiciTavan {
                tavan_hafta_istek: Some(1),
                ..Default::default()
            },
        ),
    );
    auto_stratejisi(st.as_ref()).await;
    let addr = sunucu_ac(st.clone()).await;

    let ilk = tokio::task::spawn_blocking(move || {
        gonder_kod(addr, istek_govdesi("kervan/mock_auto", "ilk"))
    });
    bekle(ilk_rx, "ilk istek yukariya ulasmadi").await;

    let ikinci_kod = kod_iste(addr, arac_ekle(istek_govdesi("auto", "ikinci"))).await;
    assert_eq!(
        ikinci_kod, 503,
        "bilet elde tutulurken ikinci Auto istegi yukariya gitmemeli"
    );
    assert_eq!(
        sayac.load(Ordering::SeqCst),
        1,
        "bilet alinmayinca ust cagri yok"
    );

    devam_tx.send(()).unwrap();
    assert_eq!(ilk.await.unwrap(), 200);
    assert_eq!(
        st.defter
            .son_izler("mock_auto", "mock_auto", 3600)
            .await
            .len(),
        1,
        "ilk basari deftere bir kez yazilmali"
    );

    let auto_kod = kod_iste(addr, arac_ekle(istek_govdesi("auto", "ucuncu"))).await;
    assert_eq!(auto_kod, 503, "Auto'da aday kalmayinca 503 donmeli");
    bilet_serbest_bekle(st.as_ref(), "mock_auto").await;
    let acik_kod = kod_iste(addr, istek_govdesi("kervan/mock_auto", "ucuncu-acik")).await;
    assert_eq!(acik_kod, 429, "acik REST kota dolunca 429 donmeli");
    assert_eq!(
        sayac.load(Ordering::SeqCst),
        1,
        "kota dolunca ust cagri yok"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_rest_sss_akisi_bileti_govde_ve_kayit_boyunca_tutar() {
    let up = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_addr = up.local_addr().unwrap();
    let sayac = Arc::new(AtomicUsize::new(0));
    let (ilk_tx, ilk_rx) = tokio::sync::oneshot::channel();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    let (eof_tx, eof_rx) = tokio::sync::oneshot::channel();
    drop(sahte_yukari_sse_kontrollu(
        up,
        sayac.clone(),
        ilk_tx,
        done_rx,
        eof_rx,
    ));

    let mut rest = std::collections::HashMap::new();
    rest.insert(
        "mock_auto".to_string(),
        rest_hedefi("mock_auto", up_addr, "TEST_P9_AUTO_KEY"),
    );
    let st = durum_kota(
        rest,
        tavan_ayari(
            "mock_auto",
            SaglayiciTavan {
                tavan_hafta_istek: Some(1),
                ..Default::default()
            },
        ),
    );
    auto_stratejisi(st.as_ref()).await;
    let addr = sunucu_ac(st.clone()).await;

    let (ilk_parca_tx, ilk_parca_rx) = tokio::sync::oneshot::channel();
    let (terminal_tx, terminal_rx) = tokio::sync::oneshot::channel();
    let ilk = tokio::task::spawn_blocking(move || {
        sse_terminale_kadar_oku(
            addr,
            akis_ekle(istek_govdesi("kervan/mock_auto", "akis")),
            ilk_parca_tx,
            terminal_tx,
        )
    });
    bekle(ilk_rx, "ilk istek yukariya ulasmadi").await;
    bekle(ilk_parca_rx, "ilk SSE parcasi gelmedi").await;
    assert_eq!(
        st.defter
            .son_izler("mock_auto", "mock_auto", 3600)
            .await
            .len(),
        0,
        "icerikteki [DONE] kayit tetiklememeli"
    );

    let ikinci_kod = kod_iste(addr, arac_ekle(istek_govdesi("auto", "ikinci"))).await;
    assert_eq!(ikinci_kod, 503, "SSE govdesi bitmeden bilet birakilmamali");
    assert_eq!(
        sayac.load(Ordering::SeqCst),
        1,
        "SSE govdesi surerken ikinci ust cagri yok"
    );

    done_tx.send(()).unwrap();
    bekle(terminal_rx, "terminal SSE parcasi gelmedi").await;
    let govde = ilk.await.unwrap();
    assert!(
        govde.lines().any(|satir| satir.trim() == "data: [DONE]"),
        "gercek terminal frami gelmeli: {govde}"
    );
    let yazilan = defter_yazimini_bekle(st.as_ref(), "mock_auto").await;
    assert_eq!(
        yazilan, 1,
        "terminalden sonra govde birakilsa da tek kayit yazilmali"
    );

    let auto_kod = kod_iste(addr, arac_ekle(istek_govdesi("auto", "ucuncu"))).await;
    assert_eq!(
        auto_kod, 503,
        "SSE sonrasi Auto aday kalmayinca 503 donmeli"
    );
    bilet_serbest_bekle(st.as_ref(), "mock_auto").await;
    let acik_kod = kod_iste(addr, istek_govdesi("kervan/mock_auto", "ucuncu-acik")).await;
    assert_eq!(acik_kod, 429, "SSE sonrasi acik REST 429 donmeli");
    assert_eq!(sayac.load(Ordering::SeqCst), 1, "SSE sonrasi ust cagri yok");
    assert_eq!(
        st.defter
            .son_izler("mock_auto", "mock_auto", 3600)
            .await
            .len(),
        1,
        "engellenen istek deftere yazilmamali"
    );
    eof_tx.send(()).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_rest_sss_istemci_terminal_almadan_ayrilsa_da_kayit_yazar() {
    let up = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_addr = up.local_addr().unwrap();
    let sayac = Arc::new(AtomicUsize::new(0));
    let (ilk_tx, ilk_rx) = tokio::sync::oneshot::channel();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    let (eof_tx, eof_rx) = tokio::sync::oneshot::channel();
    drop(sahte_yukari_sse_kontrollu(
        up,
        sayac.clone(),
        ilk_tx,
        done_rx,
        eof_rx,
    ));

    let mut rest = std::collections::HashMap::new();
    rest.insert(
        "mock_auto".to_string(),
        rest_hedefi("mock_auto", up_addr, "TEST_P9_AUTO_KEY"),
    );
    let st = durum_kota(
        rest,
        tavan_ayari(
            "mock_auto",
            SaglayiciTavan {
                tavan_hafta_istek: Some(1),
                ..Default::default()
            },
        ),
    );
    auto_stratejisi(st.as_ref()).await;
    let addr = sunucu_ac(st.clone()).await;

    let (ilk_parca_tx, ilk_parca_rx) = tokio::sync::oneshot::channel();
    let ilk = tokio::task::spawn_blocking(move || {
        sse_ilk_parcayi_oku_ve_birak(
            addr,
            akis_ekle(istek_govdesi("kervan/mock_auto", "akis")),
            ilk_parca_tx,
        )
    });
    bekle(ilk_rx, "ilk istek yukariya ulasmadi").await;
    bekle(ilk_parca_rx, "ilk SSE parcasi gelmedi").await;
    let govde = ilk.await.unwrap();
    assert!(govde.contains("data:"), "ilk SSE parcasi gelmeli: {govde}");
    assert_eq!(
        st.defter
            .son_izler("mock_auto", "mock_auto", 3600)
            .await
            .len(),
        0,
        "terminal olmadan kayit yazilmamali"
    );
    let ikinci_kod = kod_iste(addr, arac_ekle(istek_govdesi("auto", "ikinci"))).await;
    assert_eq!(ikinci_kod, 503, "istemci ayrilsa da bilet tutulmali");
    assert_eq!(
        sayac.load(Ordering::SeqCst),
        1,
        "istemci ayrilinca ikinci ust cagri yok"
    );

    done_tx.send(()).unwrap();
    let yazilan = defter_yazimini_bekle(st.as_ref(), "mock_auto").await;
    assert_eq!(
        yazilan, 1,
        "istemci ayrilsa da terminal sonucu kaydedilmeli"
    );

    let auto_kod = kod_iste(addr, arac_ekle(istek_govdesi("auto", "ucuncu"))).await;
    assert_eq!(
        auto_kod, 503,
        "SSE sonrasi Auto aday kalmayinca 503 donmeli"
    );
    bilet_serbest_bekle(st.as_ref(), "mock_auto").await;
    let acik_kod = kod_iste(addr, istek_govdesi("kervan/mock_auto", "ucuncu-acik")).await;
    assert_eq!(acik_kod, 429, "SSE sonrasi acik REST 429 donmeli");
    assert_eq!(sayac.load(Ordering::SeqCst), 1, "SSE sonrasi ust cagri yok");
    assert_eq!(
        st.defter
            .son_izler("mock_auto", "mock_auto", 3600)
            .await
            .len(),
        1,
        "engellenen istek deftere yazilmamali"
    );
    eof_tx.send(()).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn yukari_openai_terminal_done_sonrasi_acik_soketi_beklemez() {
    let up = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_addr = up.local_addr().unwrap();
    let sayac = Arc::new(AtomicUsize::new(0));
    let (ilk_tx, ilk_rx) = tokio::sync::oneshot::channel();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    let (eof_tx, eof_rx) = tokio::sync::oneshot::channel();
    drop(sahte_yukari_sse_kontrollu(
        up,
        sayac.clone(),
        ilk_tx,
        done_rx,
        eof_rx,
    ));

    let yukari = kervan_yukari::Yukari::yeni_cozuculu(
        Default::default(),
        Arc::new(|ad| (ad == "TEST_P9_AUTO_KEY").then(|| "test-key".into())),
    );
    let hedef = rest_hedefi("mock_auto", up_addr, "TEST_P9_AUTO_KEY");
    let istek = akis_ekle(istek_govdesi("mock_auto", "akis"));
    let mut rx = yukari
        .gonder_akis(&hedef, &istek, None)
        .await
        .expect("akis baslamali");
    bekle(ilk_rx, "ilk istek yukariya ulasmadi").await;

    let ilk = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .expect("ilk parca gelmedi")
        .expect("ilkan once kanal kapanmamali")
        .expect("ilk parca hata olmamali");
    assert!(ilk.contains("[DONE]"), "ilk icerik parcasi: {ilk}");
    done_tx.send(()).unwrap();
    let done = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .expect("terminal gelmedi")
        .expect("terminalden once kanal kapanmamali")
        .expect("terminal hata olmamali");
    assert_eq!(done.trim(), "data: [DONE]");

    let son = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await;
    assert!(
        matches!(son, Ok(None)),
        "gercek terminalden sonra akis kapanmali, acik soket beklenmemeli: {son:?}"
    );
    eof_tx.send(()).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_bekleyen_rest_adayini_azami_birde_atlayip_ikinciye_gecer() {
    let mesgul_up = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mesgul_addr = mesgul_up.local_addr().unwrap();
    let saglam_up = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let saglam_addr = saglam_up.local_addr().unwrap();
    let mesgul_sayac = Arc::new(AtomicUsize::new(0));
    let saglam_sayac = Arc::new(AtomicUsize::new(0));
    drop(sahte_yukari(mesgul_up, mesgul_sayac.clone(), "a yaniti"));
    drop(sahte_yukari(saglam_up, saglam_sayac.clone(), "b yaniti"));

    let mut rest = std::collections::HashMap::new();
    rest.insert(
        "a_mesgul".to_string(),
        rest_hedefi("a_mesgul", mesgul_addr, "TEST_P9_AUTO_KEY"),
    );
    rest.insert(
        "b_saglam".to_string(),
        rest_hedefi("b_saglam", saglam_addr, "TEST_P9_AUTO_KEY"),
    );
    let mut st = durum_kota(
        rest,
        tavan_ayari(
            "a_mesgul",
            SaglayiciTavan {
                tavan_hafta_istek: Some(1),
                ..Default::default()
            },
        ),
    );
    Arc::get_mut(&mut st).unwrap().azami_deneme = 1;
    auto_stratejisi(st.as_ref()).await;
    let _bilet = st
        .eklenti_hub
        .kota_izni_al("a_mesgul", "a_mesgul")
        .await
        .unwrap();
    let addr = sunucu_ac(st).await;

    let yanit = json_iste(addr, istek_govdesi("auto", "merhaba")).await;

    assert_eq!(
        mesgul_sayac.load(Ordering::SeqCst),
        0,
        "bekleyen aday yukariya gitmemeli"
    );
    assert_eq!(
        saglam_sayac.load(Ordering::SeqCst),
        1,
        "ikinci REST adayi denenmeli"
    );
    assert_eq!(yanit["choices"][0]["message"]["content"], "b yaniti");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn yonlendirme_ucu_secim_listesini_gosterir_ve_dahili_reddeder() {
    let mut rest = std::collections::HashMap::new();
    rest.insert(
        "mock_auto".to_string(),
        kervan_yukari::Hedef {
            ad: "mock_auto".into(),
            bicim: "openai".into(),
            taban_url: "http://127.0.0.1:9".into(),
            anahtar_env: "TEST_P9_YOK".into(),
            model: "mock-model".into(),
            yol: None,
            zaman_asimi: Duration::from_secs(1),
        },
    );
    let addr = sunucu_ac(durum(rest)).await;

    let (durum_json, dahili_kod, rr_kod, rr_json) = tokio::task::spawn_blocking(move || {
        let c = istemci();
        let durum_json: Value = c
            .get(&format!("http://{addr}/yonlendirme"))
            .call()
            .unwrap()
            .body_mut()
            .read_json()
            .unwrap();
        let dahili = c
            .post(&format!("http://{addr}/yonlendirme"))
            .header("Content-Type", "application/json")
            .send_json(json!({"strateji": "quota-share"}));
        let dahili_kod = match dahili {
            Ok(r) => r.status().as_u16(),
            Err(ureq::Error::StatusCode(k)) => k,
            Err(e) => panic!("beklenmeyen hata: {e}"),
        };
        let rr = c
            .post(&format!("http://{addr}/yonlendirme"))
            .header("Content-Type", "application/json")
            .send_json(json!({"strateji": "round-robin"}))
            .expect("round-robin kabul edilmeli");
        let rr_kod = rr.status().as_u16();
        let rr_json: Value = rr.into_body().read_json().unwrap();
        (durum_json, dahili_kod, rr_kod, rr_json)
    })
    .await
    .unwrap();

    assert_eq!(durum_json["strateji"], "lkgp");
    assert_eq!(durum_json["adaylar"], json!(["mock_auto"]));
    assert_eq!(dahili_kod, 400, "dahili strateji POST'ta reddedilmeli");
    assert_eq!(rr_kod, 200);
    assert_eq!(rr_json["strateji"], "round-robin");
}
