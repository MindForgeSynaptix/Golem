//! Klient pomocného programu `golem-voice` (tools/golem-voice): přepis, poslech a mluvení.
//! Program se spustí při prvním použití, po nečinnosti skončí (modely drží ~1 GB RAM) a po pádu
//! ho nahradí nový při dalším požadavku. Běží na procesoru; jen přesnější čeština ([`Czech`]) na grafické
//! kartě, když je tam místo.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Mutex, mpsc, oneshot};

use crate::MediaError;

/// Vzorkování, které čeká přepis.
pub const LISTEN_RATE: u32 = 16_000;
/// Kolik paměti karty si vezme přesnější čeština (naměřeno 906 MiB).
pub const CZECH_MIB: u64 = 950;
/// Načtení modelů z pomalého disku trvá i desítky sekund.
const START_LIMIT: Duration = Duration::from_secs(120);

/// Jeden hlas (`[voice.voices.<jméno>]`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Voice {
    #[serde(default)]
    pub about: String,
    /// Číslo mluvčího v modelu.
    pub sid: u32,
    #[serde(default = "one")]
    pub speed: f32,
}

fn one() -> f32 {
    1.0
}

/// Přesnější přepis češtiny: CzechSpeech ve `whisper-server`.
#[derive(Debug, Clone)]
pub struct Czech {
    pub exe: PathBuf,
    pub model: PathBuf,
    /// Složka llama.cpp, odkud si půjčí knihovny pro grafickou kartu.
    pub libs: PathBuf,
}

impl Czech {
    pub fn installed(&self) -> bool {
        self.exe.is_file() && self.model.is_file() && self.libs.join(CUDA).is_file()
    }
}

const CUDA: &str = if cfg!(windows) { "ggml-cuda.dll" } else { "libggml-cuda.so" };

#[derive(Debug, Clone)]
pub struct VoiceConfig {
    pub exe: PathBuf,
    /// Složka modelu přepisu.
    pub stt: PathBuf,
    pub vad: PathBuf,
    /// Složka modelu řeči (Supertonic).
    pub tts: PathBuf,
    /// Kroky generování řeči: víc = čistší a pomalejší.
    pub steps: u32,
    pub voices: BTreeMap<String, Voice>,
    pub default_voice: String,
    pub language: String,
    pub threads: u32,
    /// Ticho, po kterém je věta hotová.
    pub silence_s: f32,
    /// Po jak dlouhé nečinnosti program skončí (0 = nikdy).
    pub idle: Duration,
    /// Kam si program uloží přepis upravený pro jazyk a nápovědu jména.
    pub cache: PathBuf,
    pub czech: Option<Czech>,
}

impl VoiceConfig {
    /// Co na disku chybí (prázdné = hlas jde zapnout).
    pub fn missing(&self) -> Vec<PathBuf> {
        let mut need = vec![
            self.exe.clone(),
            self.vad.clone(),
            self.stt.join("tokens.txt"),
            self.tts.join("tts.json"),
        ];
        need.retain(|p| !p.exists());
        need
    }

    fn init(&self) -> Value {
        json!({"stt": slashes(&self.stt), "vad": slashes(&self.vad), "tts": slashes(&self.tts),
               "threads": self.threads, "silence_s": self.silence_s, "language": self.language,
               "cache": slashes(&self.cache)})
    }

    /// Přesnější čeština, jen když je stažená a na kartě je pro ni teď místo: přeplněná karta by zpomalila
    /// hlavní model víc, než přepis získá.
    async fn czech_now(&self) -> Option<Value> {
        let c = self.czech.as_ref().filter(|c| self.language == "cs" && c.installed())?;
        let free = golem_gpu::telemetry::gpus().await.iter().map(|g| g.vram_total_mib.saturating_sub(g.vram_used_mib)).max();
        (free? >= CZECH_MIB).then(|| json!({"exe": slashes(&c.exe), "model": slashes(&c.model), "libs": slashes(&c.libs)}))
    }
}

fn slashes(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

#[derive(Debug, Clone, Default)]
pub struct Say {
    pub text: String,
    /// Bez hodnoty výchozí hlas.
    pub voice: Option<String>,
    pub lang: Option<String>,
    pub speed: Option<f32>,
}

/// Zvuk PCM s16le mono.
#[derive(Debug, Clone)]
pub struct Speech {
    pub rate: u32,
    pub pcm: Vec<u8>,
    pub ms: u64,
}

impl Speech {
    pub fn seconds(&self) -> f32 {
        self.pcm.len() as f32 / 2.0 / self.rate.max(1) as f32
    }
}

/// Událost poslechu (`speech`, `partial`, `text`, `closed`).
pub type EarEvent = Value;

type Frame = (Value, Vec<u8>);

async fn write_frame(
    w: &mut (impl AsyncWrite + Unpin),
    v: &Value,
    data: &[u8],
) -> std::io::Result<()> {
    let body = v.to_string();
    let mut head = Vec::with_capacity(8 + body.len());
    head.extend_from_slice(&(body.len() as u32).to_le_bytes());
    head.extend_from_slice(&(data.len() as u32).to_le_bytes());
    head.extend_from_slice(body.as_bytes());
    w.write_all(&head).await?;
    w.write_all(data).await?;
    w.flush().await
}

async fn read_frame(r: &mut (impl AsyncRead + Unpin)) -> std::io::Result<Frame> {
    let json_len = r.read_u32_le().await? as usize;
    let data_len = r.read_u32_le().await? as usize;
    if json_len > 1 << 20 || data_len > 256 << 20 {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut body = vec![0; json_len];
    r.read_exact(&mut body).await?;
    let mut data = vec![0; data_len];
    r.read_exact(&mut data).await?;
    Ok((serde_json::from_slice(&body)?, data))
}

/// Běžící program: požadavky do fronty, odpovědi podle `id`.
struct Link {
    tx: mpsc::UnboundedSender<Frame>,
    waiting: StdMutex<HashMap<u64, oneshot::Sender<Frame>>>,
    ears: StdMutex<HashMap<u64, mpsc::UnboundedSender<EarEvent>>>,
    alive: std::sync::atomic::AtomicBool,
}

impl Link {
    fn alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    fn close(&self) {
        self.alive.store(false, Ordering::SeqCst);
        // čekající dostanou chybu, posluchači konec proudu
        if let Ok(mut w) = self.waiting.lock() {
            w.clear();
        }
        if let Ok(mut e) = self.ears.lock() {
            e.clear();
        }
    }

    fn deliver(&self, (v, data): Frame) {
        let Some(id) = v["id"].as_u64() else { return };
        if v.get("event").is_some() {
            if let Ok(mut ears) = self.ears.lock() {
                let closed = v["event"] == "closed";
                if let Some(tx) = ears.get(&id) {
                    let _ = tx.send(v);
                }
                if closed {
                    ears.remove(&id);
                }
            }
        } else if let Some(tx) = self.waiting.lock().ok().and_then(|mut w| w.remove(&id)) {
            let _ = tx.send((v, data));
        }
    }
}

struct Inner {
    cfg: VoiceConfig,
    link: Mutex<Option<Arc<Link>>>,
    next: AtomicU64,
    used: StdMutex<Instant>,
}

/// Hlas Golema. Klony sdílejí jeden program.
#[derive(Clone)]
pub struct VoiceEngine(Arc<Inner>);

impl VoiceEngine {
    pub fn new(cfg: VoiceConfig) -> Self {
        Self(Arc::new(Inner {
            cfg,
            link: Mutex::new(None),
            next: AtomicU64::new(1),
            used: StdMutex::new(Instant::now()),
        }))
    }

    pub fn config(&self) -> &VoiceConfig {
        &self.0.cfg
    }

    fn touch(&self) {
        if let Ok(mut u) = self.0.used.lock() {
            *u = Instant::now();
        }
    }

    /// Spustí program předem (uživatel zapnul mikrofon), ať první věta nečeká.
    pub async fn warm(&self) -> Result<(), MediaError> {
        self.link().await.map(drop)
    }

    async fn link(&self) -> Result<Arc<Link>, MediaError> {
        self.touch();
        let mut slot = self.0.link.lock().await;
        if let Some(l) = slot.as_ref().filter(|l| l.alive()) {
            return Ok(l.clone());
        }
        let l = self.start().await?;
        *slot = Some(l.clone());
        Ok(l)
    }

    async fn start(&self) -> Result<Arc<Link>, MediaError> {
        let cfg = &self.0.cfg;
        let missing = cfg.missing();
        if let Some(p) = missing.first() {
            return Err(MediaError::Invalid(format!(
                "hlas není nainstalovaný, chybí {}",
                p.display()
            )));
        }
        let failed = |e: std::io::Error| MediaError::Engine(format!("golem-voice: {e}"));
        let mut cmd = tokio::process::Command::new(&cfg.exe);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // bez okna konzole
        let mut child = cmd.spawn().map_err(failed)?;
        let (Some(mut stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(MediaError::Engine(
                "golem-voice nemá vstup nebo výstup".into(),
            ));
        };
        let mut init = cfg.init();
        if let Some(c) = cfg.czech_now().await {
            init["czech"] = c;
        }
        write_frame(&mut stdin, &init, &[])
            .await
            .map_err(failed)?;
        let (first, _) = tokio::time::timeout(START_LIMIT, read_frame(&mut stdout))
            .await
            .map_err(|_| MediaError::Engine("golem-voice se nenačetl včas".into()))?
            .map_err(failed)?;
        if first["event"] != "ready" {
            let why = first["error"].as_str().unwrap_or("neznámá chyba");
            return Err(MediaError::Engine(format!("golem-voice: {why}")));
        }
        let (tx, mut rx) = mpsc::unbounded_channel::<Frame>();
        let link = Arc::new(Link {
            tx,
            waiting: StdMutex::default(),
            ears: StdMutex::default(),
            alive: true.into(),
        });
        // zápis; konec fronty zavře stdin a program skončí sám
        tokio::spawn(async move {
            while let Some((v, data)) = rx.recv().await {
                if write_frame(&mut stdin, &v, &data).await.is_err() {
                    break;
                }
            }
        });
        let (l, idle, inner) = (link.clone(), cfg.idle, Arc::downgrade(&self.0));
        tokio::spawn(async move {
            tokio::select! {
                () = async { while let Ok(f) = read_frame(&mut stdout).await { l.deliver(f) } } => {}
                () = unused(inner, &l, idle) => {}
            }
            l.close();
            let _ = child.kill().await;
        });
        Ok(link)
    }

    /// Požadavek s jednou odpovědí.
    async fn ask(&self, mut v: Value, data: Vec<u8>) -> Result<Frame, MediaError> {
        let link = self.link().await?;
        let id = self.0.next.fetch_add(1, Ordering::SeqCst);
        v["id"] = json!(id);
        let (tx, rx) = oneshot::channel();
        if let Ok(mut w) = link.waiting.lock() {
            w.insert(id, tx);
        }
        let gone = || MediaError::Engine("golem-voice skončil uprostřed práce".into());
        link.tx.send((v, data)).map_err(|_| gone())?;
        if !link.alive() {
            return Err(gone());
        }
        let (v, data) = rx.await.map_err(|_| gone())?;
        self.touch();
        match v["error"].as_str() {
            Some(e) => Err(MediaError::Engine(e.into())),
            None => Ok((v, data)),
        }
    }

    /// Přepíše nahrávku (PCM s16le mono 16 kHz).
    pub async fn transcribe(&self, pcm: Vec<u8>) -> Result<String, MediaError> {
        let (v, _) = self.ask(json!({"op": "transcribe"}), pcm).await?;
        Ok(v["text"].as_str().unwrap_or_default().to_string())
    }

    /// Řekne text jedním hlasem. `None` = mezitím přišlo [`hush`](Self::hush).
    pub async fn speak(&self, say: Say) -> Result<Option<Speech>, MediaError> {
        let cfg = &self.0.cfg;
        let name = say.voice.as_deref().unwrap_or(&cfg.default_voice);
        let voice = cfg.voices.get(name).ok_or_else(|| {
            let all: Vec<_> = cfg.voices.keys().map(String::as_str).collect();
            MediaError::Invalid(format!("hlas {name} neznám, mám: {}", all.join(", ")))
        })?;
        let speed = (say.speed.unwrap_or(1.0) * voice.speed).clamp(0.5, 2.0);
        let req = json!({"op": "speak", "text": say.text, "sid": voice.sid,
                         "speed": speed, "steps": cfg.steps,
                         "lang": say.lang.as_deref().unwrap_or(&cfg.language)});
        let (v, pcm) = self.ask(req, vec![]).await?;
        if v["stopped"] == true {
            return Ok(None);
        }
        Ok(Some(Speech {
            rate: v["rate"].as_u64().unwrap_or(0) as u32,
            ms: v["ms"].as_u64().unwrap_or(0),
            pcm,
        }))
    }

    /// Umlčí všechno rozdělané a čekající mluvení.
    pub async fn hush(&self) {
        if let Some(l) = self.0.link.lock().await.as_ref() {
            let _ = l.tx.send((json!({"op": "hush"}), vec![]));
        }
    }

    /// Začne poslouchat proud z mikrofonu.
    pub async fn listen(&self) -> Result<(Ear, mpsc::UnboundedReceiver<EarEvent>), MediaError> {
        let link = self.link().await?;
        let id = self.0.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = mpsc::unbounded_channel();
        if let Ok(mut e) = link.ears.lock() {
            e.insert(id, tx);
        }
        let ear = Ear {
            id,
            link,
            engine: self.clone(),
        };
        ear.send(json!({"op": "listen"}), vec![]);
        Ok((ear, rx))
    }
}

/// Skončí, když se program `idle` nepoužil a nikdo neposlouchá (nebo zanikl celý engine).
async fn unused(inner: Weak<Inner>, link: &Link, idle: Duration) {
    loop {
        tokio::time::sleep(
            Duration::from_millis(500)
                .max(idle / 20)
                .min(Duration::from_secs(5)),
        )
        .await;
        let Some(i) = inner.upgrade() else { return };
        let busy = link.ears.lock().is_ok_and(|e| !e.is_empty())
            || link.waiting.lock().is_ok_and(|w| !w.is_empty());
        let long = i.used.lock().is_ok_and(|u| u.elapsed() > idle);
        if !busy && long && !idle.is_zero() {
            return;
        }
    }
}

/// Otevřený poslech. Zahození ho ukončí a nedořečenou větu zahodí.
pub struct Ear {
    id: u64,
    link: Arc<Link>,
    engine: VoiceEngine,
}

impl Ear {
    fn send(&self, mut v: Value, data: Vec<u8>) {
        v["id"] = json!(self.id);
        let _ = self.link.tx.send((v, data));
        self.engine.touch();
    }

    /// Kus zvuku z mikrofonu (PCM s16le mono 16 kHz).
    pub fn audio(&self, pcm: Vec<u8>) {
        self.send(json!({"op": "audio"}), pcm);
    }

    /// Konec poslechu; co zaznělo, se ještě přepíše (`text`, pak `closed`).
    pub fn finish(&self) {
        self.send(json!({"op": "unlisten"}), vec![]);
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        self.send(json!({"op": "unlisten", "discard": true}), vec![]);
        if let Ok(mut e) = self.link.ears.lock() {
            e.remove(&self.id);
        }
    }
}

/// Zabalí PCM s16le mono do WAV.
pub fn wav(pcm: &[u8], rate: u32) -> Vec<u8> {
    let n = pcm.len() as u32;
    let mut w = Vec::with_capacity(44 + pcm.len());
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + n).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&n.to_le_bytes());
    w.extend_from_slice(pcm);
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn frames_round_trip() {
        let mut buf = vec![];
        write_frame(&mut buf, &json!({"id": 1, "text": "příliš"}), &[1, 2, 3])
            .await
            .unwrap();
        write_frame(&mut buf, &json!({"id": 2}), &[]).await.unwrap();
        let mut r = &buf[..];
        let (v, d) = read_frame(&mut r).await.unwrap();
        assert_eq!((v["text"].as_str(), d), (Some("příliš"), vec![1, 2, 3]));
        assert_eq!(read_frame(&mut r).await.unwrap().0["id"], 2);
        assert!(read_frame(&mut r).await.is_err(), "konec proudu");
    }

    #[test]
    fn wav_header() {
        let w = wav(&[0; 8], 16_000);
        assert_eq!(
            (w.len(), &w[..4], &w[8..12]),
            (52, &b"RIFF"[..], &b"WAVE"[..])
        );
        assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()), 8);
    }

    #[tokio::test]
    async fn missing_model_is_reported_before_start() {
        let e = VoiceEngine::new(VoiceConfig {
            exe: "neni.exe".into(),
            stt: "neni".into(),
            vad: "neni.onnx".into(),
            tts: "neni".into(),
            steps: 5,
            voices: BTreeMap::new(),
            default_voice: "x".into(),
            language: "cs".into(),
            threads: 1,
            silence_s: 0.5,
            idle: Duration::from_secs(1),
            cache: "neni".into(),
            czech: None,
        });
        let err = e.transcribe(vec![]).await.unwrap_err().to_string();
        assert!(err.contains("neni.exe"), "{err}");
        assert!(
            e.speak(Say {
                voice: Some("jirka".into()),
                ..Default::default()
            })
            .await
            .unwrap_err()
            .to_string()
            .contains("neznám")
        );
    }
}
