use super::*;

#[tokio::test]
async fn lkgp_son_basariliyi_hatirlar() {
    let router = SmartRouter::new(RoutingStrategy::Lkgp);
    let adaylar = vec!["gemini".to_string(), "kimi".to_string()];

    assert_eq!(
        router.select_provider(&adaylar).await.as_deref(),
        Some("gemini")
    );

    router.record_success("kimi", 200).await;
    assert_eq!(
        router.select_provider(&adaylar).await.as_deref(),
        Some("kimi")
    );

    router.record_failure("kimi").await;
    assert_eq!(
        router.select_provider(&adaylar).await.as_deref(),
        Some("gemini")
    );
}

#[tokio::test]
async fn devre_kesici_uc_hatada_kilitler() {
    let router = SmartRouter::new(RoutingStrategy::Priority);
    let adaylar = vec!["gemini".to_string(), "kimi".to_string()];

    router.record_failure("gemini").await;
    router.record_failure("gemini").await;
    assert!(router.is_available("gemini").await);

    router.record_failure("gemini").await;
    assert!(!router.is_available("gemini").await);

    // Devre kesici açıldığında sonraki sağlıklı adaya geçer
    assert_eq!(
        router.select_provider(&adaylar).await.as_deref(),
        Some("kimi")
    );
}

#[tokio::test]
async fn uretim_secimi_strateji_cekirdegini_kullanir() {
    let adaylar = vec!["a".to_string(), "b".to_string(), "c".to_string()];
    let rr = SmartRouter::new(RoutingStrategy::RoundRobin);
    let mut secilen = Vec::new();
    for _ in 0..4 {
        secilen.push(rr.select_provider(&adaylar).await.unwrap());
    }
    assert_eq!(secilen, ["a", "b", "c", "a"]);

    let az = SmartRouter::new(RoutingStrategy::LeastUsed);
    az.record_success("a", 10).await;
    az.record_success("b", 10).await;
    assert_eq!(az.select_provider(&adaylar).await.as_deref(), Some("c"));
}

#[test]
fn js_yuvarla_math_round_ile_ayni() {
    // Math.round(0.49999999999999994) === 0; floor(x + 0.5) 1 verirdi.
    assert_eq!(js_yuvarla(0.499_999_999_999_999_94), 0.0);
    assert_eq!(js_yuvarla(2.5), 3.0);
    assert_eq!(js_yuvarla(2.4), 2.0);
}

#[tokio::test]
async fn bos_aday_none_doner() {
    let router = SmartRouter::new(RoutingStrategy::Auto);
    assert_eq!(router.select_provider(&[]).await, None);
}

// ---- Kota duyarlı çekirdekler (reset-aware / reset-window / headroom / quota-weighted) ----

#[tokio::test]
async fn otomatik_hesap_kota_gecikme_hata_ve_devreyi_gözetir() {
    let r = SmartRouter::new(RoutingStrategy::Auto);
    let a = Hedef::hesap("gemini", "Işık");
    let b = Hedef::hesap("gemini", "Şule");
    let aday = [a.clone(), b.clone()];
    r.record_success_hesap("gemini", Some("Işık"), 1000).await;
    r.record_success_hesap("gemini", Some("Şule"), 100).await;
    assert_eq!(
        r.hedef_sirasi(&aday).await[0].execution_key,
        b.execution_key
    );
    r.record_failure_hesap("gemini", Some("Şule")).await;
    assert_eq!(
        r.hedef_sirasi(&aday).await[0].execution_key,
        a.execution_key
    );
    r.kota_sinyalleri_besle(HashMap::from([(
        a.execution_key.clone(),
        kota::KotaSnapshot::anlik_goruntu(Some((10, 10)), None, None),
    )]))
    .await;
    let s = r.hedef_sirasi(&aday).await;
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].execution_key, b.execution_key);
    r.record_failure("gemini").await;
    r.record_failure("gemini").await;
    assert!(r.hedef_sirasi(&aday).await.is_empty());
}

fn hedef(ad: &str) -> Hedef {
    Hedef {
        model_str: ad.to_string(),
        provider: ad.to_string(),
        execution_key: ad.to_string(),
        connection_id: None,
        weight: 1.0,
    }
}

/// Sinyal beslemesi: `headroom` haritası anlık görüntüden TÜRETİLİR ve
/// sıralama dolu hedefi sona atar. Sinyalsiz hedef tam boş sayılır.
#[tokio::test]
async fn kota_sinyalleri_headroom_siralamasini_besler() {
    let router = SmartRouter::new(RoutingStrategy::Headroom);
    let hedefler = vec![hedef("dolu"), hedef("bos"), hedef("sinyalsiz")];
    let mut m = HashMap::new();
    m.insert(
        "dolu".to_string(),
        kota::KotaSnapshot {
            oturum: Some(kota::KotaPenceresi {
                percent_used: Some(0.95),
                reset_at: None,
            }),
            haftalik: Some(kota::KotaPenceresi {
                percent_used: Some(0.95),
                reset_at: None,
            }),
            ..Default::default()
        },
    );
    m.insert(
        "bos".to_string(),
        kota::KotaSnapshot {
            oturum: Some(kota::KotaPenceresi {
                percent_used: Some(0.1),
                reset_at: None,
            }),
            ..Default::default()
        },
    );
    router.kota_sinyalleri_besle(m).await;
    let sira: Vec<String> = router
        .hedef_sirasi(&hedefler)
        .await
        .into_iter()
        .map(|h| h.execution_key)
        .collect();
    assert_eq!(sira.last().map(String::as_str), Some("dolu"));
    assert!(sira[..2].contains(&"bos".to_string()));
    // Sıralama "şimdi"yi kendisi yazar; 0'da kalmamalı.
    assert!(router.durum.read().await.simdi_ms > 0);
}

/// Sinyal haritası boşken `kota`/`headroom` temizlenir: eski sinyal, kapanmış
/// bir hedefin sıralamayı sessizce yönlendirmesine izin vermez.
#[tokio::test]
async fn kota_sinyalleri_bosaltilabilir() {
    let router = SmartRouter::new(RoutingStrategy::Headroom);
    let mut m = HashMap::new();
    m.insert(
        "a".to_string(),
        kota::KotaSnapshot {
            limit_reached: true,
            ..Default::default()
        },
    );
    router.kota_sinyalleri_besle(m).await;
    assert_eq!(router.durum.read().await.kota.len(), 1);
    router.kota_sinyalleri_besle(HashMap::new()).await;
    let d = router.durum.read().await;
    assert!(d.kota.is_empty());
    assert!(d.headroom.is_empty());
}

/// Hesap düzeyi hedef: `execution_key` = `saglayici/hesap`, `connection_id` =
/// hesap adı, `model_str` = sağlayıcı (fiyat/bağlam tabloları sağlayıcıya bağlı).
fn hesap_hedefi(saglayici: &str, hesap: &str) -> Hedef {
    Hedef {
        model_str: saglayici.to_string(),
        provider: saglayici.to_string(),
        execution_key: format!("{saglayici}/{hesap}"),
        connection_id: Some(hesap.to_string()),
        weight: 1.0,
    }
}

fn sirala_adlar(
    strat: RoutingStrategy,
    hedefler: &[Hedef],
    durum: &mut StratejiDurumu,
    r: f64,
) -> Vec<String> {
    strat
        .sirala(hedefler, durum, &mut || r)
        .into_iter()
        .map(|h| h.execution_key)
        .collect()
}

/// OmniRoute `rotateLeadingTies`: eşitlik kümesi her çağrıda bir kayar; sayaç
/// `combo_adi` altında tutulur.
#[test]
fn reset_aware_esitlik_kumesi_doner() {
    let hedefler = vec![hedef("a"), hedef("b"), hedef("c")];
    let mut durum = StratejiDurumu::default();
    let mut siralar = Vec::new();
    for _ in 0..3 {
        siralar.push(sirala_adlar(
            RoutingStrategy::ResetAware,
            &hedefler,
            &mut durum,
            0.0,
        ));
    }
    assert_eq!(
        siralar,
        vec![
            vec!["a".to_string(), "b".to_string(), "c".to_string()],
            vec!["b".to_string(), "c".to_string(), "a".to_string()],
            vec!["c".to_string(), "a".to_string(), "b".to_string()],
        ]
    );
}

/// Aynı döndürme `reset-window` için ayrı sayaç anahtarıyla çalışır ve sayacı
/// `reset-aware` ile paylaşmaz.
#[test]
fn reset_window_esitlik_kumesi_ayri_sayacla_doner() {
    let hedefler = vec![hedef("a"), hedef("b")];
    let mut durum = StratejiDurumu::default();
    for h in &hedefler {
        durum.kota.insert(
            h.execution_key.clone(),
            kota::KotaSnapshot {
                haftalik: Some(kota::KotaPenceresi {
                    percent_used: Some(0.5),
                    reset_at: Some(1_000),
                }),
                ..Default::default()
            },
        );
    }
    let ilk = sirala_adlar(RoutingStrategy::ResetWindow, &hedefler, &mut durum, 0.0);
    let ikinci = sirala_adlar(RoutingStrategy::ResetWindow, &hedefler, &mut durum, 0.0);
    assert_eq!(ilk, vec!["a".to_string(), "b".to_string()]);
    assert_eq!(ikinci, vec!["b".to_string(), "a".to_string()]);
    assert!(
        durum
            .rr_kenar_sayaclari
            .iter()
            .any(|(k, _)| k == "reset-window:"),
        "reset-window kendi sayaç anahtarını yazmalı"
    );
    assert!(
        !durum
            .rr_kenar_sayaclari
            .iter()
            .any(|(k, _)| k == "reset-aware:"),
        "reset-aware sayacı reset-window çağrısıyla yazılmamalı"
    );
}

/// `MAX_RR_COUNTERS` dolunca en eski (baştaki) sayaç atılır; tavan aşılmaz.
#[test]
fn rr_sayaci_tavaninda_en_eski_atilir() {
    let hedefler = vec![hedef("a"), hedef("b")];
    let mut durum = StratejiDurumu::default();
    for i in 0..kota::AZAMI_RR_SAYACI {
        durum.rr_kenar_sayaclari.push((format!("dolgu{i}"), 0));
    }
    sirala_adlar(RoutingStrategy::ResetAware, &hedefler, &mut durum, 0.0);
    assert_eq!(durum.rr_kenar_sayaclari.len(), kota::AZAMI_RR_SAYACI);
    assert!(
        durum
            .rr_kenar_sayaclari
            .iter()
            .any(|(k, _)| k == "reset-aware:"),
        "yeni sayaç eklenmeli"
    );
    assert!(
        !durum.rr_kenar_sayaclari.iter().any(|(k, _)| k == "dolgu0"),
        "en eski sayaç atılmalı"
    );
}

/// Eşitlik yoksa (skorlar farklı) döndürme devreye girmez; sıra skor azalan.
/// Sıfırlanma anı çok ileride verilir: aciliyet 0 olur ve yalnız kalan pay
/// konuşur. (Sıfırlanma anı yokken aciliyet 0,5'tir ve dolu hesap basınç
/// terimiyle öne geçebilir — OmniRoute formülünün kendisi böyledir.)
#[test]
fn reset_aware_esit_olmayan_skorlar_donmez() {
    let hedefler = vec![hedef("dolu"), hedef("bos")];
    let uzak = Some(1_000_000_000_000);
    let mut durum = StratejiDurumu::default();
    for (ad, dolu) in [("dolu", 0.9), ("bos", 0.1)] {
        let pencere = kota::KotaPenceresi {
            percent_used: Some(dolu),
            reset_at: uzak,
        };
        durum.kota.insert(
            ad.to_string(),
            kota::KotaSnapshot {
                percent_used: Some(dolu),
                oturum: Some(pencere),
                haftalik: Some(pencere),
                ..Default::default()
            },
        );
    }
    for _ in 0..2 {
        assert_eq!(
            sirala_adlar(RoutingStrategy::ResetAware, &hedefler, &mut durum, 0.0),
            vec!["bos".to_string(), "dolu".to_string()]
        );
    }
    assert!(
        durum.rr_kenar_sayaclari.is_empty(),
        "tek elemanlı eşitlik kümesi sayaç yazmamalı"
    );
}

/// SAPMA (belgelenmiş): seçilebilir hedef yoksa OmniRoute boş liste döner,
/// Kervan girdi sırasını korur (fail-open).
#[test]
fn kota_agirlikli_secilebilir_yoksa_girdi_sirasi() {
    let hedefler = vec![hedef("a"), hedef("b")];
    let mut durum = StratejiDurumu::default();
    for h in &hedefler {
        durum.kota.insert(
            h.execution_key.clone(),
            kota::KotaSnapshot {
                limit_reached: true,
                ..Default::default()
            },
        );
    }
    assert_eq!(
        sirala_adlar(RoutingStrategy::QuotaWeighted, &hedefler, &mut durum, 0.5),
        vec!["a".to_string(), "b".to_string()]
    );
}

/// Bayat anlık görüntü A havuzuna girmez: taze ama dolu hesap, bayat ama boş
/// hesabı yener (OmniRoute `QUOTA_WEIGHTED_MAX_SNAPSHOT_AGE_MS` gerekçesi).
#[test]
fn kota_agirlikli_bayat_hedef_b_havuzuna_duser() {
    let hedefler = vec![hedef("taze"), hedef("bayat")];
    let mut durum = StratejiDurumu::default();
    durum.kota.insert(
        "taze".to_string(),
        kota::KotaSnapshot {
            percent_used: Some(0.9),
            ..Default::default()
        },
    );
    durum.kota.insert(
        "bayat".to_string(),
        kota::KotaSnapshot {
            percent_used: Some(0.0),
            bayat: true,
            ..Default::default()
        },
    );
    assert_eq!(
        sirala_adlar(RoutingStrategy::QuotaWeighted, &hedefler, &mut durum, 0.0),
        vec!["taze".to_string(), "bayat".to_string()]
    );
}

/// `floor` A havuzunu belirler: taban üstünde oda yoksa hedef B'ye düşer.
#[test]
fn kota_agirlikli_floor_havuzu_belirler() {
    let hedefler = vec![hedef("dar"), hedef("genis"), hedef("bayat")];
    let kur = || {
        let mut durum = StratejiDurumu::default();
        durum.kota.insert(
            "dar".to_string(),
            kota::KotaSnapshot {
                percent_used: Some(0.5),
                ..Default::default()
            },
        );
        durum.kota.insert(
            "genis".to_string(),
            kota::KotaSnapshot {
                percent_used: Some(0.2),
                ..Default::default()
            },
        );
        durum.kota.insert(
            "bayat".to_string(),
            kota::KotaSnapshot {
                percent_used: Some(0.0),
                bayat: true,
                ..Default::default()
            },
        );
        durum
    };
    // floor = 0: yalnız bayat B'de; A = {dar, genis}, r = 0.999 → kümülatif
    // ağırlığı r'yi ilk AŞAN kazanır (genis).
    let mut d0 = kur();
    d0.quota_weighted_floor = 0.0;
    assert_eq!(
        sirala_adlar(RoutingStrategy::QuotaWeighted, &hedefler, &mut d0, 0.999),
        vec!["genis".to_string(), "dar".to_string(), "bayat".to_string()]
    );
    // floor = 100: hiçbir hedefin "odası" yok → A boş, B = üçü; bayat da yarışır
    // ve ağırlıklı çekilişi kazanır (kümülatif ağırlık r'yi en sonda aşar).
    let mut d100 = kur();
    d100.quota_weighted_floor = 100.0;
    assert_eq!(
        sirala_adlar(RoutingStrategy::QuotaWeighted, &hedefler, &mut d100, 0.999),
        vec!["bayat".to_string(), "dar".to_string(), "genis".to_string()]
    );
}

/// `pickWeightedIndex` sıfır ağırlığı atlar (hiçbir zaman seçilmez).
#[test]
fn agirlikli_secim_sifir_agirligi_atlar() {
    assert_eq!(kota::agirlikli_secim(&[0.0, 3.0], 0.0), Some(1));
    assert_eq!(kota::agirlikli_secim(&[0.0, 0.0], 0.5), None);
}

/// `headroom`: sinyali olmayan hedef tam boş (1,0) sayılır — OmniRoute fail-open.
#[test]
fn headroom_sinyalsiz_hedef_tam_bos_sayilir() {
    let hedefler = vec![hedef("bilinmeyen"), hedef("dolu")];
    let mut durum = StratejiDurumu::default();
    durum.headroom.insert(
        "dolu".to_string(),
        HeadroomSinyali {
            util5h: 0.9,
            util7d: 0.8,
            util_gun: 0.0,
        },
    );
    assert_eq!(
        sirala_adlar(RoutingStrategy::Headroom, &hedefler, &mut durum, 0.0),
        vec!["bilinmeyen".to_string(), "dolu".to_string()]
    );
}

/// Hesap düzeyi aday: aynı sağlayıcının iki hesabı AYRI hedeftir ve
/// `least-used` sayacı hesap başına işler. Sağlayıcı adı tek anahtar olsaydı
/// iki hesap aynı sayacı paylaşır, biri hiç seçilmezdi.
#[tokio::test]
async fn hedef_sirasi_hesaplari_ayri_sayar() {
    let router = SmartRouter::new(RoutingStrategy::LeastUsed);
    let hedefler = vec![hesap_hedefi("gemini", "a"), hesap_hedefi("gemini", "b")];
    // 'b' iki istek almış: en-az-kullanılan 'a'yı öne almalı.
    router.record_success_hesap("gemini", Some("b"), 10).await;
    router.record_success_hesap("gemini", Some("b"), 10).await;

    let sirali = router.hedef_sirasi(&hedefler).await;
    let adlar: Vec<&str> = sirali.iter().map(|h| h.execution_key.as_str()).collect();
    assert_eq!(adlar, vec!["gemini/a", "gemini/b"]);
    assert!(
        sirali.iter().all(|h| h.provider == "gemini"),
        "sağlayıcı alanı devre kesici için korunmalı"
    );
    assert_eq!(sirali[0].connection_id.as_deref(), Some("a"));
}

/// LKGP hesabı hatırlar: son başarılı hesap, aynı sağlayıcının diğer
/// hesabından önce gelir.
#[tokio::test]
async fn hedef_sirasi_lkgp_hesabi_secer() {
    let router = SmartRouter::new(RoutingStrategy::Lkgp);
    let hedefler = vec![hesap_hedefi("gemini", "a"), hesap_hedefi("gemini", "b")];
    router.record_success_hesap("gemini", Some("b"), 10).await;

    let sirali = router.hedef_sirasi(&hedefler).await;
    assert_eq!(sirali[0].execution_key, "gemini/b");
}

/// Devre kesici SAĞLAYICI düzeyinde kalır: sağlayıcı açılınca bütün
/// hesapları birlikte elenir, başka sağlayıcının hesabı etkilenmez.
#[tokio::test]
async fn hedef_sirasi_devre_kesici_saglayici_duzeyinde() {
    let router = SmartRouter::new(RoutingStrategy::Priority);
    let hedefler = vec![
        hesap_hedefi("gemini", "a"),
        hesap_hedefi("gemini", "b"),
        hesap_hedefi("kimi", "a"),
    ];
    for _ in 0..3 {
        router.record_failure_hesap("gemini", Some("a")).await;
    }

    let sirali = router.hedef_sirasi(&hedefler).await;
    let adlar: Vec<&str> = sirali.iter().map(|h| h.execution_key.as_str()).collect();
    assert_eq!(adlar, vec!["kimi/a"]);
}

/// `metrik_ozeti` GUI'nin tek gerçek telemetri kaynağı: toplam/başarılı
/// istek `record_*` defterinden, ortalama gecikme ise yalnız ÖLÇÜLMÜŞ
/// isteklerden türetilmeli. Hiç istek yokken gecikme `None` dönmeli ki
/// panel "%100" ya da "0 ms" gibi uydurma bir değer basmasın (G3/G4).
#[tokio::test]
async fn metrik_ozeti_bos_defterde_none_doner() {
    let router = SmartRouter::new(RoutingStrategy::Lkgp);
    assert_eq!(router.metrik_ozeti().await, (0, 0, None));
}

/// Başarılı ve başarısız istekler ayrı sayılır; ortalama gecikme ölçülen
/// isteklerin aritmetik ortalamasıdır (başarısızda gecikme 0 kaydedilir,
/// böylece oran şişmez).
#[tokio::test]
async fn metrik_ozeti_basari_ve_gecikmeyi_defterden_okur() {
    let router = SmartRouter::new(RoutingStrategy::Lkgp);
    router.record_success("gemini", 200).await;
    router.record_success("gemini", 400).await;
    router.record_failure("kimi").await;

    let (toplam, basarili, ortalama) = router.metrik_ozeti().await;
    assert_eq!(toplam, 3, "üç istek deftere yazılmalı");
    assert_eq!(basarili, 2, "yalnız iki istek başarılı");
    assert_eq!(ortalama, Some(300), "gecikme (200+400)/2 = 300 ms");
}

/// Sağlayıcı düzeyi sayaç, hesap düzeyindeki başarıları da kapsar:
/// GUI toplamı sağlayıcı bazında okuduğu için hesap çağrıları görünmez
/// kalmamalı.
#[tokio::test]
async fn metrik_ozeti_hesap_duzeyi_istekleri_de_sayar() {
    let router = SmartRouter::new(RoutingStrategy::Lkgp);
    router.record_success_hesap("gemini", Some("a"), 100).await;
    router.record_failure_hesap("gemini", Some("b")).await;

    let (toplam, basarili, ortalama) = router.metrik_ozeti().await;
    assert_eq!((toplam, basarili), (2, 1));
    assert_eq!(ortalama, Some(100));
}
