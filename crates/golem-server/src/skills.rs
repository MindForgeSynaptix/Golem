//! Dovednosti v desktopu: přehled s přínosem a použitím, schválení, vyřazení, učení z podkladů
//! a mezery ve znalostech (docs/08, docs/12 kap. 3).

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::bail;
use golem_app::skills;
use serde::Serialize;
use serde_json::{Value, json};

use crate::Hub;

/// Za kolik dní se hledají mezery.
const GAP_DAYS: i64 = 30;

/// Běžící (nebo poslední) učení. Naráz jen jedno: každé zabere tři sloty modelu.
#[derive(Clone, Serialize)]
struct Job {
    name: String,
    topic: String,
    started: chrono::DateTime<chrono::Utc>,
    log: Vec<String>,
    /// `running`, `done`, `failed`, `stopped`.
    state: &'static str,
}

type Shared = Arc<Mutex<Option<(Job, Option<tokio::task::AbortHandle>)>>>;

fn job() -> &'static Shared {
    static JOB: OnceLock<Shared> = OnceLock::new();
    JOB.get_or_init(Default::default)
}

impl Hub {
    pub(crate) async fn skills_overview(&self, project: Option<&str>) -> anyhow::Result<Value> {
        let project =
            project.map_or_else(|| self.env().root.clone(), |p| Path::new(p).to_path_buf());
        let list = skills::list(self.env(), &project, Some(&self.store())).await;
        let gaps = self
            .store()
            .knowledge_gaps(GAP_DAYS)
            .await
            .unwrap_or_default();
        let current = job().lock().unwrap().as_ref().map(|(j, _)| j.clone());
        Ok(
            json!({"skills": list, "gaps": gaps.into_iter().take(12).collect::<Vec<_>>(), "job": current}),
        )
    }

    pub(crate) async fn skill_detail(
        &self,
        name: &str,
        project: Option<&str>,
    ) -> anyhow::Result<Value> {
        let project =
            project.map_or_else(|| self.env().root.clone(), |p| Path::new(p).to_path_buf());
        let Some(s) = skills::list(self.env(), &project, None)
            .await
            .into_iter()
            .find(|s| s.name == name)
        else {
            bail!("dovednost „{name}“ neexistuje");
        };
        let text = std::fs::read_to_string(s.dir.join("SKILL.md"))?;
        let body = golem_skills::fs::split_frontmatter(&text)
            .1
            .trim()
            .to_string();
        Ok(json!({"body": body, "report": skills::report(&s.dir)}))
    }

    pub(crate) async fn skill_learn(
        &self,
        name: String,
        topic: String,
        sources: Vec<String>,
    ) -> anyhow::Result<Value> {
        skills::check_name(&name)?;
        let topic = topic.trim().to_string();
        if topic.is_empty() || sources.is_empty() {
            bail!("chybí téma nebo podklady");
        }
        if job()
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|(j, _)| j.state == "running")
        {
            bail!("jedno učení už běží, počkej, nebo ho zastav");
        }
        // podklady se přečtou hned, ať se překlep v cestě ukáže ve formuláři
        let texts = skills::load_sources(self.env(), &sources).await?;
        let shared = job().clone();
        *shared.lock().unwrap() = Some((
            Job {
                name: name.clone(),
                topic: topic.clone(),
                started: chrono::Utc::now(),
                log: vec![],
                state: "running",
            },
            None,
        ));
        let env = self.env().clone();
        let bus = self.me();
        let log_to = shared.clone();
        let handle = tokio::spawn(async move {
            let log = |line: String| {
                if let Some((j, _)) = log_to.lock().unwrap().as_mut() {
                    j.log.push(line);
                }
            };
            let cfg = skills::learn_config(&env);
            let r = skills::learn(&env, &name, &topic, &texts, &cfg, &log).await;
            let (state, line) = match &r {
                Ok((_, l)) if l.report.ab.helps() => {
                    ("done", "hotovo, dovednost čeká na schválení".to_string())
                }
                Ok(_) => ("done", "hotovo, ale měření přínos nepotvrdilo".to_string()),
                Err(e) => ("failed", format!("{e:#}")),
            };
            log(line.clone());
            if let Some((j, _)) = log_to.lock().unwrap().as_mut() {
                j.state = state;
            }
            if let Some(hub) = bus.upgrade() {
                hub.skill_event(
                    "skill.proposed",
                    json!({"name": name, "state": state, "note": line}),
                )
                .await;
            }
        });
        if let Some((_, h)) = shared.lock().unwrap().as_mut() {
            *h = Some(handle.abort_handle());
        }
        self.skills_overview(None).await
    }

    pub(crate) async fn skill_learn_stop(&self) -> anyhow::Result<Value> {
        if let Some((j, h)) = job().lock().unwrap().as_mut()
            && j.state == "running"
        {
            if let Some(h) = h.take() {
                h.abort();
            }
            j.state = "stopped";
            // odpovědi modelu zůstaly uložené, stejné zadání naváže
            j.log
                .push("zastaveno; stejné zadání naváže tam, kde skončilo".into());
        }
        self.skills_overview(None).await
    }

    pub(crate) async fn skill_approve(
        &self,
        name: &str,
        force: bool,
        project: Option<&str>,
    ) -> anyhow::Result<Value> {
        skills::approve(self.env(), name, force)?;
        self.skill_event(
            "skill.approved",
            json!({"name": name, "force": force, "by": "user"}),
        )
        .await;
        self.skills_overview(project).await
    }

    pub(crate) async fn skill_retire(
        &self,
        name: &str,
        project: Option<&str>,
    ) -> anyhow::Result<Value> {
        skills::retire(self.env(), name)?;
        self.skill_event("skill.retired", json!({"name": name, "by": "user"}))
            .await;
        self.skills_overview(project).await
    }
}
