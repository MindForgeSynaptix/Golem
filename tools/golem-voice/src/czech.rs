//! Přesnější čeština: hotové věty přepisuje CzechSpeech (Whisper) přes `whisper-server` na grafické kartě.
//! Server si golem-voice spustí sám na náhodném místním portu a s tajnou cestou a končí s ním. Než naběhne,
//! nebo když selže, přepisuje dál model na procesoru.

use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::{RATE, text, to_pcm};

/// Předchozí věty, na které model navazuje. Bez nich slyší „Kolem mě“ místo „Goleme“ (F9-hlas-prepis.md).
/// Souhlas („povoluji“) sem nepatří: slova z nápovědy si model může v šumu domyslet.
const PROMPT: &str = "Rozhovor s Golemem. Ahoj Goleme! Goleme, slyšíme se? Goleme, otevři Seznam.cz.";
/// Věty z trénovacích dat, které si model vymýšlí do ticha a šumu.
const INVENTED: [&str; 4] = ["titulky vytvořil", "johnyx", "pane předsedající", "která se vytvořila"];
/// Věta se přepíše za desetinu vteřiny; déle se čeká, jen když kartu zrovna vytížil hlavní model.
const LIMIT: Duration = Duration::from_secs(3);
const START_LIMIT: Duration = Duration::from_secs(60);
/// Po tolika chybách za sebou už se server nezkouší.
const MAX_FAILURES: u32 = 2;

struct Server {
    child: Child,
    port: u16,
    path: String,
    _job: Option<job::Job>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct Czech {
    server: Arc<Mutex<Option<Server>>>,
    ready: Arc<AtomicBool>,
    failures: AtomicU32,
}

impl Czech {
    /// Spustí server a nečeká na něj. `None` = přesnější čeština není nastavená nebo nejde spustit.
    pub fn start(cfg: &Value) -> Option<Self> {
        let cfg = cfg.get("czech").filter(|c| c.is_object())?;
        let server = match spawn(cfg) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("přesnější čeština nejde spustit: {e}");
                return None;
            }
        };
        let (port, path) = (server.port, server.path.clone());
        let me = Self { server: Arc::new(Mutex::new(Some(server))), ready: Arc::default(), failures: AtomicU32::new(0) };
        let (slot, ready) = (me.server.clone(), me.ready.clone());
        std::thread::spawn(move || {
            let t = Instant::now();
            // první přepis kartu teprve rozjíždí, uživatel na něj čekat nemá
            while t.elapsed() < START_LIMIT {
                if request(port, &path, &[0.0; RATE as usize], Duration::from_secs(20)).is_ok() {
                    ready.store(true, Ordering::SeqCst);
                    return;
                }
                let ended = slot.lock().is_ok_and(|mut s| s.as_mut().is_none_or(|s| !matches!(s.child.try_wait(), Ok(None))));
                if ended {
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            eprintln!("přesnější čeština nenaběhla");
            if let Ok(mut s) = slot.lock() {
                *s = None;
            }
        });
        Some(me)
    }

    /// `None` = přepsat na procesoru (server nenaběhl, selhal, nebo si větu vymyslel).
    /// Vrací i jistotu: průměrný logaritmus pravděpodobnosti, 0 = úplná.
    pub fn decode(&self, samples: &[f32]) -> Option<(String, f32)> {
        if !self.ready.load(Ordering::SeqCst) {
            return None;
        }
        let (port, path) = self.server.lock().ok()?.as_ref().map(|s| (s.port, s.path.clone()))?;
        match request(port, &path, samples, LIMIT) {
            Ok((t, sure)) => {
                self.failures.store(0, Ordering::SeqCst);
                (!t.is_empty() && !invented(&t)).then_some((t, sure))
            }
            Err(e) => {
                eprintln!("přesnější čeština: {e}");
                if self.failures.fetch_add(1, Ordering::SeqCst) + 1 >= MAX_FAILURES {
                    self.ready.store(false, Ordering::SeqCst);
                    if let Ok(mut s) = self.server.lock() {
                        *s = None; // uvolní paměť karty
                    }
                }
                None
            }
        }
    }
}

fn invented(t: &str) -> bool {
    let low = t.to_lowercase();
    INVENTED.iter().any(|i| low.contains(i))
}

fn spawn(cfg: &Value) -> Result<Server, String> {
    let get = |k: &str| text(cfg, k).ok_or(format!("chybí {k}"));
    let (exe, model, libs) = (get("exe")?, get("model")?, get("libs")?);
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).and_then(|l| l.local_addr()).map_err(|e| e.to_string())?.port();
    // stránka v prohlížeči může poslat požadavek na místní port; bez téhle cesty dostane jen 404
    let part = || std::collections::hash_map::RandomState::new().build_hasher().finish();
    let path = format!("/{:016x}{:016x}", part(), part());
    // knihovny pro kartu má Golem u llama.cpp; hledají se v PATH a v pracovní složce
    let mut dirs = vec![std::path::PathBuf::from(&libs)];
    dirs.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
    let mut cmd = Command::new(&exe);
    cmd.args(["-m", &model, "-l", "cs", "-nt", "-t", "4", "-nf", "-bs", "1", "-bo", "1"])
        .args(["--host", "127.0.0.1", "--port", &port.to_string(), "--request-path", &path])
        .current_dir(&libs)
        .env("PATH", std::env::join_paths(dirs).map_err(|e| e.to_string())?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000); // bez okna konzole
    let child = cmd.spawn().map_err(|e| e.to_string())?;
    let job = job::tie(&child);
    Ok(Server { child, port, path, _job: job })
}

/// Pošle zvuk jako formulář se souborem WAV a vrátí text s jistotou nejslabšího úseku.
fn request(port: u16, path: &str, samples: &[f32], limit: Duration) -> io::Result<(String, f32)> {
    const EDGE: &str = "golem-7f3a91c2d5";
    let bad = |m: String| io::Error::new(io::ErrorKind::InvalidData, m);
    let mut body = vec![];
    for (k, v) in [("response_format", "verbose_json"), ("language", "cs"), ("temperature", "0"), ("no_timestamps", "true"), ("prompt", PROMPT)] {
        write!(body, "--{EDGE}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n")?;
    }
    write!(body, "--{EDGE}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.wav\"\r\nContent-Type: audio/wav\r\n\r\n")?;
    let pcm = to_pcm(samples);
    body.extend(wav_head(pcm.len() as u32));
    body.extend(pcm);
    write!(body, "\r\n--{EDGE}--\r\n")?;

    let mut s = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), Duration::from_millis(500))?;
    s.set_read_timeout(Some(limit))?;
    s.set_write_timeout(Some(limit))?;
    let len = body.len();
    write!(
        s,
        "POST {path}/inference HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\
         Content-Type: multipart/form-data; boundary={EDGE}\r\nContent-Length: {len}\r\n\r\n"
    )?;
    s.write_all(&body)?;
    let mut answer = vec![];
    s.take(1 << 20).read_to_end(&mut answer)?;
    let at = answer.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| bad("odpověď bez hlavičky".into()))?;
    if !answer.starts_with(b"HTTP/1.1 200") {
        return Err(bad(String::from_utf8_lossy(&answer[..at]).lines().next().unwrap_or_default().to_string()));
    }
    let v: Value = serde_json::from_slice(&answer[at + 4..]).map_err(|e| bad(e.to_string()))?;
    let t = v["text"].as_str().ok_or_else(|| bad(format!("odpověď bez textu: {}", v["error"])))?;
    let sure = v["segments"].as_array().into_iter().flatten().filter_map(|s| s["avg_logprob"].as_f64()).fold(0.0, f64::min);
    Ok((t.split_whitespace().collect::<Vec<_>>().join(" "), sure as f32))
}

fn wav_head(bytes: u32) -> Vec<u8> {
    let rate = RATE as u32;
    let mut w = b"RIFF".to_vec();
    w.extend((36 + bytes).to_le_bytes());
    w.extend(b"WAVEfmt ");
    w.extend(16u32.to_le_bytes());
    w.extend([1, 0, 1, 0]); // PCM, mono
    w.extend(rate.to_le_bytes());
    w.extend((rate * 2).to_le_bytes());
    w.extend([2, 0, 16, 0]);
    w.extend(b"data");
    w.extend(bytes.to_le_bytes());
    w
}

/// Server skončí i tehdy, když golem-voice někdo ukončí násilím; jinak by dál držel paměť karty.
#[cfg(windows)]
mod job {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::process::Child;

    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };

    pub type Job = OwnedHandle;

    pub fn tie(child: &Child) -> Option<Job> {
        // SAFETY: nová anonymní úloha bez zvláštních práv; ukazatel na strukturu platí po celé volání
        unsafe {
            let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if h.is_null() {
                return None;
            }
            let job = OwnedHandle::from_raw_handle(h);
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
            let ok = SetInformationJobObject(h, JobObjectExtendedLimitInformation, (&raw const info).cast(), size) != 0
                && AssignProcessToJobObject(h, child.as_raw_handle()) != 0;
            ok.then_some(job)
        }
    }
}

#[cfg(not(windows))]
mod job {
    pub type Job = ();
    pub fn tie(_: &std::process::Child) -> Option<Job> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Server na jedno použití: vrátí danou odpověď a to, co dostal.
    fn once(answer: &'static str) -> (u16, std::thread::JoinHandle<Vec<u8>>) {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut got = vec![];
            let mut buf = [0; 4096];
            while !got.ends_with(b"--\r\n") {
                let n = s.read(&mut buf).unwrap();
                got.extend_from_slice(&buf[..n]);
            }
            s.write_all(answer.as_bytes()).unwrap();
            got
        });
        (port, t)
    }

    #[test]
    fn sentence_goes_out_as_wav_and_text_comes_back() {
        let (port, t) = once("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"text\":\" Goleme,\\n povoluji.\\n\",\"segments\":[{\"avg_logprob\":-0.5},{\"avg_logprob\":-0.25}]}");
        assert_eq!(request(port, "/tajne", &[0.5; 160], LIMIT).unwrap(), ("Goleme, povoluji.".to_string(), -0.5));
        let got = t.join().unwrap();
        assert!(got.starts_with(b"POST /tajne/inference HTTP/1.1\r\n"));
        let at = got.windows(4).position(|w| w == b"RIFF").unwrap();
        assert_eq!(u32::from_le_bytes(got[at + 40..at + 44].try_into().unwrap()), 320);

        let (port, t) = once("HTTP/1.1 404 Not Found\r\n\r\n");
        assert!(request(port, "/x", &[0.0; 160], LIMIT).unwrap_err().to_string().contains("404"));
        t.join().unwrap();
    }

    #[test]
    fn invented_sentences_are_dropped() {
        assert!(invented("Titulky vytvořil JohnyX.") && invented("Pane předsedající,"));
        assert!(!invented("Goleme, vytvoř titulky k tomu videu."));
    }

    #[test]
    fn without_setting_nothing_starts() {
        assert!(Czech::start(&serde_json::json!({"language": "cs"})).is_none());
        assert!(Czech::start(&serde_json::json!({"czech": {"exe": "neni.exe", "model": "m", "libs": "."}})).is_none());
    }
}
