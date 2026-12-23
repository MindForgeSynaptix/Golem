//! Příkazy shellu na pozadí (docs/04 kap. 3 a 11): `shell {background: true}` spustí příkaz
//! (dev server, dlouhý build, testy) a vrátí hned. Výstup se průběžně ukládá (posledních
//! `BUF_CHARS` znaků), nástroj `shell_job` ho čte, vypisuje úlohy a ukončuje je.
//!
//! - Každá úloha běží ve vlastním Job Objectu jako běžný `shell`: ukončení, časový limit
//!   (výchozí 1 h, nejvýš 24 h) i konec procesu GOLEMu zabijí celý strom procesů.
//! - Doběhnutí se doručí do relace jako poznámka runtime (`BackgroundTasks`, bez čekání před
//!   koncem tahu) a démon z něj udělá notifikaci.
//! - Nejvýš `MAX_RUNNING` běžících úloh na relaci.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use golem_types::Risk;
use serde::Deserialize;
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};

use crate::background::{BackgroundTasks, Finished};
use crate::sandbox::{JobLimits, Sandbox};
use crate::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec, parse_args, truncate_middle};

pub const DEFAULT_BG_TIMEOUT_S: u64 = 3600;
pub const MAX_BG_TIMEOUT_S: u64 = 86_400;
const MAX_RUNNING: usize = 4;
const BUF_CHARS: usize = 200_000;
const READ_CHARS: usize = 12_000;
/// Jak dlouho po spuštění čekat na první výstup (okamžitá chyba, adresa serveru).
const STARTUP_WAIT: Duration = Duration::from_millis(2500);

#[derive(Debug, Clone, PartialEq)]
pub enum JobState {
    Running,
    Exited(i32),
    TimedOut,
    Killed,
}

impl JobState {
    fn label(&self) -> String {
        match self {
            JobState::Running => "běží".into(),
            JobState::Exited(c) => format!("skončil, exit code {c}"),
            JobState::TimedOut => "ukončen po časovém limitu".into(),
            JobState::Killed => "ukončen (shell_job kill)".into(),
        }
    }
}

struct Output {
    text: String,
    /// Znaků zahozených ze začátku (kvůli limitu bufferu).
    dropped: usize,
    /// Pozice (od začátku výstupu), odkud čte příští `output`.
    read: usize,
}

impl Output {
    fn push(&mut self, line: &str) {
        self.text.push_str(line);
        let len = self.text.chars().count();
        if len > BUF_CHARS {
            let cut = len - BUF_CHARS;
            let byte = self.text.char_indices().nth(cut).map_or(self.text.len(), |(i, _)| i);
            self.text.drain(..byte);
            self.dropped += cut;
        }
    }

    fn total(&self) -> usize {
        self.dropped + self.text.chars().count()
    }

    /// Nový výstup od posledního čtení (a posune čtení).
    fn take_new(&mut self) -> (String, usize) {
        let start = self.read.max(self.dropped);
        let skipped = start - self.read;
        let new: String = self.text.chars().skip(start - self.dropped).collect();
        self.read = self.total();
        (new, skipped)
    }

    fn tail(&self, n: usize) -> String {
        let len = self.text.chars().count();
        self.text.chars().skip(len.saturating_sub(n)).collect()
    }
}

struct Job {
    id: String,
    session: String,
    command: String,
    pid: u32,
    started: Instant,
    state: Mutex<JobState>,
    out: Mutex<Output>,
    kill: tokio::sync::Notify,
    changed: tokio::sync::Notify,
    /// Skončil během úvodního čekání: výsledek už nese odpověď nástroje (bez doručení a notifikace).
    early_exit: std::sync::atomic::AtomicBool,
}

impl Job {
    fn state(&self) -> JobState {
        self.state.lock().map(|s| s.clone()).unwrap_or(JobState::Killed)
    }
}

/// Evidence příkazů na pozadí (jedna na proces).
#[derive(Default)]
pub struct ShellJobs {
    jobs: Mutex<HashMap<String, Arc<Job>>>,
}

impl ShellJobs {
    pub fn global() -> Arc<Self> {
        static G: OnceLock<Arc<ShellJobs>> = OnceLock::new();
        G.get_or_init(|| Arc::new(Self::default())).clone()
    }

    fn of_session(&self, session: &str) -> Vec<Arc<Job>> {
        let mut v: Vec<Arc<Job>> = self
            .jobs
            .lock()
            .map(|j| j.values().filter(|j| j.session == session).cloned().collect())
            .unwrap_or_default();
        v.sort_by_key(|j| j.started);
        v
    }

    /// Všechny příkazy (napříč relacemi) pro přehled v UI, nejnovější první.
    pub fn overview(&self) -> Vec<serde_json::Value> {
        let mut v: Vec<Arc<Job>> =
            self.jobs.lock().map(|j| j.values().cloned().collect()).unwrap_or_default();
        v.sort_by_key(|j| std::cmp::Reverse(j.started));
        v.iter()
            .map(|j| {
                let state = j.state();
                json!({
                    "id": j.id, "session_id": j.session, "command": j.command, "pid": j.pid,
                    "running": state == JobState::Running, "state": state.label(),
                    "elapsed_s": j.started.elapsed().as_secs(),
                    "tail": j.out.lock().map(|o| o.tail(4000)).unwrap_or_default(),
                })
            })
            .collect()
    }

    /// Ukončí běžící příkaz i s jeho procesy; `false` = takový neběží.
    pub fn stop(&self, id: &str) -> bool {
        let job = self.jobs.lock().ok().and_then(|j| j.get(id).cloned());
        match job {
            Some(j) if j.state() == JobState::Running => {
                j.kill.notify_one();
                true
            }
            _ => false,
        }
    }

    fn get(&self, session: &str, id: &str) -> Option<Arc<Job>> {
        self.jobs.lock().ok()?.get(id).filter(|j| j.session == session).cloned()
    }

    /// Spustí příkaz na pozadí. `cmd` už má nastavenou složku a prostředí.
    pub async fn spawn(
        self: &Arc<Self>,
        mut cmd: tokio::process::Command,
        command: &str,
        session: &str,
        limits: JobLimits,
        timeout_s: u64,
        bg: Arc<BackgroundTasks>,
    ) -> Result<ToolOutput, ToolError> {
        let running = self.of_session(session).iter().filter(|j| j.state() == JobState::Running).count();
        if running >= MAX_RUNNING {
            return Err(ToolError::Failed(format!(
                "na pozadí už běží {running} příkazy (limit {MAX_RUNNING}) – nejdřív nějaký ukonči: shell_job {{\"action\": \"kill\", \"id\": …}}"
            )));
        }
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| ToolError::Failed(format!("nelze spustit shell: {e}")))?;
        let pid = child.id().unwrap_or(0);
        let sandbox = match Sandbox::attach(limits, pid) {
            Ok(s) => s,
            Err(e) => {
                let _ = child.start_kill();
                return Err(ToolError::Failed(format!("nelze přiřadit proces do sandboxu: {e}")));
            }
        };
        let id = bg.new_id_with("sh");
        let job = Arc::new(Job {
            id: id.clone(),
            session: session.to_string(),
            command: command.to_string(),
            pid,
            started: Instant::now(),
            state: Mutex::new(JobState::Running),
            out: Mutex::new(Output { text: String::new(), dropped: 0, read: 0 }),
            kill: tokio::sync::Notify::new(),
            changed: tokio::sync::Notify::new(),
            early_exit: std::sync::atomic::AtomicBool::new(false),
        });
        if let Ok(mut j) = self.jobs.lock() {
            j.insert(id.clone(), job.clone());
        }
        let label = truncate_middle(command, 120);
        bg.started_with(session, &id, &label, false);

        let readers = [
            child.stdout.take().map(|s| reader(s, job.clone(), "")),
            child.stderr.take().map(|s| reader(s, job.clone(), "[stderr] ")),
        ];
        let j = job.clone();
        let session_s = session.to_string();
        tokio::spawn(async move {
            let state = tokio::select! {
                r = child.wait() => JobState::Exited(r.ok().and_then(|s| s.code()).unwrap_or(-1)),
                _ = tokio::time::sleep(Duration::from_secs(timeout_s)) => JobState::TimedOut,
                _ = j.kill.notified() => JobState::Killed,
            };
            // ukončí i procesy, které příkaz nechal běžet (zavře roury → readery doběhnou)
            if matches!(state, JobState::Exited(_)) {
                let _ = sandbox.finish();
            } else {
                sandbox.kill_all();
                let _ = child.start_kill();
            }
            for r in readers.into_iter().flatten() {
                let _ = tokio::time::timeout(Duration::from_secs(5), r).await;
            }
            // před stavem: kdo uvidí „skončil“, uvidí i tenhle příznak
            let early = j.started.elapsed() < STARTUP_WAIT;
            j.early_exit.store(early, std::sync::atomic::Ordering::SeqCst);
            if let Ok(mut s) = j.state.lock() {
                *s = state.clone();
            }
            j.changed.notify_waiters();
            let tail = j.out.lock().map(|o| o.tail(4000)).unwrap_or_default();
            let ok = matches!(state, JobState::Exited(0));
            let text = format!(
                "{} po {}; poslední výstup:\n{}",
                state.label(),
                human(j.started.elapsed()),
                if tail.trim().is_empty() { "(bez výstupu)".into() } else { tail }
            );
            bg.finish(
                &session_s,
                Finished {
                    id: j.id.clone(),
                    kind: "shell".into(),
                    label: truncate_middle(&j.command, 120),
                    output: ToolOutput::text(ok, text),
                    quiet: state == JobState::Killed || early,
                },
            );
        });

        // chvíli počkat: okamžitá chyba nebo první řádky (adresa serveru)
        let deadline = tokio::time::Instant::from_std(job.started + STARTUP_WAIT);
        loop {
            let changed = job.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if job.state() != JobState::Running || tokio::time::timeout_at(deadline, changed).await.is_err() {
                break;
            }
        }
        let (early, _) = job.out.lock().map(|mut o| o.take_new()).unwrap_or_default();
        let st = job.state();
        // skončil až po úvodním čekání → hlásí se jako běžící, doběhnutí přijde zprávou
        let st = if job.early_exit.load(std::sync::atomic::Ordering::SeqCst) { st } else { JobState::Running };
        let mut text = if st == JobState::Running {
            format!(
                "Spuštěno na pozadí jako {id} (PID {pid}, limit {}). Běží dál, i když skončíš tah; \
                 o doběhnutí dostaneš zprávu. Výstup: shell_job {{\"action\": \"output\", \"id\": \"{id}\"}}, \
                 ukončení: shell_job {{\"action\": \"kill\", \"id\": \"{id}\"}}.\n",
                human(Duration::from_secs(timeout_s))
            )
        } else {
            format!("Příkaz {id} skončil hned ({}).\n", st.label())
        };
        if !early.trim().is_empty() {
            text.push_str(&format!("--- výstup ---\n{}\n", truncate_middle(early.trim_end(), READ_CHARS)));
        }
        Ok(ToolOutput::text(!matches!(st, JobState::Exited(c) if c != 0), text))
    }
}

fn reader<R: AsyncRead + Unpin + Send + 'static>(r: R, job: Arc<Job>, prefix: &'static str) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut lines = BufReader::new(r);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match lines.read_until(b'\n', &mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&buf);
                    if let Ok(mut o) = job.out.lock() {
                        o.push(&format!("{prefix}{line}"));
                    }
                    job.changed.notify_waiters();
                }
            }
        }
    })
}

fn human(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min", s / 60),
        _ => format!("{} h {} min", s / 3600, s % 3600 / 60),
    }
}

/// Nástroj `shell_job`: výpis, výstup a ukončení příkazů na pozadí této relace.
pub struct ShellJobTool(ToolSpec, Arc<ShellJobs>);

impl ShellJobTool {
    pub fn new(jobs: Arc<ShellJobs>) -> Self {
        Self(
            ToolSpec {
                name: "shell_job".into(),
                description: "Příkazy spuštěné přes shell s background: true. action \"list\" vypíše \
                    úlohy relace, \"output\" vrátí nový výstup od posledního čtení a stav (wait_s: \
                    počkat až N s na nový výstup nebo konec), \"kill\" ukončí úlohu i s jejími procesy."
                    .into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "action": {"type": "string", "enum": ["list", "output", "kill"]},
                        "id": {"type": "string", "description": "id úlohy (sh-1…); u output a kill"},
                        "wait_s": {"type": "integer", "minimum": 0, "maximum": 60,
                                   "description": "output: počkat na nový výstup nebo konec (výchozí 0)"}
                    },
                    "required": ["action"]
                }),
                risk: Risk::Low,
                read_only: false,
                taints_context: false,
                core: true,
                timeout_s: 90,
                gpu_lease: None,
            },
            jobs,
        )
    }
}

#[derive(Deserialize)]
struct JobArgs {
    action: String,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    wait_s: Option<u64>,
}

#[async_trait]
impl Tool for ShellJobTool {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }

    async fn run(&self, args: serde_json::Value, ctx: &mut ToolContext) -> Result<ToolOutput, ToolError> {
        let a: JobArgs = parse_args(args)?;
        let session = ctx.session_id.as_ref().map(|s| s.0.clone()).unwrap_or_default();
        let job = |id: &Option<String>| -> Result<Arc<Job>, ToolError> {
            let id = id.as_deref().ok_or_else(|| ToolError::InvalidArgs("chybí id úlohy".into()))?;
            self.1
                .get(&session, id)
                .ok_or_else(|| ToolError::Failed(format!("úloha {id} v této relaci není (shell_job {{\"action\": \"list\"}})")))
        };
        match a.action.as_str() {
            "list" => {
                let jobs = self.1.of_session(&session);
                if jobs.is_empty() {
                    return Ok(ToolOutput::text(true, "Na pozadí nic neběží."));
                }
                let mut t = String::new();
                for j in jobs {
                    let total = j.out.lock().map(|o| o.total()).unwrap_or(0);
                    t.push_str(&format!(
                        "{}  {}  {}  ({} znaků výstupu, PID {})\n  {}\n",
                        j.id,
                        j.state().label(),
                        human(j.started.elapsed()),
                        total,
                        j.pid,
                        truncate_middle(&j.command, 200)
                    ));
                }
                Ok(ToolOutput::text(true, t))
            }
            "output" => {
                let j = job(&a.id)?;
                let wait = Duration::from_secs(a.wait_s.unwrap_or(0).min(60));
                if !wait.is_zero() && j.state() == JobState::Running {
                    let has_new = j.out.lock().map(|o| o.total() > o.read).unwrap_or(false);
                    if !has_new {
                        let _ = tokio::time::timeout(wait, j.changed.notified()).await;
                        // krátce dosbírat další řádky téže dávky
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                }
                let (new, skipped) = j.out.lock().map(|mut o| o.take_new()).unwrap_or_default();
                let mut t = format!("{}: {} ({})\n", j.id, j.state().label(), human(j.started.elapsed()));
                if skipped > 0 {
                    t.push_str(&format!("(… {skipped} starších znaků už není v bufferu)\n"));
                }
                if new.trim().is_empty() {
                    t.push_str("(žádný nový výstup)\n");
                } else {
                    t.push_str(&truncate_middle(new.trim_end(), READ_CHARS));
                    t.push('\n');
                }
                Ok(ToolOutput::text(true, t))
            }
            "kill" => {
                let j = job(&a.id)?;
                if j.state() != JobState::Running {
                    return Ok(ToolOutput::text(true, format!("{} už neběží ({}).", j.id, j.state().label())));
                }
                let changed = j.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                j.kill.notify_one();
                let _ = tokio::time::timeout(Duration::from_secs(10), changed).await;
                Ok(ToolOutput::text(true, format!("{}: {}.", j.id, j.state().label())))
            }
            other => Err(ToolError::InvalidArgs(format!("neznámá akce {other} (list, output, kill)"))),
        }
    }
}
