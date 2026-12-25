use super::*;
use golem_store::SqliteStore;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{ServerName, UnixTime};
use tokio_rustls::client::TlsStream;

type Tls = TlsStream<TcpStream>;

/// Stejná kontrola jako v telefonu: platí jen certifikát s otiskem z QR kódu.
#[derive(Debug)]
struct Pinned([u8; 32]);

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if digest(&SHA256, cert).as_ref() == self.0 {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("jiný počítač".into()))
        }
    }

    fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &rustls::DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("jen TLS 1.3".into()))
    }

    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &rustls::DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        let p = rustls::crypto::aws_lc_rs::default_provider();
        rustls::crypto::verify_tls13_signature(m, c, d, &p.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::aws_lc_rs::default_provider().signature_verification_algorithms.supported_schemes()
    }
}

/// QR kód rozebraný tak, jak to dělá telefon.
struct Scanned {
    print: [u8; 32],
    code: String,
    port: u16,
}

fn scan(state: &Value) -> Scanned {
    let b = URL_SAFE_NO_PAD.decode(state["qr"]["text"].as_str().unwrap().strip_prefix(QR).unwrap()).unwrap();
    assert_eq!((b.len() - 50) % 4, 0, "adresy po čtyřech bajtech");
    Scanned { print: b[..32].try_into().unwrap(), code: URL_SAFE_NO_PAD.encode(&b[32..48]), port: u16::from_be_bytes([b[48], b[49]]) }
}

struct Key(EcdsaKeyPair);

impl Key {
    fn new() -> Self {
        let rng = SystemRandom::new();
        let k = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        Self(EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, k.as_ref()).unwrap())
    }

    fn sign(&self, nonce: &str, print: &[u8; 32], who: &str) -> String {
        STANDARD.encode(self.0.sign(&SystemRandom::new(), to_sign(nonce, &hex(print), who).as_bytes()).unwrap())
    }
}

async fn dial(print: [u8; 32], port: u16) -> anyhow::Result<(Tls, String)> {
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned(print)))
        .with_no_client_auth();
    let tcp = TcpStream::connect(("127.0.0.1", port)).await?;
    let mut s = tokio_rustls::TlsConnector::from(Arc::new(config)).connect(ServerName::try_from("golem")?, tcp).await?;
    let v = next(&mut s).await?;
    assert_eq!(v["type"], "challenge", "před ověřením nic jiného: {v}");
    Ok((s, v["nonce"].as_str().unwrap().to_string()))
}

/// Další zpráva; prázdné rámce přeskočí.
async fn next(s: &mut Tls) -> anyhow::Result<Value> {
    loop {
        let t = tokio::time::timeout(Duration::from_secs(10), read_frame(s, MAX_FRAME)).await??;
        if !t.is_empty() {
            return Ok(serde_json::from_str(&t)?);
        }
    }
}

async fn until(s: &mut Tls, kind: &str) -> Value {
    loop {
        let v = next(s).await.unwrap();
        if v["type"] == kind {
            return v;
        }
    }
}

async fn say(s: &mut Tls, v: Value) {
    write_frame(s, &v.to_string()).await.unwrap();
}

async fn pair(q: &Scanned, code: &str, key: &Key) -> (Tls, Value) {
    let (mut s, nonce) = dial(q.print, q.port).await.unwrap();
    let public = STANDARD.encode(key.0.public_key().as_ref());
    say(&mut s, json!({"type": "pair", "code": code, "name": "Pixel", "key": public, "sig": key.sign(&nonce, &q.print, code)})).await;
    let v = next(&mut s).await.unwrap();
    (s, v)
}

async fn login(q: &Scanned, device: &str, key: &Key) -> (Tls, Value) {
    let (mut s, nonce) = dial(q.print, q.port).await.unwrap();
    say(&mut s, json!({"type": "auth", "device": device, "sig": key.sign(&nonce, &q.print, device)})).await;
    let v = next(&mut s).await.unwrap();
    (s, v)
}

async fn hub(name: &str) -> (Arc<Hub>, PathBuf) {
    let dir = std::env::temp_dir().join(format!("golem-phone-{name}-{}", ulid::Ulid::new()));
    std::fs::create_dir_all(&dir).unwrap();
    crate::test_env(&dir);
    // jen tenhle počítač a volný port, ať se test neptá brány firewall
    std::fs::write(dir.join("config/local.toml"), "[phone]\nhost = \"127.0.0.1\"\nport = 0\n").unwrap();
    let store = Arc::new(SqliteStore::open(dir.join("golem.db")).await.unwrap());
    let env = golem_app::GolemEnv::load_from(dir.clone()).unwrap();
    let notifier = golem_app::notify::Notifier::for_tests(Default::default());
    (Hub::new_with_notifier(env, store, notifier), dir)
}

#[tokio::test]
async fn nobody_listens_until_it_is_turned_on() {
    let (hub, dir) = hub("off").await;
    hub.phone_start().await;
    let v = hub.phone_state().await;
    assert_eq!((&v["enabled"], &v["running"], &v["qr"]), (&json!(false), &json!(false), &Value::Null));
    assert!(!dir.join("data/phone/server.key").exists());

    let v = hub.phone_enable(true).await.unwrap();
    assert!(v["error"].is_null() && v["running"] == true, "{v}");
    let q = scan(&v);
    assert!(dial(q.print, q.port).await.is_ok());
    let v = hub.phone_enable(false).await.unwrap();
    assert_eq!((&v["running"], &v["qr"]), (&json!(false), &Value::Null));
    assert!(dial(q.print, q.port).await.is_err(), "po vypnutí je port zavřený");

    // certifikát zůstává, takže spárovaný telefon počítač pozná i po restartu
    let v = hub.phone_enable(true).await.unwrap();
    assert_eq!(scan(&v).print, q.print);
    hub.phone_stop().await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn only_a_paired_phone_gets_in() {
    let (hub, dir) = hub("pair").await;
    let q = scan(&hub.phone_enable(true).await.unwrap());
    let (mine, stranger) = (Key::new(), Key::new());

    // jiný počítač s jiným certifikátem telefon odmítne sám
    assert!(dial([7; 32], q.port).await.is_err());
    // bez spárování ani se špatným kódem se nikdo nedostane
    assert_eq!(login(&q, "0011223344556677", &stranger).await.1["reason"], "unknown_device");
    assert_eq!(pair(&q, "spatny-kod", &stranger).await.1["reason"], "bad_code");
    assert!(hub.phone_devices().is_empty());

    let (mut s, v) = pair(&q, &q.code, &mine).await;
    assert_eq!(v["type"], "welcome", "{v}");
    let id = v["device"].as_str().unwrap().to_string();
    assert_eq!(v["port"], q.port);
    assert_eq!(until(&mut s, "hello").await["running"], Value::Null);
    let v = hub.phone_state().await;
    assert_eq!((&v["devices"][0]["name"], &v["devices"][0]["online"]), (&json!("Pixel"), &json!(true)));
    assert!(v["qr"].is_null(), "kód platí jednou");
    assert_eq!(pair(&q, &q.code, &stranger).await.1["reason"], "code_expired");
    assert_eq!(hub.notifier().toasts_sent().len(), 1, "o novém telefonu se počítač dozví");
    // v souboru je jen veřejný klíč a žádný kód
    let saved = std::fs::read_to_string(dir.join("data/phone/devices.json")).unwrap();
    assert!(!saved.contains(&q.code), "{saved}");

    drop(s);
    let (mut s, v) = login(&q, &id, &mine).await;
    assert_eq!(v["type"], "welcome");
    // cizí klíč se jménem spárovaného telefonu a podpis odposlechnutý z jiného spojení neprojdou
    assert_eq!(login(&q, &id, &stranger).await.1["reason"], "bad_signature");
    let (mut again, _) = dial(q.print, q.port).await.unwrap();
    say(&mut again, json!({"type": "auth", "device": id, "sig": mine.sign("stara-vyzva", &q.print, &id)})).await;
    assert_eq!(next(&mut again).await.unwrap()["reason"], "bad_signature");

    // odebraný telefon se hned odpojí a zpátky se nedostane
    let v = hub.phone_revoke(&id).await.unwrap();
    assert_eq!(v["devices"], json!([]));
    let closed = tokio::time::timeout(Duration::from_secs(5), async { while next(&mut s).await.is_ok() {} }).await;
    assert!(closed.is_ok(), "spojení se zavřelo");
    assert_eq!(login(&q, &id, &mine).await.1["reason"], "unknown_device");
    assert!(hub.phone_revoke(&id).await.is_err());
    hub.phone_stop().await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn guessing_the_code_ends_the_pairing() {
    let (hub, dir) = hub("guess").await;
    let q = scan(&hub.phone_enable(true).await.unwrap());
    let key = Key::new();
    for _ in 0..MAX_WRONG {
        assert_eq!(pair(&q, "zkousim", &key).await.1["reason"], "bad_code");
    }
    assert_eq!(pair(&q, &q.code, &key).await.1["reason"], "code_expired");
    // nový kód zruší předchozí
    let a = scan(&hub.phone_pair(true).await.unwrap());
    let b = scan(&hub.phone_pair(true).await.unwrap());
    assert_eq!(pair(&a, &a.code, &key).await.1["reason"], "bad_code");
    assert_eq!(pair(&b, &b.code, &key).await.1["type"], "welcome");
    hub.phone_stop().await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn phone_controls_chats_but_not_the_computer() {
    let (hub, dir) = hub("use").await;
    let project = dir.join("projekt");
    std::fs::create_dir_all(&project).unwrap();
    let project = project.to_string_lossy().to_string();
    hub.open(&project, None, None).await.unwrap();
    let q = scan(&hub.phone_enable(true).await.unwrap());
    let (mut s, _) = pair(&q, &q.code, &Key::new()).await;

    say(&mut s, json!({"type": "list_projects"})).await;
    assert_eq!(until(&mut s, "projects").await["projects"].as_array().unwrap().len(), 1);
    say(&mut s, json!({"type": "open_session", "project": project})).await;
    let chat = until(&mut s, "session").await["session"].clone();
    say(&mut s, json!({"type": "set_mode", "session_id": chat["id"], "mode": "plan"})).await;
    assert_eq!(until(&mut s, "session").await["session"]["mode"], "plan");
    say(&mut s, json!({"type": "open_session", "project": std::env::temp_dir()})).await;
    assert!(until(&mut s, "error").await["message"].as_str().unwrap().contains("projekt"));

    // co se děje na počítači, vidí i telefon
    let _ = hub.out.send(ServerMsg::RunStarted { session_id: "X".into() });
    assert_eq!(until(&mut s, "run_started").await["session_id"], "X");

    for op in [
        json!({"op": "settings"}),
        json!({"op": "setting_set", "path": "phone.host", "value": "0.0.0.0"}),
        json!({"op": "cloud_connect", "provider": "anthropic", "key": "x"}),
        json!({"op": "link_connect", "app": "telegram", "token": "x"}),
        json!({"op": "phone_pair", "on": true}),
        json!({"op": "phone_revoke", "id": "x"}),
        json!({"op": "module_install", "id": "x"}),
        json!({"op": "update_install"}),
    ] {
        say(&mut s, json!({"type": "panel", "req": 1, "request": op})).await;
        let v = until(&mut s, "panel").await;
        assert!(v["result"]["error"].as_str().unwrap().contains("na počítači"), "{op}: {v}");
    }
    say(&mut s, json!({"type": "backup_now"})).await;
    until(&mut s, "error").await;
    say(&mut s, json!({"type": "sync"})).await;
    until(&mut s, "hello").await;
    hub.phone_stop().await;
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn only_private_networks() {
    for ok in ["127.0.0.1", "192.168.1.20", "10.0.0.5", "172.20.1.1", "100.101.102.103", "169.254.3.4", "::ffff:192.168.1.2", "fd7a:115c::1"] {
        assert!(is_private(ok.parse().unwrap()), "{ok}");
    }
    for no in ["8.8.8.8", "100.128.0.1", "100.63.0.1", "172.32.0.1", "::ffff:1.1.1.1", "2a00:1450::1"] {
        assert!(!is_private(no.parse().unwrap()), "{no}");
    }
}

/// Delší text by se do QR kódu v okně nevešel (qr.ts, verze 5).
#[test]
fn qr_text_fits() {
    let many: Vec<String> = (1..9).map(|n| format!("192.168.1.{n}")).chain(["pocitac.example".into()]).collect();
    let code = URL_SAFE_NO_PAD.encode([9u8; 16]);
    let t = qr_text(&[255; 32], &code, 7710, &many);
    assert!(t.len() <= 106, "{}", t.len());
    let q = scan(&json!({"qr": {"text": t}}));
    assert_eq!((q.code, q.port, q.print), (code, 7710, [255; 32]));
}

#[test]
fn long_tool_output_is_cut_for_the_phone() {
    let long = "č".repeat(TOOL_CHARS + 50);
    let mut m = ServerMsg::Session { session: json!({"messages": [{"role": "tool", "text": long}, {"role": "assistant", "text": long}]}) };
    lighter(&mut m, || "cs".into());
    let ServerMsg::Session { session } = m else { unreachable!() };
    assert_eq!(session["messages"][0]["text"].as_str().unwrap().chars().count(), TOOL_CHARS + 1);
    assert_eq!(session["messages"][1]["text"], long);

    let n = Notification::new("approval", "warn", "Čeká na schválení", "x");
    let mut m = ServerMsg::Notification { notification: n };
    lighter(&mut m, || "en".into());
    let ServerMsg::Notification { notification } = m else { unreachable!() };
    assert_eq!(notification.title, "Waiting for approval");
}
