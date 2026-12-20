//! Kervan — tarayici surulu, kota ogrenen AI ag gecidi.
//!
//! Sunucu (axum), yonlendirici, kota ogrenici ve tarayici surucusu bir arada:
//! `--serve` ile HTTP ag gecidi, `--mcp` ile stdio MCP sunucusu, argumansiz
//! cagrida tek hesapla tarayici oturumu acilir.
//!
//! Kullanim:  kervan <hesap-adi> [--headless] | kervan --serve | kervan --mcp

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use kervan::browser::{BrowserBinary, LoginState, Session, detect_login};
use kervan::{browser, config, kota, kurulum, pool, saglayicilar, server, surec, tara};

/// Saglayici verilmediginde kullanilan. Tanimlar `saglayicilar.rs`'te, ezmeler
/// `kervan.toml`'un `[providers.*]` bolumunde.
const VARSAYILAN_SAGLAYICI: &str = "gemini";

/// Bir yanit icin ust sinir. Uzun istemlerde Gemini dakikalar surebiliyor.
const YANIT_ZAMAN_ASIMI: std::time::Duration = std::time::Duration::from_secs(120);

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if yerel_soru_mu(&args[1..]) {
        return yerel_sohbet(&args[1..]);
    }
    if let Some(komut) = komut_bul(&args[1..]) {
        use std::io::{BufRead, Write};
        let mut komut_okundu = false;
        let mut port = None;
        let mut kalan = args.iter().skip(1).map(String::as_str);
        while let Some(a) = kalan.next() {
            match a {
                "--port" if port.is_none() => {
                    port = Some(
                        kalan
                            .next()
                            .context("Port eksik")?
                            .parse::<std::num::NonZeroU16>()?
                            .get(),
                    )
                }
                "--headless" => (),
                _ if a == komut && !komut_okundu => komut_okundu = true,
                _ => anyhow::bail!("Kullanım: kervan {komut} [--port SAYI]"),
            }
        }
        let mut mcp = kervan::mcp_server::McpSunucusu::port_ile(port.unwrap_or(20129));
        if std::env::var("KERVAN_MCP_DOSYA").as_deref() == Ok("1") {
            mcp.dosya_izni_ver();
        }
        if matches!(komut, "--durum" | "--modeller") {
            println!(
                "{}",
                mcp.sorgula(komut.trim_start_matches('-'))
                    .map_err(anyhow::Error::msg)?
            );
            return Ok(());
        }
        let stdin = std::io::stdin();
        let mut stdout = std::io::stdout();
        for satir in stdin.lock().lines() {
            if let Some(yanit) = mcp.isle_istek(&satir?) {
                writeln!(stdout, "{}", yanit)?;
                stdout.flush()?;
            }
        }
        return Ok(());
    }
    // Tarayıcıları bu sürece bağla; uzak bir ağ geçidini sorgulayan CLI/MCP çocuk açmaz.
    surec::agaci_bagla();
    let hesap = ilk_konumsal(&args).unwrap_or("varsayilan");
    // Gorunur kip varsayilan: insan kapisi icin pencerenin gorulebilmesi gerek.
    let headless = args.iter().any(|a| a == "--headless");

    let profiles_root = profiles_root();

    // Ikinci emniyet agi: is nesnesi yalnizca bugunden sonrasini kurtarir. Onceki
    // kosudan kalan bir tarayici profili kilitli tutuyorsa sonraki acilis modal
    // "zaten calisiyor" penceresinde asili kalir. Artiklari kapat, kilitleri sil.
    // Baska bir Kervan'in acik tarayicisina dokunulmaz (bkz. `kervan-surec`).
    if let Some(ozet) = surec::artiklari_supur(&profiles_root).ozet() {
        println!("{ozet}");
    }

    let browser = BrowserBinary::discover()?;
    let geckodriver = geckodriver_yolu()?;

    // Saglayici tanimlari: yerlesik varsayilanlar + kervan.toml ezmeleri.
    let cfg_yolu = config::varsayilan_yol();
    let cfg = config::Config::load(&cfg_yolu)?;
    let defter_saglayici = saglayicilar::kayit_defteri(&cfg.providers);
    let saglayici_adi = args
        .iter()
        .position(|a| a == "--saglayici")
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
        .unwrap_or(VARSAYILAN_SAGLAYICI);
    let saglayici = saglayicilar::bul(&defter_saglayici, saglayici_adi)?;

    println!("tarayici     : {}", browser.0.display());
    println!("surucu       : {}", geckodriver.display());
    println!(
        "kip          : {}",
        if headless { "headless" } else { "gorunur" }
    );

    // Sunucu kipinde tekil oturum HIC acilmaz: hesaplar havuzdan tembel acilir.
    // Once acip hemen kapatmak bir tarayici baslatma bedelini bosuna oderdi.
    if args.iter().any(|a| a == "--serve") {
        let port: u16 = args
            .iter()
            .position(|a| a == "--port")
            .and_then(|i| args.get(i + 1))
            .and_then(|s| s.parse().ok())
            .unwrap_or(20129);

        println!("yapilandirma : {}", cfg_yolu.display());
        println!("hesap havuzu ({} hesap):", cfg.accounts.len());
        for a in &cfg.accounts {
            println!("  - {} ({})", a.name, a.saglayicilar().join(", "));
        }
        println!(
            "hiz butcesi  : {} ms + 0-{} ms sapma, saatlik tavan {}",
            cfg.pacing.min_delay_ms, cfg.pacing.jitter_ms, cfg.pacing.hourly_cap
        );

        // Ilk hesabin saglayicisi varsayilan olur: model belirtmeyen istemci en
        // azindan tanimli bir seye duser, "gemini" diye sabit bir varsayima degil.
        let varsayilan = cfg
            .accounts
            .first()
            .and_then(|a| a.saglayicilar().first().cloned())
            .unwrap_or_else(|| VARSAYILAN_SAGLAYICI.to_string());

        // Saglayici basina es zamanlilik tavani; verilmeyene 1 uygulanir.
        let eszamanli: std::collections::HashMap<String, u32> = cfg
            .providers
            .iter()
            .filter_map(|(ad, a)| a.eszamanli.map(|n| (ad.clone(), n)))
            .collect();

        // `cfg.pacing` az sonra havuza tasiniyor; tavan bilgisi burada aliniyor.
        let tavan = cfg.pacing.hourly_cap;
        let havuz = pool::Pool::new(
            cfg.accounts,
            cfg.pacing,
            &defter_saglayici,
            &eszamanli,
            pool::Ortam {
                profiles_root: profiles_root.clone(),
                browser: browser.clone(),
                geckodriver: geckodriver.clone(),
                headless,
            },
        )?;
        let defter = kota::Defter::ac(kota::varsayilan_yol())?;
        println!("kota defteri : {}", kota::yol_goster(&defter).display());

        // Saatlik tavan penceresi bellekte durdugu icin yeniden baslatmada
        // bosaliyordu; defterden geri kuruluyor. Sayiyi basmak sart: tohumlanmadigi
        // gun sessizce eski davranisa donerdik ve fark edilmezdi.
        if tavan > 0 {
            let n = havuz.tavani_tohumla(&defter).await;
            println!("tavan tohumu : son bir saatten {n} istek defterden geri yuklendi");
        }

        let mut rest_hedefleri = std::collections::HashMap::new();
        for (ad, r) in &cfg.rest {
            rest_hedefleri.insert(
                ad.clone(),
                kervan_yukari::Hedef::rest_ayardan(ad, r, YANIT_ZAMAN_ASIMI),
            );
        }

        // Akıllı yönlendirici stratejisi: bilinmeyen ad açılışta reddedilir.
        // `normallestir` sessizce priority'ye düşürür; açılışta sessizlik istenmez.
        let strateji =
            kervan::router::RoutingStrategy::from_str_canonical(&cfg.yonlendirme.strateji)
                .with_context(|| {
                    format!(
                        "[yonlendirme] strateji='{}' bilinmiyor. Kullanilabilir: {}",
                        cfg.yonlendirme.strateji,
                        kervan::router::RoutingStrategy::KAMUYA_ACIK.join(", ")
                    )
                })?;
        if strateji.is_internal() {
            anyhow::bail!(
                "[yonlendirme] strateji='{}' dahili bir stratejidir; kullanıcıya açık değil",
                strateji.as_str()
            );
        }
        if !strateji.kervanda_desteklenir() {
            eprintln!(
                "akilli-rota   : uyari: '{}' stratejisi henuz tasinmadi; siralama priority gibi davranir",
                strateji.as_str()
            );
        }
        println!("akilli-rota   : strateji = [{}]", strateji.as_str());
        println!(
            "eklenti token: {}",
            kervan::eklenti::token_dosyasi().display()
        );

        let state = Arc::new(server::AppState {
            pool: havuz,
            defter,
            kota_ayar: cfg.kota,
            saglayicilar: defter_saglayici,
            varsayilan_saglayici: varsayilan,
            timeout: YANIT_ZAMAN_ASIMI,
            eklenti_hub: kervan::eklenti::EklentiHub::kalici(),
            compressor: kervan::compressor::Compressor::new(),
            router: kervan::router::SmartRouter::new(strateji),
            sayaclar: Default::default(),
            rest_hedefleri,
            yukari: kervan_yukari::Yukari::new(),
            yedek_deneme: cfg.yonlendirme.yedek_deneme,
            azami_deneme: cfg.yonlendirme.azami_deneme,
            panel: server::PanelOrtami {
                profiles_root,
                browser: Some(browser),
                geckodriver,
                config_yolu: cfg_yolu,
                kapatma: Default::default(),
            },
        });

        // Bosta tarayici supurucusu. Havuzun buyuyebilmesini saglayan sey bu:
        // hesap sayisinin tavani kod degil bellekti.
        if cfg.bosta_dakika > 0 {
            let esik = std::time::Duration::from_secs(cfg.bosta_dakika * 60);
            println!("bosta kapatma: {} dk", cfg.bosta_dakika);
            let s = state.clone();
            tokio::spawn(async move {
                // Esigin altinda bir tur: gecikme en fazla bir tur kadar sarkar.
                let mut tik = tokio::time::interval(esik.min(Duration::from_secs(60)));
                loop {
                    tik.tick().await;
                    s.pool.bosta_kapat(esik).await;
                }
            });
        } else {
            println!("bosta kapatma: kapali");
        }

        // --gui bayrağı verildiyse egui arayüzünü başlat, sunucuyu arka planda koştur
        if args.iter().any(|a| a == "--gui") {
            #[cfg(feature = "gui")]
            {
                let s = state.clone();
                tokio::spawn(async move {
                    // Sessiz yutma yok: port doluysa GUI açılır ama ağ geçidi ölür;
                    // hata en azından günlüğe düşmeli.
                    if let Err(e) = server::serve(s, port).await {
                        eprintln!("sunucu hatasi: {e:#}");
                    }
                });
                return match kervan::gui::KervanApp::baslat(state, port) {
                    Ok(()) => Ok(()),
                    Err(e) => anyhow::bail!("GUI baslatilamadi: {e}"),
                };
            }
            #[cfg(not(feature = "gui"))]
            {
                eprintln!(
                    "uyari: Kervan GUI ozelligi olmadan derlenmis. '--features gui' ile derleyin."
                );
            }
        }

        return server::serve(state, port).await;
    }

    // --tara: profil dizinindeki her profili acip gercekte hangi hesabin ve hangi
    // saglayicilarin oturumlu oldugunu OLC. Istem harcamaz.
    if args.iter().any(|a| a == "--tara") {
        let mut profiller: Vec<String> = std::fs::read_dir(&profiles_root)
            .with_context(|| format!("profil dizini okunamadi: {}", profiles_root.display()))?
            .filter_map(|g| g.ok())
            .filter(|g| g.path().is_dir())
            .map(|g| g.file_name().to_string_lossy().into_owned())
            .collect();
        profiller.sort();
        println!(
            "\n{} profil taranacak, hicbir istem gonderilmeyecek.\n",
            profiller.len()
        );
        let raporlar = tara::tara(
            &profiller,
            &defter_saglayici,
            &profiles_root,
            &browser,
            &geckodriver,
        )
        .await;
        tara::rapor_bas(&raporlar);
        return Ok(());
    }

    // --kur: birden cok hesabi sirayla kur.
    if args.iter().any(|a| a == "--kur") {
        let epostalar = match args.iter().position(|a| a == "--eposta") {
            Some(i) => args
                .get(i + 1)
                .context("--eposta icin virgulle ayrilmis liste gerekli")?
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            None => kurulum::epostalari_oku()?,
        };
        if epostalar.is_empty() {
            anyhow::bail!("eposta listesi bos");
        }
        println!(
            "\n{} hesap kurulacak. Sifreler Kervan'a GIRILMEZ; her hesabin",
            epostalar.len()
        );
        println!("giris ekrani sirayla acilir, sifreyi tarayiciya sen yazarsin.");

        println!("saglayici    : {saglayici_adi}");
        let sonuclar = kurulum::calistir(
            &epostalar,
            saglayici_adi,
            &saglayici,
            &profiles_root,
            &browser,
            &geckodriver,
            &cfg_yolu,
        )
        .await?;
        kurulum::ozet_bas(&sonuclar);
        return Ok(());
    }

    println!("hesap        : {hesap}");

    // --giris: bir kerelik elle giris. Gerekcesi browser::elle_giris uzerinde.
    if args.iter().any(|a| a == "--giris") {
        println!("\nOtomasyon DISINDA tarayici aciliyor — Google, WebDriver ile surulen");
        println!("tarayicida oturum acmayi engelliyor. Bu pencere sira bir tarayici.");
        println!("\n1. Acilan pencerede hesaba giris yap.");
        println!("2. Tarayici penceresini DUZGUN kapat (cerezler o sirada diske yaziliyor).");
        println!("3. Buraya donup Enter'a bas; Kervan girisi dogrulayacak.\n");

        browser::elle_giris(&profiles_root, hesap, &browser, &saglayici.url)?;

        // Surecin bitmesini BEKLEYEMEYIZ: Firefox/Zen bir baslatici surec kullaniyor,
        // o hemen cikip asil tarayiciyi ayri surecte birakiyor — `wait()` aninda
        // donuyor ve dogrulama kullanici giris yapmadan calisiyordu (olculdu).
        // Bitisi insan bildirir. Tarayicinin DUZGUN kapatilmasi ayrica sart:
        // cerezler o sirada diske yaziliyor, zorla oldurmek girisi kaybettirebilir.
        println!("Giris bitince tarayiciyi kapat, sonra buraya donup Enter'a bas.");
        let mut satir = String::new();
        std::io::stdin().read_line(&mut satir).ok();

        println!("dogrulaniyor...");
        // Tarayici penceresi kapansa da surec kilidi birkac saniye elinde tutuyor.
        browser::kilidin_birakilmasini_bekle(
            &profiles_root.join(hesap),
            std::time::Duration::from_secs(20),
        )
        .await;
        // Dogrulama WebDriver ile: giris tuttu mu, havuzun gordugu haliyle bakiyoruz.
        let oturum = Session::open(&profiles_root, hesap, &browser, &geckodriver, true)
            .await
            .context(
                "profil acilamadi — tarayici penceresi hala acik olabilir. Kapat ve \
                 `--giris` ile yeniden dene.",
            )?;
        oturum.goto(&saglayici.url).await?;
        let durum = detect_login(&oturum.client, &saglayici.selectors).await?;
        oturum.close().await.ok();
        return match durum {
            LoginState::Ready => {
                println!("durum        : GIRISLI — hesap havuza eklenmeye hazir.");
                println!("kervan.toml'a ekle:\n\n[[accounts]]\nname = \"{hesap}\"\n");
                Ok(())
            }
            _ => anyhow::bail!(
                "giris dogrulanamadi ({durum:?}). Pencerede giris tamamlanmamis olabilir; \
                 `--giris` ile yeniden dene."
            ),
        };
    }

    let oturum = Session::open(&profiles_root, hesap, &browser, &geckodriver, headless).await?;
    println!("profil       : {}", oturum.profile_dir.display());

    // --url ile baska bir adres denenebilir (teshis icin; ornegin giris adreslerinin
    // eposta on-doldurmayi destekleyip desteklemedigini olcmek).
    let adres = args
        .iter()
        .position(|a| a == "--url")
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
        .unwrap_or(saglayici.url.as_str());
    oturum.goto(adres).await?;
    println!("acilan sayfa : {}", oturum.client.current_url().await?);

    match detect_login(&oturum.client, &saglayici.selectors).await? {
        LoginState::Ready => println!("durum        : GIRISLI — istem kutusu bulundu"),
        LoginState::NeedsLogin => println!(
            "durum        : GIRIS GEREKLI — pencerede elle giris yap. Profil kalici, \
             bir daha sorulmayacak."
        ),
        LoginState::Unknown => println!(
            "durum        : BELIRSIZ — ne istem kutusu ne giris baglantisi bulundu. \
             Secici kirilmis ya da dogrulama duvari cikmis olabilir; pencereye bak."
        ),
    }

    // --model <kod>: secilecek model kodu (`kervan.toml` > [providers."x"] > modeller).
    // --sor ile birlikte kullanilir; model secimi uretim yoluyla AYNI fonksiyondan gecer.
    let model_etiketi = match args.iter().position(|a| a == "--model") {
        Some(i) => {
            let kod = args.get(i + 1).context("--model icin model kodu gerekli")?;
            let menu = saglayici.model.as_ref().with_context(|| {
                format!(
                    "'{}' icin model secimi tanimli degil (kervan.toml > [providers.\"{}\"])",
                    saglayici.ad, saglayici.ad
                )
            })?;
            let etiket = menu.etiket(kod).with_context(|| {
                format!(
                    "tanimsiz model kodu '{kod}'. Tanimli: {}",
                    menu.kodlar().join(", ")
                )
            })?;
            println!("model        : {kod} => {etiket}");
            Some(etiket.to_string())
        }
        None => None,
    };

    // --anahtar <kod=acik|kapali>: site arayuzundeki AC/KAPA ozelliklerini ayarla.
    // TEKRARLANABILIR; her bayrak uygulanir (ikinciyi sessizce yutmak, kullanicinin
    // istedigi ayarla istek gonderdigini sanmasina yol acardi).
    // Uretim yoluyla AYNI fonksiyondan gecer (`anahtar_ayarla`): durum okunur,
    // gerekirse tıklanır ve YENIDEN OKUNARAK dogrulanir. Dogrulanamazsa komut hata verir.
    let mut anahtar_istegi: Vec<(browser::Anahtar, bool)> = Vec::new();
    let mut ara_indeks = 0usize;
    while let Some(goreli) = args[ara_indeks..].iter().position(|a| a == "--anahtar") {
        let i = ara_indeks + goreli;
        let ham = args
            .get(i + 1)
            .context("--anahtar icin 'kod=acik|kapali' gerekli")?;
        let (kod, durum) = ham
            .split_once('=')
            .context("--anahtar bicimi: 'kod=acik' ya da 'kod=kapali'")?;
        let istenen = match durum {
            "acik" => true,
            "kapali" => false,
            _ => anyhow::bail!("--anahtar durumu 'acik' ya da 'kapali' olmali, verilen: '{durum}'"),
        };
        let anahtar = saglayici
            .anahtarlar
            .iter()
            .find(|a| a.kod.eq_ignore_ascii_case(kod))
            .with_context(|| {
                let tanimli: Vec<String> = saglayici
                    .anahtarlar
                    .iter()
                    .map(|a| format!("{} => {}", a.kod, a.etiket))
                    .collect();
                format!(
                    "'{}' icin tanimsiz anahtar kodu '{kod}'. Tanimli: {}",
                    saglayici.ad,
                    if tanimli.is_empty() {
                        "yok (kervan.toml > [providers.\"x\".anahtarlar])".to_string()
                    } else {
                        tanimli.join(", ")
                    }
                )
            })?;
        println!(
            "anahtar      : {kod} => {}",
            if istenen { "acik" } else { "kapali" }
        );
        anahtar_istegi.push((anahtar.clone(), istenen));
        ara_indeks = i + 2;
    }

    // --sor "<istem>" verildiyse gercek bir tur at.
    if let Some(i) = args.iter().position(|a| a == "--sor") {
        let istem = args.get(i + 1).context("--sor icin istem metni gerekli")?;
        println!("\nistem        : {istem}");
        let t = std::time::Instant::now();
        let model_cagrisi = match (&saglayici.model, &model_etiketi) {
            (Some(m), Some(e)) => Some((m, e.as_str())),
            _ => None,
        };
        match browser::ask(
            &oturum.client,
            &saglayici.selectors,
            istem,
            YANIT_ZAMAN_ASIMI,
            model_cagrisi,
            &anahtar_istegi,
        )
        .await
        {
            Ok(yanit) => {
                println!("sure         : {:.1} sn", t.elapsed().as_secs_f32());
                println!("--- yanit ---\n{yanit}");
            }
            // {e:#} tum neden zincirini basar. Ham hatayi yutmak, OmniRoute'un
            // gemini-web'de yaptigi ve bize saatler kaybettiren seydi.
            Err(e) => println!("HATA         : {e:#}"),
        }
    } else if !anahtar_istegi.is_empty() {
        // --sor yoksa yalniz anahtarlari uygula ve dogrula (olcum icin).
        for (anahtar, istenen) in &anahtar_istegi {
            match browser::anahtar_ayarla(
                &oturum.client,
                anahtar,
                *istenen,
                YANIT_ZAMAN_ASIMI.min(std::time::Duration::from_secs(60)),
            )
            .await
            {
                Ok(sonuc) => println!("anahtar      : {} ({sonuc:?})", anahtar.kod),
                Err(e) => println!("HATA         : {e:#}"),
            }
        }
    }

    // --dom: secicilerin sayfada neyi esledigini olc (canlilik sinamasi).
    // --sor'dan SONRA calisir; bos sayfada olcum bir sey soylemez.
    if args.iter().any(|a| a == "--dom") {
        println!(
            "\n{}",
            browser::dom_ozeti(&oturum.client, &saglayici.selectors).await?
        );
    }

    // --kim: sayfadan oturum sahibini oku (once Google dugmesi, sonra duz metin).
    if args.iter().any(|a| a == "--kim") {
        let k = match browser::google_hesabi(&oturum.client).await {
            Some(e) => Some(e),
            None => browser::sayfada_eposta(&oturum.client).await,
        };
        println!(
            "kimlik       : {}",
            k.unwrap_or_else(|| "bulunamadi".into())
        );
    }

    // --tikla <css>: olcum icin bir ogeye tikla (model menusunu acmak gibi).
    // --incele'den ONCE calisir; menu icerigi ancak tiklamadan sonra DOM'a girer.
    if let Some(i) = args.iter().position(|a| a == "--tikla") {
        let secici = args
            .get(i + 1)
            .context("--tikla icin bir CSS secici gerekli")?;
        browser::tikla_ilk(&oturum.client, secici).await?;
        println!("\ntiklandi     : {secici}");
    }

    // --tikla-metin "<css>::<metin>": menudeki metne gore ogeye tikla (olcum).
    if let Some(i) = args.iter().position(|a| a == "--tikla-metin") {
        let ham = args
            .get(i + 1)
            .context("--tikla-metin icin \"<css>::<metin>\" gerekli")?;
        let (secici, metin) = ham
            .split_once("::")
            .context("--tikla-metin bicimi: \"<css>::<metin>\"")?;
        browser::metinle_tikla(&oturum.client, secici, metin).await?;
        println!("\ntiklandi     : {secici} -> {metin}");
    }

    // --uzerine-gel "<css>" veya "<css>::<metin>": fareyi ogenin uzerine gotur.
    // Alt menuler yalniz fare girdisiyle aciliyor (perplexity); hedef oge metinle
    // secilebilsin diye "::" bicimi de kabul edilir.
    if let Some(i) = args.iter().position(|a| a == "--uzerine-gel") {
        let ham = args
            .get(i + 1)
            .context("--uzerine-gel icin bir CSS secici gerekli")?;
        match ham.split_once("::") {
            Some((secici, metin)) => {
                browser::metinle_uzerine_gel(&oturum.client, secici, metin).await?;
                println!("\nuzerine-gel  : {secici} -> {metin}");
            }
            None => {
                browser::uzerine_gel(&oturum.client, ham).await?;
                println!("\nuzerine-gel  : {ham}");
            }
        }
    }

    // --metin <css>: ilk eslesen ogenin metni (secili modeli okumak icin).
    if let Some(i) = args.iter().position(|a| a == "--metin") {
        let secici = args.get(i + 1).context("--metin icin CSS secici gerekli")?;
        println!(
            "\nmetin        : {:?}",
            browser::oge_metni(&oturum.client, secici).await?
        );
    }

    // --js <dosya>: olcum icin sayfada JS calistir (durum okumak, menu acmak).
    if let Some(i) = args.iter().position(|a| a == "--js") {
        let yol = args.get(i + 1).context("--js icin JS dosyasi gerekli")?;
        let kod =
            std::fs::read_to_string(yol).with_context(|| format!("JS dosyasi okunamadi: {yol}"))?;
        println!(
            "\njs           : {}",
            browser::js_calistir(&oturum.client, &kod).await?
        );
    }

    // --incele <css>: bir secicinin esledigi ogeleri tek tek dok.
    if let Some(i) = args.iter().position(|a| a == "--incele") {
        let secici = args
            .get(i + 1)
            .context("--incele icin bir CSS secici gerekli")?;
        println!("\n{}", browser::oge_dokumu(&oturum.client, secici).await?);
    }

    if !headless {
        println!("\nPencere acik. Kapatmak icin Enter'a bas.");
        let mut satir = String::new();
        std::io::stdin().read_line(&mut satir).ok();
    }

    oturum.close().await?;
    Ok(())
}

fn komut_bul(args: &[String]) -> Option<&str> {
    let mut kalan = args.iter().map(String::as_str).peekable();
    while let Some(a) = kalan.next() {
        if DEGERLI_BAYRAKLAR.contains(&a) {
            if a != "--port" || !kalan.peek().is_some_and(|deger| deger.starts_with("--")) {
                kalan.next();
            }
            continue;
        }
        if matches!(a, "--mcp" | "mcp" | "--durum" | "--modeller") {
            return Some(a);
        }
    }
    None
}

fn yerel_soru_mu(args: &[String]) -> bool {
    let mut kalan = args.iter().map(String::as_str);
    while let Some(a) = kalan.next() {
        if a == "--sor-yerel" {
            return true;
        }
        if DEGERLI_BAYRAKLAR.contains(&a) {
            let deger = kalan.next();
            if matches!(a, "--port" | "--model") && deger == Some("--sor-yerel") {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
#[test]
fn eksik_model_degeri_yerel_istegi_tarayiciya_dusurmez() {
    let kip =
        |args: &[&str]| yerel_soru_mu(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
    assert!(kip(&["--model", "--sor-yerel", "Işık?"]));
    assert!(kip(&["--port", "--sor-yerel", "Işık?"]));
    assert!(kip(&["--sor-yerel", "--mcp"]));
    assert!(!kip(&["--sor", "--sor-yerel"]));
}

fn yerel_sohbet(args: &[String]) -> Result<()> {
    let mut port = None;
    let mut model = None;
    let mut istem = None;
    let mut kalan = args.iter().map(String::as_str);
    while let Some(bayrak) = kalan.next() {
        match bayrak {
            "--sor-yerel" if istem.is_none() => istem = kalan.next(),
            "--model" if model.is_none() => {
                model = Some(
                    kalan
                        .next()
                        .filter(|a| !a.trim().is_empty() && !a.starts_with("--"))
                        .context("--model için model kimliği gerekli")?,
                );
            }
            "--port" if port.is_none() => {
                port = Some(
                    kalan
                        .next()
                        .context("Port eksik")?
                        .parse::<std::num::NonZeroU16>()?
                        .get(),
                );
            }
            _ => anyhow::bail!("Kullanım: kervan --sor-yerel İSTEM [--model KİMLİK] [--port SAYI]"),
        }
    }
    let istem = istem.context("--sor-yerel için istem gerekli")?;
    const GIRDI_SINIRI: usize = 256 * 1024;
    let mut girdi = Vec::new();
    let istem = if istem == "-" {
        use std::io::Read;
        std::io::stdin()
            .lock()
            .take((GIRDI_SINIRI + 1) as u64)
            .read_to_end(&mut girdi)
            .context("Standart girdi okunamadı")?;
        anyhow::ensure!(girdi.len() <= GIRDI_SINIRI, "İstem 256 KiB sınırını aşıyor");
        std::str::from_utf8(&girdi).context("İstem geçerli UTF-8 olmalı")?
    } else {
        istem
    };
    anyhow::ensure!(!istem.trim().is_empty(), "--sor-yerel için istem gerekli");
    anyhow::ensure!(istem.len() <= GIRDI_SINIRI, "İstem 256 KiB sınırını aşıyor");
    let port = port.unwrap_or(20129);
    let govde = serde_json::json!({
        "model": model.unwrap_or("auto"),
        "messages": [{"role": "user", "content": istem}],
        "stream": false,
    });
    let ajan: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(YANIT_ZAMAN_ASIMI))
        .http_status_as_error(false)
        .build()
        .into();
    let mut yanit = ajan
        .post(format!("http://127.0.0.1:{port}/v1/chat/completions"))
        .send_json(&govde)
        .map_err(|_| {
            anyhow::anyhow!("Yerel Kervan yanıt vermedi; --serve ve portu kontrol edin")
        })?;
    anyhow::ensure!(
        yanit.status() == 200,
        "Yerel Kervan HTTP {} döndürdü",
        yanit.status().as_u16()
    );
    let veri: serde_json::Value = yanit
        .body_mut()
        .with_config()
        .limit(1_048_576)
        .read_json()
        .map_err(|_| anyhow::anyhow!("Geçersiz veya 1 MiB sınırını aşan Kervan yanıtı"))?;
    anyhow::ensure!(
        veri["choices"][0]["message"].is_object(),
        "Kervan sohbet yanıtında mesaj yok"
    );
    println!("{veri}");
    Ok(())
}

/// Profiller depo disinda tutulur — icinde cerez ve oturum var, asla commit'lenmez.
/// Deger alan bayraklar. Bunlardan sonraki arguman DEGERDIR, hesap adi degil.
const DEGERLI_BAYRAKLAR: [&str; 12] = [
    "--saglayici",
    "--port",
    "--url",
    "--sor",
    "--incele",
    "--tikla",
    "--tikla-metin",
    "--uzerine-gel",
    "--metin",
    "--js",
    "--model",
    "--anahtar",
];

/// Ilk konumsal arguman = hesap adi.
///
/// NEDEN ayri fonksiyon: onceki hali "-- ile baslamayan ilk arguman"i aliyordu,
/// yani `kervan --saglayici copilot --giris` komutunda hesap adi "copilot"
/// oluyordu ve o adla bos bir profil aciliyordu. Sessizce YANLIS HESAP acmak bu
/// projenin tekrar tekrar carptigi hata sinifi; deger alan bayraklarin
/// argumanini atlamak onu kapatiyor.
fn ilk_konumsal(args: &[String]) -> Option<&str> {
    let mut i = 1;
    while i < args.len() {
        let a = &args[i];
        if DEGERLI_BAYRAKLAR.contains(&a.as_str()) {
            i += 2;
        } else if a.starts_with("--") {
            i += 1;
        } else {
            return Some(a);
        }
    }
    None
}

fn profiles_root() -> PathBuf {
    std::env::var_os("KERVAN_PROFILES")
        .map(PathBuf::from)
        .unwrap_or_else(|| yerel_veri().join("kervan").join("profiles"))
}

fn geckodriver_yolu() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("KERVAN_GECKODRIVER") {
        return Ok(PathBuf::from(p));
    }
    let p = yerel_veri()
        .join("kervan")
        .join("bin")
        .join("geckodriver.exe");
    if p.is_file() {
        return Ok(p);
    }
    // PATH'te olabilir; Command onu da cozer.
    which_gecko().context(
        "geckodriver bulunamadi. KERVAN_GECKODRIVER ile yol ver ya da \
         %LOCALAPPDATA%\\kervan\\bin\\geckodriver.exe altina koy.",
    )
}

fn which_gecko() -> Result<PathBuf> {
    let out = std::process::Command::new("where")
        .arg("geckodriver")
        .output()?;
    let s = String::from_utf8_lossy(&out.stdout);
    let ilk = s.lines().next().unwrap_or("").trim().to_string();
    if ilk.is_empty() {
        anyhow::bail!("PATH'te geckodriver yok");
    }
    Ok(PathBuf::from(ilk))
}

fn yerel_veri() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| s.to_string()).collect()
    }

    /// Bayrak degeri hesap adi sanilirsa o adla bos bir profil acilir ve giris
    /// yanlis yere yapilir — sessiz, fark edilmesi zor.
    #[test]
    fn bayrak_degeri_hesap_adi_sanilmaz() {
        let a = v(&["kervan", "--saglayici", "copilot", "--giris"]);
        assert_eq!(ilk_konumsal(&a), None);
    }

    #[test]
    fn komut_metni_istem_sanilmaz() {
        assert_eq!(komut_bul(&v(&["--sor", "--durum"])), None);
        assert_eq!(komut_bul(&v(&["--sor", "--modeller"])), None);
        assert_eq!(komut_bul(&v(&["--sor", "--mcp"])), None);
        assert_eq!(komut_bul(&v(&["--sor", "mcp"])), None);
        assert_eq!(
            komut_bul(&v(&["--model", "--durum", "--sor", "Işık"])),
            None
        );
        assert_eq!(komut_bul(&v(&["--durum"])), Some("--durum"));
        assert_eq!(komut_bul(&v(&["--modeller"])), Some("--modeller"));
        assert_eq!(komut_bul(&v(&["mcp"])), Some("mcp"));
        assert_eq!(komut_bul(&v(&["--port", "--mcp"])), Some("--mcp"));
        assert_eq!(
            komut_bul(&v(&["--port", "20129", "--durum"])),
            Some("--durum")
        );
        assert_eq!(
            komut_bul(&v(&["--modeller", "--port", "20129"])),
            Some("--modeller")
        );
    }

    #[test]
    fn hesap_bayraklardan_once_de_sonra_da_bulunur() {
        assert_eq!(
            ilk_konumsal(&v(&[
                "kervan",
                "buzbey_@hotmail.com",
                "--saglayici",
                "copilot"
            ])),
            Some("buzbey_@hotmail.com")
        );
        assert_eq!(
            ilk_konumsal(&v(&[
                "kervan",
                "--saglayici",
                "copilot",
                "buzbey_@hotmail.com"
            ])),
            Some("buzbey_@hotmail.com")
        );
    }
}
