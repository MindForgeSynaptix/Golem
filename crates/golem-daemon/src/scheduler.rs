//! Plánovač (docs/01 kap. 3, docs/04 kap. 11): každých `tick_s` sekund spustí úlohy, jejichž
//! termín nastal (`golem cron`). Úlohy běží po jedné (jedno GPU) jako headless `golem`; když
//! hlídaný LLM není připravený, termín počká. Zmeškané termíny se slijí do jednoho běhu.

use std::sync::Arc;
use std::time::Duration;

use golem_store::{Executor, SqliteStore};
use tokio::sync::watch;

pub struct Scheduler {
    pub store: Arc<SqliteStore>,
    pub executor: Executor,
    pub tick: Duration,
    /// Stav démona (`/status`); `None` = LLM nehlídáme (běží ručně/jinde).
    pub status: Option<watch::Receiver<serde_json::Value>>,
    /// Výsledky běhů pro oznámení (Telegram).
    pub notify: Option<tokio::sync::broadcast::Sender<serde_json::Value>>,
}

/// Je hlídaný LLM připravený přijímat požadavky?
pub fn llm_ready(status: &serde_json::Value) -> bool {
    matches!(
        status["llm"]["state"].as_str(),
        Some("ready") | Some("external")
    )
}

impl Scheduler {
    pub async fn run(self, mut shutdown: watch::Receiver<bool>) {
        tracing::info!(
            "plánovač úloh: kontrola každých {} s, program {}",
            self.tick.as_secs(),
            self.executor.golem_exe.display()
        );
        let mut waiting_logged = false;
        loop {
            tokio::select! {
                _ = tokio::time::sleep(self.tick) => {}
                _ = shutdown.changed() => return,
            }
            if *shutdown.borrow() {
                return;
            }
            let due = match self.store.due_tasks(chrono::Utc::now()).await {
                Ok(d) => d,
                Err(e) => {
                    tracing::warn!("plánovač: {e}");
                    continue;
                }
            };
            if due.is_empty() {
                continue;
            }
            if let Some(st) = &self.status
                && !llm_ready(&st.borrow())
            {
                if !waiting_logged {
                    tracing::info!("plánovač: {} úloh čeká, až bude LLM připravený", due.len());
                    waiting_logged = true;
                }
                continue;
            }
            waiting_logged = false;
            for task in due {
                if *shutdown.borrow() {
                    return;
                }
                tracing::info!(
                    "plánovač: spouštím úlohu {} {}",
                    task.id,
                    task.name.as_deref().unwrap_or("")
                );
                // běh se při ukončení démona zruší (kill_on_drop)
                let run = tokio::select! {
                    r = self.executor.run(&self.store, &task) => r,
                    _ = shutdown.changed() => return,
                };
                tracing::info!(
                    "plánovač: úloha {} → {} za {:.0} s{}",
                    task.id,
                    run.status,
                    run.elapsed_s,
                    run.result_file
                        .as_ref()
                        .map(|f| format!(" · {}", f.display()))
                        .unwrap_or_default()
                );
                if let Some(tx) = &self.notify {
                    let _ = tx.send(serde_json::json!({
                        "task_id": task.id, "name": task.name, "status": run.status,
                        "elapsed_s": run.elapsed_s, "final_text": run.final_text,
                        "error": run.error, "session_id": run.session_id,
                    }));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readiness_from_status() {
        assert!(llm_ready(&serde_json::json!({"llm": {"state": "ready", "pid": 1}})));
        assert!(llm_ready(&serde_json::json!({"llm": {"state": "external"}})));
        assert!(!llm_ready(&serde_json::json!({"llm": {"state": "starting"}})));
        assert!(!llm_ready(&serde_json::json!({"llm": {"state": "failed"}})));
    }
}
