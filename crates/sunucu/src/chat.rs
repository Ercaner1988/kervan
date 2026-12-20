//! Sohbet yolu: OpenAI uyumlu istek/yanit bicimleri ve saglayici deneme donguleri.
//!
//! NEDEN AYRI DOSYA (2026-11-06): sandik siniri dosya basina 1500 fiziksel satirdir;
//! `server.rs` hesap duzeyi yonlendirme eklenince 2094'e cikmisti. Buradaki her sey
//! yalniz `/v1/chat/completions` yoluna hizmet eder; uclar ve durum `server.rs`te kalir.
//! `hata` / `simdi` yardimcilari baska modullerden de cagrildigi icin orada durur.

use std::sync::Arc;
use std::time::Duration;

use crate::browser::ask;
use crate::kota::{self, Sonuc};
use anyhow::Result;
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use crate::rest::{rest_auto_denemesi, rest_denemesi};
use crate::server::{
    AppState, Message, TOHUM_AZAMI, hata, hesap_kota_tavanlari, konusma_izi,
    kota_anlik_goruntuleri, kota_goruntusu, model_kimligi, simdi, son_kullanici_mesaji,
    tohum_istemi, yonlendirme_hedefleri,
};

// ─── OpenAI bicimleri ────────────────────────────────────────────────────────

#[derive(Deserialize)]
pub struct ChatRequest {
    #[serde(default)]
    pub model: String,
    pub messages: Vec<Message>,
    /// Çoğu ajan istemcisi VARSAYILAN OLARAK akis ister. Bunu desteklemeyen
    /// bir uc, istemci tarafinda "empty stream" olarak gorunur ve sessizce yedege duser.
    #[serde(default)]
    pub stream: bool,
    /// OpenAI araç tanımları. Tarayıcı modeli bunları bilmez: istemine biçim
    /// yönergesi eklenir, yanıttaki ```json bloğu `tool_calls`'a çevrilir.
    #[serde(default)]
    pub tools: Vec<serde_json::Value>,
    /// Kervan'a özgü alanlar (site aç/kapa özellikleri). OpenAI istemcileri bunu
    /// bilmez ve göndermez; panel gönderir. Sessiz yok sayılmaz: tanımsız anahtar
    /// ya da anahtar desteklemeyen yol AÇIK hataya düşer.
    #[serde(default)]
    pub kervan: Option<KervanIstegi>,
}

/// `kervan` alanı: sitedeki aç/kapa özelliklerinin istenen durumu.
///
/// Örnek: `{"anahtarlar": {"derin": true, "arama": false}}`.
#[derive(Debug, Default, Deserialize)]
pub struct KervanIstegi {
    #[serde(default)]
    pub anahtarlar: std::collections::BTreeMap<String, bool>,
    /// Panelden SEÇİLEN hesap: `provider:profile` (ör. `gemini:ercaner1988@gmail.com`).
    ///
    /// NEDEN: sağlayıcıda yedi hesap bağlıyken sunucu en-az-kullanılanı seçiyordu;
    /// kullanıcı panelde A'yı seçip B'den yanıt alabiliyordu. Verilirse yalnız O
    /// hesap kullanılır; bağlı değilse açık hata (sessiz hesap değişimi yasak).
    #[serde(default)]
    pub hesap: Option<String>,
}

#[derive(Serialize)]
struct ChatResponse {
    id: String,
    object: &'static str,
    created: u64,
    model: String,
    choices: Vec<Choice>,
    usage: Usage,
}

#[derive(Serialize)]
struct Choice {
    index: u32,
    message: Message,
    finish_reason: &'static str,
}

/// Tarayici arayuzu token saymiyor. Uydurma sayi vermek, kota hesabini bozar ve
/// istemciyi yaniltir — sifir doner, bilinmedigi acikca belli olur.
/// Asama 3'teki kota ogrenici istek SAYISINDAN ogrenecek, token'dan degil.
#[derive(Serialize)]
struct Usage {
    prompt_tokens: u32,
    completion_tokens: u32,
    total_tokens: u32,
}

pub(crate) async fn chat(
    State(st): State<Arc<AppState>>,
    Json(raw_val): Json<serde_json::Value>,
) -> Response {
    let req: ChatRequest = match serde_json::from_value(raw_val.clone()) {
        Ok(r) => r,
        Err(e) => {
            return hata(
                StatusCode::BAD_REQUEST,
                &format!("Geçersiz ChatRequest gövdesi: {}", e),
            );
        }
    };

    let model_adi = crate::eklenti::profil_trim(&req.model);

    // 1. REST yukarı akış kancası: model [rest.*] yapılandırmasına çözülürse yukari'ya devret
    if let Some((hedef, alt_model)) = st.rest_hedefi_coz(model_adi) {
        return match rest_denemesi(&st, &hedef, &raw_val, alt_model.as_deref(), req.stream).await {
            Ok(yanit) => yanit,
            Err((yanit, _)) => yanit,
        };
    }

    // Hesap kimliğe gömülü gelir: `kervan/gemini/3-1-pro@eposta`. OpenCode
    // istekte yalnız `model` alanını gönderdiği için hesap ancak böyle taşınır.
    let (model_temel, model_hesap) = crate::olcum::hesap_eki(model_adi);
    let model_temel = model_temel.as_str();

    let Some(istem) = son_kullanici_mesaji(&req.messages) else {
        return hata(StatusCode::BAD_REQUEST, "messages icinde user rolu yok");
    };

    let otomatik = model_adi.is_empty() || model_adi == "auto";

    // Model kimliginden saglayiciyi sec. 'auto' verilirse SmartRouter adayları sıralar.
    // Model KODU ayrica cozulur: `kervan/gemini/yuksek`. Bos ise site varsayilani.
    let mut model_kodu: Option<String> = None;
    // İsteğin çözüldüğü menü: seçim aşamasına AYNEN taşınır (bkz. SecimIstegi::menu).
    let mut secim_menusu: Option<kervan_secim::ModelMenusu> = None;

    // Ac/kapa ozellikleri: "auto" yolunda hangi saglayicinin secilecegi onceden
    // bilinmedigi icin uygulanamaz — sessizce yok saymak yerine acik hata.
    let istenen_anahtarlar: Vec<(String, bool)> = req
        .kervan
        .as_ref()
        .map(|k| k.anahtarlar.iter().map(|(a, b)| (a.clone(), *b)).collect())
        .unwrap_or_default();
    if otomatik && !istenen_anahtarlar.is_empty() {
        return hata(
            StatusCode::BAD_REQUEST,
            "ac/kapa anahtarlari icin saglayiciyi acikca belirt ('auto' ile uygulanamaz)",
        );
    }
    // Cozulmus istek: (tanim, istenen durum). Cozulmemis kod istek GONDERILMEDEN hata.
    let mut anahtar_istegi: Vec<(crate::browser::Anahtar, bool)> = Vec::new();
    let strateji = *st.router.strategy.read().await;
    let akilli = otomatik && strateji == crate::router::RoutingStrategy::Auto;
    let web_hesaplari = if akilli {
        Some(st.eklenti_hub.bagli_hesaplar().await)
    } else {
        None
    };
    let (adaylar, yedeklenebilir) = if otomatik {
        // 'auto' adayları ÜÇ kaynaktan gelir: bağlı eklenti sekmeleri, havuz
        // hesapları ve REST hedefleri. Böylece yerel (anahtarlı) ve web
        // (oturumlu) sağlayıcılar tek yönlendirme kararında yarışır.
        //
        // Karar HESAP düzeyinde verilir: aynı sağlayıcının iki hesabı ayrı
        // adaydır, böylece kota/least-used stratejileri hesap seçebilir.
        let hedefler = yonlendirme_hedefleri(&st, web_hesaplari.as_deref()).await;
        if hedefler.is_empty() && akilli {
            (hedefler, false)
        } else if hedefler.is_empty() {
            (
                vec![crate::router::Hedef::saglayici(&st.varsayilan_saglayici)],
                false,
            )
        } else {
            // Kota sinyali sıralamadan ÖNCE beslenir: `headroom`/`reset-aware`/
            // `reset-window`/`quota-weighted` ancak bu harita doluysa ayırt edici.
            st.router
                .kota_sinyalleri_besle(kota_anlik_goruntuleri(&st).await)
                .await;
            let sirali = st.router.stratejiyle_sirala(&hedefler, strateji).await;
            (sirali, true)
        }
    } else {
        // Hesap eki yukarıda kimlikten çözüldü; burada yalnız sağlayıcı+kod
        // ayrıştırılır. Ek yoksa davranış eskisi gibi (havuz/site varsayılanı).
        let (saglayici, kod) = match crate::saglayicilar::model_coz(model_temel, &st.saglayicilar) {
            Some(v) => v,
            None => {
                let sade = model_temel.strip_prefix("kervan/").unwrap_or(model_temel);
                if st.eklenti_hub.sekme_var_mi(sade).await {
                    (sade.to_string(), None)
                } else {
                    let mut mevcut: Vec<String> = st
                        .pool
                        .slots
                        .iter()
                        .map(|s| model_kimligi(&s.provider.ad))
                        .collect::<std::collections::BTreeSet<_>>()
                        .into_iter()
                        .collect();
                    for ext_s in st.eklenti_hub.bagli_sekmeler().await {
                        mevcut.push(model_kimligi(&ext_s));
                    }
                    mevcut.push("auto".into());
                    mevcut.sort();
                    mevcut.dedup();
                    return hata(
                        StatusCode::BAD_REQUEST,
                        &format!(
                            "'{}' hangi saglayiciya ait bilinmiyor. Kullanilabilir: {}",
                            req.model,
                            mevcut.join(", ")
                        ),
                    );
                }
            }
        };
        // Ölçüm varsa O hesabın menüsü otoritedir (kilit kararı tek yerde:
        // `coz_istek`). Ölçüm yoksa sağlayıcı geneli yapılandırma kullanılır.
        let yapilandirma = st.saglayicilar.get(&saglayici);
        let olculen_menu = match (model_hesap.as_deref(), yapilandirma) {
            (Some(profil), Some(y)) => y.model.as_ref().and_then(|m| {
                crate::olcum::menu_olarak(
                    &crate::olcum::yukle(),
                    &saglayici,
                    profil,
                    m.dugme.clone(),
                    m.oge.clone(),
                )
            }),
            _ => None,
        };
        let menu = olculen_menu
            .as_ref()
            .or_else(|| yapilandirma.and_then(|s| s.model.as_ref()));
        let tanimli_anahtarlar = yapilandirma
            .map(|s| s.anahtarlar.as_slice())
            .unwrap_or_default();
        let cozulen = match kervan_secim::coz_istek(
            &saglayici,
            menu,
            kod.as_deref(),
            tanimli_anahtarlar,
            &istenen_anahtarlar,
        ) {
            Ok(v) => v,
            Err(e) => {
                let durum = StatusCode::from_u16(e.durum).unwrap_or(StatusCode::BAD_REQUEST);
                return hata(durum, &e.mesaj);
            }
        };
        model_kodu = cozulen.model_kodu;
        anahtar_istegi = cozulen.anahtarlar;
        secim_menusu = menu.cloned();
        (vec![crate::router::Hedef::saglayici(&saglayici)], false)
    };

    // Panelden hesap sabitleme (`kervan.hesap`): "saglayici:profil" ya da yalniz
    // "profil". Sabitlenen hesap bagli degilse SESSIZCE baska hesaba dusmek
    // yasak — istek acik hatayla doner.
    //
    // İki kaynak çelişirse (kimlikte `@A`, `kervan.hesap`=`B`) sessiz seçim
    // yapılmaz: hangisinin kastedildiği istemciden gelmeli, sunucu tahmin etmez.
    let panel_hesabi: Option<String> = match req.kervan.as_ref().and_then(|k| k.hesap.as_deref()) {
        None => None,
        Some(ham) if crate::eklenti::profil_trim(ham).is_empty() => None,
        Some(ham) => {
            if otomatik {
                return hata(
                    StatusCode::BAD_REQUEST,
                    "'auto' ile hesap sabitlenemez; saglayiciyi acikca belirt",
                );
            }
            let ham = crate::eklenti::profil_trim(ham);
            let (onek, profil) = match ham.split_once(':') {
                Some((s, p)) => (Some(s.trim()), crate::eklenti::profil_trim(p)),
                None => (None, ham),
            };
            let saglayici_adi = adaylar
                .first()
                .map(|h| h.provider.as_str())
                .unwrap_or_default();
            if let Some(onek) = onek
                && onek != saglayici_adi
            {
                return hata(
                    StatusCode::BAD_REQUEST,
                    &format!("'{ham}' secilen saglayiciya ('{saglayici_adi}') ait degil"),
                );
            }
            if profil.is_empty() {
                return hata(StatusCode::BAD_REQUEST, "kervan.hesap icinde profil bos");
            }
            // Sabitlenecek hesap iki taşıyıcıdan birinde olabilir: eklenti sekmesi
            // (tarayıcı eklentisi) ya da WebDriver havuzu (kervan.toml + Zen profili).
            // İkisinde de yoksa istek açık hatayla döner — sessiz hesap değişimi yok.
            if !havuzda_var(&st, saglayici_adi, profil)
                && !st.eklenti_hub.sekme_var_mi(saglayici_adi).await
            {
                return hata(
                    StatusCode::BAD_REQUEST,
                    &format!(
                        "'{saglayici_adi}' icin '{profil}' hesabi ne eklentiye bagli ne havuzda tanimli; \
                         hesap sabitlenemez. Havuz hesaplari: {}",
                        havuz_hesaplari(&st, saglayici_adi).join(", ")
                    ),
                );
            }
            Some(profil.to_string())
        }
    };
    if let (Some(a), Some(b)) = (panel_hesabi.as_deref(), model_hesap.as_deref())
        && a != b
    {
        return hata(
            StatusCode::BAD_REQUEST,
            &format!(
                "hesap celiskisi: model kimligi '{b}' diyor, kervan.hesap '{a}' diyor. \
                 Tek kaynak birak: ya model kimligindeki eki kullan ya kervan.hesap'i kaldir"
            ),
        );
    }
    let hedef_profil: Option<String> = panel_hesabi.or_else(|| model_hesap.clone());

    // Hesap GERÇEKTEN bağlı mı? Bağlı değilse sessizce başka hesaba düşmek
    // yasak: istek, hangi sağlayıcıda hangi hesapların bağlı olduğunu söyleyen
    // açık 400 ile döner. (2026-10-25: bu denetim yoktu, `kervan/gemini@olmayan`
    // eklentiye gidip 500 üretiyordu — kullanıcı sebebi göremiyordu.)
    //
    // 2026-11-17: kapsam genişledi. Hesap havuzda (kervan.toml `[[accounts]]`,
    // Zen profili) tanımlıysa da geçerlidir; aksi hâlde panelden seçilen havuz
    // hesabı, hiç eklenti bağlı değilken 400'e düşüyordu.
    if let Some(profil) = hedef_profil.as_deref() {
        let saglayici_adi = adaylar
            .first()
            .map(|h| h.provider.as_str())
            .unwrap_or_default();
        if !havuzda_var(&st, saglayici_adi, profil) {
            let bagli = st.eklenti_hub.bagli_hesaplar().await;
            let aranan = format!("{saglayici_adi}:{profil}");
            if !bagli.iter().any(|k| k == &aranan) {
                return hata(
                    StatusCode::BAD_REQUEST,
                    &format!(
                        "'{profil}' hesabi '{saglayici_adi}' icin bagli degil. \
                         Bagli hesaplar: {} | Havuz hesaplari: {}",
                        bagli
                            .iter()
                            .filter(|k| k.starts_with(&format!("{saglayici_adi}:")))
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(", "),
                        havuz_hesaplari(&st, saglayici_adi).join(", ")
                    ),
                );
            }
        }
    }

    // TOKEN SIKIŞTIRMA (RTK + Caveman): Gelen istemi göndermeden önce gereksiz boşluk ve kalıplardan arındır
    let sikistirma = st.compressor.rtk_sikistir(&istem);
    let mut gonderilecek_istem = if sikistirma.tasarruf_yuzdesi > 3.0 {
        println!(
            "sıkıştırma   : %{:.1} token tasarrufu sağlandı ({} -> {} karakter)",
            sikistirma.tasarruf_yuzdesi, sikistirma.orijinal_uzunluk, sikistirma.yeni_uzunluk
        );
        sikistirma.metin.clone()
    } else {
        istem.clone()
    };
    // Yönerge sıkıştırmadan SONRA eklenir: biçim örneği bozulmamalı.
    let yonerge = arac_yonergesi(&req.tools);
    gonderilecek_istem.push_str(&yonerge);

    // Araç isteğinde gerçek işlev çağrısını yalnız REST hedefleri yapabilir;
    // tarayıcı yolu araçları yönergeyle taklit eder. REST adayı varsa diğerleri
    // elenir. Yoksa istek tamamen düşmesin diye tarayıcı yoluyla denenir ve bu
    // açıkça uyarılır.
    let mut adaylar = adaylar;
    if otomatik && !req.tools.is_empty() {
        if adaylar
            .iter()
            .any(|h| st.rest_hedefleri.contains_key(&h.provider))
        {
            adaylar.retain(|h| st.rest_hedefleri.contains_key(&h.provider));
        } else {
            println!(
                "akilli-rota   : uyari: araç isteği var ama REST adayı yok; tarayıcı yolu yalnız yönergeyle denenecek"
            );
        }
    }

    if akilli {
        st.pool
            .hazir_adaylari_sec(&mut adaylar, konusma_izi(&req.messages))
            .await;
    }

    // Yedek deneme: yalnız 'auto' isteğinde ve akış/yanıt başlamadan önceki
    // hatada sıradaki adaya geçilir. `azami_deneme` kaç aday deneneceğini sınırlar.
    let azami = if yedeklenebilir && st.yedek_deneme {
        st.azami_deneme.max(1) as usize
    } else {
        1
    };

    // Deneme listesi SAĞLAYICI ÇEŞİTLİLİĞİ ile kurulur. Neden: aday listesi
    // hesap düzeyinde ve çok hesaplı bir sağlayıcının TÜM hesapları strateji
    // sırasında art arda gelebiliyor; `azami_deneme = 3` ile ilk üç deneme tek
    // sağlayıcıya gidip diğer sağlayıcıları dışarıda bırakıyordu. İlk tur her
    // sağlayıcıdan bir aday alır, ikinci tur kalanları strateji sırasıyla doldurur.
    //
    // Bilinçli sapma: tek sağlayıcı + çok hesap kurulumunda ikinci tur devreye
    // girer, yani hesap yedeği kaybolmaz. Stratejinin 2. tercihi, farklı bir
    // sağlayıcı varsa 3. sıraya düşebilir — "üç deneme aynı sağlayıcıya gitmesin"
    // kuralı bunu bilerek seçer (bkz. kervan.toml.example).
    let mut denenecek: Vec<&crate::router::Hedef> = Vec::new();
    if azami < adaylar.len() {
        let mut gorulen: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for h in &adaylar {
            if !akilli && denenecek.len() == azami {
                break;
            }
            if gorulen.insert(h.provider.as_str()) {
                denenecek.push(h);
            }
        }
        let kalan_sinir = if akilli {
            adaylar.len()
        } else {
            azami - denenecek.len()
        };
        let secilenler: std::collections::HashSet<_> =
            denenecek.iter().map(|h| &h.execution_key).collect();
        denenecek.extend(
            adaylar
                .iter()
                .filter(|h| !secilenler.contains(&h.execution_key))
                .take(kalan_sinir),
        );
    } else {
        denenecek.extend(adaylar.iter());
    }
    let mut denenen = 0;
    let mut son_hata: Option<Response> = None;
    // Secimler tek yapida toplanir: deneme dongusu icinde ayni sekilde kullanilir.
    // `tercih` her adayda değiştiği için döngü içinde kopyalanır.
    let secim_temel = SecimIstegi {
        model_kodu: model_kodu.clone(),
        anahtarlar: anahtar_istegi.clone(),
        hesap: hedef_profil,
        menu: secim_menusu,
        tercih: None,
        kesin: akilli,
    };
    // Sabitlenen hesap havuzda mı? Havuzda ise eklenti sekmesi hiç denenmez:
    // hesap yalnız WebDriver taşıyıcısında yaşar, eklentiye sormak anlamsızdır
    // (ve eklenti `null` dönüp isteği 500'e kilitlerdi). Sağlayıcı bazında
    // sorulur: `auto` dışında aday listesi tek sağlayıcıdır, ama kural yine de
    // sağlayıcıya bağlanır ki ikinci bir aday eklendiğinde yanlış atlama olmasın.
    let sabit_profil = secim_temel.hesap.clone();
    for hedef in denenecek.iter().copied() {
        let ad = hedef.provider.as_str();
        // Açık hesap seçimini yönlendirici değiştiremez.
        let secim = SecimIstegi {
            tercih: secim_temel
                .hesap
                .clone()
                .or_else(|| hedef.connection_id.clone()),
            ..secim_temel.clone()
        };
        if otomatik {
            println!(
                "akilli-rota   : 'auto' adayı değerlendiriliyor -> [{}{}]",
                ad,
                hedef
                    .connection_id
                    .as_deref()
                    .map(|h| format!("@{h}"))
                    .unwrap_or_default()
            );
        }

        let web_profili = hedef.connection_id.as_deref().filter(|profil| {
            akilli
                && !havuzda_var(&st, ad, profil)
                && web_hesaplari.as_ref().is_some_and(|hesaplar| {
                    hesaplar.contains(&crate::eklenti::hesap_anahtari(ad, profil))
                })
        });
        let sonuc = if let Some(hedef) = st.rest_hedefleri.get(ad) {
            let Some(sonuc) = rest_auto_denemesi(&st, hedef, &raw_val, req.stream).await else {
                continue;
            };
            sonuc
        } else if let Some(profil) = web_profili {
            if sabit_profil.as_deref().is_some_and(|p| p != profil) {
                continue;
            }
            let Ok(_izin) = hesap_kota_izni(&st, ad, profil).await else {
                continue;
            };
            let secim = SecimIstegi {
                hesap: Some(profil.into()),
                ..secim
            };
            eklenti_denemesi(&st, ad, &gonderilecek_istem, &req, &secim).await
        } else if !akilli
            && !sabit_profil
                .as_deref()
                .is_some_and(|p| havuzda_var(&st, ad, p))
            && st.eklenti_hub.sekme_var_mi(ad).await
        {
            // TAŞIYICI AYRIMI (2026-11-14 ölçümü; tazelik süzgeci 2026-11-15):
            // `sekme_var_mi` 90 sn'lik yaş süzgeci uyguluyor
            // (`SEKME_TAZELIK_ESIGI`), yani ÖLÜ kaydı canlı saymaz — eklenti
            // sessizce düşerse kayıt en geç 90 sn içinde budanır.
            // Kalan yarış: kayıt taze olsa bile tarayıcı tam bu anda kapanabilir
            // ya da sekme askıya alınabilir; o tur eklenti `null` döner ve istek
            // tek adayda 500'e kilitlenirdi. Aynı sağlayıcının HAVUZ hesabı
            // (WebDriver) hâlâ kullanılabilir olduğu için eklenti taşıyamazsa
            // havuz yedeği denenir. 429 KOTA yanıtı taşıyıcı hatası DEĞİLDİR:
            // istemciye aynen döner.
            match eklenti_denemesi(&st, ad, &gonderilecek_istem, &req, &secim).await {
                Err((yanit, true))
                    if !akilli
                        && sabit_profil.is_none()
                        && yanit.status() != StatusCode::TOO_MANY_REQUESTS =>
                {
                    println!(
                        "[{}] eklenti yolu taşıyamadı ({}), havuz yedeği denenecek",
                        ad,
                        yanit.status()
                    );
                    let Some(sonuc) = havuz_denemesi(
                        &st,
                        ad,
                        &req,
                        &istem,
                        &yonerge,
                        &gonderilecek_istem,
                        &secim,
                    )
                    .await
                    .transpose() else {
                        continue;
                    };
                    sonuc
                }
                diger => diger,
            }
        } else {
            let _izin = if akilli {
                let Some(profil) = hedef.connection_id.as_deref() else {
                    continue;
                };
                let Ok(izin) = hesap_kota_izni(&st, ad, profil).await else {
                    continue;
                };
                izin
            } else {
                None
            };
            let Some(sonuc) =
                havuz_denemesi(&st, ad, &req, &istem, &yonerge, &gonderilecek_istem, &secim)
                    .await
                    .transpose()
            else {
                continue;
            };
            sonuc
        };

        denenen += 1;
        match sonuc {
            Ok(yanit) => return yanit,
            Err((yanit, yeniden)) => {
                son_hata = Some(yanit);
                if !yeniden || denenen >= azami {
                    break;
                }
            }
        }
    }

    son_hata.unwrap_or_else(|| {
        hata(
            StatusCode::SERVICE_UNAVAILABLE,
            "kullanilabilir saglayici bulunamadi",
        )
    })
}

async fn hesap_kota_izni(
    st: &Arc<AppState>,
    saglayici: &str,
    profil: &str,
) -> Result<Option<Arc<()>>, StatusCode> {
    let tavanlar = hesap_kota_tavanlari(&st.kota_ayar);
    if tavanlar.iter().all(Option::is_none) {
        return Ok(None);
    }
    let izin = st
        .eklenti_hub
        .kota_izni_al(saglayici, profil)
        .await
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let guncel = kota_goruntusu(st, profil, saglayici, tavanlar).await;
    if kervan_havuz::kota_duyarli::kalan_yuzde(Some(&guncel)) == 0.0 {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }
    Ok(Some(izin))
}

fn hesap_kota_hatasi(kod: StatusCode) -> Response {
    let mesaj = if kod == StatusCode::TOO_MANY_REQUESTS {
        "Hesap kotası dolu"
    } else {
        "Hesapta başka bir istek sürüyor"
    };
    hata(kod, mesaj)
}

/// Eklenti sekmesi üzerinden tek deneme. Yanıt kotaysa bu model yanıtı değildir:
/// 429 döner, sağlayıcı sağlıksız işaretlenir ve yedek deneme sıradaki adaya geçer.
#[allow(
    clippy::result_large_err,
    reason = "hata yaniti istemciye aynen doner; Boxing cagri yerlerini karmasiklastirirdi"
)]
async fn eklenti_denemesi(
    st: &Arc<AppState>,
    saglayici: &str,
    gonderilecek_istem: &str,
    req: &ChatRequest,
    secim: &SecimIstegi,
) -> Result<Response, (Response, bool)> {
    println!(
        "[{}] istek Kervan Eklentisi uzerinden iletiliyor ({} karakter)",
        saglayici,
        gonderilecek_istem.len()
    );
    let t = std::time::Instant::now();
    let es = crate::eklenti::EklentiSecimi {
        menu: secim
            .menu
            .clone()
            .or_else(|| st.saglayicilar.get(saglayici).and_then(|s| s.model.clone())),
        model_kodu: secim.model_kodu.clone(),
        anahtarlar: secim.anahtarlar.clone(),
    };
    let (profil, sonuc, _izin) = if secim.hesap.is_none()
        && hesap_kota_tavanlari(&st.kota_ayar)
            .iter()
            .all(Option::is_none)
    {
        let (profil, sonuc) = st
            .eklenti_hub
            .sor_secimli_secilen(saglayici, gonderilecek_istem, Vec::new(), &es, st.timeout)
            .await
            .map_err(|e| {
                (
                    hata(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        &format!("Eklenti hatası: {e:#}"),
                    ),
                    true,
                )
            })?;
        (profil, sonuc, None)
    } else {
        let (profil, izin) = if let Some(profil) = secim.hesap.as_deref() {
            let profil = crate::eklenti::profil_trim(profil).to_owned();
            // Auto izni aday döngüsünde alır. Açık seçim aynı izni kullanır.
            let izin = if secim.kesin {
                None
            } else {
                hesap_kota_izni(st, saglayici, &profil)
                    .await
                    .map_err(|kod| (hesap_kota_hatasi(kod), false))?
            };
            (profil, izin)
        } else {
            let adaylar = st.eklenti_hub.profil_adaylari(saglayici).await;
            if adaylar.is_empty() {
                return Err((
                    hata(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Bağlı eklenti sekmesi bulunamadı",
                    ),
                    true,
                ));
            }
            let mut secilen = None;
            let mut red = StatusCode::TOO_MANY_REQUESTS;
            for aday in adaylar {
                match hesap_kota_izni(st, saglayici, &aday).await {
                    Ok(izin) => {
                        secilen = Some((aday, izin));
                        break;
                    }
                    Err(kod) if kod == StatusCode::SERVICE_UNAVAILABLE => red = kod,
                    Err(_) => {}
                }
            }
            secilen.ok_or_else(|| {
                (
                    hesap_kota_hatasi(red),
                    red == StatusCode::SERVICE_UNAVAILABLE,
                )
            })?
        };
        let sonuc = st
            .eklenti_hub
            .sor_secimli_hesap(
                saglayici,
                Some(&profil),
                gonderilecek_istem,
                Vec::new(),
                &es,
                st.timeout,
            )
            .await;
        (profil, sonuc, izin)
    };
    let sonuc = match sonuc {
        Err(e) => match e.downcast::<crate::eklenti::YarimYanit>() {
            Ok(crate::eklenti::YarimYanit(yarim)) => kurtar(st, saglayici, &profil, yarim).await,
            Err(e) => Err(e),
        },
        tamam => tamam,
    };
    match sonuc {
        Ok(yanit) => {
            if kota::kota_sinyali(&yanit, &st.kota_ayar.isaretler) {
                st.router
                    .record_failure_hesap(saglayici, Some(&profil))
                    .await;
                st.defter
                    .yaz(&profil, saglayici, Sonuc::Kota, Some(kirp(&yanit)))
                    .await;
                println!("[{}] eklenti KOTA bildirdi", saglayici);
                return Err((
                    hata(
                        StatusCode::TOO_MANY_REQUESTS,
                        "saglayici kotasini bildirdi (eklenti)",
                    ),
                    true,
                ));
            }
            let latency = t.elapsed().as_millis() as u64;
            st.router
                .record_success_hesap(saglayici, Some(&profil), latency)
                .await;
            st.defter.yaz(&profil, saglayici, Sonuc::Basari, None).await;
            println!(
                "[{}] eklenti yaniti alindi ({:.1} sn)",
                saglayici,
                t.elapsed().as_secs_f32()
            );
            Ok(yanit_olustur(
                st,
                req,
                yanit,
                yanit_model_adi(&req.model, saglayici),
            ))
        }
        Err(e) => {
            st.router
                .record_failure_hesap(saglayici, Some(&profil))
                .await;
            println!("[{}] eklenti hatasi: {e:#}", saglayici);
            Err((
                hata(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &format!("Eklenti hatası: {e:#}"),
                ),
                true,
            ))
        }
    }
}

/// Havuzda (kervan.toml `[[accounts]]` → Zen profili) bu sağlayıcı için
/// tanımlı hesapların adları. Eklenti hesabı olmayan kurulumlarda tek gerçek
/// hesap kaynağı budur; hata mesajları ve panel bu listeyi gösterir.
fn havuz_hesaplari(st: &AppState, saglayici: &str) -> Vec<String> {
    st.pool
        .slots
        .iter()
        .filter(|s| s.provider.ad == saglayici)
        .map(|s| s.hesap_adi.clone())
        .collect()
}

/// Hesap adı bu sağlayıcı için havuzda TANIMLI mı?
///
/// NEDEN GEREKLİ (2026-11-17): hesap sabitleme kapıları yalnız eklenti
/// hesaplarını (`bagli_hesaplar`) tanıyordu; havuz hesapları — ücretsiz Zen
/// profilleri dahil — panelden seçilemiyordu. Kasa özelliği hesap değiştirmeyi
/// dosya düzeyinde yapıyor, seçimi ise buradan geçiyor.
fn havuzda_var(st: &AppState, saglayici: &str, hesap: &str) -> bool {
    st.pool
        .slots
        .iter()
        .any(|s| s.provider.ad == saglayici && s.hesap_adi == hesap)
}

/// Tek bir denemede site arayuzune uygulanacak secimler (model + ac/kapa).
///
/// NEDEN TEK YAPI: ikisi de ayni yerde cozulur, ayni `ask` cagrisina gider ve
/// ikisi de "uygulanamazsa acik hata" kuralina tabidir. Ayri parametreler
/// `havuz_denemesi` imzasini okunamaz hale getiriyordu.
#[derive(Debug, Default, Clone)]
struct SecimIstegi {
    model_kodu: Option<String>,
    anahtarlar: Vec<(crate::browser::Anahtar, bool)>,
    /// Panelden sabitlenen eklenti profili (hesap). `None` = en-az-kullanılan.
    hesap: Option<String>,
    /// İsteğin çözüldüğü ANDAKİ menü (ölçüm varsa ÖLÇÜLEN, yoksa yapılandırma).
    ///
    /// NEDEN TAŞINIYOR: seçim aşaması menüyü yeniden `kervan.toml`'dan okuduğu
    /// için ölçülen menüde olup yapılandırmada olmayan kodlar ("otomatik")
    /// burada "tanımsız model kodu" hatasına düşüyordu (2026-10-25 ölçüldü:
    /// `kervan/gemini/otomatik@hesap` → 500). Karar ile uygulama AYNI menüyü
    /// görmek zorunda.
    menu: Option<kervan_secim::ModelMenusu>,
    tercih: Option<String>,
    kesin: bool,
}

/// WebDriver havuzundan tek deneme. Hesap kiralanamazsa ya da model yanıtı
/// gelmezse hata yedeklenebilir sayılır (akış henüz başlamadı).
#[allow(
    clippy::result_large_err,
    reason = "hata yaniti istemciye aynen doner; Boxing cagri yerlerini karmasiklastirirdi"
)]
async fn havuz_denemesi(
    st: &Arc<AppState>,
    saglayici: &str,
    req: &ChatRequest,
    istem: &str,
    yonerge: &str,
    gonderilecek_istem: &str,
    secim: &SecimIstegi,
) -> Result<Option<Response>, (Response, bool)> {
    // Model kodu cozulurken dogrulanmisti; burada yalniz eslestirme yapilir.
    // Yine de savunma amacli: tanimsiz kod istek gonderilmeden acik hataya duser.
    let model_istegi: Option<(crate::browser::ModelMenusu, String)> =
        match secim.model_kodu.as_deref() {
            None => None,
            Some(kod) => {
                let menu = st.saglayicilar.get(saglayici).and_then(|s| s.model.clone());
                let etiket = menu
                    .as_ref()
                    .and_then(|m| m.etiket(kod))
                    .map(str::to_string);
                match (menu, etiket) {
                    (Some(m), Some(e)) => Some((m, e)),
                    _ => {
                        return Err((
                            hata(
                                StatusCode::BAD_REQUEST,
                                &format!("'{saglayici}' icin tanimsiz model kodu '{kod}'"),
                            ),
                            false,
                        ));
                    }
                }
            }
        };
    let iz = konusma_izi(&req.messages);
    let kiralama = match secim.tercih.as_deref() {
        Some(ad) if secim.kesin || secim.hesap.is_some() => {
            let izin = if secim.kesin {
                None
            } else {
                hesap_kota_izni(st, saglayici, ad)
                    .await
                    .map_err(|kod| (hesap_kota_hatasi(kod), false))?
            };
            st.pool
                .secileni_kirala(iz, saglayici, ad)
                .await
                .map(|lease| (lease, izin))
        }
        tercih => {
            st.pool
                .acquire_for_hesap_izinli(iz, saglayici, tercih, |ad| async move {
                    hesap_kota_izni(st, saglayici, &ad).await.ok()
                })
                .await
        }
    };
    let (mut lease, _izin) = match kiralama {
        Ok(l) => l,
        Err(e) if secim.kesin && e.is::<kervan_havuz::pool::HesapHazirDegil>() => return Ok(None),
        Err(e) => {
            return Err((
                hata(StatusCode::SERVICE_UNAVAILABLE, &format!("{e:#}")),
                true,
            ));
        }
    };
    // Dizi bossa gecmisi TOHUMLA. Devam eden dizide tohumlamak gecmisi ikinci kez
    // yazmak olurdu; bos dizide tohumlamamak ise modele gecmissiz cevap verdirir.
    let gonderilecek = if lease.yeni_dizi {
        tohum_istemi(&req.messages, TOHUM_AZAMI) + yonerge
    } else {
        gonderilecek_istem.to_string()
    };
    println!(
        "[{}/{}] istek ({} karakter{})",
        saglayici,
        lease.name,
        gonderilecek.len(),
        if lease.yeni_dizi && gonderilecek.len() > istem.len() {
            ", yeni dizi — gecmis tohumlandi"
        } else {
            ""
        }
    );
    let secililer = lease.provider.selectors.clone();
    let t_wd = std::time::Instant::now();
    let model_cagrisi = model_istegi.as_ref().map(|(m, e)| (m, e.as_str()));
    let mut sonuc = ask(
        lease.client(),
        &secililer,
        &gonderilecek,
        st.timeout,
        model_cagrisi,
        &secim.anahtarlar,
    )
    .await;

    // Saglayici "limite ulastin" dediyse bu bir YANIT DEGIL. Oldugu gibi dondurmek
    // istemciye modelin cevabi diye limit mesajini vermek olurdu; ustelik kota
    // ogrenici de olayi hic gormezdi.
    let kota_carpmasi = match &sonuc {
        Ok(m) if kota::kota_sinyali(m, &st.kota_ayar.isaretler) => Some(m.clone()),
        _ => None,
    };
    if let Some(m) = &kota_carpmasi {
        sonuc = Err(anyhow::anyhow!("saglayici kota bildirdi: {m}"));
    }
    if let Err(e) = &sonuc {
        println!("[{}] HATA: {e:#}", lease.name);
        // INSAN KAPISI: dogrulama katmani cikmissa pencere one getirildi ve insan
        // cozecek. Oturumu insanin eline birakiyoruz ki bosta supurucu 15 dakika
        // sonra pencereyi kapatmasin — cozum yarida kalirdi.
        if format!("{e:#}").contains(crate::browser::INSAN_KAPISI) {
            lease.insan_eline_birak();
            println!(
                "[{}] oturum insanin elinde: dogrulamayi coz, sonra istegi tekrarla.",
                lease.name
            );
        }
    }

    // Sonucu havuza bildir: basari sayaci sifirlar, hata ustel geri cekilme uygular
    // ve dogrulama duvariysa hesabi insan kapisinda duraklatir.
    match (&kota_carpmasi, &sonuc) {
        (Some(metin), _) => {
            st.router
                .record_failure_hesap(&lease.provider.ad, Some(&lease.name))
                .await;
            st.defter
                .yaz(
                    &lease.name,
                    &lease.provider.ad,
                    Sonuc::Kota,
                    Some(kirp(metin)),
                )
                .await;
            // Pencere ogrenildiyse onu, ogrenilmediyse muhafazakar varsayilani bekle.
            let ozet = st.defter.ozet(&lease.name, &lease.provider.ad).await;
            // Ogrenilmis pencere varsa onu bekle; yoksa muhafazakar varsayilan.
            // `max(1)`: ogrenilen pencere sifir dakika cikarsa beklemeden yeniden
            // denemek limite carpip durmak olurdu.
            let dk = ozet
                .tahmin
                .pencere_dk
                .map(|d| d.max(1))
                .unwrap_or(st.kota_ayar.bilinmeyen_pencere_dk);
            println!("[{}] KOTA doldu, {dk} dk bekletiliyor", lease.name);
            st.pool
                .kota_doldu(lease.index, Duration::from_secs(dk * 60))
                .await;
        }
        (None, Ok(_)) => {
            let latency = t_wd.elapsed().as_millis() as u64;
            st.router
                .record_success_hesap(&lease.provider.ad, Some(&lease.name), latency)
                .await;
            st.defter
                .yaz(&lease.name, &lease.provider.ad, Sonuc::Basari, None)
                .await;
            st.pool.basarili(lease.index).await;
        }
        (None, Err(e)) => {
            st.router
                .record_failure_hesap(&lease.provider.ad, Some(&lease.name))
                .await;
            st.defter
                .yaz(&lease.name, &lease.provider.ad, Sonuc::Hata, None)
                .await;
            st.pool.basarisiz(lease.index, &format!("{e:#}")).await;
        }
    }

    let model_adi = if req.model.is_empty() {
        model_kimligi(saglayici)
    } else {
        req.model.clone()
    };

    match sonuc {
        Ok(metin) => Ok(Some(yanit_olustur(st, req, metin, model_adi))),
        // Ham neden zinciri ({e:#}) istemciye gider. Hatayi maskelemek, OmniRoute'un
        // gemini-web'de yaptigi ve teshisi imkansizlastiran seydi.
        Err(e) => Err((hata(StatusCode::BAD_GATEWAY, &format!("{e:#}")), true)),
    }
}

/// Eklenti zaman aşımında kesilen yanıtı bir kez devam istemiyle sürdürür ve diker.
/// Devam da gelmezse yarım metni yanıt diye vermek yerine hata döner.
async fn kurtar(st: &AppState, saglayici: &str, profil: &str, yarim: String) -> Result<String> {
    use kervan_akis::stream_recovery::DikisBirlestirici as Dikis;
    println!(
        "[{saglayici}] yanit yarida kesildi ({} karakter), devam isteniyor",
        yarim.len()
    );
    let devam = st
        .eklenti_hub
        .sor_ekli_hesap(
            saglayici,
            Some(profil),
            &Dikis::devam_istemi_olustur(&yarim),
            Vec::new(),
            st.timeout,
        )
        .await
        .map_err(|e| anyhow::anyhow!("yanit yarida kesildi, devami da alinamadi: {e:#}"))?;
    st.sayaclar
        .kurtarilan_yanit
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok(Dikis::dikis_ekle(&yarim, &devam))
}

/// Yanıtta gösterilecek model adı: istemcinin İSTEDİĞİ kimlik.
///
/// NEDEN: `kervan/gemini/otomatik@hesap` istendiğinde yanıt `kervan/gemini`
/// diyordu; istemci hangi hesabın/modeline cevap verdiğini göremiyordu
/// (2026-10-25 ölçüldü). Kimlik istemciden geldiyse aynen yankılanır; istemci
/// model belirtmediyse (`auto`/boş) sağlayıcı kimliği yazılır.
fn yanit_model_adi(istenen: &str, saglayici: &str) -> String {
    let t = crate::eklenti::profil_trim(istenen);
    if t.is_empty() || t == "auto" {
        model_kimligi(saglayici)
    } else {
        t.to_string()
    }
}

/// Başarılı yanıtı istemcinin istediği biçimde (akış ya da tek parça) kurar; araç
/// tanımı geldiyse yanıttaki çağrıları `tool_calls`'a çevirir.
fn yanit_olustur(st: &AppState, req: &ChatRequest, metin: String, model: String) -> Response {
    let (icerik, cagrilar) = arac_cagrilarini_ayikla(&req.tools, metin);
    st.sayaclar
        .arac_cagrisi
        .fetch_add(cagrilar.len() as u64, std::sync::atomic::Ordering::Relaxed);
    let bitis = if cagrilar.is_empty() {
        "stop"
    } else {
        "tool_calls"
    };
    if req.stream {
        return sse_yanit(&icerik, &cagrilar, bitis, &model);
    }
    Json(ChatResponse {
        id: format!("chatcmpl-kervan-{}", simdi()),
        object: "chat.completion",
        created: simdi(),
        model,
        choices: vec![Choice {
            index: 0,
            message: Message {
                role: "assistant".into(),
                content: icerik,
                tool_calls: (!cagrilar.is_empty()).then_some(serde_json::Value::Array(cagrilar)),
                ..Default::default()
            },
            finish_reason: bitis,
        }],
        usage: Usage {
            prompt_tokens: 0,
            completion_tokens: 0,
            total_tokens: 0,
        },
    })
    .into_response()
}

fn arac_adlari(tools: &[serde_json::Value]) -> Vec<&str> {
    tools
        .iter()
        .filter_map(|t| t["function"]["name"].as_str())
        .collect()
}

/// Yönergeye gömülecek toplam metin bütçesi (karakter).
///
/// NEDEN VAR (2026-11-14, ölçüldü): yönerge araçların `parameters` JSON
/// şemasını olduğu gibi gömüyordu. Claude Code 14 araç tanımlıyor ve şemaları
/// tek başına 33.334 karakter tutuyordu; istem toplamı 58.486 karaktere çıkıp
/// tarayıcı sekmesinin sınırına çarpıyordu (gönderim reddediliyor ya da 90+
/// saniyede yarım yanıt geliyordu). Ad + parametre adları + kısa açıklama
/// modelin çağrı kurabilmesi için yeterli; tam şema gerekmiyor.
const ARAC_YONERGE_BUTCESI: usize = 3_000;

/// Tek araç açıklamasının yönergeye girecek en fazla karakteri.
const ARAC_ACIKLAMA_SINIRI: usize = 160;

/// Araç tanımlarını tarayıcı modelinin anlayacağı düz yönergeye çevirir.
///
/// Şema yerine imza yazar: `- Read(file_path*, offset, limit): ...`. Yıldız
/// zorunlu alanı gösterir. Açıklamanın tamamı değil ilk cümlesi girer;
/// gerekçe `ARAC_YONERGE_BUTCESI`.
pub fn arac_yonergesi(tools: &[serde_json::Value]) -> String {
    let tanimlar: Vec<&serde_json::Value> = tools
        .iter()
        .filter(|t| t["function"]["name"].as_str().is_some())
        .collect();
    if tanimlar.is_empty() {
        return String::new();
    }
    let mut y = String::from(
        "\n\n[ARAÇLAR] Bir aracı çağırman gerekirse yanıtına YALNIZCA şu biçimde bir blok koy, \
         sonucu bir sonraki mesajda alacaksın:\n```json\n{\"name\": \"ARAÇ_ADI\", \"arguments\": {}}\n```\n\
         Kullanılabilir araçlar (yıldızlı alan zorunlu):\n",
    );
    for t in tanimlar {
        let f = &t["function"];
        let Some(ad) = f["name"].as_str() else {
            continue;
        };
        let imza = arac_imzasi(f);
        let aciklama = arac_ozeti(f["description"].as_str().unwrap_or(""));
        y.push_str(&format!("- {ad}{imza}"));
        if !aciklama.is_empty() {
            y.push_str(&format!(": {aciklama}"));
        }
        y.push('\n');
    }
    if y.chars().count() > ARAC_YONERGE_BUTCESI {
        // Bütçe aşılırsa AÇIKLAMALAR düşer, araç adları ve imzalar kalır:
        // çağrı kurabilmek için gereken bilgi imzadadır, açıklama değil.
        let mut kisa = String::new();
        for t in tools {
            let f = &t["function"];
            if let Some(ad) = f["name"].as_str() {
                kisa.push_str(&format!("- {ad}{}\n", arac_imzasi(f)));
            }
        }
        println!(
            "yönerge      : {} karakter, bütçe {ARAC_YONERGE_BUTCESI} — açıklamalar düşürüldü",
            y.chars().count()
        );
        return format!(
            "\n\n[ARAÇLAR] Bir aracı çağırman gerekirse yanıtına YALNIZCA şu biçimde bir blok koy:\n\
             ```json\n{{\"name\": \"ARAÇ_ADI\", \"arguments\": {{}}}}\n```\n\
             Kullanılabilir araçlar (yıldızlı alan zorunlu):\n{kisa}"
        );
    }
    y
}

/// `(zorunlu1*, zorunlu2*, istege_bagli)` biçiminde parametre imzası.
fn arac_imzasi(f: &serde_json::Value) -> String {
    let Some(ozellikler) = f["parameters"]["properties"].as_object() else {
        return String::new();
    };
    if ozellikler.is_empty() {
        return String::new();
    }
    let zorunlu: Vec<&str> = f["parameters"]["required"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    let alanlar: Vec<String> = ozellikler
        .keys()
        .map(|ad| {
            if zorunlu.contains(&ad.as_str()) {
                format!("{ad}*")
            } else {
                ad.clone()
            }
        })
        .collect();
    format!("({})", alanlar.join(", "))
}

/// Açıklamanın ilk cümlesini, sınırı aşmadan döndürür.
fn arac_ozeti(aciklama: &str) -> String {
    let duz: String = aciklama.split_whitespace().collect::<Vec<_>>().join(" ");
    let ilk = duz
        .find(". ")
        .map(|i| &duz[..=i])
        .unwrap_or(duz.as_str())
        .trim();
    if ilk.chars().count() <= ARAC_ACIKLAMA_SINIRI {
        return ilk.to_string();
    }
    let kesik: String = ilk.chars().take(ARAC_ACIKLAMA_SINIRI).collect();
    format!("{}…", kesik.trim_end())
}

/// Yanıttaki ```json çağrılarından YALNIZ istemcinin tanımladığı araçları `tool_calls`
/// biçimine çevirir. Eşleşme yoksa metin olduğu gibi kalır.
pub fn arac_cagrilarini_ayikla(
    tools: &[serde_json::Value],
    metin: String,
) -> (String, Vec<serde_json::Value>) {
    use kervan_akis::translator::{AracCagrisi, AracCagrisiAyiklayici};
    let adlar = arac_adlari(tools);
    if adlar.is_empty() {
        return (metin, Vec::new());
    }
    let sonuc = AracCagrisiAyiklayici::ayikla(&metin);
    let mut cagrilar: Vec<_> = sonuc
        .cagrilar
        .into_iter()
        .filter_map(|c| match c {
            AracCagrisi::GenelFonksiyon {
                ad,
                parametreler_json,
            } if adlar.contains(&ad.as_str()) => Some(serde_json::json!({
                "id": format!("call_{:08x}", rand::random::<u32>()),
                "type": "function",
                "function": { "name": ad, "arguments": parametreler_json },
            })),
            _ => None,
        })
        .collect();
    let mut temiz = sonuc.temiz_metin;

    // NEDEN VAR (2026-11-14): tarayıcı modeli yönergeyi çitle değil, çıplak JSON
    // nesnesiyle uyguluyor (`{"name":"Read","arguments":{...}}`). Yalnız çitli
    // biçimi arayan ayıklayıcı bunu kaçırınca Claude Code aracı hiç çalıştırmadı.
    // Adlar istemcinin tanımladığı listeden geldiği için yanlış pozitif riski düşük.
    if cagrilar.is_empty()
        && let Some((govde, kalan)) = ciplak_cagri_ayikla(&temiz, &adlar)
    {
        cagrilar.push(govde);
        temiz = kalan;
    }

    if cagrilar.is_empty() {
        (metin, cagrilar)
    } else {
        (temiz.trim().to_string(), cagrilar)
    }
}

/// Metnin içinde çitsiz bir `{"name": ..., "arguments": ...}` nesnesi arar.
///
/// Yalnız istemcinin tanımladığı adlara uyan nesne kabul edilir; ilk eşleşme
/// metinden çıkarılır ve (tool_call, kalan_metin) döner.
fn ciplak_cagri_ayikla(metin: &str, adlar: &[&str]) -> Option<(serde_json::Value, String)> {
    let bas = metin.find('{')?;
    let bayt = metin.as_bytes();
    let mut derinlik = 0i32;
    let mut icerde_dize = false;
    let mut kacis = false;
    let mut son: Option<usize> = None;
    for (i, &b) in bayt.iter().enumerate().skip(bas) {
        if icerde_dize {
            if kacis {
                kacis = false;
            } else if b == b'\\' {
                kacis = true;
            } else if b == b'"' {
                icerde_dize = false;
            }
            continue;
        }
        match b {
            b'"' => icerde_dize = true,
            b'{' => derinlik += 1,
            b'}' => {
                derinlik -= 1;
                if derinlik == 0 {
                    son = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let son = son?;
    let ham = &metin[bas..=son];
    let deger: serde_json::Value = serde_json::from_str(ham).ok()?;
    // `{"name": "...", "arguments": {...}}` ya da `{"type":"function","function":{...}}`
    let (ad, arguman) = match (
        deger.get("name").and_then(|v| v.as_str()),
        deger.get("arguments"),
    ) {
        (Some(ad), Some(arg)) => (ad, arg.clone()),
        _ => {
            let f = deger.get("function")?;
            let ad = f.get("name")?.as_str()?;
            (ad, f.get("arguments")?.clone())
        }
    };
    if !adlar.contains(&ad) {
        return None;
    }
    let arguman = match arguman {
        serde_json::Value::String(s) => s,
        digeri => digeri.to_string(),
    };
    let kalan = format!("{}{}", &metin[..bas], &metin[son + 1..]);
    Some((
        serde_json::json!({
            "id": format!("call_{:08x}", rand::random::<u32>()),
            "type": "function",
            "function": { "name": ad, "arguments": arguman },
        }),
        kalan,
    ))
}

/// Kota mesajindan deftere yazilacak kisa kesit. Amac gercek ifadeyi ogrenmek,
/// sohbet biriktirmek degil.
fn kirp(m: &str) -> String {
    m.chars().take(200).collect()
}

/// OpenAI uyumlu SSE akisi.
///
/// ponytail: tarayici bize metni parca parca degil, tamamlandiginda veriyor
/// (bitisi kararlilikla algiliyoruz), o yuzden tek parca + [DONE] gonderiyoruz.
/// Protokol acisindan gecerli; istemci akis bekledigi icin bu sart.
/// Yukseltme yolu: `ask` icindeki yoklama dongusu zaten metnin BUYUDUGUNU goruyor —
/// oradan bir kanal acilirsa gercek artimli akis neredeyse bedava gelir. Ihtiyac
/// olunca yap; su an tek parca yeterli ve yanlis degil.
fn sse_yanit(metin: &str, cagrilar: &[serde_json::Value], neden: &str, model: &str) -> Response {
    let id = format!("chatcmpl-kervan-{}", simdi());
    let olustu = simdi();
    let mut delta = serde_json::json!({ "role": "assistant", "content": metin });
    if !cagrilar.is_empty() {
        // Akışta her çağrı sırasını `index` ile taşır.
        let sirali: Vec<_> = cagrilar
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let mut c = c.clone();
                c["index"] = i.into();
                c
            })
            .collect();
        delta["tool_calls"] = sirali.into();
    }
    let parca = serde_json::json!({
        "id": id, "object": "chat.completion.chunk", "created": olustu, "model": model,
        "choices": [{ "index": 0, "delta": delta }]
    });
    let bitis = serde_json::json!({
        "id": id, "object": "chat.completion.chunk", "created": olustu, "model": model,
        "choices": [{ "index": 0, "delta": {}, "finish_reason": neden }]
    });
    let govde = format!("data: {parca}\n\ndata: {bitis}\n\ndata: [DONE]\n\n");
    (
        StatusCode::OK,
        [
            ("content-type", "text/event-stream"),
            ("cache-control", "no-cache"),
        ],
        govde,
    )
        .into_response()
}
