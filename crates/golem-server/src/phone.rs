//! Aplikace v telefonu (ADR-022, docs/11 kap. 3a): vlastní šifrované spojení, párování QR kódem
//! a přístup, který jde každému telefonu zvlášť odebrat. Vypnuté, dokud ho uživatel nezapne.
//!
//! Telefon ovládá Golema, a tím i příkazy na počítači. Proto má svůj port a ne `/ws`: dokud se
//! neprokáže, dostane jen výzvu k podpisu a může poslat jedinou krátkou zprávu.
//!
//! - TLS 1.3 s vlastním certifikátem; telefon zná jeho otisk z QR kódu a nic jiného nepřijme.
//! - Telefon se prokazuje klíčem, který vznikl v jeho zabezpečeném úložišti a neopouští ho. Tady je
//!   jen veřejná část (`data/phone/devices.json`), sama k ničemu není.
//! - Spojí se jen adresy z domácí sítě a soukromé VPN; veřejné se zavřou před šifrováním, i kdyby
//!   někdo port na routeru přesměroval.
//!
//! Rámec: délka (4 bajty, od nejvyššího) a JSON. Prázdný rámec drží spojení při životě.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1, ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair, UnparsedPublicKey};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use futures::StreamExt;
use golem_app::notify::Notification;
use golem_app::settings;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, Semaphore, watch};
use tokio_rustls::TlsAcceptor;

use crate::hub::{ClientMsg, Hub, ServerMsg};
use crate::panels::PanelRequest;

/// Značka na začátku textu v QR kódu.
const QR: &str = "GOLEM1.";
const PORT: u16 = 7710;
const PAIR_FOR: Duration = Duration::from_secs(10 * 60);
/// Po tolika špatných kódech přestane platit i ten správný.
const MAX_WRONG: u8 = 5;
const HANDSHAKE: Duration = Duration::from_secs(10);
/// Kolik telefonů se smí najednou teprve prokazovat.
const MAX_KNOCKING: usize = 16;
const MAX_FIRST: usize = 4 << 10;
const MAX_FRAME: usize = 16 << 20;
/// Telefon na každý prázdný rámec odpoví; kdo tak dlouho mlčí, už tam není.
const SILENCE: Duration = Duration::from_secs(120);
const SEND: Duration = Duration::from_secs(30);
/// Do QR kódu se víc adres nevejde; ostatní telefon dostane po spárování.
const QR_ADDRESSES: usize = 4;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Device {
    id: String,
    name: String,
    /// Veřejný klíč P-256 (nekomprimovaný bod, base64).
    key: String,
    added: chrono::DateTime<chrono::Utc>,
    #[serde(default)]
    last_seen: Option<chrono::DateTime<chrono::Utc>>,
}

struct Pairing {
    code: String,
    until: Instant,
    wrong: u8,
}

struct Runner {
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
    port: u16,
}

#[derive(Default)]
pub struct Phones {
    runner: tokio::sync::Mutex<Option<Runner>>,
    error: Mutex<Option<String>>,
    pairing: Mutex<Option<Pairing>>,
    /// Připojené telefony (spojení → telefon a jak ho odpojit). Drží se i při čtení a zápisu
    /// `devices.json`, takže odebraný telefon nemůže proklouznout mezi kontrolou a připojením.
    live: Mutex<HashMap<u64, (String, Arc<Notify>)>>,
    seq: AtomicU64,
    /// Kdy se naposledy zapsalo odmítnutí do auditu (jednou za minutu stačí).
    refused: Mutex<Option<Instant>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn random<const N: usize>() -> anyhow::Result<[u8; N]> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("náhodná čísla: {e}"))?;
    Ok(b)
}

// ---------------------------------------------------------------- certifikát

/// Čím se počítač prokazuje telefonu.
struct Identity {
    cert: Vec<u8>,
    key: Vec<u8>,
}

impl Identity {
    fn fingerprint(&self) -> [u8; 32] {
        digest(&SHA256, &self.cert).as_ref().try_into().unwrap_or([0; 32])
    }
}

fn der(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let n: usize = parts.iter().map(|p| p.len()).sum();
    let mut out = vec![tag];
    match n {
        0..=127 => out.push(n as u8),
        128..=255 => out.extend([0x81, n as u8]),
        _ => out.extend([0x82, (n >> 8) as u8, n as u8]),
    }
    parts.iter().for_each(|p| out.extend_from_slice(p));
    out
}

/// Certifikát podepsaný sám sebou, bez konce platnosti. Důvěra stojí na otisku, ne na jméně a datu.
fn new_identity() -> anyhow::Result<Identity> {
    let fail = |_| anyhow::anyhow!("klíč pro telefon se nepodařilo vytvořit");
    let rng = SystemRandom::new();
    let key = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).map_err(fail)?.as_ref().to_vec();
    let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &key)
        .map_err(|e| anyhow::anyhow!("klíč pro telefon: {e}"))?;
    // ecdsa-with-SHA256; ecPublicKey, prime256v1; commonName
    let signed_by = der(0x30, &[&[0x06, 8, 0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 3, 2]]);
    let curve = der(0x30, &[&[0x06, 7, 0x2a, 0x86, 0x48, 0xce, 0x3d, 2, 1], &[0x06, 8, 0x2a, 0x86, 0x48, 0xce, 0x3d, 3, 1, 7]]);
    let name = der(0x30, &[&der(0x31, &[&der(0x30, &[&[0x06, 3, 0x55, 4, 3], &der(0x0c, &[b"Golem"])])])]);
    let valid = der(0x30, &[&der(0x17, &[b"250101000000Z"]), &der(0x18, &[b"99991231235959Z"])]);
    let mut serial = random::<16>()?;
    serial[0] = serial[0] & 0x7f | 0x40;
    let body = der(
        0x30,
        &[
            &der(0xa0, &[&der(2, &[&[2]])]),
            &der(2, &[&serial]),
            &signed_by,
            &name,
            &valid,
            &name,
            &der(0x30, &[&curve, &der(3, &[&[0], pair.public_key().as_ref()])]),
        ],
    );
    let signature = pair.sign(&rng, &body).map_err(fail)?;
    Ok(Identity { cert: der(0x30, &[&body, &signed_by, &der(3, &[&[0], signature.as_ref()])]), key })
}

fn acceptor(id: &Identity) -> anyhow::Result<TlsAcceptor> {
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(id.key.clone()));
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(id.cert.clone())], key)?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

// ---------------------------------------------------------------- adresy

/// Domácí síť, soukromá VPN (Tailscale používá 100.64.0.0/10) a tenhle počítač.
fn is_private(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v) => {
            let [a, b, ..] = v.octets();
            v.is_private() || v.is_loopback() || v.is_link_local() || (a == 100 && (64..128).contains(&b))
        }
        IpAddr::V6(v) => v.is_loopback() || v.is_unique_local() || v.is_unicast_link_local(),
    }
}

/// Adresa, ze které by počítač volal na `to`. Nic se neposílá, systém jen vybere cestu.
fn local_ip(to: &str) -> Option<Ipv4Addr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect(to).ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(v) if is_private(v.into()) && !v.is_loopback() => Some(v),
        _ => None,
    }
}

fn is_tailscale(v: Ipv4Addr) -> bool {
    v.octets()[0] == 100
}

fn computer() -> String {
    std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "Golem".into())
}

// ---------------------------------------------------------------- rámce

async fn write_frame(w: &mut (impl AsyncWrite + Unpin), text: &str) -> io::Result<()> {
    let n = u32::try_from(text.len()).map_err(io::Error::other)?;
    w.write_all(&n.to_be_bytes()).await?;
    w.write_all(text.as_bytes()).await?;
    w.flush().await
}

async fn read_frame(r: &mut (impl AsyncRead + Unpin), max: usize) -> io::Result<String> {
    let n = r.read_u32().await? as usize;
    if n > max {
        return Err(io::Error::other("rámec je moc dlouhý"));
    }
    let mut b = vec![0; n];
    r.read_exact(&mut b).await?;
    String::from_utf8(b).map_err(io::Error::other)
}

// ---------------------------------------------------------------- ověření

/// První zpráva telefonu: spárování, nebo přihlášení spárovaného.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum First {
    Pair { code: String, name: String, key: String, sig: String },
    Auth { device: String, sig: String },
}

/// Co telefon podepisuje: výzva platí jen pro tohle spojení a jen pro tenhle počítač.
fn to_sign(nonce: &str, fingerprint: &str, who: &str) -> String {
    format!("golem-phone-1\n{nonce}\n{fingerprint}\n{who}")
}

fn verified(key: &[u8], text: &str, sig: &str) -> bool {
    STANDARD
        .decode(sig)
        .is_ok_and(|s| UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, key).verify(text.as_bytes(), &s).is_ok())
}

/// Smí to telefon? Ovládání chatů ano; účty, klíče, moduly, nastavení a přidávání dalších telefonů
/// zůstávají u počítače, aby ukradený telefon nezměnil, kdo a jak se ke Golemovi dostane.
pub(crate) fn allowed(msg: &ClientMsg) -> bool {
    use PanelRequest as P;
    match msg {
        ClientMsg::ListProjects
        | ClientMsg::ListPersonas
        | ClientMsg::Monitor
        | ClientMsg::ListSessions { .. }
        | ClientMsg::OpenSession { .. }
        | ClientMsg::SendMessage { .. }
        | ClientMsg::NextChat { .. }
        | ClientMsg::SetMode { .. }
        | ClientMsg::Cancel { .. }
        | ClientMsg::Approve { .. }
        | ClientMsg::ApprovePlan { .. }
        | ClientMsg::Sync
        | ClientMsg::Image { .. } => true,
        ClientMsg::Panel { request, .. } => matches!(
            request,
            P::Models
                | P::SetModel { .. }
                | P::SetPersona { .. }
                | P::ModelUse { .. }
                | P::Processes
                | P::StopProcess { .. }
                | P::Context { .. }
                | P::Changes { .. }
                | P::Subagents { .. }
                | P::Subagent { .. }
                | P::RenameSession { .. }
                | P::ArchiveSession { .. }
                | P::BranchSession { .. }
        ),
        _ => false,
    }
}

/// Dlouhé výstupy nástrojů telefon stejně neukáže celé; po mobilních datech by zdržovaly.
const TOOL_CHARS: usize = 4000;

/// Úprava zprávy pro telefon: kratší výstupy a nadpis oznámení v jazyce Golema (na pozadí ho telefon
/// ukazuje bez stránky, která jinak překládá).
pub(crate) fn lighter(msg: &mut ServerMsg, language: impl Fn() -> String) {
    if let ServerMsg::Notification { notification } = msg
        && language() == "en"
    {
        notification.title = golem_app::notify::english(&notification.title).into();
    }
    let ServerMsg::Session { session } = msg else { return };
    for m in session["messages"].as_array_mut().into_iter().flatten().filter(|m| m["role"] == "tool") {
        if let Some((i, _)) = m["text"].as_str().and_then(|t| t.char_indices().nth(TOOL_CHARS)) {
            let short = format!("{}…", &m["text"].as_str().unwrap_or("")[..i]);
            m["text"] = json!(short);
        }
    }
}

impl Hub {
    fn phone_get(&self, key: &str) -> Option<toml::Value> {
        self.env().live().get("phone")?.get(key).cloned()
    }

    fn phone_port(&self) -> u16 {
        self.phone_get("port").and_then(|v| v.as_integer()).and_then(|p| u16::try_from(p).ok()).unwrap_or(PORT)
    }

    fn phone_dir(&self) -> PathBuf {
        self.env().data_dir().join("phone")
    }

    /// Certifikát počítače; vznikne při prvním zapnutí.
    fn phone_identity(&self) -> anyhow::Result<Identity> {
        let dir = self.phone_dir();
        // `*.key` agent podle pravidel nečte
        let (cert, key) = (dir.join("server.crt"), dir.join("server.key"));
        if let (Ok(cert), Ok(key)) = (std::fs::read(&cert), std::fs::read(&key)) {
            return Ok(Identity { cert, key });
        }
        std::fs::create_dir_all(&dir)?;
        let id = new_identity()?;
        std::fs::write(&key, &id.key)?;
        std::fs::write(&cert, &id.cert)?;
        Ok(id)
    }

    fn phone_devices(&self) -> Vec<Device> {
        std::fs::read_to_string(self.phone_dir().join("devices.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn phone_save(&self, devices: &[Device]) -> anyhow::Result<()> {
        let dir = self.phone_dir();
        std::fs::create_dir_all(&dir)?;
        let tmp = dir.join("devices.json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(devices)?)?;
        std::fs::rename(&tmp, dir.join("devices.json"))?;
        Ok(())
    }

    /// Adresy, na kterých počítač najde telefon: síť, kterou jde do internetu, Tailscale, ostatní
    /// síťové karty a ručně zadané.
    async fn phone_addresses(&self) -> Vec<String> {
        let mut out: Vec<Ipv4Addr> = [local_ip("192.0.2.1:9"), local_ip("100.100.100.100:9").filter(|v| is_tailscale(*v))]
            .into_iter()
            .flatten()
            .collect();
        if let Ok(all) = tokio::net::lookup_host((computer(), 0)).await {
            out.extend(all.filter_map(|a| match a.ip() {
                IpAddr::V4(v) if is_private(v.into()) && !v.is_loopback() && !v.is_link_local() => Some(v),
                _ => None,
            }));
        }
        let own = self.phone_get("addresses").and_then(|v| v.as_array().cloned()).unwrap_or_default();
        let own = own.iter().filter_map(|v| v.as_str().map(|s| s.trim().to_string())).filter(|s| !s.is_empty());
        let mut list: Vec<String> = own.collect();
        for a in out {
            let a = a.to_string();
            if !list.contains(&a) {
                list.push(a);
            }
        }
        list
    }

    /// Začne poslouchat podle nastavení; dosavadní spojení nejdřív ukončí. Vypnuto = nic.
    pub fn phone_start(&self) -> futures::future::BoxFuture<'_, ()> {
        Box::pin(async move {
            let mut runner = self.phones.runner.lock().await;
            self.phone_halt(runner.take()).await;
            *lock(&self.phones.error) = None;
            if self.phone_get("enabled").and_then(|v| v.as_bool()) != Some(true) {
                return;
            }
            match self.phone_listen().await {
                Ok(r) => *runner = Some(r),
                Err(e) => {
                    tracing::warn!("aplikace v telefonu: {e:#}");
                    *lock(&self.phones.error) = Some(format!("{e:#}"));
                }
            }
        })
    }

    pub async fn phone_stop(&self) {
        let r = self.phones.runner.lock().await.take();
        self.phone_halt(r).await;
    }

    async fn phone_halt(&self, r: Option<Runner>) {
        if let Some(r) = r {
            let _ = r.stop.send(true);
            let _ = r.task.await;
        }
        self.phone_kick(None);
    }

    /// Odpojí jeden telefon, nebo všechny.
    fn phone_kick(&self, device: Option<&str>) {
        for (id, kick) in lock(&self.phones.live).values() {
            if device.is_none_or(|d| d == id) {
                kick.notify_one();
            }
        }
    }

    async fn phone_listen(&self) -> anyhow::Result<Runner> {
        let host = self.phone_get("host").and_then(|v| v.as_str().map(String::from)).unwrap_or_else(|| "0.0.0.0".into());
        let port = self.phone_port();
        let id = Arc::new(self.phone_identity()?);
        let tls = acceptor(&id)?;
        // po restartu Golema může port chvíli držet ještě starý démon
        let mut tries = 0;
        let listener = loop {
            match TcpListener::bind((host.as_str(), port)).await {
                Ok(l) => break l,
                Err(_) if tries < 10 => {
                    tries += 1;
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
                Err(e) if e.kind() == io::ErrorKind::AddrInUse => bail!("port {port} používá jiný program; jiný nastavíš v Pokročilých (phone.port)"),
                Err(e) => return Err(e).with_context(|| format!("na {host}:{port} nejde poslouchat")),
            }
        };
        let port = listener.local_addr()?.port();
        tracing::info!("aplikace v telefonu: poslouchám na {host}:{port}");
        let (stop, mut stopped) = watch::channel(false);
        let hub = self.me();
        let task = tokio::spawn(async move {
            let knocking = Arc::new(Semaphore::new(MAX_KNOCKING));
            loop {
                let next = tokio::select! {
                    a = listener.accept() => a,
                    _ = async { let _ = stopped.wait_for(|s| *s).await; } => break,
                };
                let Ok((tcp, from)) = next else {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                };
                let Some(hub) = hub.upgrade() else { break };
                if !is_private(from.ip()) {
                    hub.phone_refused("public_address", from).await;
                    continue;
                }
                let Ok(permit) = knocking.clone().try_acquire_owned() else { continue };
                let (tls, id) = (tls.clone(), id.clone());
                tokio::spawn(async move {
                    if let Err(e) = hub.phone_client(tcp, from, tls, &id, permit).await {
                        tracing::debug!("telefon {from}: {e:#}");
                    }
                });
            }
        });
        Ok(Runner { stop, task, port })
    }

    async fn phone_refused(&self, why: &str, from: SocketAddr) {
        {
            let mut last = lock(&self.phones.refused);
            if last.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
                return;
            }
            *last = Some(Instant::now());
        }
        tracing::warn!("telefon z {} odmítnut: {why}", from.ip());
        self.audit("phone.refused", json!({"why": why, "from": from.ip().to_string()})).await;
    }

    async fn phone_client(
        self: Arc<Self>,
        tcp: TcpStream,
        from: SocketAddr,
        tls: TlsAcceptor,
        id: &Identity,
        permit: tokio::sync::OwnedSemaphorePermit,
    ) -> anyhow::Result<()> {
        let _ = tcp.set_nodelay(true);
        let port = tcp.local_addr()?.port();
        let print = hex(&id.fingerprint());
        let hello = async {
            let mut s = tls.accept(tcp).await?;
            let nonce = hex(&random::<32>()?);
            write_frame(&mut s, &json!({"type": "challenge", "protocol": 1, "nonce": nonce}).to_string()).await?;
            let first: First = serde_json::from_str(&read_frame(&mut s, MAX_FIRST).await?)?;
            anyhow::Ok((s, nonce, first))
        };
        let (mut s, nonce, first) = tokio::time::timeout(HANDSHAKE, hello).await??;
        let (device, conn, kick) = match self.phone_let_in(&first, &nonce, &print) {
            Ok(x) => x,
            Err(why) => {
                self.phone_refused(why, from).await;
                write_frame(&mut s, &json!({"type": "denied", "reason": why}).to_string()).await?;
                let _ = tokio::time::timeout(SEND, s.shutdown()).await;
                return Ok(());
            }
        };
        drop(permit);
        // od téhle chvíle je telefon v seznamu připojených; ven z něj musí při každém konci
        let _gone = Gone(&self.phones, conn);
        if matches!(first, First::Pair { .. }) {
            tracing::info!("aplikace v telefonu: spárován {}", device.name);
            self.audit("phone.paired", json!({"device": device.id, "name": device.name})).await;
            self.notifier().notify(Notification::new("phone.paired", "warn", "Nový telefon může ovládat Golema", device.name.clone()));
        }
        let welcome = json!({
            "type": "welcome", "device": device.id, "computer": computer(),
            "port": port, "addresses": self.phone_addresses().await,
        });
        tokio::time::timeout(SEND, write_frame(&mut s, &welcome.to_string())).await??;

        let (r, w) = tokio::io::split(s);
        let kicked = async move { kick.notified().await };
        let frames = futures::stream::unfold(r, |mut r| async move {
            let t = tokio::time::timeout(SILENCE, read_frame(&mut r, MAX_FRAME)).await.ok()?.ok()?;
            Some((t, r))
        });
        let sink = futures::sink::unfold(w, |mut w, text: String| async move {
            tokio::time::timeout(SEND, write_frame(&mut w, &text)).await.map_err(io::Error::other)??;
            Ok::<_, io::Error>(w)
        });
        crate::talk(self.clone(), Box::pin(sink), Box::pin(frames.take_until(Box::pin(kicked))), Some(device.id)).await;
        Ok(())
    }

    /// Ověří první zprávu a zapíše telefon mezi připojené; chyba = kód důvodu pro telefon.
    fn phone_let_in(&self, first: &First, nonce: &str, print: &str) -> Result<(Device, u64, Arc<Notify>), &'static str> {
        let now = chrono::Utc::now();
        let mut live = lock(&self.phones.live);
        let mut devices = self.phone_devices();
        let device = match first {
            First::Auth { device, sig } => {
                let d = devices.iter_mut().find(|d| d.id == *device).ok_or("unknown_device")?;
                let key = STANDARD.decode(&d.key).map_err(|_| "unknown_device")?;
                if !verified(&key, &to_sign(nonce, print, device), sig) {
                    return Err("bad_signature");
                }
                // zapisovat každé připojení by jen drhlo disk
                let write = d.last_seen.is_none_or(|t| (now - t).num_minutes() >= 5);
                d.last_seen = Some(now);
                let d = d.clone();
                if write && let Err(e) = self.phone_save(&devices) {
                    tracing::warn!("aplikace v telefonu: {e:#}");
                }
                d
            }
            First::Pair { code, name, key, sig } => {
                // z Androidu přichází klíč s hlavičkou (SPKI), bod je na konci
                let raw = STANDARD.decode(key).map_err(|_| "bad_key")?;
                let point = raw.len().checked_sub(65).map(|i| &raw[i..]).filter(|p| p[0] == 4).ok_or("bad_key")?;
                {
                    let mut p = lock(&self.phones.pairing);
                    let now = p.as_mut().filter(|p| p.until >= Instant::now()).ok_or("code_expired")?;
                    if !crate::token_eq(&now.code, code) {
                        now.wrong += 1;
                        if now.wrong >= MAX_WRONG {
                            *p = None;
                        }
                        return Err("bad_code");
                    }
                    if !verified(point, &to_sign(nonce, print, code), sig) {
                        return Err("bad_signature");
                    }
                    *p = None;
                }
                let name: String = name.chars().filter(|c| !c.is_control()).take(60).collect();
                let d = Device {
                    id: hex(&digest(&SHA256, point).as_ref()[..8]),
                    name: if name.trim().is_empty() { "Telefon".into() } else { name.trim().into() },
                    key: STANDARD.encode(point),
                    added: now,
                    last_seen: Some(now),
                };
                devices.retain(|x| x.id != d.id);
                devices.push(d.clone());
                self.phone_save(&devices).map_err(|e| {
                    tracing::warn!("aplikace v telefonu: {e:#}");
                    "not_saved"
                })?;
                d
            }
        };
        let (conn, kick) = (self.phones.seq.fetch_add(1, Ordering::Relaxed), Arc::new(Notify::new()));
        live.insert(conn, (device.id.clone(), kick.clone()));
        Ok((device, conn, kick))
    }

    // ------------------------------------------------------------ okno Nastavení

    pub(crate) async fn phone_state(&self) -> Value {
        let port = self.phones.runner.lock().await.as_ref().filter(|r| !r.task.is_finished()).map(|r| r.port);
        let addresses = self.phone_addresses().await;
        let code = {
            let mut p = lock(&self.phones.pairing);
            if p.as_ref().is_some_and(|p| p.until < Instant::now()) {
                *p = None;
            }
            p.as_ref().map(|p| (p.code.clone(), p.until.saturating_duration_since(Instant::now()).as_secs()))
        };
        let qr = match (&code, port) {
            (Some((code, left)), Some(port)) => self
                .phone_identity()
                .map(|id| json!({"text": qr_text(&id.fingerprint(), code, port, &addresses), "left_s": left}))
                .unwrap_or_default(),
            _ => Value::Null,
        };
        let live = lock(&self.phones.live);
        let devices: Vec<Value> = self
            .phone_devices()
            .iter()
            .map(|d| json!({"id": d.id, "name": d.name, "added": d.added, "last_seen": d.last_seen, "online": live.values().any(|(id, _)| *id == d.id)}))
            .collect();
        json!({
            "enabled": self.phone_get("enabled").and_then(|v| v.as_bool()) == Some(true),
            "running": port.is_some(),
            "error": *lock(&self.phones.error),
            "computer": computer(),
            "port": port.unwrap_or_else(|| self.phone_port()),
            "vpn": addresses.iter().any(|a| a.parse().is_ok_and(is_tailscale)),
            "addresses": addresses,
            "devices": devices,
            "qr": qr,
        })
    }

    pub(crate) async fn phone_enable(&self, on: bool) -> anyhow::Result<Value> {
        settings::set(&self.env().root, "phone.enabled", on.into())?;
        self.audit(if on { "phone.enabled" } else { "phone.disabled" }, json!({})).await;
        *lock(&self.phones.pairing) = None;
        self.phone_start().await;
        if on && self.phone_devices().is_empty() {
            return self.phone_pair(true).await;
        }
        Ok(self.phone_state().await)
    }

    /// Ukáže nový QR kód (dřívější přestane platit), nebo párování zruší.
    pub(crate) async fn phone_pair(&self, on: bool) -> anyhow::Result<Value> {
        let code = if on { Some(URL_SAFE_NO_PAD.encode(random::<16>()?)) } else { None };
        *lock(&self.phones.pairing) = code.map(|code| Pairing { code, until: Instant::now() + PAIR_FOR, wrong: 0 });
        Ok(self.phone_state().await)
    }

    /// Odebere telefonu přístup a hned ho odpojí.
    pub(crate) async fn phone_revoke(&self, id: &str) -> anyhow::Result<Value> {
        {
            let _live = lock(&self.phones.live);
            let mut devices = self.phone_devices();
            let before = devices.len();
            devices.retain(|d| d.id != id);
            if devices.len() == before {
                bail!("tenhle telefon už přístup nemá");
            }
            self.phone_save(&devices)?;
        }
        self.phone_kick(Some(id));
        self.audit("phone.revoked", json!({"device": id})).await;
        Ok(self.phone_state().await)
    }
}

/// Odhlášení telefonu ze seznamu připojených, ať spojení skončí jakkoli.
struct Gone<'a>(&'a Phones, u64);

impl Drop for Gone<'_> {
    fn drop(&mut self) {
        lock(&self.0.live).remove(&self.1);
    }
}

/// Text QR kódu: otisk certifikátu, jednorázový kód, port a adresy.
fn qr_text(print: &[u8; 32], code: &str, port: u16, addresses: &[String]) -> String {
    let mut b = print.to_vec();
    b.extend(URL_SAFE_NO_PAD.decode(code).unwrap_or_default());
    b.extend(port.to_be_bytes());
    for a in addresses.iter().filter_map(|a| a.parse::<Ipv4Addr>().ok()).take(QR_ADDRESSES) {
        b.extend(a.octets());
    }
    format!("{QR}{}", URL_SAFE_NO_PAD.encode(b))
}

#[cfg(test)]
mod tests;
