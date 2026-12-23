//! Sebezlepšování v desktopu a v noci (docs/07): kolo běží jako samostatný proces `golem evolve run`,
//! hub ho jen spouští, zastavuje a ukazuje jeho výstup. Přerušené kolo příště naváže.

use std::sync::Arc;
use std::time::Duration;

use anyhow::bail;
use golem_app::evolve;
use golem_app::notify::Notification;
use serde_json::{Value, json};

use crate::Hub;
use crate::childjob::ChildJob;

static ROUND: ChildJob = ChildJob::new();

impl Hub {
    pub(crate) fn evolve_overview(&self) -> Value {
        let env = self.env();
        let variants = evolve::list(env);
        let on = |k: &str| env.get(&["evolve", k]).cloned();
        json!({
            "variants": variants,
            "round": ROUND.snapshot(),
            "nightly": on("enabled").and_then(|v| v.as_bool()).unwrap_or(false),
            "cron": on("schedule_cron").and_then(|v| v.as_str().map(String::from)),
            "holdout": env.root.join("eval/holdout/tasks").is_dir(),
        })
    }

    /// Spustí jedno kolo. `hours` = nejdelší doba, jinak podle `[evolve]`.
    pub fn evolve_start(&self, hours: Option<f64>, nightly: bool) -> anyhow::Result<()> {
        let mut args = vec!["evolve".to_string(), "run".into()];
        if let Some(h) = hours {
            args.extend(["--hours".into(), h.clamp(0.1, 24.0).to_string()]);
        }
        let known: Vec<String> = evolve::list(self.env())
            .into_iter()
            .filter(|v| v.state == evolve::State::Proposed)
            .map(|v| v.id)
            .collect();
        let me = self.me();
        ROUND.start(
            self.env(),
            if nightly { "Noční kolo" } else { "Kolo" },
            &args,
            move |state| async move {
                let Some(hub) = me.upgrade() else { return };
                hub.skill_event("evolve.round", json!({"state": state, "nightly": nightly}))
                    .await;
                let fresh = evolve::list(hub.env())
                    .into_iter()
                    .filter(|v| v.state == evolve::State::Proposed && !known.contains(&v.id))
                    .collect::<Vec<_>>();
                if let Some(v) = fresh.first() {
                    hub.notifier().notify(Notification::new(
                        "evolve.proposed",
                        "info",
                        "Golem navrhuje zlepšení",
                        golem_app::notify::clip(&v.hypothesis, 200),
                    ));
                }
            },
        )
    }

    pub fn evolve_stop(&self) {
        ROUND.stop();
    }

    pub(crate) async fn evolve_act(&self, id: &str, act: &str) -> anyhow::Result<Value> {
        let v = match act {
            "approve" => evolve::deploy(self.env(), id)?,
            "canary" => evolve::start_canary(self.env(), id)?,
            "rollback" => evolve::rollback(self.env(), id, "vrátil uživatel")?,
            "dismiss" => evolve::dismiss(self.env(), id)?,
            _ => bail!("neznámá akce {act}"),
        };
        self.skill_event(
            &format!("evolve.{act}"),
            json!({"variant": v.id, "level": v.level, "target": v.target, "by": "user"}),
        )
        .await;
        Ok(self.evolve_overview())
    }

    /// Započítá dokončenou úlohu do zkoušení na části chatů a výsledek oznámí.
    pub(crate) async fn count_canary(&self, variant: Option<&str>, ok: bool) {
        match evolve::canary_result(self.env(), variant, ok) {
            Ok(None) => {}
            Ok(Some(v)) => {
                let active = v.state == evolve::State::Active;
                self.skill_event(
                    "evolve.canary",
                    json!({"variant": v.id, "deployed": active, "canary": v.canary}),
                )
                .await;
                let head = if active {
                    "Zkoušená změna se osvědčila a platí"
                } else {
                    "Zkoušená změna se neosvědčila"
                };
                self.notifier().notify(Notification::new(
                    "evolve.proposed",
                    "info",
                    head,
                    golem_app::notify::clip(&v.hypothesis, 200),
                ));
            }
            Err(e) => tracing::warn!("sebezlepšování: {e:#}"),
        }
    }

    /// Noční plán: po termínu cronu spustí kolo, když agent nepracuje, a zastaví ho, jakmile uživatel
    /// začne. Vypnuté je `[evolve] enabled = false`.
    pub async fn evolve_nightly(self: Arc<Self>, mut stop: tokio::sync::watch::Receiver<bool>) {
        let get = |k: &str| self.env().get(&["evolve", k]).cloned();
        if !get("enabled").and_then(|v| v.as_bool()).unwrap_or(false) {
            return;
        }
        let Some(cron) = get("schedule_cron").and_then(|v| v.as_str().map(String::from)) else {
            return;
        };
        let idle = get("idle_min")
            .and_then(|v| v.as_integer())
            .unwrap_or(15)
            .max(1) as u32;
        let mut due = golem_store::tasks::next_after(&cron, chrono::Local::now()).ok();
        let (mut quiet, mut started) = (0, false);
        loop {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(60)) => {}
                _ = stop.wait_for(|s| *s) => break,
            }
            let busy = self.running_session().await.is_some();
            quiet = if busy { 0 } else { quiet + 1 };
            if busy && started && ROUND.running() {
                tracing::info!("sebezlepšování: uživatel pracuje, kolo se přerušuje");
                self.evolve_stop();
                started = false;
            }
            if due.is_some_and(|d| d <= chrono::Utc::now()) && quiet >= idle && !ROUND.running() {
                match self.evolve_start(None, true) {
                    Ok(()) => started = true,
                    Err(e) => tracing::warn!("sebezlepšování: {e:#}"),
                }
                due = golem_store::tasks::next_after(&cron, chrono::Local::now()).ok();
            }
        }
        self.evolve_stop();
    }
}
