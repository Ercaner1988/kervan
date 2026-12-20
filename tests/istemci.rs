use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};

#[test]
fn cli_ve_mcp_ayni_yerel_veriyi_kimliksiz_sunar() {
    let sunucu = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = sunucu.local_addr().unwrap().port().to_string();
    let hizmet = std::thread::spawn(move || {
        for _ in 0..6 {
            let (mut bag, _) = sunucu.accept().unwrap();
            let mut satir = String::new();
            let mut oku = BufReader::new(&bag);
            oku.read_line(&mut satir).unwrap();
            let veri = if satir.starts_with("GET /v1/models ") {
                json!({"data":[{"id":"kervan/ışık","kilitli":false},{"id":"gizli@Şule","kilitli":false},{"id":"kapalı","kilitli":true}]})
            } else {
                assert!(satir.starts_with("GET /kervan/durum "));
                json!({"strateji":"auto","toplam_istek":3,"basarili_istek":2,"ortalama_gecikme_ms":41,"havuz_yuvalari":8,"bagli_sekmeler":1,"kalan_yuzdeler":[24],"hesap":"Şule"})
            }.to_string();
            for s in oku.lines() {
                if s.unwrap().is_empty() {
                    break;
                }
            }
            write!(bag,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",veri.len(),veri).unwrap();
        }
    });
    for komut in ["durum", "modeller"] {
        let calistir = |kip: &str| {
            let mut c = Command::new(env!("CARGO_BIN_EXE_kervan"));
            c.env_remove("KERVAN_MCP_DOSYA");
            if komut == "durum" {
                c.args(["--port", &port, kip]);
            } else {
                c.args([kip, "--port", &port]);
            }
            c
        };
        let cli = calistir(&format!("--{komut}")).output().unwrap();
        assert!(cli.status.success(), "{:?}", cli);
        let veri: Value = serde_json::from_slice(&cli.stdout).unwrap();
        assert!(!veri.to_string().contains("Şule"));
        if komut == "modeller" {
            assert_eq!(veri, json!({"modeller":["kervan/ışık"]}));
        } else {
            assert_eq!(veri["kalan_yuzdeler"], json!([24]));
        }
        for surum in ["2024-11-05", "2025-06-18"] {
            let mut mcp = calistir("--mcp")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let ad = format!("kervan_{komut}");
            let mut girdi = mcp.stdin.take().unwrap();
            let cikti = mcp.stdout.take().unwrap();
            let (tx, rx) = std::sync::mpsc::channel::<Value>();
            let okur = std::thread::spawn(move || {
                for satir in BufReader::new(cikti).lines() {
                    if tx
                        .send(serde_json::from_str(&satir.unwrap()).unwrap())
                        .is_err()
                    {
                        break;
                    }
                }
            });
            let oku = |id| {
                let yanit = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
                assert_eq!(yanit["id"], id);
                yanit
            };
            writeln!(girdi, "{}", json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":surum,"capabilities":{},"clientInfo":{"name":"Işık testi","version":"1"}}})).unwrap();
            assert_eq!(oku(1)["result"]["protocolVersion"], surum);
            writeln!(
                girdi,
                "{}",
                json!({"jsonrpc":"2.0","method":"notifications/initialized"})
            )
            .unwrap();
            writeln!(
                girdi,
                "{}",
                json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})
            )
            .unwrap();
            let liste = oku(2);
            let araclar = liste["result"]["tools"].as_array().unwrap();
            let arac = araclar.iter().find(|a| a["name"] == ad).unwrap();
            if surum == "2025-06-18" {
                let sema = &arac["outputSchema"];
                assert_eq!(sema["type"], "object");
                assert_eq!(sema["additionalProperties"], false);
                let alanlar = sema["properties"].as_object().unwrap();
                let anahtarlar = veri.as_object().unwrap();
                assert_eq!(alanlar.len(), anahtarlar.len());
                assert!(anahtarlar.keys().all(|k| alanlar.contains_key(k)));
                let gerekli = sema["required"].as_array().unwrap();
                assert_eq!(gerekli.len(), anahtarlar.len());
                assert!(anahtarlar.keys().all(|k| gerekli.contains(&json!(k))));
                if komut == "durum" {
                    assert_eq!(
                        alanlar["ortalama_gecikme_ms"]["type"],
                        json!(["integer", "null"])
                    );
                    assert_eq!(
                        alanlar["kalan_yuzdeler"]["items"],
                        json!({"type":"number", "minimum":0, "maximum":100})
                    );
                } else {
                    assert_eq!(alanlar["modeller"]["items"]["type"], "string");
                }
            } else {
                assert!(arac.get("outputSchema").is_none());
            }
            assert!(!araclar.iter().any(|a| a["name"] == "kervan_yerel_dosya"));
            writeln!(
                girdi,
                "{}",
                json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":ad}})
            )
            .unwrap();
            let yanit = oku(3);
            let sonuc = &yanit["result"];
            assert_eq!(sonuc["content"][0]["text"], veri.to_string());
            if surum == "2025-06-18" {
                assert_eq!(sonuc["structuredContent"], veri);
            } else {
                assert!(sonuc.get("structuredContent").is_none());
            }
            drop(girdi);
            assert!(mcp.wait().unwrap().success());
            okur.join().unwrap();
            assert!(matches!(
                rx.try_recv(),
                Err(std::sync::mpsc::TryRecvError::Disconnected)
            ));
        }
    }
    hizmet.join().unwrap();
    let hata = Command::new(env!("CARGO_BIN_EXE_kervan"))
        .args(["--durum", "--port", &port])
        .output()
        .unwrap();
    assert!(!hata.status.success());
    assert!(hata.stdout.is_empty());
}

#[test]
fn yerel_soru_calismakta_olan_ag_gecidine_gider() {
    let (port, hizmet) = sohbet_yaniti(
        "200 OK",
        json!({"choices":[{"message":{"content":"Şule yanıtı"}}]}),
    );
    let sonuc = Command::new(env!("CARGO_BIN_EXE_kervan"))
        .args([
            "--port",
            &port,
            "--sor-yerel",
            "Işık?",
            "--model",
            "kervan/gemini/ışık",
        ])
        .output()
        .unwrap();
    assert!(
        sonuc.status.success(),
        "{}",
        String::from_utf8_lossy(&sonuc.stderr)
    );
    let yanit: Value = serde_json::from_slice(&sonuc.stdout).unwrap();
    assert_eq!(yanit["choices"][0]["message"]["content"], "Şule yanıtı");
    let istek = hizmet.join().unwrap();
    assert_eq!(istek["model"], "kervan/gemini/ışık");
    assert_eq!(
        istek["messages"],
        json!([{"role":"user","content":"Işık?"}])
    );
    assert_eq!(istek["stream"], false);
}

#[test]
fn yerel_soru_stdin_uzerinden_cok_satirli_istem_alir() {
    let (port, hizmet) = sohbet_yaniti(
        "200 OK",
        json!({"choices":[{"message":{"content":"İpek"}}]}),
    );
    let mut komut = Command::new(env!("CARGO_BIN_EXE_kervan"))
        .args([
            "--model",
            "kervan/gemini",
            "--sor-yerel",
            "-",
            "--port",
            &port,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let istem = "Işık\nŞule\n";
    komut
        .stdin
        .take()
        .unwrap()
        .write_all(istem.as_bytes())
        .unwrap();
    assert!(komut.wait_with_output().unwrap().status.success());
    let istek = hizmet.join().unwrap();
    assert_eq!(istek["model"], "kervan/gemini");
    assert_eq!(istek["messages"][0]["content"], istem);
}

#[test]
fn yerel_soru_http_hatasinda_govdeyi_yaymaz() {
    let (port, hizmet) = sohbet_yaniti(
        "503 Service Unavailable",
        json!({"error":{"message":"Şule iç notu"}}),
    );
    let sonuc = Command::new(env!("CARGO_BIN_EXE_kervan"))
        .args(["--sor-yerel", "Işık?", "--port", &port])
        .output()
        .unwrap();
    assert!(!sonuc.status.success());
    assert!(sonuc.stdout.is_empty());
    let hata = String::from_utf8_lossy(&sonuc.stderr);
    assert!(hata.contains("HTTP 503"));
    assert!(!hata.contains("Şule"));
    assert_eq!(hizmet.join().unwrap()["model"], "auto");
}

fn sohbet_yaniti(kod: &'static str, veri: Value) -> (String, std::thread::JoinHandle<Value>) {
    use std::time::{Duration, Instant};
    let sunucu = TcpListener::bind("127.0.0.1:0").unwrap();
    sunucu.set_nonblocking(true).unwrap();
    let port = sunucu.local_addr().unwrap().port().to_string();
    let gorev = std::thread::spawn(move || {
        let son = Instant::now() + Duration::from_secs(5);
        let mut bag = loop {
            match sunucu.accept() {
                Ok((bag, _)) => break bag,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < son => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(e) => panic!("Yerel POST alınmadı: {e}"),
            }
        };
        bag.set_nonblocking(false).unwrap();
        bag.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut oku = BufReader::new(&bag);
        let mut satir = String::new();
        oku.read_line(&mut satir).unwrap();
        assert!(satir.starts_with("POST /v1/chat/completions "));
        let mut uzunluk = None;
        loop {
            satir.clear();
            assert_ne!(oku.read_line(&mut satir).unwrap(), 0);
            if satir == "\r\n" {
                break;
            }
            if let Some((ad, deger)) = satir.split_once(':')
                && ad.eq_ignore_ascii_case("content-length")
            {
                // HTTP başlık adı ASCII'dir.
                uzunluk = Some(deger.trim().parse::<usize>().unwrap());
            }
        }
        let mut govde = vec![0; uzunluk.unwrap()];
        oku.read_exact(&mut govde).unwrap();
        let giden = veri.to_string();
        write!(bag, "HTTP/1.1 {kod}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{giden}", giden.len()).unwrap();
        serde_json::from_slice(&govde).unwrap()
    });
    (port, gorev)
}

#[test]
fn istemci_gecersiz_portu_reddeder() {
    for port in ["0", "65536", "Şule"] {
        let sonuc = Command::new(env!("CARGO_BIN_EXE_kervan"))
            .args(["--durum", "--port", port])
            .output()
            .unwrap();
        assert!(!sonuc.status.success());
        assert!(sonuc.stdout.is_empty());
    }
}
