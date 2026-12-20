**🌍 [Türkçe](README.md) | [English](README.en.md) | [العربية](README.ar.md) | [日本語](README.ja.md)**

# Kervan

[![CodSpeed](https://img.shields.io/endpoint?url=https://codspeed.io/badge.json)](https://app.codspeed.io/Ercaner1988/kervan?utm_source=badge)

Web üzerinden yapay zekâ kullanımını istediğiniz arayüzlere yönlendirmeyi sağlayan bir geçit altyapısı. Rust, tek ikili dosya.

> Çok yoldan yük taşıyan, hangi yolun ne kadar kaldırdığını bilen.

---

## 📦 Gereksinimler

| Gereksinim | Sürüm / Not |
|---|---|
| Rust | 1.88+ — `edition = "2024"` ve let-chains kullanılıyor; daha eski araç zincirleri derleyemez |
| Firefox | Zen veya standart Firefox |
| geckodriver | Sunucu açılışta arar: `KERVAN_GECKODRIVER` ortam değişkeni ya da `%LOCALAPPDATA%\kervan\bin\geckodriver.exe` (eklenti köprüsünü tek başına kullananlar dâhil) |
| İşletim sistemi | Windows, Linux, macOS |

## 🛠 İşlev ve Özellikler

API anahtarı olmayan AI hesaplarını (Gemini, Claude, Perplexity web arayüzleri) OpenAI uyumlu tek bir uca dönüştürür. Çerez kopyalamak yerine **gerçek tarayıcı** sürer: bir kez giriş yaparsın, oturum profil dizininde kalır.

Var olan çözümlerden farkı dört noktada:

- **Hesap başına gerçek yalıtım** — her hesap kendi tarayıcı profilinde. Gizli pencere yetmez: aynı tarayıcı örneğindeki tüm gizli pencereler tek profili paylaşır.
- **Kalıcı oturum** — çerez yapıştırma yok, çerez döndüğünde yenileme yok.
- **Tek yerden yönlendirme** — tarayıcı sekmeleri, oturum havuzu ve anahtarlı `[rest.*]` hedefleri aynı kararda yarışır; `model: "auto"` bunların arasından seçer, aday düşerse sıradakine geçer (bkz. Yönlendirme).
- **İnsan kapısı** — doğrulama duvarına çarpıldığında sessizce düşmez; hesabı duraklatır, pencereyi öne getirir, sen çözersin. Bot tespitini yenmeye çalışmaz.

## ⚙ Kurulum

### Kurulum Adımları

1. Depoyu klonlayın:

```bash
git clone https://github.com/Ercaner1988/kervan.git
cd kervan
```

2. Derleyin:

```bash
cargo build --release
```

3. Yapılandırma dosyasını oluşturun:

```bash
cp kervan.toml.example kervan.toml
```

4. Hesaplarınızı `kervan.toml`'da tanımlayın.

### Kullanım

```bash
./target/release/kervan --serve
```

Sunucu `127.0.0.1:20129` üzerinde çalışır. OpenAI uyumlu uç:

```bash
curl http://127.0.0.1:20129/v1/chat/completions \
  -H "Content-Type: application/json" \
  -d '{"model": "gemini", "messages": [{"role": "user", "content": "Merhaba"}]}'
```

Anthropic uyumlu uç: `POST /v1/messages` — gövde OpenAI biçimine çevrilir, yanıt
Anthropic `messages` yanıtı olarak döner. Yalnız **metin** blokları çevrilir;
`tools`/`tool_use`/`tool_result`, görsel ve `thinking` blokları geçmez. İstemcinin
gönderdiği `model` adı hedef seçmez; hedef `model: "auto"` gibi yönlendirmeyle belirlenir.

Çalıştırma kipleri:

| Kip | Ne yapar |
|---|---|
| `--serve` | Sunucuyu başlatır (uç + eklenti köprüsü). `--port <n>` ile port değişir. |
| `--giris <hesap>` | Hesabın tarayıcı penceresini açar; bir kez elle giriş yapılır. |
| `--tara` | Tanımlı hesapların oturum durumunu yeniden tarar. |
| (bayraksız) | Tek oturum kipi: profili açar ve Enter bekler — sunucu başlatmaz. |

Hesap tanımları ve tüm alanlar için `kervan.toml.example`.

### Eklenti köprüsü (WebSocket)

Tarayıcı eklentisi `eklenti/` altındadır ve Kervan'a WebDriver olmadan bağlanır:
`ws://127.0.0.1:20129/ws/eklenti` (sunucu açılışı yine de makinede geckodriver
arar — bkz. Gereksinimler). Eklenti her sekmenin oturumunu `provider:profile`
anahtarıyla bildirir; profil = Firefox'un `cookieStoreId`'si, yoksa `varsayilan`.

**İlk kurulum (bir kez):**

1. Firefox → `about:debugging#/runtime/this-firefox` → **Geçici Eklenti Yükle…**
   → `kervan/eklenti/manifest.json` seç.
2. Kervan `--serve` ile açık olmalı; sunucu kapalıyken eklenti 3 saniyede bir
   yeniden bağlanmayı dener.
3. Sağlayıcı sayfasını (örn. `gemini.google.com`) aç ve giriş yap — sekme
   köprüye otomatik kaydolur.

Geçici yükleme tarayıcı kapanınca düşer; kalıcı kullanım için imzalı bir XPI
paketi gerekir (Firefox ESR tercih ediliyorsa `xpinstall.signatures.required`
ayarıyla). Yeniden yükleme sonrası eski kayıtlar düşer, yeni bağlantı kendini
yeniden kaydeder.

**Çok hesap:** İkinci hesap, sağlayıcıyı **ikinci bir Firefox container'ında**
açmaktır (Multi-Account Containers eklentisi). Aynı container'daki ikinci sekme
ayrı hesap **değildir** — son açılan öncekinin kaydının yerine geçer; ayrı
hesap için ayrı `cookieStoreId` gerekir. Seçim hesap düzeyinde en-az-kullanılan
ilkesiyle yapılır.

Köprü artık kimlik ister:

- `Host` yalnız `127.0.0.1`, `localhost` ya da `[::1]` olabilir (DNS rebinding'e karşı).
- `Origin` yoksa (yerel istemci) ya da uzantı şemasıysa (`chrome-extension://`,
  `moz-extension://`) kabul edilir; `http(s)://` sayfalar reddedilir.
- Paylaşılan token zorunludur. Kervan açılışta yolunu basar:
  `%LOCALAPPDATA%\kervan\eklenti.token` (Linux/macOS'ta
  `~/.local/state/kervan/eklenti.token`; `HOME` da yoksa çalışma dizinindeki
  `kervan/eklenti.token`). Eklenti token'ı yalnız uzantı kaynaklı isteklere açık
  olan `GET /eklenti/token` ucundan alır ve `storage.local`'da saklar — kullanıcı
  için ek iş yok.

Eski eklenti sürümü token göndermediği için bağlanamaz; `eklenti/` klasörünü
yukarıdaki adımlarla yeniden yükleyin.

### Doğrudan REST sağlayıcıları

Tarayıcı sekmesi açmadan kendi API'sine gitmek isteyen sağlayıcı `[rest.<ad>]`
ile tanımlanır (`bicim`: `openai`, `claude`, `gemini`). Anahtar ortam
değişkeninden okunur; dosyaya yazılmaz ve `/v1/models` listesine `kervan/<ad>`
olarak girer. Ayrıntı ve ad çakışma kuralları `kervan.toml.example` içinde.

Bilinen sınırlama: istemci bağlantıyı kopardığında tarayıcı yolu üretimi
durdurulur, ama gider durumdaki bir REST çağrısı iptal edilemez (bloklayan
HTTP istemcisi); çağrı `zaman_asimi`'na kadar sürer ve sonucu çöpe gider.
Kalıcı çözüm eşzamansız istemciye geçmektir; bilinçli olarak ertelendi.

### Yönlendirme

`model: "auto"` üç kaynağı yarıştırır: bağlı eklenti sekmeleri, tarayıcı havuzu
ve `[rest.*]` hedefleri. Strateji `[yonlendirme]` ile seçilir, çalışma anında
`GET`/`POST /yonlendirme` ile okunur ve değiştirilir. 20 ad kabul edilir;
`auto` stratejisi kalan kotayı, başarı oranını ve gecikmeyi birlikte kullanır.
Dolu, duraklatılmış veya bekleyen havuz hesaplarını deneme sınırından önce eler;
uygun konuşma hesabını önce tutar. Bağlı eklenti profilleri de tek tek aday olur;
bilinen kotası dolan profil elenir ve yarım yanıtın devamı seçilen profile gider.
Aynı profil havuzda da varsa tek hesap sayılır ve havuz kuralları uygulanır.
Tavan bilinmiyorsa yarım ağırlık verir. Tavan tanımlıysa Auto, eklenti profili
başına bir denemeye izin verir ve göndermeden hemen önce kotayı yeniden okur.
Meşgul profil deneme sınırını tüketmez. `/kota`, havuz hesaplarıyla bağlı eklenti
profillerini aynı listede, tekilleştirilmiş olarak gösterir. Bu ayırma yalnız aynı
Kervan sürecindeki Auto eklenti denemeleri içindir; REST, WebDriver ve başka
istemcilerin sağlayıcı kullanımı kapsam dışıdır.
Bu strateji ile `model: "auto"` ayrı seçimlerdir. `cache-optimized`, `fusion`,
`pipeline` henüz taşınmadı. Beş ad üretimde sırayı değiştirmez (`cost-optimized`,
`context-optimized` — fiyat/bağlam tablosu boş; `priority`, `fill-first`,
`context-relay` — çekirdek sırayı dokunmaz, adaylar zaten alfabetik gelir).
Liste ve gerekçeler `kervan.toml.example`'da. Araç (`tools`) içeren isteklerde
REST adayı varsa tarayıcı adayları elenir.

## Yerel CLI ve isteğe bağlı MCP

Çalışan ağ geçidine terminalden istem gönderilebilir; bu komut tarayıcı başlatmaz:

```sh
kervan --sor-yerel "Işık nedir?" --model auto --port 20129
kervan --sor-yerel - --model kervan/gemini < istem.txt
```

`-` istemi UTF-8 standart girdiden okur. Yanıt akışsız OpenAI biçiminde JSON olarak
standart çıktıya yazılır; HTTP hataları yalnız durum kodunu bildirir. İstem en çok
256 KiB, yanıt en çok 1 MiB olabilir. Komut yalnız `127.0.0.1` ve seçilen porta bağlanır;
vekil sunucu veya HTTP yönlendirmesi kullanmaz. Ağ geçidi, seçilen model için mevcut
sağlayıcı ayarlarını kullanır. Doğrudan tarayıcıyı kullanan eski `--sor` kipi değişmedi.

Çalışan `kervan --serve` süreci için `kervan --durum` ve `kervan --modeller`
JSON döndürür. İkisi de `--port 20129` kabul eder. `--durum` yönlendiricinin
kaydettiği denemeleri ve bilinen kalan kota yüzdelerini gösterir; hesap adlarını
vermez. `--modeller` kilitli ve `@profil` içeren kayıtları göstermez. Yerel
sunucu kapalıysa bu sorgular başarısız olur, sağlayıcıya istek göndermez.

`kervan --mcp` aynı sorguları stdio üzerinden `kervan_durum` ve
`kervan_modeller` olarak sunar. `2024-11-05` istemcileri metin yanıtını almaya
devam eder; [`2025-06-18`](https://modelcontextprotocol.io/specification/2025-06-18/server/tools)
oturumlarında iki araç ayrıca çıktı şeması ve `structuredContent` döndürür.
`kervan_yerel_dosya` varsayılan olarak
kapalıdır. Yalnız güvenilen istemcide `KERVAN_MCP_DOSYA=1` ile açın;
süreç yetkileriyle dosya okuma ve yazma sağlar, klasörle sınırlı değildir.

- [Zed](https://zed.dev/docs/ai/mcp): Settings → AI → MCP Servers → Add Local Server.
  Komut `kervan`, argümanlar `["--mcp"]`. PATH dışında ikilinin tam yolunu seçin.
- [OpenCode v2](https://opencode.ai/docs/mcp-servers/): `opencode mcp add kervan -- kervan --mcp`.
- [OpenChamber paneli](eklenti-openchamber/README.md) ayrı bir kontrol uzantısıdır.
  MCP kaydı sohbet sağlayıcısı eklemez; OpenAI uyumlu taban `http://127.0.0.1:20129/v1`.

## 🗺 Durum ve Yol Haritası

| Durum | Konu |
|---|---|
| ✅ Kurulu | Çok sağlayıcı, çok hesap, hız bütçesi, insan kapısı |
| 🔬 Deneysel | Kota öğrenme (gözlemlenen kota sınırları) |
| 📅 Gelecekte | `kervan.toml` şablonları, sağlayıcı başına kota öğrenme |

### Teknik Detaylar

| | |
|---|---|
| Tarayıcı | Firefox tabanlı (Zen ya da Firefox), geckodriver ile; ya da `eklenti/` WebSocket köprüsü |
| Uç | `POST /v1/chat/completions`, `POST /v1/messages` (Anthropic uyumlu), `GET /v1/models`, `GET /health` |
| Havuz | `GET /accounts`, `POST /accounts/{i}/devam`, `POST /accounts/{i}/duraklat` |
| Yönlendirme | `GET /yonlendirme`, `POST /yonlendirme` |
| Eklenti | `GET /ws/eklenti` (token + Origin), `GET /eklenti/token`, `GET /eklenti/sekmeler` |
| Tanı | `GET /kimlikler/{k}/ekran` — açık pencerenin PNG görüntüsü (tarayıcı tarafı arızaları metinden değil görüntüden teşhis etmek için; oturum kapalıysa `409`) |
| Bağlanma | yalnız `127.0.0.1` |

Tam uç kayıt defteri: `port/uclar.toml` (`/telemetri`, `/bakiye`, `/kimlikler`,
`/kota` ve hesap görünürlük uçları dâhil).

### Sağlayıcılar

Tanımlı: `gemini`, `kimi`, `copilot`, `copilot-m365`, `perplexity`, `claude`, `deepseek`, `qwen`, `z.ai`. Her hesap `kervan.toml`'da bir ya da birkaç sağlayıcıya bağlıdır.

#### Sağlayıcı Durumu

<!-- DURUM:BASLA -->
> Bu blok araclar/kapilar/durum-uret.ts çıktısıdır; elle düzenlemeyin. Kaynak: port/durum.json

- Faz: P10 (2026-11-14T15:24:35.040Z)
- Tüm kapılar yeşil mi: hayır (10/13)
- Fazlar: yok
- Defter: planlandi 5, dogrulandi 1; route_ts 730
<!-- DURUM:BITIS -->

##### Sağlayıcı notları (elle yazılmış; kapı doğrulamaz)

| Sağlayıcı | Durum |
|---|---|
| `gemini` | ✅ Havuzda — çok hesap, ~11 sn |
| `kimi` | ✅ Havuzda — çok hesap, ~24 sn. **Adres `kimi.ai`**, `kimi.com` değil |
| `copilot` | ✅ Havuzda — kişisel Microsoft hesabı, ~12 sn |
| `copilot-m365` | ✅ Havuzda — iş/okul hesabı, ~14 sn |
| `perplexity` | ⚠️ Kararsız — bazı hesaplarda Cloudflare |
| `claude` | ❌ Cloudflare — havuzda devre dışı |
| `deepseek` | ✅ Bu hesapta çalıştı (2026-10-22; model ekseni yok, iki aç/kapa düğmesi var). Başka hesaplarda Cloudflare |
| `qwen` | ❌ Cloudflare — tüm hesaplarda |
| `z.ai` | ✅ Bu hesapta çalıştı (2026-10-22, GLM-5.3, ~14 sn). Başka hesaplarda Cloudflare görülebilir |

**Araç çağıran istemci (Claude Code, MCP) için kararlı yol:** API anahtarıyla
konuşan sağlayıcı. Tarayıcı yolu araç çağrısını *üretebiliyor* (2026-11-14
ölçümü: `/v1/messages` `stream:true` + `Read` → 13 sn, `tool_use
id=call_fe9d5685`, `stop_reason: tool_use`), ama tarayıcı tarafı dalgalı:
Cloudflare katmanı (`502 INSAN KAPISI`), modelin aracı çağırmak yerine
listelemeyi seçmesi, sekme kaydının bayatlaması. Canlı Claude Code turu
`kervan/deepseek` ile tamamlandı (2026-11-14: `notlar.txt` içeriği aynen
okundu, `exit=0`). Sınama yaparken hangi sağlayıcının denendiğini yazın —
"çalışmadı" tek başına hangi katmanın arızalandığını söylemiyor.

##### Model menüsü (yalnız ölçülmüş olanlar)

`kervan/<sağlayıcı>/<kod>` adları buradan gelir. Ölçüm tarihi 2026-10-22/23, tek hesap
(`emineyildizer92@gmail.com`). Seçim, hedef öğenin KENDİ işareti okunarak doğrulanır;
kartlarında hiçbir işaret yayınlamayan siteler için açma düğmesinin metni ikinci
tanık olarak kabul edilir (2026-10-23, AI Studio ölçümü).

| Sağlayıcı | Kodlar | Seçim işareti |
|---|---|---|
| `gemini` | `dusuk`, `orta`, `yuksek` (düşünme düzeyi) | `.selected` / `aria-label="Seçildi"` |
| `gemini` (kilitli) | `3-1-pro`, `4-argon` | menüde var, **tıklanınca seçilmiyor** (ücretli plan) |
| `kimi` | `k3`, `k2-8`, `hizli` | öğede `checked` sınıfı |
| `z.ai` | `glm-5.3-flash`, `glm-5.3`, `glm-5.2` | `data-selected="true"` |

Kilitli kod, hesabın potansiyelini gösterir ama **seçilebilir gibi sunulmaz**:
`/v1/models` ve `/kervan/secenekler` bunları `kilitli: true` + `kilit_nedeni` ile
listeler, panelde seçenek `disabled` olur, istek gelirse siteye hiç dokunulmadan
**402 Payment Required** döner:

```json
{"error":{"message":"'gemini' icin '3.1 Pro' bu hesapta secilemiyor: ücretli plan gerekiyor. Secilebilir kodlar: dusuk, orta, yuksek"}}
```

Ölçülemeyenler (kod yazılmadı; `kervan/<sağlayıcı>/<kod>` istenirse 400, hiç menü
tanımlı değilse 501 döner — sessizce varsayılana düşmez):

- `perplexity`: model menüsünün BÜTÜN üst düzey öğeleri alt menü açıyor
  (`aria-haspopup="menu"`); açılan tek alt menü "Upgrade plan" upsell'i ve seçim
  sonrası hiçbir öğede işaret yayınlanmıyor → model seçimi DOM'dan doğrulanamıyor.
- `kimi` ek ekseni: "Düşünme yoğunluğu" ayrı bir alt menü; model kodlarına dahil değil.
- `kimi` yanıt okuma: seçim doğrulandı (`K3 (Degisti)`) ama aynı koşuda yanıt 120 sn
  içinde okunamadı; okuma seçicisi ayrıca ölçülmeli.
- `gemini` web'de video/görsel/slayt araçları: kompozörde böyle bir düğme/menü öğesi
  YOK (2026-10-23 ölçümü, iki hesapta da). Menüde bağlanacak bir şey olmadığı için
  kodlanmadı. AI Studio (`aistudio.google.com`) aynı hesapla girişli ve orada
  görsel modelleri (Nano Banana) model listesinde görünüyor; ayrı sağlayıcı olarak
  ölçülmesi gerekiyor.
- AI Studio sağlayıcısı **açılmadı** (2026-10-23 ölçümü, girişli profil): istem kutusu
  (`textarea[aria-label='Enter a prompt']`), model listesi
  (`button.content-button[id^='model-carousel-row-models/']`, kartlarda seçim işareti
  yok) ve "Paid" rozetli
  modellerin seçilip oyun alanında `empty-state--gated` duvarına düştüğü ölçüldü.
  Ama `prompts/new_chat` iki farklı yerleşimle açılıyor (model kartlı sohbet /
  "Explore Google models" galerisi) ve galeri yerleşiminde model düğmesi ile
  `button.ctrl-enter-submit` **yok**; yerleşim bir kez galeriye dönünce kartlı
  varyant geri gelmedi. Kararsız seçici üzerine sağlayıcı kurulmadı.

İstem gönderme: varsayılan ENTER'dır. ENTER'i satır atlama sayan siteler için
`kervan.toml`'da `gonder = "..."` verilir; o zaman düğme tıklanır, bulunamazsa istek
**açık hatayla** düşer (sessizce ENTER'a dönülmez). Bugün yerleşik sağlayıcıların
hiçbiri bu alanı kullanmıyor; düğme yolunun uçtan uca canlı doğrulaması yapılmadı.

##### Aç/kapa özellikleri (yalnız ölçülmüş olanlar)

Model ekseninden AYRI bir eksen: tek seçimli menü değil, bağımsız düğmeler.
İstek gövdesinde `kervan.anahtarlar` olarak taşınır (`{"kod": true|false}`);
model kimliğine gömülmez.

| Sağlayıcı | Kod | Düğme (ölçülmüş) | Durum işareti |
|---|---|---|---|
| `deepseek` | `derin` | `.ds-toggle-button` (metin "DeepThink") | `aria-pressed` + `ds-toggle-button--selected` |
| `deepseek` | `arama` | `.ds-toggle-button` (metin "Search") | aynı |

Kurallar:

- Yalnız `kervan.toml`'da tanımlı kod kabul edilir; tanımsız kod **400** (tanımlıları listeler).
- Anahtar, açıkça seçilmiş tek sağlayıcıda uygulanır. `auto` + anahtar = **400**.
- Sağlayıcının hiç anahtarı yoksa = **501**.
- Uygulama: oku → durum zaten istenen ise `ZatenIstendigi` → tıkla → **yeniden oku ve doğrula**.
  Doğrulanamazsa açık hata; "uygulandı" denmez. Sayfa yenilenince site kendi varsayılanına döner.

##### Panel (OpenChamber uzantısı)

Panel, Kervan'la doğrudan değil uzantı servisi üzerinden konuşur; servis beyaz listesi:

| Uç | Ne yapar |
|---|---|
| `GET /durum` | sağlayıcı/hesap özeti |
| `GET /secenekler` | sağlayıcı başına `modeller` (kilitli bilgisiyle) + `anahtarlar` |
| `POST /dene` | seçilen model + anahtarlarla gerçek deneme; sonuç Kervan günlüğünden okunur |

Anahtarlar panelde **üç durumludur**: "değiştirme" / "açık" / "kapalı". "Değiştirme"
istek gövdesine hiç yazılmaz — alanın yokluğu "dokunma" demektir.

## ⚠️ Bilinen Sorunlar / Deneysel Kısımlar

- **Kota öğrenme:** Web sağlayıcıları kota durumunu açıklamaz. Kervan her isteğin sonucunu `%LOCALAPPDATA%\kervan\kota.jsonl`'ye yazar ve kota dolduğunda işaretler.
- **Cloudflare:** Claude, Deepseek, Qwen çoğu hesapta Cloudflare duvarına çarpar; z.ai'de bu hesapta görülmedi (2026-10-22).
- **İnsan kapısı:** Doğrulama duvarında hesabı duraklatır ve pencereyi öne getirir — otomatik çözüm yok.

## 🤝 Katkıda Bulunanlar

- [Ercan ER](https://github.com/Ercaner1988) — tasarım ve geliştirme

## 📜 Lisans

MIT — ayrıntı için [LICENSE](LICENSE).