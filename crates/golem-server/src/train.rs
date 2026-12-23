//! Trenažér v okně (docs/09): přehled specialistů, dat a modelů. Práci dělá proces `golem train`.

use anyhow::bail;
use golem_app::notify::Notification;
use golem_app::train;
use serde_json::{Value, json};

use crate::Hub;
use crate::childjob::ChildJob;

static JOB: ChildJob = ChildJob::new();

impl Hub {
    pub(crate) fn train_overview(&self) -> Value {
        let env = self.env();
        let records = train::records(env);
        let specialists: Vec<Value> = train::specialists(env)
            .into_iter()
            .map(|name| match train::specialist(env, &name) {
                Ok(s) => json!({
                    "name": name,
                    "base_model": s.base_model,
                    "labels": s.labels.keys().collect::<Vec<_>>(),
                    "test": train::test_rows(env, &s).map(|r| r.len()).unwrap_or(0),
                    "datasets": train::datasets(env, &name),
                    "runs": records.iter().filter(|r| r.specialist == name).map(|r| {
                        let mut v = json!(r);
                        v["curve"] = json!(train::curve(env, &r.id));
                        v
                    }).collect::<Vec<_>>(),
                }),
                Err(e) => json!({"name": name, "error": format!("{e:#}")}),
            })
            .collect();
        json!({"specialists": specialists, "job": JOB.snapshot(), "ready": train::ready(env).err().map(|e| e.to_string())})
    }

    /// `act`: `data`, `run`, `eval`, `resume`; `key` je jméno specialisty nebo id běhu.
    pub(crate) fn train_start(&self, act: &str, key: &str) -> anyhow::Result<Value> {
        let (label, done, failed) = match act {
            "data" => (
                "Příprava dat",
                "Trénovací data jsou připravená",
                "Příprava dat se nepovedla",
            ),
            "run" | "resume" => ("Trénink", "Model je natrénovaný", "Trénink se nepovedl"),
            "eval" => ("Měření", "Model je změřený", "Měření se nepovedlo"),
            _ => bail!("neznámá práce {act}"),
        };
        // argument nesmí vypadat jako volba příkazu
        if key.is_empty()
            || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            || key.starts_with('-')
        {
            bail!("neplatné jméno");
        }
        let me = self.me();
        let (act, key) = (act.to_string(), key.to_string());
        JOB.start(
            self.env(),
            label,
            &["train".into(), act.clone(), key.clone()],
            move |state| async move {
                let Some(hub) = me.upgrade() else { return };
                hub.skill_event("train.job", json!({"act": act, "key": key, "state": state}))
                    .await;
                let (level, head) = match state {
                    "done" => ("info", done),
                    "failed" => ("warning", failed),
                    _ => return,
                };
                hub.notifier()
                    .notify(Notification::new("train.done", level, head, ""));
            },
        )?;
        Ok(self.train_overview())
    }

    /// Trénink se zastaví po nejbližším kroku a jde na něj navázat; ostatní práce hned.
    pub(crate) fn train_stop(&self) -> Value {
        let run = train::records(self.env())
            .into_iter()
            .find(|r| r.state == "running");
        if run.is_none_or(|r| train::stop(self.env(), &r.id).is_err()) {
            JOB.stop();
        }
        self.train_overview()
    }

    pub(crate) async fn train_act(&self, id: &str, act: &str) -> anyhow::Result<Value> {
        let r = match act {
            // okno se u nedoloženého přínosu ptá podruhé
            "approve" => train::approve(self.env(), id, true)?,
            "archive" => train::archive(self.env(), id)?,
            _ => bail!("neznámá akce {act}"),
        };
        self.skill_event(
            &format!("train.{act}"),
            json!({"id": r.id, "specialist": r.specialist, "model": r.model_blake3, "by": "user"}),
        )
        .await;
        Ok(self.train_overview())
    }
}
