//! Supervisor inferenčního procesu (docs/01 kap. 3, docs/11 kap. 6): spustí llama-server,
//! počká na `/health`, hlídá zdraví a při pádu nebo zamrznutí restartuje s backoffem.
//!
//! - Když na portu už zdravý server běží (např. `scripts/start_llm.py`), převezme ho jen
//!   k hlídání (`External`); když zmizí, spustí vlastní.
//! - Vlastní proces běží v Job Objectu → skončí i při pádu démona.
//! - Stav jde do `watch` kanálu (`/status` brány), změny jako eventy do auditu.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use golem_bus::EventStore;
use golem_tools::sandbox::{Job, JobLimits};
use golem_types::Event;
use serde::Serialize;
use serde_json::json;
use tokio::process::{Child, Command};
use tokio::sync::watch;

/// Co spouštět.
#[derive(Debug, Clone)]
pub struct ProcSpec {
    pub name: String,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
    pub log_path: PathBuf,
    pub health_url: String,
}

/// Pravidla restartů.
#[derive(Debug, Clone)]
pub struct RestartPolicy {
    pub startup_timeout: Duration,
    pub health_interval: Duration,
    /// Kolik neúspěšných kontrol zdraví za sebou = zamrznutí → restart.
    pub unhealthy_after: u32,
    pub base_backoff: Duration,
    pub max_backoff: Duration,
    /// Nejvýš restartů v okně; pak `Failed` (nehoníme rozbitou konfiguraci donekonečna).
    pub max_restarts: u32,
    pub window: Duration,
}

impl Default for RestartPolicy {
    fn default() -> Self {
        Self {
            startup_timeout: Duration::from_secs(900),
            health_interval: Duration::from_secs(5),
            unhealthy_after: 3,
            base_backoff: Duration::from_secs(2),
            max_backoff: Duration::from_secs(60),
            max_restarts: 5,
            window: Duration::from_secs(600),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ProcState {
    Starting {
        attempt: u32,
        pid: Option<u32>,
    },
    Ready {
        pid: u32,
        load_s: f32,
    },
    /// Běží cizí server – jen hlídáme.
    External,
    Restarting {
        attempt: u32,
        in_s: f32,
        reason: String,
    },
    Failed {
        reason: String,
    },
    /// Odložený GPU arbitrem; vrátí se, až GPU nikdo nepotřebuje.
    Paused {
        reason: String,
    },
    Stopped,
}

/// Ovládání běžícího supervisoru zvenku (GPU arbiter).
#[derive(Clone)]
pub struct ProcControl {
    pause: watch::Sender<Option<String>>,
    state: watch::Receiver<ProcState>,
}

impl ProcControl {
    /// Zastaví proces a drží ho zastavený. Cizí server nechá být.
    pub fn pause(&self, reason: &str) {
        self.pause.send_replace(Some(reason.into()));
    }

    pub fn resume(&self) {
        self.pause.send_replace(None);
    }

    pub fn state(&self) -> watch::Receiver<ProcState> {
        self.state.clone()
    }
}

/// Skončí, až má být proces odložený.
async fn pause_wanted(pause: &mut watch::Receiver<Option<String>>) {
    if pause.wait_for(Option::is_some).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Náhradní program, když hlavní nenaběhne nebo padá (Strata → llama.cpp).
pub struct Fallback {
    pub spec: ProcSpec,
    pub startup_timeout: Duration,
    /// Dostane důvod výměny.
    pub tell: Box<dyn Fn(&str) + Send + Sync>,
}

pub struct Supervisor {
    pub fallback: Option<Fallback>,
    pub spec: ProcSpec,
    pub policy: RestartPolicy,
    pub state: watch::Sender<ProcState>,
    pub store: Option<Arc<dyn EventStore>>,
    pause: watch::Sender<Option<String>>,
    http: reqwest::Client,
}

enum Outcome {
    Shutdown,
    Paused,
    Exited(String),
}

impl Supervisor {
    pub fn new(
        spec: ProcSpec,
        policy: RestartPolicy,
        store: Option<Arc<dyn EventStore>>,
    ) -> (Self, watch::Receiver<ProcState>) {
        let (tx, rx) = watch::channel(ProcState::Stopped);
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .expect("http klient");
        (
            Self {
                fallback: None,
                spec,
                policy,
                state: tx,
                store,
                pause: watch::Sender::new(None),
                http,
            },
            rx,
        )
    }

    pub fn control(&self) -> ProcControl {
        ProcControl {
            pause: self.pause.clone(),
            state: self.state.subscribe(),
        }
    }

    async fn event(&self, kind: &str, mut payload: serde_json::Value) {
        payload["process"] = json!(self.spec.name);
        tracing::info!("{kind} {payload}");
        if let Some(store) = &self.store
            && let Err(e) = store.append(Event::draft(kind, payload)).await
        {
            tracing::warn!("event {kind} se nezapsal: {e}");
        }
    }

    fn set(&self, s: ProcState) {
        let _ = self.state.send(s);
    }

    /// `Some(true)` = zdravý, `Some(false)` = odpovídá, ale ne 200 (načítá), `None` = neodpovídá.
    async fn health(&self) -> Option<bool> {
        match self.http.get(&self.spec.health_url).send().await {
            Ok(r) => Some(r.status().is_success()),
            Err(_) => None,
        }
    }

    fn spawn(&self) -> std::io::Result<(Child, Job)> {
        if let Some(dir) = self.spec.log_path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.spec.log_path)?;
        let err = log.try_clone()?;
        let mut cmd = Command::new(&self.spec.program);
        cmd.args(&self.spec.args)
            .envs(self.spec.env.iter().map(|(k, v)| (k, v)))
            .current_dir(&self.spec.cwd)
            .stdin(std::process::Stdio::null())
            .stdout(log)
            .stderr(err)
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let child = cmd.spawn()?;
        // Job: bez limitů, jen „skonči s démonem“ (KILL_ON_JOB_CLOSE).
        let job = Job::new(JobLimits {
            memory_mb: None,
            ui_restrictions: false,
        })?;
        if let Some(pid) = child.id() {
            job.assign_pid(pid)?;
        }
        Ok((child, job))
    }

    /// Hlavní smyčka; skončí po signálu `shutdown` (true) nebo ve stavu `Failed`.
    pub async fn run(mut self, mut shutdown: watch::Receiver<bool>) {
        let mut restarts: Vec<Instant> = vec![];
        let mut attempt: u32 = 0;
        let mut pause = self.pause.subscribe();
        loop {
            if *shutdown.borrow() {
                break;
            }
            let paused = pause.borrow_and_update().clone();
            if let Some(reason) = paused {
                self.set(ProcState::Paused {
                    reason: reason.clone(),
                });
                self.event("system.llm.paused", json!({"reason": reason}))
                    .await;
                tokio::select! {
                    r = async { pause.wait_for(Option::is_none).await.is_ok() } => if !r { break },
                    _ = shutdown.changed() => break,
                }
                attempt = 0;
                continue;
            }
            // Cizí zdravý server: jen hlídat, dokud běží.
            if self.health().await == Some(true) {
                self.set(ProcState::External);
                self.event(
                    "system.llm.external",
                    json!({"health_url": self.spec.health_url}),
                )
                .await;
                if self.watch_external(&mut shutdown).await {
                    break;
                }
                self.event(
                    "system.llm.lost",
                    json!({"reason": "cizí server přestal odpovídat"}),
                )
                .await;
                continue;
            }

            attempt += 1;
            let log_from = std::fs::metadata(&self.spec.log_path).map_or(0, |m| m.len());
            let outcome = self.run_once(attempt, &mut shutdown).await;
            let mut reason = match outcome {
                Outcome::Shutdown => break,
                Outcome::Paused => continue,
                Outcome::Exited(r) => r,
            };
            if out_of_gpu_memory(&self.spec.log_path, log_from) {
                reason = "došla paměť grafické karty".into();
                if let Some(mib) = smaller_cache(&mut self.spec.args) {
                    reason = format!("{reason}, cache expertů zmenšuju na {mib} MiB");
                }
            }
            let ran = matches!(*self.state.borrow(), ProcState::Ready { .. });
            let now = Instant::now();
            restarts.retain(|t| now.duration_since(*t) < self.policy.window);
            restarts.push(now);
            // nenaběhl, nebo spadl podruhé: dál s náhradním programem
            if let Some(f) = self.fallback.take_if(|_| !ran || restarts.len() > 1) {
                if let Some(said) = last_line(&self.spec.log_path, log_from) {
                    reason = format!("{reason}: {said}");
                }
                self.event("system.llm.fallback", json!({"reason": reason, "to": f.spec.name})).await;
                (f.tell)(&reason);
                self.spec = f.spec;
                self.policy.startup_timeout = f.startup_timeout;
                restarts.clear();
                attempt = 0;
                continue;
            }
            if restarts.len() as u32 > self.policy.max_restarts {
                let r = format!(
                    "{} pádů za {} s – vzdávám (poslední: {reason})",
                    restarts.len(),
                    self.policy.window.as_secs()
                );
                self.set(ProcState::Failed { reason: r.clone() });
                self.event("system.llm.failed", json!({"reason": r})).await;
                return;
            }
            let backoff = self
                .policy
                .base_backoff
                .saturating_mul(1 << (restarts.len() as u32 - 1).min(16))
                .min(self.policy.max_backoff);
            self.set(ProcState::Restarting {
                attempt: attempt + 1,
                in_s: backoff.as_secs_f32(),
                reason: reason.clone(),
            });
            self.event(
                "system.llm.restarting",
                json!({"reason": reason, "backoff_s": backoff.as_secs_f32(), "attempt": attempt + 1}),
            )
            .await;
            tokio::select! {
                _ = tokio::time::sleep(backoff) => {}
                _ = pause_wanted(&mut pause) => {}
                _ = shutdown.changed() => break,
            }
        }
        self.set(ProcState::Stopped);
        self.event("system.llm.stopped", json!({})).await;
    }

    /// Vrací true při shutdownu, false když cizí server zmizel.
    async fn watch_external(&self, shutdown: &mut watch::Receiver<bool>) -> bool {
        let mut fails = 0;
        loop {
            tokio::select! {
                _ = tokio::time::sleep(self.policy.health_interval) => {}
                _ = shutdown.changed() => return true,
            }
            match self.health().await {
                Some(_) => fails = 0,
                None => {
                    fails += 1;
                    if fails >= self.policy.unhealthy_after {
                        return false;
                    }
                }
            }
        }
    }

    async fn run_once(&self, attempt: u32, shutdown: &mut watch::Receiver<bool>) -> Outcome {
        let mut pause = self.pause.subscribe();
        let started = Instant::now();
        let (mut child, job) = match self.spawn() {
            Ok(x) => x,
            Err(e) => return Outcome::Exited(format!("nelze spustit: {e}")),
        };
        let pid = child.id().unwrap_or(0);
        self.set(ProcState::Starting {
            attempt,
            pid: Some(pid),
        });
        self.event(
            "system.llm.starting",
            json!({"attempt": attempt, "pid": pid, "program": self.spec.program, "log": self.spec.log_path}),
        )
        .await;

        // 1) načítání
        loop {
            if started.elapsed() > self.policy.startup_timeout {
                job.terminate(1);
                return Outcome::Exited(format!(
                    "nenaběhl do {} s",
                    self.policy.startup_timeout.as_secs()
                ));
            }
            tokio::select! {
                st = child.wait() => {
                    return Outcome::Exited(format!("skončil při startu ({})", exit_text(st)));
                }
                _ = shutdown.changed() => {
                    job.terminate(0);
                    return Outcome::Shutdown;
                }
                _ = pause_wanted(&mut pause) => {
                    job.terminate(0);
                    let _ = child.wait().await;
                    return Outcome::Paused;
                }
                _ = tokio::time::sleep(Duration::from_millis(500)) => {}
            }
            if self.health().await == Some(true) {
                break;
            }
        }
        let load_s = started.elapsed().as_secs_f32();
        self.set(ProcState::Ready { pid, load_s });
        self.event("system.llm.ready", json!({"pid": pid, "load_s": load_s}))
            .await;

        // 2) provoz: pád procesu nebo opakovaně neodpovídající /health
        let mut fails = 0;
        loop {
            tokio::select! {
                st = child.wait() => {
                    return Outcome::Exited(format!("proces skončil ({})", exit_text(st)));
                }
                _ = shutdown.changed() => {
                    job.terminate(0);
                    let _ = child.wait().await;
                    return Outcome::Shutdown;
                }
                _ = pause_wanted(&mut pause) => {
                    job.terminate(0);
                    let _ = child.wait().await;
                    return Outcome::Paused;
                }
                _ = tokio::time::sleep(self.policy.health_interval) => {}
            }
            match self.health().await {
                Some(true) => fails = 0,
                // 503 = zaneprázdněný/načítá slot – proces žije, není to zamrznutí
                Some(false) => fails = 0,
                None => {
                    fails += 1;
                    if fails >= self.policy.unhealthy_after {
                        self.event(
                            "system.llm.unhealthy",
                            json!({"pid": pid, "failed_checks": fails}),
                        )
                        .await;
                        job.terminate(1);
                        let _ = child.wait().await;
                        return Outcome::Exited(format!(
                            "neodpovídá na /health ({fails}× po sobě)"
                        ));
                    }
                }
            }
        }
    }
}

/// Konec logu posledního běhu; `from` = délka logu před jeho startem.
fn tail(log: &std::path::Path, from: u64) -> std::io::Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(log)?;
    let start = f.metadata()?.len().saturating_sub(16 * 1024).max(from);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = vec![];
    f.read_to_end(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Skončil poslední běh na nedostatku paměti karty?
fn out_of_gpu_memory(log: &std::path::Path, from: u64) -> bool {
    tail(log, from).is_ok_and(|t| {
        let t = t.to_lowercase();
        t.contains("cuda") && t.contains("out of memory")
    })
}

/// Co program řekl naposled.
fn last_line(log: &std::path::Path, from: u64) -> Option<String> {
    let text = tail(log, from).ok()?;
    let line = text.lines().rev().map(str::trim).find(|l| !l.is_empty())?;
    Some(golem_app::notify::clip(line, 200))
}

/// Velikost cache se počítá podle volné paměti při startu; když kartu mezitím zabere jiný program
/// (třeba 3D hra v prohlížeči), stejně velká by spadla znovu.
fn smaller_cache(args: &mut [String]) -> Option<u32> {
    const STEP: u32 = 300;
    let at = args.iter().position(|a| a == "--moe-cache-mib")? + 1;
    let now: u32 = args.get(at)?.parse().ok()?;
    let less = now.checked_sub(STEP).filter(|n| *n > 0)?;
    args[at] = less.to_string();
    Some(less)
}

fn exit_text(st: std::io::Result<std::process::ExitStatus>) -> String {
    match st {
        Ok(s) => s
            .code()
            .map(|c| format!("exit code {c}"))
            .unwrap_or_else(|| "bez exit code".into()),
        Err(e) => e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Falešný llama-server v Pythonu: /health → 200, po `life` s skončí (simulace pádu).
    const FAKE: &str = r#"
import http.server, sys, threading, os
port, life = int(sys.argv[1]), float(sys.argv[2])
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200); self.end_headers(); self.wfile.write(b'{"status":"ok"}')
    def log_message(self, *a): pass
srv = http.server.HTTPServer(("127.0.0.1", port), H)
if life > 0:
    threading.Timer(life, lambda: os._exit(3)).start()
srv.serve_forever()
"#;

    fn python() -> Option<String> {
        ["python", "python3"]
            .into_iter()
            .find(|p| {
                std::process::Command::new(p)
                    .arg("--version")
                    .output()
                    .is_ok_and(|o| o.status.success())
            })
            .map(String::from)
    }

    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    fn spec(py: &str, port: u16, life: f32, dir: &std::path::Path) -> ProcSpec {
        ProcSpec {
            name: "fake-llm".into(),
            program: py.into(),
            args: vec!["-c".into(), FAKE.into(), port.to_string(), life.to_string()],
            env: vec![],
            cwd: dir.to_path_buf(),
            log_path: dir.join("fake.log"),
            health_url: format!("http://127.0.0.1:{port}/health"),
        }
    }

    /// Program, který nenaběhne, hned vystřídá náhradní; důvod se ohlásí.
    #[tokio::test]
    async fn falls_back_when_the_program_does_not_start() {
        let Some(py) = python() else { return };
        let dir = std::env::temp_dir().join(format!("golem-sup-nahrada-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = spec(&py, free_port(), 0.0, &dir);
        let mut bad = good.clone();
        bad.name = "strata-main".into();
        bad.args = vec!["-c".into(), "print('soubor chybi', flush=True); raise SystemExit(5)".into()];
        let (mut sup, mut rx) = Supervisor::new(bad, fast_policy(), None);
        let told = Arc::new(std::sync::Mutex::new(vec![]));
        let t = told.clone();
        sup.fallback = Some(Fallback {
            spec: good,
            startup_timeout: Duration::from_secs(20),
            tell: Box::new(move |r| t.lock().unwrap().push(r.to_string())),
        });
        let (stop, stopped) = watch::channel(false);
        let run = tokio::spawn(sup.run(stopped));
        let ready = rx.wait_for(|s| matches!(s, ProcState::Ready { .. }));
        tokio::time::timeout(Duration::from_secs(30), ready).await.expect("náhradní program běží").unwrap();
        assert_eq!(told.lock().unwrap().len(), 1);
        assert_eq!(told.lock().unwrap()[0], "skončil při startu (exit code 5): soubor chybi");
        stop.send(true).unwrap();
        run.await.unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn fast_policy() -> RestartPolicy {
        RestartPolicy {
            startup_timeout: Duration::from_secs(20),
            health_interval: Duration::from_millis(200),
            unhealthy_after: 2,
            base_backoff: Duration::from_millis(100),
            max_backoff: Duration::from_millis(400),
            max_restarts: 2,
            window: Duration::from_secs(60),
        }
    }

    async fn wait_for(
        rx: &mut watch::Receiver<ProcState>,
        pred: impl Fn(&ProcState) -> bool,
    ) -> ProcState {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if pred(&rx.borrow()) {
                    return rx.borrow().clone();
                }
                rx.changed().await.unwrap();
            }
        })
        .await
        .expect("stav se nedostavil")
    }

    #[tokio::test]
    async fn restarts_after_crash_then_gives_up() {
        let Some(py) = python() else { return };
        let dir = std::env::temp_dir().join(format!("golem-sup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Arc::new(golem_store::SqliteStore::in_memory().await.unwrap());
        // server po 1,5 s „spadne“ → restart → … → po 2 restartech v okně Failed
        let (sup, mut rx) = Supervisor::new(
            spec(&py, free_port(), 1.5, &dir),
            fast_policy(),
            Some(store.clone()),
        );
        let (stop_tx, stop_rx) = watch::channel(false);
        let task = tokio::spawn(sup.run(stop_rx));
        let ready = wait_for(&mut rx, |s| matches!(s, ProcState::Ready { .. })).await;
        let ProcState::Ready { pid, .. } = ready else {
            unreachable!()
        };
        wait_for(&mut rx, |s| matches!(s, ProcState::Restarting { .. })).await;
        let again = wait_for(
            &mut rx,
            |s| matches!(s, ProcState::Ready { pid: p, .. } if *p != pid),
        )
        .await;
        assert!(matches!(again, ProcState::Ready { .. }));
        let failed = wait_for(&mut rx, |s| matches!(s, ProcState::Failed { .. })).await;
        assert!(format!("{failed:?}").contains("vzdávám"));
        task.await.unwrap();
        drop(stop_tx);
        // starting/ready ×3, restarting ×2, failed
        assert!(
            store.count().await.unwrap() >= 9,
            "{}",
            store.count().await.unwrap()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Po pádu na paměť karty se další start pokusí o menší cache, jiný pád ji nemění.
    #[tokio::test]
    async fn running_out_of_gpu_memory_makes_the_cache_smaller() {
        let mut none = vec!["--port".to_string(), "1".into()];
        assert_eq!(smaller_cache(&mut none), None);
        let mut small = vec!["--moe-cache-mib".to_string(), "300".into()];
        assert_eq!(smaller_cache(&mut small), None);

        let Some(py) = python() else { return };
        let dir = std::env::temp_dir().join(format!("golem-sup-oom-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = spec(&py, free_port(), 0.0, &dir);
        // s cache nad 1 000 MiB spadne, s menší běží; starší záznam o paměti v logu nevadí
        s.args[1] = format!(
            "import sys\nif int(sys.argv[4]) > 1000:\n    sys.exit('CUDA error: out of memory')\n{FAKE}"
        );
        s.args.extend(["--moe-cache-mib".into(), "1200".into()]);
        std::fs::write(&s.log_path, "CUDA error: out of memory\n").unwrap();
        let from = std::fs::metadata(&s.log_path).unwrap().len();
        assert!(!out_of_gpu_memory(&s.log_path, from));
        let store = Arc::new(golem_store::SqliteStore::in_memory().await.unwrap());
        let (sup, mut rx) = Supervisor::new(s, fast_policy(), Some(store));
        let (stop_tx, stop_rx) = watch::channel(false);
        let task = tokio::spawn(sup.run(stop_rx));
        let state = wait_for(&mut rx, |s| matches!(s, ProcState::Restarting { .. })).await;
        assert!(format!("{state:?}").contains("zmenšuju na 900 MiB"), "{state:?}");
        wait_for(&mut rx, |s| matches!(s, ProcState::Ready { .. })).await;
        stop_tx.send(true).unwrap();
        task.await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn adopts_external_server_and_takes_over_when_it_dies() {
        let Some(py) = python() else { return };
        let dir = std::env::temp_dir().join(format!("golem-sup-ext-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let port = free_port();
        // „cizí“ server (jako start_llm.py), žije 2 s
        let mut external = std::process::Command::new(&py)
            .args(["-c", FAKE, &port.to_string(), "2"])
            .spawn()
            .unwrap();
        let s = spec(&py, port, 0.0, &dir);
        let url = s.health_url.clone();
        let t = Instant::now();
        while reqwest::get(&url).await.is_err() && t.elapsed() < Duration::from_secs(10) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let (sup, mut rx) = Supervisor::new(s, fast_policy(), None);
        let (stop_tx, stop_rx) = watch::channel(false);
        let task = tokio::spawn(sup.run(stop_rx));
        wait_for(&mut rx, |s| *s == ProcState::External).await;
        let _ = external.wait();
        // cizí server zmizel → supervisor spustí vlastní
        wait_for(&mut rx, |s| matches!(s, ProcState::Ready { .. })).await;
        stop_tx.send(true).unwrap();
        task.await.unwrap();
        assert_eq!(*rx.borrow(), ProcState::Stopped);
        // vlastní proces po zastavení neběží
        assert!(reqwest::get(&url).await.is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn pause_stops_process_and_resume_starts_it_again() {
        let Some(py) = python() else { return };
        let dir = std::env::temp_dir().join(format!("golem-sup-pause-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = spec(&py, free_port(), 0.0, &dir);
        let url = s.health_url.clone();
        let policy = RestartPolicy {
            max_restarts: 0, // odložení se nesmí počítat jako pád
            ..fast_policy()
        };
        let (sup, mut rx) = Supervisor::new(s, policy, None);
        let ctl = sup.control();
        let (stop_tx, stop_rx) = watch::channel(false);
        let task = tokio::spawn(sup.run(stop_rx));
        for _ in 0..2 {
            wait_for(&mut rx, |s| matches!(s, ProcState::Ready { .. })).await;
            ctl.pause("GPU má trénink");
            let paused = wait_for(&mut rx, |s| matches!(s, ProcState::Paused { .. })).await;
            assert!(format!("{paused:?}").contains("trénink"));
            assert!(reqwest::get(&url).await.is_err(), "proces neběží");
            ctl.resume();
        }
        // odložení uprostřed startu a konec démona v odloženém stavu
        wait_for(&mut rx, |s| matches!(s, ProcState::Starting { .. })).await;
        ctl.pause("znovu");
        wait_for(&mut rx, |s| matches!(s, ProcState::Paused { .. })).await;
        stop_tx.send(true).unwrap();
        task.await.unwrap();
        assert_eq!(*rx.borrow(), ProcState::Stopped);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
