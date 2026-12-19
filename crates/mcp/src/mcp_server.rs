//! Model Context Protocol (MCP) Server for Kervan
//!
//! OmniRoute `mcp-server/` mimarisinden saf Rust ile uyarlanmıştır.
//!
//! Claude Desktop, Antigravity, Open-Notebook ve Cursor gibi harici yapay
//! zeka araçlarının Kervan'a birleşik bir MCP aracı olarak bağlanmasını sağlar.
//!
//! Taşıma: stdio üzerinde satır ayrımlı JSON-RPC 2.0.

use crate::compressor::{Compressor, SikistirmaSeviyesi};
use crate::task_router::{AkilliRota, GorevRotaYapilandirmasi};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};

const ESKI_SURUM: &str = "2024-11-05";
const YENI_SURUM: &str = "2025-06-18";

/// MCP JSON-RPC 2.0 İstek Modeli.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpIstek {
    pub jsonrpc: String,
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Option<Value>,
}

/// MCP JSON-RPC 2.0 Başarılı Yanıt Modeli.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpYanit {
    pub jsonrpc: String,
    pub id: Value,
    pub result: Value,
}

/// MCP JSON-RPC 2.0 Hata Modeli.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpHataYaniti {
    pub jsonrpc: String,
    pub id: Value,
    pub error: McpHataDetay,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpHataDetay {
    pub code: i32,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// MCP Araç Tanımı.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpAracTanimi {
    pub name: String,
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
}

/// MCP Sunucu Motoru.
pub struct McpSunucusu {
    port: u16,
    dosya_izni: bool,
    yapili_sonuc: AtomicBool,
    sunucu_adi: &'static str,
    sunucu_surumu: &'static str,
    akilli_rota: AkilliRota,
}

impl Default for McpSunucusu {
    fn default() -> Self {
        Self {
            port: 20129,
            dosya_izni: false,
            yapili_sonuc: AtomicBool::new(false),
            sunucu_adi: "kervan-mcp",
            sunucu_surumu: "0.1.0",
            akilli_rota: AkilliRota::yeni(GorevRotaYapilandirmasi::default()),
        }
    }
}

impl McpSunucusu {
    pub fn yeni() -> Self {
        Self::default()
    }

    pub fn dosya_izni_ver(&mut self) {
        self.dosya_izni = true;
    }

    pub fn port_ile(port: u16) -> Self {
        Self {
            port,
            ..Self::default()
        }
    }

    pub fn sorgula(&self, komut: &str) -> Result<String, &'static str> {
        self.sorgula_json(komut).map(|veri| veri.to_string())
    }

    fn sorgula_json(&self, komut: &str) -> Result<Value, &'static str> {
        let yol = match komut {
            "durum" => "/kervan/durum",
            "modeller" => "/v1/models",
            _ => return Err("Bilinmeyen sorgu"),
        };
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(std::time::Duration::from_secs(3)))
            .build()
            .into();
        let mut yanit = agent
            .get(format!("http://127.0.0.1:{}{}", self.port, yol))
            .call()
            .map_err(|_| "Yerel Kervan yanıt vermedi; --serve ve portu kontrol edin")?;
        if yanit.status() != 200 {
            return Err("Beklenmeyen HTTP durumu");
        }
        let hata = "Geçersiz Kervan yanıtı";
        let veri: Value = yanit
            .body_mut()
            .with_config()
            .limit(1048576)
            .read_json()
            .map_err(|_| hata)?;
        if komut == "modeller" {
            let liste = veri["data"].as_array().ok_or(hata)?;
            let mut modeller = Vec::new();
            for m in liste {
                let id = m["id"].as_str().ok_or(hata)?;
                if id.starts_with("kervan/")
                    && id.chars().count() <= 256
                    && !id.contains('@')
                    && !id.chars().any(|c| c.is_control() || c.is_whitespace())
                    && !m["kilitli"].as_bool().ok_or(hata)?
                {
                    modeller.push(id);
                }
            }
            return Ok(json!({"modeller": modeller}));
        }
        Self::durumu_suz(veri)
    }

    fn durumu_suz(mut veri: Value) -> Result<Value, &'static str> {
        let hata = "Geçersiz Kervan yanıtı";
        let alanlar = veri.as_object_mut().ok_or(hata)?;
        alanlar.retain(|k, v| match k.as_str() {
            "strateji" => v
                .as_str()
                .is_some_and(|s| kervan_havuz::router::RoutingStrategy::KAMUYA_ACIK.contains(&s)),
            "kalan_yuzdeler" => v.as_array().is_some_and(|a| {
                a.iter()
                    .all(|n| n.as_f64().is_some_and(|x| (0.0..=100.0).contains(&x)))
            }),
            "ortalama_gecikme_ms" => v.is_null() || v.is_u64(),
            "toplam_istek" | "basarili_istek" | "havuz_yuvalari" | "bagli_sekmeler" => v.is_u64(),
            _ => false,
        });
        if alanlar.len() != 7 {
            return Err(hata);
        }
        Ok(veri)
    }

    /// JSON-RPC 2.0 istek satırını işler ve yanıt JSON'unu üretir.
    pub fn isle_istek(&self, istek_satiri: &str) -> Option<String> {
        let trimmed = istek_satiri.trim();
        if trimmed.is_empty() {
            return None;
        }

        let istek: McpIstek = match serde_json::from_str(trimmed) {
            Ok(m) => m,
            Err(e) => {
                let hata = McpHataYaniti {
                    jsonrpc: "2.0".to_string(),
                    id: Value::Null,
                    error: McpHataDetay {
                        code: -32700,
                        message: format!("Ayrıştırma hatası (Parse error): {}", e),
                        data: None,
                    },
                };
                return serde_json::to_string(&hata).ok();
            }
        };

        // Bildirimler (id olmayan istekler) için yanıt dönülmez
        let istek_id = match istek.id {
            Some(ref id) => id.clone(),
            None => {
                // Bildirimleri sessizce kabul et (örn: notifications/initialized)
                return None;
            }
        };

        let yanit_sonucu = match istek.method.as_str() {
            "initialize" => self.isle_initialize(istek.params.as_ref()),
            "ping" => Ok(json!({})),
            "tools/list" => self.isle_tools_list(),
            "tools/call" => self.isle_tools_call(istek.params.unwrap_or(Value::Null)),
            bilinmeyen => Err(McpHataDetay {
                code: -32601,
                message: format!("Bilinmeyen metot (Method not found): {}", bilinmeyen),
                data: None,
            }),
        };

        match yanit_sonucu {
            Ok(sonuc) => {
                let basarili = McpYanit {
                    jsonrpc: "2.0".to_string(),
                    id: istek_id,
                    result: sonuc,
                };
                serde_json::to_string(&basarili).ok()
            }
            Err(hata_detay) => {
                let hata = McpHataYaniti {
                    jsonrpc: "2.0".to_string(),
                    id: istek_id,
                    error: hata_detay,
                };
                serde_json::to_string(&hata).ok()
            }
        }
    }

    fn isle_initialize(&self, params: Option<&Value>) -> Result<Value, McpHataDetay> {
        let istenen = params.and_then(|v| v["protocolVersion"].as_str());
        let yeni = istenen.is_some_and(|s| s != ESKI_SURUM);
        self.yapili_sonuc.store(yeni, Ordering::Relaxed);
        Ok(json!({
            "protocolVersion": if yeni { YENI_SURUM } else { ESKI_SURUM },
            "capabilities": {
                "tools": {
                    "listChanged": false
                }
            },
            "serverInfo": {
                "name": self.sunucu_adi,
                "version": self.sunucu_surumu
            }
        }))
    }

    fn isle_tools_list(&self) -> Result<Value, McpHataDetay> {
        let mut araclar = vec![
            McpAracTanimi {
                name: "kervan_modeller".to_string(),
                description: "Yerel katalogdaki kilitsiz ve hesaba özel olmayan model kimliklerini listeler.".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {}
                }),
            },
            McpAracTanimi {
                name: "kervan_gorev_rotala".to_string(),
                description: "Verilen istemi analiz edip en uygun sağlayıcı ve modeli otomatik önerir.".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "istem": { "type": "string", "description": "Analiz edilecek kullanıcı istemi veya görev tanımı." }
                    },
                    "required": ["istem"]
                }),
            },
            McpAracTanimi {
                name: "kervan_sikistir".to_string(),
                description: "Akademik metin ve istemleri anlam kaybı olmadan sıkıştırarak token tasarrufu sağlar.".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "metin": { "type": "string", "description": "Sıkıştırılacak metin veya bağlam." },
                        "seviye": {
                            "type": "string",
                            "enum": ["hafif", "orta", "agresif"],
                            "description": "Sıkıştırma derinliği (varsayılan: orta)."
                        }
                    },
                    "required": ["metin"]
                }),
            },
            McpAracTanimi {
                name: "kervan_yerel_dosya".to_string(),
                description: "Kervan'ın güvenli yerel dosya okuma ve yazma aracını çalıştırır.".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "eylem": { "type": "string", "enum": ["oku", "yaz", "dizin"], "description": "Yapılacak işlem." },
                        "hedef": { "type": "string", "description": "Dosya veya dizin yolu." },
                        "icerik": { "type": "string", "description": "Yazma işleminde yazılacak içerik." }
                    },
                    "required": ["eylem", "hedef"]
                }),
            },
            McpAracTanimi {
                name: "kervan_durum".to_string(),
                description: "Yerel yönlendirme, istek, gecikme, havuz ve kota özetini döndürür.".to_string(),
                input_schema: json!({
                    "type": "object",
                    "properties": {}
                }),
            },
        ];

        araclar.retain(|a| self.dosya_izni || a.name != "kervan_yerel_dosya");
        let yeni = self.yapili_sonuc.load(Ordering::Relaxed);
        let araclar: Vec<Value> = araclar
            .into_iter()
            .map(|arac| {
                let mut veri = json!(arac);
                if yeni && let Some(sema) = Self::cikti_semasi(&arac.name) {
                    veri["outputSchema"] = sema;
                }
                veri
            })
            .collect();
        Ok(json!({"tools": araclar}))
    }

    fn cikti_semasi(ad: &str) -> Option<Value> {
        let sayac = json!({"type":"integer", "minimum":0});
        let alanlar = match ad {
            "kervan_durum" => json!({
                "strateji":{"type":"string", "enum": kervan_havuz::router::RoutingStrategy::KAMUYA_ACIK},
                "toplam_istek":sayac,
                "basarili_istek":sayac,
                "ortalama_gecikme_ms":{"type":["integer","null"], "minimum":0},
                "havuz_yuvalari":sayac,
                "bagli_sekmeler":sayac,
                "kalan_yuzdeler":{"type":"array", "items":{"type":"number", "minimum":0, "maximum":100}}
            }),
            "kervan_modeller" => json!({"modeller":{"type":"array", "items":{"type":"string"}}}),
            _ => return None,
        };
        let gerekli: Vec<_> = alanlar.as_object()?.keys().collect();
        Some(
            json!({"type":"object", "properties":alanlar, "required":gerekli, "additionalProperties":false}),
        )
    }

    fn isle_tools_call(&self, params: Value) -> Result<Value, McpHataDetay> {
        let name = params
            .get("name")
            .and_then(|n| n.as_str())
            .ok_or_else(|| McpHataDetay {
                code: -32602,
                message: "Eksik araç adı (name parameter missing)".to_string(),
                data: None,
            })?;

        let args = params.get("arguments").cloned().unwrap_or(json!({}));

        let metin_sonuc = match name {
            "kervan_gorev_rotala" => {
                let istem = args.get("istem").and_then(|i| i.as_str()).unwrap_or("");
                let hedef = self.akilli_rota.cozumle("auto", "auto", istem);
                format!(
                    "Akıllı Rota Kararı:\nSağlayıcı: {}\nModel: {}\nAçıklama: {}",
                    hedef.saglayici, hedef.model, hedef.aciklama
                )
            }
            "kervan_sikistir" => {
                let metin = args.get("metin").and_then(|m| m.as_str()).unwrap_or("");
                let seviye_str = args
                    .get("seviye")
                    .and_then(|s| s.as_str())
                    .unwrap_or("orta");
                let seviye = match seviye_str {
                    "hafif" => SikistirmaSeviyesi::Hafif,
                    "agresif" => SikistirmaSeviyesi::Agresif,
                    _ => SikistirmaSeviyesi::Orta,
                };
                let comp = Compressor::new();
                let sonuc = comp.akilli_sikistir(metin, seviye);
                format!(
                    "Sıkıştırılmış Metin:\n{}\n\n[Telemetri: {} -> {} karakter, %{:.1} tasarruf, ~{} token]",
                    sonuc.metin,
                    sonuc.orijinal_uzunluk,
                    sonuc.yeni_uzunluk,
                    sonuc.tasarruf_yuzdesi,
                    sonuc.tahmini_tasarruf_token
                )
            }
            "kervan_yerel_dosya" if self.dosya_izni => {
                let eylem = args.get("eylem").and_then(|e| e.as_str()).unwrap_or("");
                let hedef = args.get("hedef").and_then(|h| h.as_str()).unwrap_or("");
                let icerik = args.get("icerik").and_then(|c| c.as_str()).unwrap_or("");

                match eylem {
                    "oku" => match std::fs::read_to_string(hedef) {
                        Ok(icerik) => icerik,
                        Err(e) => format!("Dosya okuma hatası: {}", e),
                    },
                    "yaz" => match std::fs::write(hedef, icerik) {
                        Ok(_) => format!("Başarıyla yazıldı: {} ({} bayt)", hedef, icerik.len()),
                        Err(e) => format!("Dosya yazma hatası: {}", e),
                    },
                    "dizin" => match std::fs::read_dir(hedef) {
                        Ok(entries) => {
                            let mut dosyalar = Vec::new();
                            for entry in entries.flatten() {
                                if let Ok(ad) = entry.file_name().into_string() {
                                    dosyalar.push(ad);
                                }
                            }
                            format!("Dizin Listesi ({}):\n{}", hedef, dosyalar.join("\n"))
                        }
                        Err(e) => format!("Dizin okuma hatası: {}", e),
                    },
                    _ => format!("Geçersiz eylem: {}", eylem),
                }
            }
            "kervan_modeller" | "kervan_durum" => {
                return match self.sorgula_json(name.trim_start_matches("kervan_")) {
                    Ok(veri) => {
                        let mut sonuc = json!({"content":[{"type":"text","text":veri.to_string()}],"isError":false});
                        if self.yapili_sonuc.load(Ordering::Relaxed) {
                            sonuc["structuredContent"] = veri;
                        }
                        Ok(sonuc)
                    }
                    Err(hata) => {
                        Ok(json!({"content":[{"type":"text","text":hata}],"isError":true}))
                    }
                };
            }
            bilinmeyen => {
                return Err(McpHataDetay {
                    code: -32601,
                    message: format!("Bilinmeyen araç: {}", bilinmeyen),
                    data: None,
                });
            }
        };

        Ok(json!({
            "content": [
                {
                    "type": "text",
                    "text": metin_sonuc
                }
            ],
            "isError": false
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durum_hassas_metin_ve_gecersiz_kotayi_reddeder() {
        let mut v = json!({"strateji":"Şule", "kalan_yuzdeler":[50], "toplam_istek":1, "basarili_istek":1, "ortalama_gecikme_ms":null, "havuz_yuvalari":1, "bagli_sekmeler":0});
        assert!(McpSunucusu::durumu_suz(v.clone()).is_err());
        v["strateji"] = json!("auto");
        assert!(McpSunucusu::durumu_suz(v.clone()).is_ok());
        v["kalan_yuzdeler"] = json!([101]);
        assert!(McpSunucusu::durumu_suz(v).is_err());
    }

    #[test]
    fn test_mcp_initialize() {
        let sunucu = McpSunucusu::yeni();
        let istek = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
        let yanit_str = sunucu.isle_istek(istek).expect("Yanıt üretilmeli");
        let yanit: Value = serde_json::from_str(&yanit_str).unwrap();

        assert_eq!(yanit["result"]["serverInfo"]["name"], "kervan-mcp");
        assert_eq!(yanit["result"]["protocolVersion"], "2024-11-05");
    }

    #[test]
    fn test_mcp_tools_list() {
        let sunucu = McpSunucusu::yeni();
        let istek = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
        let yanit_str = sunucu.isle_istek(istek).unwrap();
        let yanit: Value = serde_json::from_str(&yanit_str).unwrap();

        let tools = yanit["result"]["tools"].as_array().unwrap();
        assert!(!tools.iter().any(|t| t["name"] == "kervan_yerel_dosya"));
        let istek = r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"kervan_yerel_dosya","arguments":{}}}"#;
        let v: Value = serde_json::from_str(&sunucu.isle_istek(istek).unwrap()).unwrap();
        assert_eq!(v["error"]["code"], -32601);
        assert!(tools.iter().any(|t| t["name"] == "kervan_modeller"));
        assert!(tools.iter().any(|t| t["name"] == "kervan_gorev_rotala"));
        assert!(tools.iter().any(|t| t["name"] == "kervan_sikistir"));
    }

    #[test]
    fn test_mcp_tools_call_gorev_rotala() {
        let sunucu = McpSunucusu::yeni();
        let istek = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kervan_gorev_rotala","arguments":{"istem":"Bu Rust kodundaki hatayı düzelt fn main() {}"}}}"#;
        let yanit_str = sunucu.isle_istek(istek).unwrap();
        let yanit: Value = serde_json::from_str(&yanit_str).unwrap();

        let text = yanit["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Sağlayıcı: deepseek"));
    }

    #[test]
    fn test_mcp_tools_call_sikistir() {
        let sunucu = McpSunucusu::yeni();
        let istek = r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"kervan_sikistir","arguments":{"metin":"Bu çalışmada esasen ve sonuç olarak incelenmiştir.","seviye":"orta"}}}"#;
        let yanit_str = sunucu.isle_istek(istek).unwrap();
        let yanit: Value = serde_json::from_str(&yanit_str).unwrap();

        let text = yanit["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Telemetri:"));
    }

    #[test]
    fn test_mcp_gecersiz_metot() {
        let sunucu = McpSunucusu::yeni();
        let istek = r#"{"jsonrpc":"2.0","id":5,"method":"bilinmeyen/metot"}"#;
        let yanit_str = sunucu.isle_istek(istek).unwrap();
        let yanit: Value = serde_json::from_str(&yanit_str).unwrap();

        assert_eq!(yanit["error"]["code"], -32601);
    }
}
