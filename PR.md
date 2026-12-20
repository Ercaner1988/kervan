# OmniRoute portu — P1–P10 tarihsel PR taslağı

Referans: OmniRoute `release/v3.8.52` (`dbe703a`). İlk taslağın kaynak dalı `omniroute-port`, hedefi `main` idi. Bu kayıt güncel dal, birleştirme, satır sayısı veya kapı sonucu bildirmez.

| Faz | Taslağın kapsamı | İnceleme noktası |
|---|---|---|
| P1–P3 | Deterministik kapılar, mühür ve mutasyon kuralları | `araclar/kapilar/`, `port/muhur.toml`, `port/mutantlar.toml` |
| P4–P5 | REST geçişi, dinamik nonce ve model listesi | `crates/yukari/`, `crates/sunucu/tests/p5_e2e_test.rs` |
| P6 | Claude ve Gemini çevirisi, desteklenmeyen alanlar | `port/altin/`, `crates/sunucu/tests/p6_unsupported_test.rs` |
| P7 | Devre kesici, 429 ve Retry-After, hata metinleri | `crates/sunucu/tests/p7_resilience_test.rs` |
| P8 | SSE ve araç çağrıları | `crates/sunucu/tests/p8_sse_ve_tool_test.rs` |
| P9 | Strateji ayrımları ve yönlendirme | `crates/havuz/src/router.rs`, `crates/sunucu/tests/p9_auto_rest_test.rs` |
| P10 | Referans uygulamanın envanteri ve sonraki dalgaların planı | `port/envanter.json` (Kervan’ın kaynak sayımı değildir) |

## Üç inceleme açısı

- **Bakımcı:** REST, SSE ve yönlendirme değişikliklerini ilgili faz testleriyle incele. Mühür ve mutasyon sonuçları kendi koşusuna aittir.
- **Benimseyici:** REST ve tarayıcı yollarını ayrı doğrula. Kullanılan biçimde desteklenmeyen alanlar için faz testlerindeki hata davranışına bak.
- **Dağıtımcı:** Yerel taklit servis sonuçlarını canlı sağlayıcı doğrulaması sayma. Yayımdan önce güncel kapı kayıtlarını ve hedef ortamdaki sınamaları kontrol et.

`port/durum.json` yalnız kaydedildiği koşuyu gösterir. Pano üretimi kapıları yeniden çalıştırmaz. Güncel kullanım için [README](README.md), kapsam ve kanıt ayrımı için [değerlendirme yöntemi](port/pano/DEGERLENDIRME.md).
