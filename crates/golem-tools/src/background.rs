//! Úlohy na pozadí (docs/04 kap. 4 a 11): subagenti (`task {background: true}`) a příkazy
//! shellu (`shell {background: true}`). Nástroj vrátí hned, úloha běží dál a její výsledek se
//! doručí do relace na začátku dalšího tahu (runner).
//!
//! - Na subagenty (`wait = true`) runner před koncem tahu počká – žádná práce nezůstane
//!   osiřelá.
//! - Na příkazy shellu (`wait = false`) nečeká: dev server neskončí nikdy. Doběhnou-li, výsledek
//!   se doručí, jakmile relace pokračuje.
//!
//! Evidence je jedna na proces (`global()`), úlohy se řadí podle relace (rodiče). Doběhnutí se
//! navíc vysílá (`subscribe`), aby démon mohl poslat notifikaci.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::ToolOutput;

/// Doběhlá úloha na pozadí.
#[derive(Debug, Clone)]
pub struct Finished {
    pub id: String,
    /// `subagent` nebo `shell`.
    pub kind: String,
    /// Popis pro model a notifikace: jméno subagenta, příkaz shellu.
    pub label: String,
    pub output: ToolOutput,
    /// Úlohu ukončil sám agent (`shell_job kill`) – nedoručuje se.
    pub quiet: bool,
}

#[derive(Default)]
struct ParentState {
    /// (id, label, čekat před koncem tahu)
    pending: Vec<(String, String, bool)>,
    done: Vec<Finished>,
}

/// Evidence úloh na pozadí podle relace rodiče.
pub struct BackgroundTasks {
    state: Mutex<HashMap<String, ParentState>>,
    notify: tokio::sync::Notify,
    next: AtomicU32,
    events: tokio::sync::broadcast::Sender<(String, Finished)>,
}

impl Default for BackgroundTasks {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            notify: tokio::sync::Notify::new(),
            next: AtomicU32::new(0),
            events: tokio::sync::broadcast::channel(64).0,
        }
    }
}

impl BackgroundTasks {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sdílená evidence procesu (runtime agentů i nástroj shell).
    pub fn global() -> Arc<Self> {
        static G: OnceLock<Arc<BackgroundTasks>> = OnceLock::new();
        G.get_or_init(|| Arc::new(Self::new())).clone()
    }

    /// Nové id úlohy (`bg-1`, `bg-2`…).
    pub fn new_id(&self) -> String {
        self.new_id_with("bg")
    }

    /// Nové id s předponou (`sh-3`); čísla jsou společná, takže se ids nepletou.
    pub fn new_id_with(&self, prefix: &str) -> String {
        format!("{prefix}-{}", self.next.fetch_add(1, Ordering::Relaxed) + 1)
    }

    /// Subagent na pozadí (runner na něj před koncem tahu počká).
    pub fn started(&self, parent: &str, id: &str, label: &str) {
        self.started_with(parent, id, label, true);
    }

    pub fn started_with(&self, parent: &str, id: &str, label: &str, wait: bool) {
        if let Ok(mut s) = self.state.lock() {
            s.entry(parent.to_string())
                .or_default()
                .pending
                .push((id.to_string(), label.to_string(), wait));
        }
    }

    /// Doběhnutí subagenta.
    pub fn finished(&self, parent: &str, id: &str, label: &str, output: ToolOutput) {
        self.finish(
            parent,
            Finished {
                id: id.to_string(),
                kind: "subagent".into(),
                label: label.to_string(),
                output,
                quiet: false,
            },
        );
    }

    pub fn finish(&self, parent: &str, f: Finished) {
        if let Ok(mut s) = self.state.lock() {
            let st = s.entry(parent.to_string()).or_default();
            st.pending.retain(|(i, _, _)| *i != f.id);
            if !f.quiet {
                st.done.push(f.clone());
            }
        }
        let _ = self.events.send((parent.to_string(), f));
        self.notify.notify_waiters();
    }

    /// Doběhnutí úloh (relace rodiče, úloha) – pro notifikace.
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<(String, Finished)> {
        self.events.subscribe()
    }

    /// Výsledky připravené k doručení (vyjme je).
    pub fn take(&self, parent: &str) -> Vec<Finished> {
        self.state
            .lock()
            .ok()
            .and_then(|mut s| s.get_mut(parent).map(|st| std::mem::take(&mut st.done)))
            .unwrap_or_default()
    }

    /// Běžící úlohy, na které se čeká před koncem tahu: (id, label).
    pub fn pending(&self, parent: &str) -> Vec<(String, String)> {
        self.state
            .lock()
            .ok()
            .and_then(|s| {
                s.get(parent).map(|st| {
                    st.pending
                        .iter()
                        .filter(|(_, _, w)| *w)
                        .map(|(i, l, _)| (i.clone(), l.clone()))
                        .collect()
                })
            })
            .unwrap_or_default()
    }

    /// Vše, co běží, napříč relacemi: (relace, id, popis).
    pub fn all_pending(&self) -> Vec<(String, String, String)> {
        let Ok(s) = self.state.lock() else {
            return vec![];
        };
        s.iter()
            .flat_map(|(p, st)| {
                st.pending
                    .iter()
                    .map(move |(i, l, _)| (p.clone(), i.clone(), l.clone()))
            })
            .collect()
    }

    fn ready(&self, parent: &str) -> bool {
        self.state
            .lock()
            .ok()
            .and_then(|s| {
                s.get(parent)
                    .map(|st| !st.done.is_empty() || !st.pending.iter().any(|(_, _, w)| *w))
            })
            .unwrap_or(true)
    }

    /// Počká, až je k dispozici aspoň jeden výsledek (nebo nic, na co se čeká, neběží);
    /// false = timeout.
    pub async fn wait(&self, parent: &str, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.ready(parent) {
                return true;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return self.ready(parent);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn deliver_and_wait() {
        let bg = Arc::new(BackgroundTasks::new());
        assert!(
            bg.wait("p", Duration::from_millis(10)).await,
            "nic neběží → hned"
        );
        let id = bg.new_id();
        bg.started("p", &id, "planner");
        assert_eq!(bg.pending("p").len(), 1);
        assert!(
            !bg.wait("p", Duration::from_millis(50)).await,
            "běží → timeout"
        );
        let mut rx = bg.subscribe();
        let b2 = bg.clone();
        let id2 = id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            b2.finished("p", &id2, "planner", ToolOutput::text(true, "hotovo"));
        });
        assert!(bg.wait("p", Duration::from_secs(5)).await);
        let done = bg.take("p");
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].id, "bg-1");
        assert_eq!(rx.recv().await.unwrap().1.label, "planner");
        assert!(bg.take("p").is_empty());
        assert!(bg.pending("p").is_empty());
        assert!(bg.take("jiná").is_empty());
    }

    #[tokio::test]
    async fn shell_jobs_do_not_block_and_quiet_is_not_delivered() {
        let bg = BackgroundTasks::new();
        let id = bg.new_id_with("sh");
        assert_eq!(id, "sh-1");
        bg.started_with("p", &id, "npm run dev", false);
        assert!(bg.pending("p").is_empty(), "na shell se nečeká");
        assert!(bg.wait("p", Duration::from_millis(10)).await);
        bg.finish(
            "p",
            Finished { id: id.clone(), kind: "shell".into(), label: "x".into(), output: ToolOutput::text(true, ""), quiet: true },
        );
        assert!(bg.take("p").is_empty(), "ukončené agentem se nedoručuje");
    }
}
