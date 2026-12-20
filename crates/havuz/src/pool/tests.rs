use super::*;

fn pacing(cap: u32) -> Pacing {
    Pacing {
        min_delay_ms: 0,
        jitter_ms: 0,
        hourly_cap: cap,
    }
}

#[test]
fn engelsiz_sekme_kapatmayi_engellemez() {
    let kapanmaz: HashSet<String> = HashSet::new();
    assert_eq!(kapatma_engeli(&["gemini", "deepseek"], &kapanmaz), None);
    assert_eq!(kapatma_engeli(&[], &kapanmaz), None);
}

/// ASIL KUSUR: Cloudflare arkasindaki sekme acikken oturum kapatilirsa her
/// yeniden acilis taze bir bot-risk degerlendirmesi olur — sinama davet edilir.
#[test]
fn bulut_korumali_sekme_kapatmayi_engeller() {
    let kapanmaz: HashSet<String> = ["deepseek".to_string()].into_iter().collect();
    assert_eq!(
        kapatma_engeli(&["gemini", "deepseek"], &kapanmaz),
        Some("deepseek".to_string()),
        "kapanmaz listesindeki sekme engel olmali"
    );
    assert_eq!(kapatma_engeli(&["gemini"], &kapanmaz), None);
}

#[test]
fn saatlik_tavan_dolunca_hesap_secilmez() {
    let mut st = AccountState::default();
    let p = pacing(2);
    let simdi = Instant::now();
    assert!(st.hazir_mi(simdi, &p));
    st.recent.push(simdi);
    st.recent.push(simdi);
    assert!(!st.hazir_mi(simdi, &p), "tavan dolmusken hazir gorunmemeli");
}

/// YENIDEN BASLATMA EMNIYETI: tavan penceresi defterden geri kurulmali.
///
/// Bu sinama olmasa tohumlama sessizce bozulabilir ve fark edilmezdi — belirtisi
/// "hesap biraz fazla istek aldi" gibi gorunmez bir seydir, hata mesaji vermez.
#[tokio::test]
async fn tavan_penceresi_defterden_geri_kurulur() {
    use crate::kota::{Defter, Olay, Sonuc};
    use std::io::Write;

    let simdi_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let yol = std::env::temp_dir().join("kervan-tavan-tohum-testi.jsonl");
    let mut f = std::fs::File::create(&yol).unwrap();
    let ev = |t: u64, hesap: &str, sag: &str| Olay {
        t,
        hesap: hesap.into(),
        saglayici: Some(sag.into()),
        sonuc: Sonuc::Basari,
        not: None,
    };
    for o in [
        ev(simdi_unix - 7200, "hesap0", "gemini"), // pencere DISINDA
        ev(simdi_unix - 600, "hesap0", "gemini"),  // icinde
        ev(simdi_unix - 300, "hesap0", "gemini"),  // icinde
        ev(simdi_unix - 100, "hesap0", "kimi"),    // baska saglayici
        ev(simdi_unix - 100, "hesap9", "gemini"),  // baska hesap
    ] {
        writeln!(f, "{}", serde_json::to_string(&o).unwrap()).unwrap();
    }
    drop(f);

    let defter = Defter::ac(yol).unwrap();
    let p = havuz(pacing(2));
    let n = p.tavani_tohumla(&defter).await;

    assert_eq!(
        n, 2,
        "yalniz pencere icindeki kendi saglayicisinin istekleri"
    );

    let mut st = p.slots[0].state.lock().await;
    assert!(
        !st.hazir_mi(Instant::now(), &pacing(2)),
        "tohumlanmis tavan dolu olmali — yoksa yeniden baslatmak butceyi delerdi"
    );
    // Tohumsuz davranis: ayni hesap bastan iki istek hakki kazanirdi.
    assert!(AccountState::default().hazir_mi(Instant::now(), &pacing(2)));
}

#[test]
fn duraklatilmis_hesap_secilmez() {
    let mut st = AccountState {
        paused_reason: Some("captcha".into()),
        ..Default::default()
    };
    assert!(!st.hazir_mi(Instant::now(), &pacing(0)));
}

/// Hiz penceresi dolmadan ayni hesap tekrar secilmemeli.
#[test]
fn hiz_penceresi_beklenir() {
    let mut st = AccountState {
        not_before: Some(Instant::now() + Duration::from_secs(30)),
        ..Default::default()
    };
    assert!(!st.hazir_mi(Instant::now(), &pacing(0)));
}

/// Dogrulama duvari ile gecici ag hatasi ayrilmali; ilkinde insan cagrilir,
/// ikincisinde otomatik yeniden denenir.
#[test]
fn insan_kapisi_yalniz_dogrulama_icin() {
    assert!(insan_kapisi_gerekir("Please complete the CAPTCHA"));
    assert!(insan_kapisi_gerekir("Sign in to continue"));
    assert!(!insan_kapisi_gerekir("connection reset by peer"));
    assert!(!insan_kapisi_gerekir("yanit 120 sn icinde tamamlanmadi"));
}

fn havuz(pacing: Pacing) -> Pool {
    havuz_n(pacing, 1, &HashMap::new())
}

/// `n` hesapli havuz; hepsi ayni saglayiciya bagli.
fn havuz_n(pacing: Pacing, n: usize, eszamanli: &HashMap<String, u32>) -> Pool {
    // Tarayici baslatilmiyor: bu testler yalniz durum mantigina dokunuyor.
    let defter = crate::saglayicilar::kayit_defteri(&HashMap::new());
    Pool::new(
        (0..n)
            .map(|i| Account {
                name: format!("hesap{i}"),
                provider: None,
                providers: vec!["gemini".into()],
            })
            .collect(),
        pacing,
        &defter,
        eszamanli,
        Ortam {
            profiles_root: PathBuf::from("."),
            browser: BrowserBinary(PathBuf::from(".")),
            geckodriver: PathBuf::from("."),
            headless: true,
        },
    )
    .expect("gemini taninmali")
}

fn havuz_ortamli(pacing: Pacing, n: usize, profiles_root: PathBuf, geckodriver: PathBuf) -> Pool {
    let defter = crate::saglayicilar::kayit_defteri(&HashMap::new());
    Pool::new(
        (0..n)
            .map(|i| Account {
                name: format!("hesap{i}"),
                provider: None,
                providers: vec!["gemini".into()],
            })
            .collect(),
        pacing,
        &defter,
        &HashMap::new(),
        Ortam {
            profiles_root,
            browser: BrowserBinary(PathBuf::from(".")),
            geckodriver,
            headless: true,
        },
    )
    .expect("gemini taninmali")
}

fn gecici_test_yolu(etiket: &str) -> PathBuf {
    let zaman = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("kervan-{etiket}-{}-{zaman}", std::process::id()))
}

#[tokio::test]
async fn otomatik_secim_yalniz_hazir_ve_elenmemis_sabiti_onceler() {
    use crate::router::Hedef;
    let p = havuz_n(pacing(0), 5, &HashMap::new());
    for i in 0..3 {
        p.kota_doldu(i, Duration::from_secs(60)).await;
    }
    let adaylar = || {
        (0..5)
            .map(|i| Hedef::hesap("gemini", &format!("hesap{i}")))
            .collect::<Vec<_>>()
    };
    p.sabitle(9, 4).await;
    let mut liste = adaylar();
    p.hazir_adaylari_sec(&mut liste, Some(9)).await;
    assert_eq!(
        liste
            .iter()
            .map(|h| h.connection_id.as_deref())
            .collect::<Vec<_>>(),
        [Some("hesap4"), Some("hesap3")]
    );
    liste.remove(0);
    liste.push(Hedef::saglayici("Şule"));
    p.hazir_adaylari_sec(&mut liste, Some(9)).await;
    assert_eq!(liste.len(), 2);
    assert_eq!(liste[0].connection_id.as_deref(), Some("hesap3"));
    assert_eq!(liste[1].provider, "Şule");
    p.kota_doldu(4, Duration::from_millis(15)).await;
    let mut liste = adaylar();
    p.hazir_adaylari_sec(&mut liste, Some(9)).await;
    assert_eq!(liste[0].connection_id.as_deref(), Some("hesap4"));
    p.kota_doldu(4, PIN_MAX_BEKLEME + Duration::from_secs(60))
        .await;
    let mut liste = adaylar();
    p.hazir_adaylari_sec(&mut liste, Some(9)).await;
    assert_eq!(liste.len(), 1);
    assert_eq!(liste[0].connection_id.as_deref(), Some("hesap3"));
}

#[tokio::test]
async fn kota_reddi_havuz_beklemesini_baslatmaz() {
    let p = havuz_n(pacing(1), 1, &HashMap::new());
    p.slots[0].state.lock().await.recent.push(Instant::now());
    p.sabitle(9, 0).await;
    for iz in [None, Some(9)] {
        let sonuc = tokio::time::timeout(
            Duration::from_millis(200),
            p.acquire_for_hesap_izinli(iz, "gemini", None, |_| std::future::ready(None::<()>)),
        )
        .await;
        assert!(matches!(sonuc, Ok(Err(e)) if e.to_string().contains("kota izni")));
    }
}

#[tokio::test]
async fn bekleyen_secim_sabit_hesaba_donmez() {
    let p = havuz_n(pacing(0), 2, &HashMap::new());
    p.sabitle(9, 0).await;
    let kilit = p.kimlikler[p.slots[1].kimlik].oturum.lock().await;
    let istek = p.secileni_kirala(Some(9), "gemini", "hesap1");
    tokio::pin!(istek);
    tokio::select! {
        biased;
        _ = &mut istek => panic!("Kilit bırakılmadan seçim tamamlandı"),
        _ = std::future::ready(()) => (),
    }
    p.kota_doldu(1, Duration::from_secs(60)).await;
    drop(kilit);
    assert!(matches!(istek.await, Err(e) if e.is::<HesapHazirDegil>()));
    assert_eq!(p.kapilar["gemini"].available_permits(), 1);
}

#[tokio::test]
async fn secileni_kirala_hazirlama_hatasini_basarisiz_kaydeder() {
    let profil_engeli = gecici_test_yolu("profil-engeli");
    std::fs::write(&profil_engeli, b"dosya").unwrap();
    let p = havuz_ortamli(pacing(0), 1, profil_engeli.clone(), PathBuf::from("."));

    let once = Instant::now();
    let hata = match p.secileni_kirala(None, "gemini", "hesap0").await {
        Err(e) => e,
        Ok(_) => panic!("hazirlama hatasi acik donmeli"),
    };
    assert!(!format!("{hata:#}").contains(crate::browser::SURUCU_ARIZASI));

    let st = p.slots[0].state.lock().await;
    assert_eq!(st.consecutive_errors, 1);
    assert!(
        st.not_before
            .is_some_and(|t| t > once && t > Instant::now()),
        "hazirlama hatasi geri cekilme kurmali"
    );
    assert!(st.paused_reason.is_none());
    drop(st);
    assert_eq!(p.kapilar["gemini"].available_permits(), 1);
    std::fs::remove_file(profil_engeli).ok();
}

#[tokio::test]
async fn secileni_kirala_surucu_arizasini_cezalandirmaz() {
    let kok = gecici_test_yolu("surucu-koku");
    std::fs::create_dir_all(&kok).unwrap();
    let p = havuz_ortamli(pacing(0), 1, kok.clone(), kok.join("olmayan-geckodriver"));

    let hata = match p.secileni_kirala(None, "gemini", "hesap0").await {
        Err(e) => e,
        Ok(_) => panic!("surucu arizasi acik donmeli"),
    };
    assert!(format!("{hata:#}").contains(crate::browser::SURUCU_ARIZASI));

    let st = p.slots[0].state.lock().await;
    assert_eq!(st.consecutive_errors, 0);
    assert!(st.not_before.is_none());
    assert!(st.paused_reason.is_none());
    drop(st);
    assert_eq!(p.kapilar["gemini"].available_permits(), 1);
    std::fs::remove_dir_all(kok).ok();
}

#[tokio::test]
async fn sekiz_hesapta_izinler_ve_beklemeler_ayridir() {
    let p = Arc::new(havuz_n(
        pacing(0),
        8,
        &HashMap::from([("gemini".into(), 8)]),
    ));
    let mut isler = tokio::task::JoinSet::new();
    for i in 0..8 {
        let p = p.clone();
        isler.spawn(async move {
            let izin = p.kapi_izin("gemini").await.unwrap();
            match i {
                0 => p.duraklat(i, "İnsan doğrulaması").await,
                1 => p.kota_doldu(i, Duration::from_secs(60)).await,
                _ => p.basarili(i).await,
            }
            izin
        });
    }
    let izinler = tokio::time::timeout(Duration::from_secs(3), isler.join_all())
        .await
        .unwrap();
    assert_eq!(p.kapilar["gemini"].available_permits(), 0);
    let simdi = Instant::now();
    for (i, slot) in p.slots.iter().enumerate() {
        let zaman = slot.state.lock().await.hazir_zamani(simdi, &p.pacing);
        match i {
            0 => assert!(zaman.is_none()),
            1 => assert!(zaman.unwrap() > simdi),
            _ => assert!(zaman.unwrap() <= simdi),
        }
    }
    drop(izinler);
    assert_eq!(p.kapilar["gemini"].available_permits(), 8);
}

/// Kapi varsayilan olarak 1 olmali: hesap sayisi kac olursa olsun ayni siteye
/// ayni anda tek istek. Olculdu — yedi profille ayni anda gitmek Cloudflare'i
/// interaktif sinamaya gecirdi.
#[test]
fn kapi_varsayilani_siralidir() {
    let p = havuz_n(pacing(0), 7, &HashMap::new());
    assert_eq!(p.slots.len(), 7, "yedi hesap kurulmali");
    assert_eq!(
        p.kapilar["gemini"].available_permits(),
        1,
        "yedi hesap olsa da kapi tek gecis vermeli"
    );
}

/// Cloudflare arkasinda olmayan bir saglayicida hiz istenirse acilabilmeli.
#[test]
fn kapi_yapilandirmayla_genisler() {
    let mut e = HashMap::new();
    e.insert("gemini".to_string(), 3);
    let p = havuz_n(pacing(0), 7, &e);
    assert_eq!(p.kapilar["gemini"].available_permits(), 3);
}

/// 0 verilirse havuz KILITLENIRDI: sifir izinli bir kapidan hicbir istek gecmez
/// ve `acquire_for` sonsuza kadar bekler. Yazim hatasi butun saglayiciyi
/// sessizce olduremesin.
#[test]
fn kapi_sifira_dusurulemez() {
    let mut e = HashMap::new();
    e.insert("gemini".to_string(), 0);
    let p = havuz_n(pacing(0), 2, &e);
    assert!(p.kapilar["gemini"].available_permits() >= 1);
}

/// Panelin "Duraklat" dugmesi otomatik duraklatmayla AYNI alani kullanir:
/// hesap secimden duser, `/devam` geri acar. Iki yol ayrisirsa panel
/// duraklatmis gorunurken istekler akmaya devam eder.
#[tokio::test]
async fn elle_duraklat_secimi_kapatir_ve_devam_acar() {
    let p = havuz(pacing(0));
    assert!(p.slots[0].state.lock().await.paused_reason.is_none());

    p.duraklat(0, "elle duraklatildi").await;
    {
        let mut st = p.slots[0].state.lock().await;
        assert_eq!(st.paused_reason.as_deref(), Some("elle duraklatildi"));
        assert!(
            st.hazir_zamani(Instant::now(), &p.pacing).is_none(),
            "duraklatilan hesap secime girmemeli"
        );
    }

    p.devam_ettir(0).await;
    assert!(p.slots[0].state.lock().await.paused_reason.is_none());
}

/// Havuz, Cloudflare arkasindaki saglayicilari "kapanmaz" diye tanimali.
/// Bu kume bos kalirsa supurucu o tarayicilari kapatir ve her yeniden acilis
/// yeni bir bot-risk degerlendirmesi olur — bugun tam bunu yasadik.
#[test]
fn cloudflare_saglayicisi_kapanmaz_sayilir() {
    let defter = crate::saglayicilar::kayit_defteri(&HashMap::new());
    let p = Pool::new(
        vec![Account {
            name: "a".into(),
            provider: None,
            providers: vec!["gemini".into(), "perplexity".into()],
        }],
        pacing(0),
        &defter,
        &HashMap::new(),
        Ortam {
            profiles_root: PathBuf::from("."),
            browser: BrowserBinary(PathBuf::from(".")),
            geckodriver: PathBuf::from("."),
            headless: true,
        },
    )
    .expect("iki saglayici da taninmali");
    assert!(
        p.kapanmaz.contains("perplexity"),
        "perplexity Cloudflare arkasinda"
    );
    assert!(
        !p.kapanmaz.contains("gemini"),
        "gemini takilmiyor, kapatilabilir"
    );
}

/// Bilinmeyen saglayici adi havuz kurulurken PATLAMALI: sessizce varsayilana
/// dusmek, hesabi yanlis siteye baglamak demek olurdu.
#[test]
fn bilinmeyen_saglayicili_hesap_havuzu_kurmaz() {
    let defter = crate::saglayicilar::kayit_defteri(&HashMap::new());
    let r = Pool::new(
        vec![Account {
            name: "a".into(),
            provider: None,
            providers: vec!["yokboyle".into()],
        }],
        pacing(0),
        &defter,
        &HashMap::new(),
        Ortam {
            profiles_root: PathBuf::from("."),
            browser: BrowserBinary(PathBuf::from(".")),
            geckodriver: PathBuf::from("."),
            headless: true,
        },
    );
    assert!(r.is_err());
}

/// SABIT KILIDI (2026-10-21 olcumu): konusma bir hesaba sabitlenmisken o hesap
/// duraklatilirsa `acquire_for` sabiti BIRAKIP yoluna devam etmeli. Eskiden
/// `if let` kosulundaki `sabitler` guard'i GOVDE boyunca yasiyordu; govdedeki
/// `self.sabitler.lock().await.remove(..)` ayni gorevde ayni muteksi bekliyor,
/// yani istek ne yanit ne hata uretmeden sonsuza kadar asili kaliyordu.
/// Canli olcum: 300 saniye sessizlik, kayit yok, `istek=0 hata=0`.
#[tokio::test]
async fn duraklatilan_sabit_hesap_kendini_kilitlemez() {
    let p = havuz(Pacing {
        min_delay_ms: 0,
        jitter_ms: 0,
        hourly_cap: 0,
    });
    p.duraklat(0, "elle duraklatildi").await;
    p.sabitler.lock().await.insert(7, 0);

    let sonuc = tokio::time::timeout(Duration::from_secs(2), p.acquire_for(Some(7), "gemini"))
        .await
        .expect("sabit birakma kendini kilitlememeli — istek asili kaldi");
    assert!(
        sonuc.is_err(),
        "kullanilabilir hesap yokken acik hata donmeli, sessiz bekleme degil"
    );
    assert!(
        !p.sabitler.lock().await.contains_key(&7),
        "duraklatilan hesabin sabiti birakilmaliydi"
    );
}

/// Yönlendiricinin hesap TERCİHİ kilit değildir: tercih edilen hesap hazır
/// değilse (burada: duraklatılmış) istek o hesabı BEKLEMEZ, açık hataya
/// düşer. Bekleseydi kota dolmuş tek bir hesap bütün trafiği kilitlerdi.
#[tokio::test]
async fn tercih_duraklatilmis_hesapta_beklemez() {
    let p = havuz_n(
        Pacing {
            min_delay_ms: 0,
            jitter_ms: 0,
            hourly_cap: 0,
        },
        2,
        &HashMap::new(),
    );
    assert_eq!(p.slots[1].hesap_adi, "hesap1");
    p.duraklat(0, "elle duraklatildi").await;
    p.duraklat(1, "elle duraklatildi").await;

    let sonuc = tokio::time::timeout(
        Duration::from_secs(2),
        p.acquire_for_hesap(None, "gemini", Some("hesap1")),
    )
    .await
    .expect("tercih edilen hesap duraklatilmissa beklememeli — istek asili kaldi");
    assert!(
        sonuc.is_err(),
        "kullanilabilir hesap yokken acik hata donmeli, sessiz bekleme degil"
    );
}

/// Supurucu MESGUL kimlige dokunmamali. `try_lock` yerine `lock` yazilsaydi bu
/// cagri, istek isleyen bir hesabin kilidinde sonsuza kadar asili kalir ve
/// supurucu gorevi bir daha hic tik atmazdi.
#[tokio::test]
async fn supurucu_mesgul_kimlikte_asili_kalmaz() {
    let p = havuz(Pacing {
        min_delay_ms: 0,
        jitter_ms: 0,
        hourly_cap: 0,
    });
    let _mesgul = p.kimlikler[0].oturum.lock().await;
    let kapanan = tokio::time::timeout(
        Duration::from_secs(2),
        p.bosta_kapat(Duration::from_secs(0)),
    )
    .await
    .expect("mesgul kimlik supurucuyu bloklamamali");
    assert_eq!(kapanan, 0);
}

/// Hiz butcesi istek BITTIGINDE kurulmali. Bastan kurulunca uzun suren bir yanit
/// butceyi yiyip sonraki istegi sifir arayla gecirtiyordu — canli olcumde gorulmustu.
#[tokio::test]
async fn hiz_butcesi_bitisten_itibaren_sayilir() {
    let p = havuz(Pacing {
        min_delay_ms: 3000,
        jitter_ms: 0,
        hourly_cap: 0,
    });
    p.basarili(0).await;
    let mut st = p.slots[0].state.lock().await;
    assert!(
        !st.hazir_mi(Instant::now(), &p.pacing),
        "bitisten hemen sonra hazir olmamali"
    );
    let nb = st.not_before.expect("bitiste not_before kurulmali");
    assert!(nb.duration_since(Instant::now()) > Duration::from_millis(2500));
}

/// Sebebi ne olursa olsun ust uste N hata insan kapisini acmali; olu bir oturuma
/// sonsuza kadar 64 saniyede bir istek atmak hesabi bosuna yipratir.
#[tokio::test]
async fn ust_uste_hata_insan_kapisini_acar() {
    let p = havuz(Pacing {
        min_delay_ms: 0,
        jitter_ms: 0,
        hourly_cap: 0,
    });
    for _ in 0..UST_USTE_SINIR - 1 {
        p.basarisiz(0, "connection reset by peer").await;
    }
    assert!(
        p.slots[0].state.lock().await.paused_reason.is_none(),
        "sinira gelmeden duraklamamali"
    );
    p.basarisiz(0, "connection reset by peer").await;
    assert!(
        p.slots[0].state.lock().await.paused_reason.is_some(),
        "sinirda insan cagrilmali"
    );
}

/// Tavan dolunca bekleme suresi SIFIR degil, pencerenin bosalmasina kalan sure
/// olmali. Sifir cikarsa dongu bir saat boyunca bosa doner (canli kosuda islemciyi
/// yakan, hicbir yere hata da yazmayan bir hata).
#[test]
fn tavan_dolunca_bekleme_pencere_sonuna_kadar() {
    let simdi = Instant::now();
    let mut st = AccountState {
        recent: vec![simdi],
        // hiz butcesi coktan gecmis: tek engel tavan
        not_before: Some(simdi - Duration::from_secs(10)),
        ..Default::default()
    };
    let t = st
        .hazir_zamani(simdi, &pacing(1))
        .expect("duraklatilmis degil");
    let kalan = t.duration_since(simdi);
    assert!(
        kalan > Duration::from_secs(3500),
        "pencere sonuna kadar beklemeli, kalan: {kalan:?}"
    );
}

/// Sabitlenmis hesap kisa bir hiz butcesi beklemesi icin BIRAKILMAMALI — birakilirsa
/// konusma baska hesaba gecer ve tarayicidaki sohbet gecmisi bosa cikar.
#[test]
fn kisa_bekleme_icin_sabit_birakilmaz() {
    let p = pacing(0);
    let mut st = AccountState {
        not_before: Some(Instant::now() + Duration::from_secs(4)),
        ..Default::default()
    };
    assert!(matches!(
        sabit_karari(&mut st, Instant::now(), &p),
        Sabit::Bekle(_)
    ));
}

/// Saatlik tavan dolduysa beklemek istegi bir saat askida birakirdi: sureklilik
/// yerine yanit vermeyi seciyoruz.
#[test]
fn tavan_dolunca_sabit_birakilir() {
    let p = pacing(1);
    let simdi = Instant::now();
    // not_before gecmiste: eski kodda bekleme 0 cikip Bekle(0) donuyordu, yani
    // sabit hic birakilmiyor ve dongu bir saat bosa doniyordu.
    let mut st = AccountState {
        recent: vec![simdi],
        not_before: Some(simdi - Duration::from_secs(10)),
        ..Default::default()
    };
    assert!(matches!(sabit_karari(&mut st, simdi, &p), Sabit::Birak(_)));
}

/// Insan kapisindaki hesap beklenmez, birakilir.
#[test]
fn duraklatilmis_sabit_birakilir() {
    let mut st = AccountState {
        paused_reason: Some("captcha".into()),
        ..Default::default()
    };
    assert!(matches!(
        sabit_karari(&mut st, Instant::now(), &pacing(0)),
        Sabit::Birak(_)
    ));
}

/// Bos hesap dogrudan kullanilmali.
#[test]
fn hazir_sabit_kullanilir() {
    let mut st = AccountState::default();
    assert!(matches!(
        sabit_karari(&mut st, Instant::now(), &pacing(0)),
        Sabit::Kullan
    ));
}

/// Sabit tablosu tavani asinca bosalmali; sinirsiz buyumemeli.
#[tokio::test]
async fn sabit_tablosu_tavanda_bosalir() {
    let p = havuz(Pacing {
        min_delay_ms: 0,
        jitter_ms: 0,
        hourly_cap: 0,
    });
    for k in 0..SABIT_TAVANI as u64 {
        p.sabitle(k, 0).await;
    }
    assert_eq!(p.sabit_sayisi().await, SABIT_TAVANI);
    p.sabitle(u64::MAX, 0).await;
    assert_eq!(
        p.sabit_sayisi().await,
        1,
        "tavan asilinca tablo bosalip yeniden baslamali"
    );
}

/// Kendi TAHMIN iceren hata metnimiz hesabi duraklatmamali; yoksa tek bir yavas
/// yanit saglam bir hesabi insan kapisinda kilitler.
#[test]
fn kendi_tahminimiz_hesabi_duraklatmaz() {
    let m = "yanit gelmedi (120 sn). Dogrulama duvari cikmis olabilir — \
             gorunur kipte calistirip bak.";
    assert!(!insan_kapisi_gerekir(m));
    let m2 = "istem kutusu bulunamadi — oturum dusmus ya da secici kirilmis olabilir";
    assert!(!insan_kapisi_gerekir(m2));
}
