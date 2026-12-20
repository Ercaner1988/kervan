//! Eklenti yolu taşıyamadığında havuz yedeğine düşülmesi.
//!
//! NEDEN: eklenti kaydı taze olsa bile (2026-11-15'ten itibaren 90 sn'lik yaş
//! süzgeci ölü kaydı düşürür) tarayıcı tam o anda kapanabilir, sekme askıya
//! alınabilir ya da sayfa yeniden yükleniyor olabilir; eklenti `null` döner.
//! O durumda istek tek adayda 500 "Eklenti hatası" ile kilitleniyor, oysa aynı
//! sağlayıcının havuz hesabı kullanılabilirdi (2026-11-14 ölçümü).
//!
//! Burada sınanan sözleşme iki maddelidir:
//!   1. Eklenti taşıyamazsa istek havuz yoluna düşer (500 değil, havuzun
//!      ürettiği 503).
//!   2. Sağlayıcı KOTA bildirdiğinde (429) havuz DENENMEZ: yeniden denemek
//!      kotayı boşa harcar, yanıt istemciye aynen döner.

use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;

use kervan_sunucu::eklenti::{GelenMesaj, GidenMesaj};
use kervan_sunucu::server::{self, AppState};

/// Boş havuzlu, eklenti kaydı sonradan yapılacak durum.
///
/// Havuz BİLEREK boş: yedek yolunun gerçekten denendiği, dönen hatanın havuz
/// kaynaklı olmasıyla (`... icin tanimli hesap yok`) anlaşılır.
fn durum(timeout: Duration) -> Arc<AppState> {
    durum_kur(timeout, Default::default())
}

fn durum_kur(timeout: Duration, kota_ayar: kervan_sunucu::config::Kota) -> Arc<AppState> {
    let temp_dir = std::env::temp_dir().join(format!("kervan_p11_test_{}", rand::random::<u64>()));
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
        timeout,
        eklenti_hub: kervan_sunucu::eklenti::EklentiHub::new(),
        compressor: kervan_sunucu::compressor::Compressor::new(),
        router: kervan_sunucu::router::SmartRouter::new(
            kervan_sunucu::router::RoutingStrategy::Lkgp,
        ),
        sayaclar: Default::default(),
        rest_hedefleri: Default::default(),
        yukari: kervan_yukari::Yukari::new(),
        yedek_deneme: true,
        azami_deneme: 3,
        panel: Default::default(),
    })
}

async fn sunucu_ac(state: Arc<AppState>) -> std::net::SocketAddr {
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
            .timeout_global(Some(Duration::from_secs(10)))
            .build(),
    )
}

fn istek(addr: std::net::SocketAddr) -> Result<Value, u16> {
    istek_model(addr, "kervan/gemini")
}

fn istek_model(addr: std::net::SocketAddr, model: &str) -> Result<Value, u16> {
    match istemci()
        .post(&format!("http://{addr}/v1/chat/completions"))
        .header("Content-Type", "application/json")
        .send_json(json!({
            "model": model,
            "messages": [{"role": "user", "content": "merhaba"}]
        })) {
        Ok(r) => Ok(r.into_body().read_json().expect("gecerli JSON")),
        Err(ureq::Error::StatusCode(k)) => Err(k),
        Err(e) => panic!("beklenmeyen tasiyici hatasi: {e}"),
    }
}

/// Eklentiye giden istemi yakalar ve sağlayıcı hatası döndürür.
async fn eklenti_hatali(st: Arc<AppState>, mut rx: tokio::sync::mpsc::Receiver<GidenMesaj>) {
    match rx.recv().await {
        Some(GidenMesaj::Sor { id, .. }) => {
            st.eklenti_hub
                .mesaji_isle(GelenMesaj::Hata {
                    id,
                    mesaj: "sahte taşıyıcı hatası: açık bir sekme bulunamadı".into(),
                })
                .await;
        }
        diger => panic!("eklentiye Sor gitmedi: {diger:?}"),
    }
}

/// Eklentiye giden istemi yakalar ve kota metni içeren TAM yanıt döndürür.
async fn eklenti_kota_bildirir(st: Arc<AppState>, mut rx: tokio::sync::mpsc::Receiver<GidenMesaj>) {
    match rx.recv().await {
        Some(GidenMesaj::Sor { id, .. }) => {
            st.eklenti_hub
                .mesaji_isle(GelenMesaj::Parca {
                    id: id.clone(),
                    delta: "Kotanız doldu, yarın deneyin.".into(),
                    done: true,
                })
                .await;
        }
        diger => panic!("eklentiye Sor gitmedi: {diger:?}"),
    }
}

/// 1) Eklenti kaydı VAR ama eklenti taşıyamıyor → havuz yedeği denenir.
///
/// Dönen 500, eski kusurun ta kendisidir; kabul edilen sonuç havuzun
/// ürettiği hatadır (boş havuzda 503).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn eklenti_tasiyamazsa_havuz_yedegine_duser() {
    let st = durum(Duration::from_secs(5));
    let (tx, rx) = tokio::sync::mpsc::channel(8);
    st.eklenti_hub
        .sekme_kaydet("gemini".into(), "varsayilan".into(), tx)
        .await;
    assert!(st.eklenti_hub.sekme_var_mi("gemini").await);

    let hub = st.clone();
    tokio::spawn(async move { eklenti_hatali(hub, rx).await });

    let addr = sunucu_ac(st).await;
    let kod = tokio::task::spawn_blocking(move || istek(addr))
        .await
        .unwrap()
        .expect_err("eklenti tasiyamadiginda 200 beklenmiyor");

    assert_eq!(
        kod, 503,
        "eklenti hatasi havuz yedegine dusmeli; 500 = eski kilitlenme geri geldi"
    );
}

/// 2) Sağlayıcı KOTA bildirdi → 429 aynen döner, havuz DENENMEZ.
///
/// Havuz denenmiş olsaydı boş havuz 503 üretirdi; 429 görmek yedeğin
/// atlandığının kanıtıdır.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn kota_yaniti_yedege_dusmez() {
    let st = durum(Duration::from_secs(5));
    let (tx, rx) = tokio::sync::mpsc::channel(8);
    st.eklenti_hub
        .sekme_kaydet("gemini".into(), "varsayilan".into(), tx)
        .await;

    let hub = st.clone();
    tokio::spawn(async move { eklenti_kota_bildirir(hub, rx).await });

    let addr = sunucu_ac(st).await;
    let kod = tokio::task::spawn_blocking(move || istek(addr))
        .await
        .unwrap()
        .expect_err("kota yanitinda 200 beklenmiyor");

    assert_eq!(
        kod, 429,
        "kota sinyali istemciye 429 donmeli; 503 = havuz yedegi bosuna denendi"
    );
}

#[tokio::test]
async fn auto_kotasi_dolmus_web_profilleri_yerine_uygun_olani_secer() {
    let st = durum_kur(
        Duration::from_secs(2),
        kervan_sunucu::config::Kota {
            tavan_5saat_istek: Some(1),
            ..Default::default()
        },
    );
    *st.router.strategy.write().await = kervan_sunucu::router::RoutingStrategy::Auto;
    let mut profiller = Vec::new();
    for i in 0..8 {
        let (tx, rx) = tokio::sync::mpsc::channel(2);
        let profil = format!("Işık-{i}");
        st.eklenti_hub
            .sekme_kaydet("gemini".into(), profil.clone(), tx)
            .await;
        if i < 7 {
            st.defter
                .yaz(
                    &profil,
                    "gemini",
                    kervan_saglayici::kota::Sonuc::Basari,
                    None,
                )
                .await;
        }
        profiller.push(rx);
    }
    let addr = sunucu_ac(st.clone()).await;
    let gonder = move || {
        istemci()
            .post(&format!("http://{addr}/v1/chat/completions"))
            .send_json(json!({
                "model": "auto", "messages": [{"role": "user", "content": "Şule"}]
            }))
    };
    let ilk = tokio::task::spawn_blocking(gonder);
    let mesaj = tokio::time::timeout(Duration::from_secs(3), profiller[7].recv()).await;
    let Ok(Some(GidenMesaj::Sor { id, .. })) = mesaj else {
        panic!("Auto, kotası olan Işık-7 profiline göndermedi: {mesaj:?}");
    };
    st.eklenti_hub
        .mesaji_isle(GelenMesaj::Parca {
            id,
            delta: "Işık-7 yanıtı".into(),
            done: false,
        })
        .await;
    let devam = tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            match profiller[7].recv().await {
                Some(GidenMesaj::Durdur { .. }) => {}
                Some(GidenMesaj::Sor { id, .. }) => break id,
                diger => panic!("Devam isteği yerine: {diger:?}"),
            }
        }
    })
    .await
    .expect("Devam isteği de Işık-7 profiline gitmeli");
    st.eklenti_hub
        .mesaji_isle(GelenMesaj::Parca {
            id: devam,
            delta: "Şule devamı".into(),
            done: true,
        })
        .await;
    let yanit: Value = ilk.await.unwrap().unwrap().into_body().read_json().unwrap();
    let metin = yanit["choices"][0]["message"]["content"].as_str().unwrap();
    assert!(metin.starts_with("Işık-7 yanıtı"));
    assert!(metin.ends_with("Şule devamı"));
    assert!(matches!(
        tokio::task::spawn_blocking(gonder).await.unwrap(),
        Err(ureq::Error::StatusCode(503))
    ));
    for rx in &mut profiller {
        assert!(
            rx.try_recv().is_err(),
            "kotası dolmuş profile bir istek daha gitti"
        );
    }
}

#[tokio::test]
async fn auto_eszamanli_istege_son_kota_hakkini_iki_kez_vermez() {
    let st = durum_kur(
        Duration::from_secs(6),
        kervan_sunucu::config::Kota {
            tavan_5saat_istek: Some(1),
            ..Default::default()
        },
    );
    *st.router.strategy.write().await = kervan_sunucu::router::RoutingStrategy::Auto;
    let (tx, mut rx) = tokio::sync::mpsc::channel(2);
    st.eklenti_hub
        .sekme_kaydet("gemini".into(), "Işık".into(), tx)
        .await;
    let addr = sunucu_ac(st.clone()).await;
    let gonder = move || {
        istemci()
            .post(&format!("http://{addr}/v1/chat/completions"))
            .send_json(json!({
                "model": "auto", "messages": [{"role": "user", "content": "Şule"}]
            }))
    };

    let ilk = tokio::task::spawn_blocking(gonder);
    let Some(GidenMesaj::Sor { id, .. }) = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
    else {
        panic!("İlk istek eklentiye ulaşmadı");
    };
    let ikinci = tokio::task::spawn_blocking(gonder);
    let sonuc = tokio::time::timeout(Duration::from_secs(2), ikinci).await;
    assert!(
        matches!(sonuc, Ok(Ok(Err(ureq::Error::StatusCode(503))))),
        "İlk istek sürerken ikinci istek aynı kota hakkını almamalı: {sonuc:?}"
    );
    assert!(rx.try_recv().is_err());

    st.eklenti_hub
        .mesaji_isle(GelenMesaj::Hata {
            id,
            mesaj: "Taklit taşıyıcı kapandı".into(),
        })
        .await;
    assert!(matches!(
        ilk.await.unwrap(),
        Err(ureq::Error::StatusCode(500))
    ));
    let tekrar = tokio::task::spawn_blocking(gonder);
    let Some(GidenMesaj::Sor { id, .. }) = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
    else {
        panic!("Başarısız denemenin kota hakkı bırakılmadı");
    };
    st.eklenti_hub
        .mesaji_isle(GelenMesaj::Parca {
            id,
            delta: "Işık yanıtı".into(),
            done: true,
        })
        .await;
    assert_eq!(tekrar.await.unwrap().unwrap().status().as_u16(), 200);
    assert!(matches!(
        tokio::task::spawn_blocking(gonder).await.unwrap(),
        Err(ureq::Error::StatusCode(503))
    ));
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn auto_mesgul_profili_atlayip_tek_denemeyi_bos_profile_kullanir() {
    let mut st = durum_kur(
        Duration::from_secs(6),
        kervan_sunucu::config::Kota {
            tavan_gun_istek: Some(1),
            ..Default::default()
        },
    );
    Arc::get_mut(&mut st).unwrap().azami_deneme = 1;
    *st.router.strategy.write().await = kervan_sunucu::router::RoutingStrategy::Auto;
    let (tx_a, mut rx_a) = tokio::sync::mpsc::channel(2);
    let (tx_b, mut rx_b) = tokio::sync::mpsc::channel(2);
    st.eklenti_hub
        .sekme_kaydet("gemini".into(), "Işık".into(), tx_a)
        .await;
    st.eklenti_hub
        .sekme_kaydet("gemini".into(), "Şule".into(), tx_b)
        .await;
    let addr = sunucu_ac(st.clone()).await;
    let gonder = move || {
        istemci()
            .post(&format!("http://{addr}/v1/chat/completions"))
            .send_json(json!({
                "model": "auto", "messages": [{"role": "user", "content": "İstek"}]
            }))
    };
    let ilk = tokio::task::spawn_blocking(gonder);
    let (mesaj, diger_rx) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::select! {
            a = rx_a.recv() => (a, &mut rx_b),
            b = rx_b.recv() => (b, &mut rx_a),
        }
    })
    .await
    .unwrap();
    let Some(GidenMesaj::Sor { id: ilk_id, .. }) = mesaj else {
        panic!("İlk istek eklentiye ulaşmadı");
    };
    let ikinci = tokio::task::spawn_blocking(gonder);
    let Some(GidenMesaj::Sor { id: ikinci_id, .. }) =
        tokio::time::timeout(Duration::from_secs(3), diger_rx.recv())
            .await
            .unwrap()
    else {
        panic!("İkinci istek boş profile ulaşmadı");
    };
    for id in [ikinci_id, ilk_id] {
        st.eklenti_hub
            .mesaji_isle(GelenMesaj::Parca {
                id,
                delta: "İstek tamamlandı".into(),
                done: true,
            })
            .await;
    }
    assert!(ilk.await.unwrap().is_ok());
    assert!(ikinci.await.unwrap().is_ok());
    assert!(matches!(
        tokio::task::spawn_blocking(gonder).await.unwrap(),
        Err(ureq::Error::StatusCode(503))
    ));
    assert!(rx_a.try_recv().is_err() && rx_b.try_recv().is_err());

    let kota: Value = tokio::task::spawn_blocking(move || {
        istemci()
            .get(&format!("http://{addr}/kota"))
            .call()
            .unwrap()
            .into_body()
            .read_json()
            .unwrap()
    })
    .await
    .unwrap();
    let hesaplar = kota["hesaplar"].as_array().unwrap();
    assert_eq!(hesaplar.len(), 2);
    for hesap in ["Işık", "Şule"] {
        assert!(
            hesaplar.iter().any(|satir| satir["hesap"] == hesap
                && satir["saglayici"] == "gemini"
                && satir["tavan"]["tavan_gun_istek"] == 1
                && satir["kullanim"]["son_gun"] == 1),
            "Kota özeti eksik: {hesap}"
        );
    }
}

#[tokio::test]
async fn auto_mesgul_adaydan_sonra_saglayici_cesitliligini_korur() {
    let mut st = durum_kur(
        Duration::from_secs(6),
        kervan_sunucu::config::Kota {
            tavan_hafta_istek: Some(2),
            ..Default::default()
        },
    );
    Arc::get_mut(&mut st).unwrap().azami_deneme = 2;
    *st.router.strategy.write().await = kervan_sunucu::router::RoutingStrategy::Auto;
    let mut rxler = Vec::new();
    for (saglayici, profil) in [
        ("gemini", "Işık"),
        ("gemini", "Şule"),
        ("kimi", "İpek"),
        ("qwen", "Çınar"),
    ] {
        let (tx, rx) = tokio::sync::mpsc::channel(2);
        st.eklenti_hub
            .sekme_kaydet(saglayici.into(), profil.into(), tx)
            .await;
        rxler.push(rx);
    }
    let _mesgul = st.eklenti_hub.kota_izni_al("kimi", "İpek").await.unwrap();
    let addr = sunucu_ac(st.clone()).await;
    let istek = tokio::task::spawn_blocking(move || {
        istemci()
            .post(&format!("http://{addr}/v1/chat/completions"))
            .send_json(json!({"model": "auto", "messages": [{"role": "user", "content": "İstek"}]}))
    });
    let [ilk, ayni, mesgul, yedek] = rxler.as_mut_slice() else {
        unreachable!()
    };
    let Some(GidenMesaj::Sor { id, .. }) = tokio::time::timeout(Duration::from_secs(3), ilk.recv())
        .await
        .unwrap()
    else {
        panic!("İlk deneme Gemini profiline ulaşmadı");
    };
    st.eklenti_hub
        .mesaji_isle(GelenMesaj::Hata {
            id,
            mesaj: "Taklit taşıyıcı kapandı".into(),
        })
        .await;
    let mesaj = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::select! {
            a = ayni.recv() => panic!("Uygun başka sağlayıcı varken Gemini tekrar denendi: {a:?}"),
            b = mesgul.recv() => panic!("Meşgul sağlayıcıya istek gitti: {b:?}"),
            c = yedek.recv() => c,
        }
    })
    .await
    .unwrap();
    let Some(GidenMesaj::Sor { id, .. }) = mesaj else {
        panic!("Yedek sağlayıcı soruyu almadı");
    };
    st.eklenti_hub
        .mesaji_isle(GelenMesaj::Parca {
            id,
            delta: "Çınar yanıtı".into(),
            done: true,
        })
        .await;
    assert!(istek.await.unwrap().is_ok());
}

#[tokio::test]
async fn auto_bos_aday_listesinde_profilsiz_eklenti_denemesi_yapmaz() {
    let st = durum(Duration::from_secs(2));
    *st.router.strategy.write().await = kervan_sunucu::router::RoutingStrategy::Auto;
    let addr = sunucu_ac(st).await;
    let (kod, yanit): (u16, Value) = tokio::task::spawn_blocking(move || {
        let istemci = ureq::Agent::new_with_config(
            ureq::config::Config::builder()
                .timeout_global(Some(Duration::from_secs(3)))
                .http_status_as_error(false)
                .build(),
        );
        let r = istemci
            .post(&format!("http://{addr}/v1/chat/completions"))
            .send_json(json!({
                "model": "auto", "messages": [{"role": "user", "content": "Şule"}]
            }))
            .unwrap();
        (r.status().as_u16(), r.into_body().read_json().unwrap())
    })
    .await
    .unwrap();
    assert_eq!(kod, 503);
    assert_eq!(
        yanit["error"]["message"],
        "kullanilabilir saglayici bulunamadi"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn acik_profil_istegi_beklerken_auto_ayni_profile_gonderilmez() {
    let st = durum_kur(
        Duration::from_secs(5),
        kervan_sunucu::config::Kota {
            tavan_5saat_istek: Some(1),
            ..Default::default()
        },
    );
    *st.router.strategy.write().await = kervan_sunucu::router::RoutingStrategy::Auto;
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    st.eklenti_hub
        .sekme_kaydet("gemini".into(), "Işık".into(), tx)
        .await;
    let addr = sunucu_ac(st.clone()).await;

    let ilk = tokio::task::spawn_blocking(move || istek_model(addr, "kervan/gemini@Işık"));
    let Some(GidenMesaj::Sor {
        id: ilk_id,
        profile,
        ..
    }) = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
    else {
        panic!("açık profil isteği eklentiye ulaşmadı");
    };
    assert_eq!(profile.as_deref(), Some("Işık"));

    let mut ikinci = tokio::task::spawn_blocking(move || istek_model(addr, "auto"));
    let erken = tokio::time::timeout(Duration::from_secs(2), &mut ikinci).await;

    st.eklenti_hub
        .mesaji_isle(GelenMesaj::Parca {
            id: ilk_id,
            delta: "Işık yanıtı".into(),
            done: true,
        })
        .await;
    assert!(
        tokio::time::timeout(Duration::from_secs(3), ilk)
            .await
            .expect("açık profil isteği bitmeli")
            .unwrap()
            .is_ok()
    );

    let mut gec_sor = false;
    if erken.is_err() {
        if let Ok(Some(GidenMesaj::Sor { id, .. })) =
            tokio::time::timeout(Duration::from_secs(3), rx.recv()).await
        {
            gec_sor = true;
            st.eklenti_hub
                .mesaji_isle(GelenMesaj::Parca {
                    id,
                    delta: "geç yanıt".into(),
                    done: true,
                })
                .await;
        }
        let _ = tokio::time::timeout(Duration::from_secs(3), ikinci).await;
    }

    assert!(
        erken.is_ok(),
        "Auto, açık profil isteği beklerken 2 sn içinde 503 dönmedi"
    );
    assert!(
        matches!(erken.unwrap(), Ok(Err(503))),
        "Auto eldeki tek aday meşgulken 503 dönmeli"
    );
    assert!(!gec_sor, "Auto aynı profile yeni üst çağrı yaptı");
    assert!(rx.try_recv().is_err(), "Auto aynı profile Sor göndermemeli");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn saglayici_only_basari_deftere_islenir_ve_sonraki_auto_503_doner() {
    let st = durum_kur(
        Duration::from_secs(5),
        kervan_sunucu::config::Kota {
            tavan_5saat_istek: Some(1),
            ..Default::default()
        },
    );
    *st.router.strategy.write().await = kervan_sunucu::router::RoutingStrategy::Auto;
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    st.eklenti_hub
        .sekme_kaydet("gemini".into(), "Işık".into(), tx)
        .await;
    let addr = sunucu_ac(st.clone()).await;

    let ilk = tokio::task::spawn_blocking(move || istek_model(addr, "kervan/gemini"));
    let Some(GidenMesaj::Sor {
        id,
        provider,
        profile,
        ..
    }) = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
    else {
        panic!("sağlayıcı-only istek eklentiye ulaşmadı");
    };
    assert_eq!(provider, "gemini");
    assert_eq!(profile.as_deref(), Some("Işık"));
    st.eklenti_hub
        .mesaji_isle(GelenMesaj::Parca {
            id,
            delta: "Işık yanıtı".into(),
            done: true,
        })
        .await;
    assert!(
        tokio::time::timeout(Duration::from_secs(3), ilk)
            .await
            .expect("sağlayıcı-only istek bitmeli")
            .unwrap()
            .is_ok()
    );

    let kota: Value = tokio::task::spawn_blocking(move || {
        istemci()
            .get(&format!("http://{addr}/kota"))
            .call()
            .unwrap()
            .into_body()
            .read_json()
            .unwrap()
    })
    .await
    .unwrap();
    let hesaplar = kota["hesaplar"].as_array().unwrap();
    let satir = hesaplar
        .iter()
        .find(|s| s["hesap"] == "Işık" && s["saglayici"] == "gemini")
        .expect("Işık/gemini /kota özetinde bulunmalı");
    assert_eq!(
        satir["kullanim"]["toplam"], 1,
        "sağlayıcı-only başarı seçilen profile deftere işlenmeli: {satir}"
    );
    assert_eq!(
        satir["kullanim"]["son_saat"], 1,
        "seçilen profilin tüketimi defterde görünmeli: {satir}"
    );

    let ikinci = tokio::task::spawn_blocking(move || istek_model(addr, "auto"));
    let auto = tokio::time::timeout(Duration::from_secs(2), ikinci).await;
    assert!(
        matches!(auto, Ok(Ok(Err(503)))),
        "tek hak tükendikten sonra Auto 503 dönmeli: {auto:?}"
    );
    assert!(rx.try_recv().is_err(), "Auto yeni üst çağrı yapmamalı");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn profilsiz_istek_dolu_a_yerine_hazir_b_profiline_gider() {
    let st = durum_kur(
        Duration::from_secs(5),
        kervan_sunucu::config::Kota {
            tavan_5saat_istek: Some(1),
            ..Default::default()
        },
    );
    let (tx_a, mut rx_a) = tokio::sync::mpsc::channel(4);
    let (tx_b, mut rx_b) = tokio::sync::mpsc::channel(4);
    st.eklenti_hub
        .sekme_kaydet("gemini".into(), "A".into(), tx_a)
        .await;
    st.eklenti_hub
        .sekme_kaydet("gemini".into(), "B".into(), tx_b)
        .await;
    st.defter
        .yaz("A", "gemini", kervan_saglayici::kota::Sonuc::Basari, None)
        .await;
    let addr = sunucu_ac(st.clone()).await;

    let ilk = tokio::task::spawn_blocking(move || istek_model(addr, "kervan/gemini"));
    let mesaj_b = tokio::time::timeout(Duration::from_secs(2), rx_b.recv()).await;
    let Ok(Some(GidenMesaj::Sor {
        id,
        provider,
        profile,
        ..
    })) = mesaj_b
    else {
        let sonuc = tokio::time::timeout(Duration::from_secs(2), ilk).await;
        panic!("profilsiz istek hazır B profiline ulaşmadı: rx_b={mesaj_b:?}, sonuc={sonuc:?}");
    };
    assert_eq!(provider, "gemini");
    assert_eq!(profile.as_deref(), Some("B"));
    st.eklenti_hub
        .mesaji_isle(GelenMesaj::Parca {
            id,
            delta: "B yanıtı".into(),
            done: true,
        })
        .await;
    let yanit = tokio::time::timeout(Duration::from_secs(3), ilk)
        .await
        .expect("profilsiz istek bitmeli")
        .unwrap();
    assert!(
        yanit.is_ok(),
        "profilsiz istek B profilinde başarılı olmalı: {yanit:?}"
    );
    assert!(
        rx_a.try_recv().is_err(),
        "defter kotası dolu A profiline Sor gitmemeli"
    );

    let acik_a = tokio::task::spawn_blocking(move || istek_model(addr, "kervan/gemini@A"));
    let sonuc_a = tokio::time::timeout(Duration::from_secs(2), acik_a).await;
    assert!(
        matches!(sonuc_a, Ok(Ok(Err(429)))),
        "açık A kotası doluyken 429 dönmeli: {sonuc_a:?}"
    );
    assert!(
        rx_a.try_recv().is_err(),
        "açık A için üst çağrı yapılmamalı"
    );
    assert!(rx_b.try_recv().is_err(), "açık A isteği B'ye gitmemeli");
}
