//! Dlouhá práce spuštěná z okna jako samostatný proces `golem …` (sebezlepšování, trénink).
//! Hub ho spustí, ukazuje jeho výstup a umí ho zastavit i s potomky.

use std::sync::{Arc, Mutex};

use anyhow::{Context, bail};
use golem_app::GolemEnv;
use golem_tools::sandbox::{Job, JobLimits};
use serde::Serialize;
use tokio::io::{AsyncBufReadExt, BufReader};

/// Kolik posledních řádků výstupu se drží pro okno.
const LOG_LINES: usize = 200;

#[derive(Clone, Serialize)]
pub(crate) struct Run {
    pub label: String,
    pub started: chrono::DateTime<chrono::Utc>,
    /// `running`, `done`, `failed`, `stopped`.
    pub state: &'static str,
    pub log: Vec<String>,
}

struct Slot {
    run: Run,
    stop: Arc<tokio::sync::Notify>,
}

/// Jedno místo pro jednu práci; další se spustí až po skončení předchozí.
pub(crate) struct ChildJob(Mutex<Option<Slot>>);

impl ChildJob {
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }

    pub fn running(&self) -> bool {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|s| s.run.state == "running")
    }

    pub fn snapshot(&self) -> Option<Run> {
        self.0.lock().unwrap().as_ref().map(|s| s.run.clone())
    }

    pub fn stop(&self) {
        if let Some(s) = self
            .0
            .lock()
            .unwrap()
            .as_ref()
            .filter(|s| s.run.state == "running")
        {
            s.stop.notify_one();
        }
    }

    /// Spustí `golem <args>`; `ended` dostane výsledný stav.
    pub fn start<F>(
        &'static self,
        env: &GolemEnv,
        label: &str,
        args: &[String],
        ended: impl FnOnce(&'static str) -> F + Send + 'static,
    ) -> anyhow::Result<()>
    where
        F: Future<Output = ()> + Send,
    {
        let exe = std::env::current_exe()?.with_file_name(if cfg!(windows) {
            "golem.exe"
        } else {
            "golem"
        });
        if !exe.is_file() {
            bail!(
                "vedle démona chybí {}",
                exe.file_name().unwrap_or_default().to_string_lossy()
            );
        }
        let mut place = self.0.lock().unwrap();
        if place.as_ref().is_some_and(|s| s.run.state == "running") {
            bail!("jedna taková práce už běží");
        }
        let mut cmd = tokio::process::Command::new(&exe);
        cmd.args(args)
            .current_dir(&env.root)
            .env("GOLEM_HOME", &env.root)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = cmd.spawn().context("práce se nespustila")?;
        // celý strom procesů skončí s prací nebo s démonem
        let job = Job::new(JobLimits {
            memory_mb: None,
            ui_restrictions: false,
        })?;
        if let Some(pid) = child.id() {
            job.assign_pid(pid)?;
        }
        let stop = Arc::new(tokio::sync::Notify::new());
        *place = Some(Slot {
            run: Run {
                label: label.into(),
                started: chrono::Utc::now(),
                state: "running",
                log: vec![],
            },
            stop: stop.clone(),
        });
        drop(place);
        let mut readers = vec![];
        for pipe in [
            child
                .stdout
                .take()
                .map(|p| Box::new(p) as Box<dyn tokio::io::AsyncRead + Send + Unpin>),
            child.stderr.take().map(|p| Box::new(p) as _),
        ]
        .into_iter()
        .flatten()
        {
            readers.push(tokio::spawn(async move {
                let mut lines = BufReader::new(pipe).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if line.trim().is_empty() {
                        continue;
                    }
                    if let Some(s) = self.0.lock().unwrap().as_mut() {
                        if s.run.log.len() >= LOG_LINES {
                            s.run.log.remove(0);
                        }
                        s.run.log.push(line);
                    }
                }
            }));
        }
        tokio::spawn(async move {
            let state = tokio::select! {
                r = child.wait() => if r.is_ok_and(|s| s.success()) { "done" } else { "failed" },
                _ = stop.notified() => {
                    job.terminate(1);
                    let _ = child.wait().await;
                    "stopped"
                }
            };
            drop(job);
            // důvod chyby bývá na posledním řádku, stav proto až po dočtení výstupu
            for r in readers {
                let _ = tokio::time::timeout(std::time::Duration::from_secs(5), r).await;
            }
            if let Some(s) = self.0.lock().unwrap().as_mut() {
                s.run.state = state;
            }
            ended(state).await;
        });
        Ok(())
    }
}
