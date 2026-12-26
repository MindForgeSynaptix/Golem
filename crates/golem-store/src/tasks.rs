//! Plánované úlohy (docs/04 kap. 11, docs/13 tabulka `tasks`): „každé ráno shrň …“.
//! Úloha = cron výraz + zadání pro agenta nad projektem. Spouští ji démon (scheduler) nebo
//! `golem cron run`; běh je samostatný headless `golem` (vlastní relace, bez terminálu, takže
//! akce, na které se policy ptá, se zamítnou). Zmeškané termíny (démon neběžel) se slijí do
//! jednoho běhu při dalším spuštění.

use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use chrono::{DateTime, Local, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::SqliteStore;
use golem_bus::{EventStore, StoreError};
use golem_types::Event;

/// Co a kdy úloha dělá.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskSpec {
    /// Cron výraz (5 polí, místní čas) nebo `@daily`, `@hourly`…
    pub schedule: String,
    pub prompt: String,
    pub project: String,
    /// Režim oprávnění (ask, plan, accept-edits, auto).
    pub mode: String,
    pub profile: String,
    /// 0 = bez omezení. Úlohy uložené do 1.4.0 měly pod `max_turns` výchozích 40, ta už neplatí.
    #[serde(default, rename = "turn_limit")]
    pub max_turns: u32,
    /// Místo zadání spustit workflow tohoto jména (`golem workflow run`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct TaskRecord {
    pub id: String,
    pub kind: String,
    pub name: Option<String>,
    pub spec: Option<TaskSpec>,
    pub state: String,
    pub next_run: Option<DateTime<Utc>>,
    pub last_run: Option<DateTime<Utc>>,
    pub last_status: Option<String>,
    pub created_at: String,
    /// Specifikace jako JSON (u běhů workflow jiný tvar než `TaskSpec`).
    pub raw_spec: serde_json::Value,
    /// Stav rozpracované úlohy (běh workflow).
    pub checkpoint: Option<serde_json::Value>,
}

/// Režimy, ve kterých smí plánovaná úloha běžet (sandbox-yolo jen ručně).
pub const TASK_MODES: [&str; 4] = ["ask", "plan", "accept-edits", "auto"];

/// Další termín po `after` (místní čas).
pub fn next_after(schedule: &str, after: DateTime<Local>) -> Result<DateTime<Utc>, String> {
    let cron = croner::Cron::from_str(schedule.trim())
        .map_err(|e| format!("neplatný cron výraz „{schedule}“: {e}"))?;
    cron.find_next_occurrence(&after, false)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|e| format!("cron „{schedule}“ nemá další termín: {e}"))
}

/// Lidský popis výrazu (anglicky z croneru) – pro výpis.
pub fn describe(schedule: &str) -> String {
    croner::Cron::from_str(schedule.trim())
        .map(|c| c.describe())
        .unwrap_or_default()
}

fn backend(e: impl std::fmt::Display) -> StoreError {
    StoreError::Backend(e.to_string())
}

fn ts(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn parse_ts(s: Option<String>) -> Option<DateTime<Utc>> {
    s.and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
        .map(|t| t.with_timezone(&Utc))
}

fn row_to_task(r: &sqlx::sqlite::SqliteRow) -> TaskRecord {
    let raw: serde_json::Value = serde_json::from_str(&r.get::<String, _>("spec")).unwrap_or_default();
    TaskRecord {
        id: r.get("id"),
        kind: r.get("kind"),
        name: r.get("name"),
        spec: serde_json::from_value(raw.clone()).ok(),
        raw_spec: raw,
        checkpoint: r
            .get::<Option<String>, _>("checkpoint")
            .and_then(|c| serde_json::from_str(&c).ok()),
        state: r.get("state"),
        next_run: parse_ts(r.get("next_run")),
        last_run: parse_ts(r.get("last_run")),
        last_status: r.get("last_status"),
        created_at: r.get("created_at"),
    }
}

fn check_spec(spec: &TaskSpec) -> Result<(), StoreError> {
    if !TASK_MODES.contains(&spec.mode.as_str()) {
        return Err(StoreError::Backend(format!(
            "režim {} pro plánovanou úlohu nejde (jen {})",
            spec.mode,
            TASK_MODES.join(", ")
        )));
    }
    if spec.prompt.trim().is_empty() && spec.workflow.is_none() {
        return Err(StoreError::Backend("prázdné zadání".into()));
    }
    Ok(())
}

macro_rules! cols {
    () => {
        "id, kind, name, spec, state, next_run, last_run, last_status, created_at, checkpoint"
    };
}

impl SqliteStore {
    /// Nová plánovaná úloha (ověří cron výraz a režim, spočítá první termín).
    pub async fn create_task(
        &self,
        name: Option<String>,
        spec: TaskSpec,
    ) -> Result<TaskRecord, StoreError> {
        check_spec(&spec)?;
        let next = next_after(&spec.schedule, Local::now()).map_err(StoreError::Backend)?;
        let rec = TaskRecord {
            id: golem_types::JobId::new().to_string(),
            kind: "cron".into(),
            name,
            spec: Some(spec),
            state: "active".into(),
            next_run: Some(next),
            created_at: ts(Utc::now()),
            ..Default::default()
        };
        sqlx::query(
            "INSERT INTO tasks (id, kind, name, spec, state, next_run, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&rec.id)
        .bind(&rec.kind)
        .bind(rec.name.as_deref())
        .bind(serde_json::to_string(&rec.spec).map_err(backend)?)
        .bind(&rec.state)
        .bind(rec.next_run.map(ts))
        .bind(&rec.created_at)
        .execute(self.pool())
        .await
        .map_err(backend)?;
        Ok(rec)
    }

    /// Změní název a zadání úlohy; termín se přepočítá, historie běhů zůstane.
    pub async fn update_task(
        &self,
        id: &str,
        name: Option<String>,
        spec: TaskSpec,
    ) -> Result<(), StoreError> {
        check_spec(&spec)?;
        let next = next_after(&spec.schedule, Local::now()).map_err(StoreError::Backend)?;
        let r = sqlx::query("UPDATE tasks SET name = ?, spec = ?, next_run = ? WHERE id = ? AND kind = 'cron'")
            .bind(name)
            .bind(serde_json::to_string(&spec).map_err(backend)?)
            .bind(ts(next))
            .bind(id)
            .execute(self.pool())
            .await
            .map_err(backend)?;
        if r.rows_affected() == 0 {
            return Err(StoreError::Backend(format!("úloha {id} neexistuje")));
        }
        Ok(())
    }

    /// Posune termín aktivní úlohy na teď: plánovač ji spustí při nejbližší kontrole.
    pub async fn run_task_now(&self, id: &str) -> Result<bool, StoreError> {
        let r = sqlx::query(
            "UPDATE tasks SET next_run = ? WHERE id = ? AND state = 'active' AND kind = 'cron'",
        )
        .bind(ts(Utc::now()))
        .bind(id)
        .execute(self.pool())
        .await
        .map_err(backend)?;
        Ok(r.rows_affected() > 0)
    }

    pub async fn list_tasks(&self) -> Result<Vec<TaskRecord>, StoreError> {
        let rows = sqlx::query(concat!(
            "SELECT ",
            cols!(),
            " FROM tasks WHERE kind = 'cron' ORDER BY state, next_run, id"
        ))
        .fetch_all(self.pool())
        .await
        .map_err(backend)?;
        Ok(rows.iter().map(row_to_task).collect())
    }

    /// Úloha podle id nebo jednoznačného začátku id (aspoň 4 znaky).
    pub async fn get_task(&self, id: &str) -> Result<Option<TaskRecord>, StoreError> {
        let prefix = id.trim().replace(['%', '_'], "");
        if prefix.len() < 4 {
            return Ok(None);
        }
        let rows = sqlx::query(concat!("SELECT ", cols!(), " FROM tasks WHERE id LIKE ? LIMIT 2"))
            .bind(format!("{prefix}%"))
            .fetch_all(self.pool())
            .await
            .map_err(backend)?;
        Ok(if rows.len() == 1 {
            Some(row_to_task(&rows[0]))
        } else {
            None
        })
    }

    pub async fn delete_task(&self, id: &str) -> Result<bool, StoreError> {
        let r = sqlx::query("DELETE FROM tasks WHERE id = ?")
            .bind(id)
            .execute(self.pool())
            .await
            .map_err(backend)?;
        Ok(r.rows_affected() > 0)
    }

    /// `active` / `paused`; při obnovení se přepočítá termín (zmeškané se nedohánějí).
    pub async fn set_task_state(&self, id: &str, state: &str) -> Result<(), StoreError> {
        let task = self
            .get_task(id)
            .await?
            .ok_or_else(|| StoreError::Backend(format!("úloha {id} neexistuje")))?;
        let next = match (state, &task.spec) {
            ("active", Some(spec)) => {
                Some(next_after(&spec.schedule, Local::now()).map_err(StoreError::Backend)?)
            }
            _ => task.next_run,
        };
        sqlx::query("UPDATE tasks SET state = ?, next_run = ? WHERE id = ?")
            .bind(state)
            .bind(next.map(ts))
            .bind(&task.id)
            .execute(self.pool())
            .await
            .map_err(backend)?;
        Ok(())
    }

    /// Aktivní úlohy, jejichž termín už nastal.
    pub async fn due_tasks(&self, now: DateTime<Utc>) -> Result<Vec<TaskRecord>, StoreError> {
        let rows = sqlx::query(concat!(
            "SELECT ",
            cols!(),
            " FROM tasks WHERE kind = 'cron' AND state = 'active' AND next_run IS NOT NULL
             AND next_run <= ? ORDER BY next_run"
        ))
        .bind(ts(now))
        .fetch_all(self.pool())
        .await
        .map_err(backend)?;
        Ok(rows.iter().map(row_to_task).collect())
    }

    /// Nový záznam běhu (workflow): stav `running`, specifikace a checkpoint jako JSON.
    pub async fn create_run(
        &self,
        kind: &str,
        name: &str,
        spec: &serde_json::Value,
        checkpoint: &serde_json::Value,
    ) -> Result<String, StoreError> {
        let id = golem_types::JobId::new().to_string();
        let now = ts(Utc::now());
        sqlx::query(
            "INSERT INTO tasks (id, kind, name, spec, state, checkpoint, last_run, created_at)
             VALUES (?, ?, ?, ?, 'running', ?, ?, ?)",
        )
        .bind(&id)
        .bind(kind)
        .bind(name)
        .bind(spec.to_string())
        .bind(checkpoint.to_string())
        .bind(&now)
        .bind(&now)
        .execute(self.pool())
        .await
        .map_err(backend)?;
        Ok(id)
    }

    /// Checkpoint a stav běhu po kroku (`running`, `completed`, `failed`).
    pub async fn update_run(
        &self,
        id: &str,
        state: &str,
        checkpoint: &serde_json::Value,
    ) -> Result<(), StoreError> {
        sqlx::query("UPDATE tasks SET state = ?, checkpoint = ?, last_run = ?, last_status = ? WHERE id = ?")
            .bind(state)
            .bind(checkpoint.to_string())
            .bind(ts(Utc::now()))
            .bind(state)
            .bind(id)
            .execute(self.pool())
            .await
            .map_err(backend)?;
        Ok(())
    }

    /// Poslední běhy daného druhu (nejnovější nahoře).
    pub async fn list_runs(&self, kind: &str, limit: u32) -> Result<Vec<TaskRecord>, StoreError> {
        let rows = sqlx::query(concat!(
            "SELECT ",
            cols!(),
            " FROM tasks WHERE kind = ? ORDER BY created_at DESC, id DESC LIMIT ?"
        ))
        .bind(kind)
        .bind(limit as i64)
        .fetch_all(self.pool())
        .await
        .map_err(backend)?;
        Ok(rows.iter().map(row_to_task).collect())
    }

    /// Zapíše výsledek běhu a další termín (po `now` – zmeškané termíny se slijí).
    pub async fn finish_task_run(
        &self,
        id: &str,
        status: &str,
        started: DateTime<Utc>,
        next_run: Option<DateTime<Utc>>,
    ) -> Result<(), StoreError> {
        sqlx::query("UPDATE tasks SET last_run = ?, last_status = ?, next_run = ? WHERE id = ?")
            .bind(ts(started))
            .bind(status)
            .bind(next_run.map(ts))
            .bind(id)
            .execute(self.pool())
            .await
            .map_err(backend)?;
        Ok(())
    }
}

/// Výsledek jednoho běhu úlohy.
#[derive(Debug, Clone)]
pub struct TaskRun {
    /// ok | incomplete | failed | timeout
    pub status: String,
    pub session_id: Option<String>,
    pub final_text: String,
    pub elapsed_s: f64,
    pub result_file: Option<PathBuf>,
    pub error: Option<String>,
}

/// Jak spustit úlohu: program `golem` a kořen GOLEMu (`GOLEM_HOME` pro dítě).
#[derive(Debug, Clone)]
pub struct Executor {
    pub golem_exe: PathBuf,
    pub golem_home: PathBuf,
    pub data_dir: PathBuf,
    pub timeout: Duration,
}

impl Executor {
    /// Příkaz headless běhu (bez terminálu: dotazy policy se zamítnou).
    pub fn command(&self, spec: &TaskSpec) -> tokio::process::Command {
        let mut cmd = tokio::process::Command::new(&self.golem_exe);
        cmd.arg("--project")
            .arg(&spec.project)
            .arg("--mode")
            .arg(&spec.mode)
            .arg("--profile")
            .arg(&spec.profile)
            .arg("--max-turns")
            .arg(spec.max_turns.to_string())
            .arg("--json");
        match &spec.workflow {
            Some(wf) => cmd.arg("workflow").arg("run").arg(wf),
            None => cmd.arg("-p").arg(&spec.prompt),
        };
        cmd.env("GOLEM_HOME", &self.golem_home)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        cmd
    }

    /// Spustí úlohu, zapíše eventy, soubor s výsledkem a stav úlohy (další termín).
    pub async fn run(&self, store: &SqliteStore, task: &TaskRecord) -> TaskRun {
        let started = Utc::now();
        let Some(spec) = task.spec.clone() else {
            return TaskRun {
                status: "failed".into(),
                session_id: None,
                final_text: String::new(),
                elapsed_s: 0.0,
                result_file: None,
                error: Some("poškozená specifikace úlohy".into()),
            };
        };
        let _ = store
            .append(Event::draft(
                "task.run.started",
                serde_json::json!({"task_id": task.id, "name": task.name, "prompt": spec.prompt,
                                   "project": spec.project, "mode": spec.mode}),
            ))
            .await;
        let t = std::time::Instant::now();
        let out = tokio::time::timeout(self.timeout, self.command(&spec).output()).await;
        let elapsed_s = t.elapsed().as_secs_f64();
        let mut run = TaskRun {
            status: "failed".into(),
            session_id: None,
            final_text: String::new(),
            elapsed_s,
            result_file: None,
            error: None,
        };
        match out {
            Err(_) => {
                run.status = "timeout".into();
                run.error = Some(format!("překročen limit {} min", self.timeout.as_secs() / 60));
            }
            Ok(Err(e)) => run.error = Some(format!("spuštění {}: {e}", self.golem_exe.display())),
            Ok(Ok(o)) => match serde_json::from_slice::<serde_json::Value>(&o.stdout) {
                Ok(j) => {
                    run.session_id = j["session_id"].as_str().map(String::from);
                    run.final_text = j["final_text"].as_str().unwrap_or("").to_string();
                    run.status = if j["completed"].as_bool() == Some(true) {
                        "ok".into()
                    } else {
                        run.error = j["stop"].as_str().map(|s| format!("stop: {s}"));
                        "incomplete".into()
                    };
                }
                Err(_) => {
                    let err = String::from_utf8_lossy(&o.stderr);
                    run.error = Some(
                        err.lines()
                            .rev()
                            .find(|l| !l.trim().is_empty())
                            .unwrap_or("bez výstupu")
                            .chars()
                            .take(300)
                            .collect(),
                    );
                }
            },
        }
        run.result_file = write_result(&self.data_dir, task, &spec, started, &run).ok();
        let _ = store
            .append(Event::draft(
                "task.run.finished",
                serde_json::json!({
                    "task_id": task.id, "status": run.status, "session_id": run.session_id,
                    "elapsed_s": run.elapsed_s, "error": run.error,
                    "result_file": run.result_file.as_ref().map(|p| p.to_string_lossy()),
                }),
            ))
            .await;
        let next = if task.state == "active" {
            next_after(&spec.schedule, Local::now()).ok()
        } else {
            task.next_run
        };
        let _ = store.finish_task_run(&task.id, &run.status, started, next).await;
        run
    }
}

/// `data/tasks/<id>/<datum>.md` – zadání, stav a odpověď agenta.
fn write_result(
    data_dir: &Path,
    task: &TaskRecord,
    spec: &TaskSpec,
    started: DateTime<Utc>,
    run: &TaskRun,
) -> std::io::Result<PathBuf> {
    let dir = data_dir.join("tasks").join(&task.id);
    std::fs::create_dir_all(&dir)?;
    let local = started.with_timezone(&Local);
    let path = dir.join(format!("{}.md", local.format("%Y-%m-%d_%H%M%S")));
    let text = format!(
        "# {}\n\n- čas: {}\n- stav: {}{}\n- projekt: {}\n- režim: {}\n- relace: {}\n- trvání: {:.0} s\n\n## Zadání\n\n{}\n\n## Výsledek\n\n{}\n",
        task.name.as_deref().unwrap_or("Plánovaná úloha"),
        local.format("%Y-%m-%d %H:%M"),
        run.status,
        run.error.as_ref().map(|e| format!(" ({e})")).unwrap_or_default(),
        spec.project,
        spec.mode,
        run.session_id.as_deref().unwrap_or("–"),
        run.elapsed_s,
        spec.prompt,
        if run.final_text.trim().is_empty() { "(bez odpovědi)" } else { run.final_text.trim() },
    );
    std::fs::write(&path, text)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn spec(schedule: &str) -> TaskSpec {
        TaskSpec {
            schedule: schedule.into(),
            prompt: "shrň novinky".into(),
            project: "C:/p".into(),
            mode: "ask".into(),
            profile: "fast".into(),
            max_turns: 10,
            workflow: None,
        }
    }

    #[test]
    fn next_occurrence_in_local_time() {
        let at = Local.with_ymd_and_hms(2026, 12, 15, 6, 30, 0).unwrap();
        let next = next_after("0 7 * * *", at).unwrap().with_timezone(&Local);
        assert_eq!(next, Local.with_ymd_and_hms(2026, 12, 15, 7, 0, 0).unwrap());
        let next = next_after("0 7 * * *", next).unwrap().with_timezone(&Local);
        assert_eq!(next, Local.with_ymd_and_hms(2026, 12, 16, 7, 0, 0).unwrap(), "ne stejný termín");
        let next = next_after("@hourly", at).unwrap().with_timezone(&Local);
        assert_eq!(next, Local.with_ymd_and_hms(2026, 12, 15, 7, 0, 0).unwrap());
        // pondělí–pátek 8:15; 19. 12. 2026 je sobota
        let sat = Local.with_ymd_and_hms(2026, 12, 19, 9, 0, 0).unwrap();
        let next = next_after("15 8 * * 1-5", sat).unwrap().with_timezone(&Local);
        assert_eq!(next, Local.with_ymd_and_hms(2026, 12, 21, 8, 15, 0).unwrap());
        assert!(next_after("každé ráno", at).is_err());
        assert!(next_after("61 * * * *", at).is_err());
    }

    #[tokio::test]
    async fn task_lifecycle() {
        let store = SqliteStore::in_memory().await.unwrap();
        assert!(store.create_task(None, TaskSpec { mode: "sandbox-yolo".into(), ..spec("@daily") }).await.is_err());
        assert!(store.create_task(None, spec("nesmysl")).await.is_err());
        let t = store.create_task(Some("ranní".into()), spec("*/5 * * * *")).await.unwrap();
        assert!(t.next_run.unwrap() > Utc::now());
        assert_eq!(store.list_tasks().await.unwrap().len(), 1);
        let got = store.get_task(&t.id[..8]).await.unwrap().unwrap();
        assert_eq!(got.spec.as_ref().unwrap().prompt, "shrň novinky");
        assert!(store.due_tasks(Utc::now()).await.unwrap().is_empty());
        let later = Utc::now() + chrono::Duration::minutes(6);
        assert_eq!(store.due_tasks(later).await.unwrap().len(), 1);
        store.set_task_state(&t.id, "paused").await.unwrap();
        assert!(store.due_tasks(later).await.unwrap().is_empty(), "pozastavená neběží");
        store.set_task_state(&t.id, "active").await.unwrap();
        store
            .finish_task_run(&t.id, "ok", Utc::now(), Some(Utc::now() + chrono::Duration::hours(1)))
            .await
            .unwrap();
        let got = store.get_task(&t.id).await.unwrap().unwrap();
        assert_eq!(got.last_status.as_deref(), Some("ok"));
        assert!(store.due_tasks(later).await.unwrap().is_empty());
        assert!(store.delete_task(&t.id).await.unwrap());
        assert!(store.list_tasks().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn task_edit_and_run_now() {
        let store = SqliteStore::in_memory().await.unwrap();
        let t = store.create_task(Some("a".into()), spec("@daily")).await.unwrap();
        store.finish_task_run(&t.id, "ok", Utc::now(), t.next_run).await.unwrap();
        store.update_task(&t.id, Some("b".into()), TaskSpec { prompt: "jinak".into(), ..spec("*/5 * * * *") }).await.unwrap();
        let got = store.get_task(&t.id).await.unwrap().unwrap();
        assert_eq!((got.name.as_deref(), got.last_status.as_deref()), (Some("b"), Some("ok")), "historie zůstane");
        assert_eq!(got.spec.as_ref().unwrap().prompt, "jinak");
        assert!(got.next_run.unwrap() <= Utc::now() + chrono::Duration::minutes(5));
        assert!(store.update_task(&t.id, None, spec("nesmysl")).await.is_err());
        assert!(store.update_task("neni", None, spec("@daily")).await.is_err());
        assert!(store.run_task_now(&t.id).await.unwrap());
        assert_eq!(store.due_tasks(Utc::now()).await.unwrap().len(), 1);
        store.set_task_state(&t.id, "paused").await.unwrap();
        assert!(!store.run_task_now(&t.id).await.unwrap(), "pozastavená se nespustí");
    }

    #[tokio::test]
    async fn workflow_runs_are_separate_from_cron() {
        let store = SqliteStore::in_memory().await.unwrap();
        store.create_task(None, spec("@daily")).await.unwrap();
        let id = store
            .create_run("workflow", "prehled", &serde_json::json!({"workflow": "prehled"}), &serde_json::json!({"next": 0}))
            .await
            .unwrap();
        assert_eq!(store.list_tasks().await.unwrap().len(), 1, "cron výpis bez běhů workflow");
        assert!(store.due_tasks(Utc::now() + chrono::Duration::days(2)).await.unwrap().iter().all(|t| t.kind == "cron"));
        store.update_run(&id, "completed", &serde_json::json!({"next": 3})).await.unwrap();
        let runs = store.list_runs("workflow", 10).await.unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].state, "completed");
        assert_eq!(runs[0].checkpoint.as_ref().unwrap()["next"], 3);
        assert_eq!(runs[0].raw_spec["workflow"], "prehled");
        assert_eq!(store.get_task(&id).await.unwrap().unwrap().kind, "workflow");
    }

    /// Běh přes „program“, který vypíše JSON jako headless golem (PowerShell / sh).
    #[tokio::test]
    async fn executor_records_run() {
        let store = SqliteStore::in_memory().await.unwrap();
        let task = store.create_task(Some("test".into()), spec("@daily")).await.unwrap();
        let dir = std::env::temp_dir().join(format!("golem-tasks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(windows)]
        let fake = {
            let p = dir.join("fake.cmd");
            std::fs::write(&p, "@echo {\"session_id\":\"S1\",\"completed\":true,\"stop\":\"Completed\",\"final_text\":\"Hotovo: 3 novinky.\"}\r\n").unwrap();
            p
        };
        #[cfg(not(windows))]
        let fake = {
            use std::os::unix::fs::PermissionsExt;
            let p = dir.join("fake.sh");
            std::fs::write(&p, "#!/bin/sh\necho '{\"session_id\":\"S1\",\"completed\":true,\"stop\":\"Completed\",\"final_text\":\"Hotovo: 3 novinky.\"}'\n").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let ex = Executor {
            golem_exe: fake,
            golem_home: dir.clone(),
            data_dir: dir.clone(),
            timeout: Duration::from_secs(30),
        };
        let run = ex.run(&store, &task).await;
        assert_eq!(run.status, "ok", "{:?}", run.error);
        assert_eq!(run.session_id.as_deref(), Some("S1"));
        let text = std::fs::read_to_string(run.result_file.unwrap()).unwrap();
        assert!(text.contains("Hotovo: 3 novinky.") && text.contains("shrň novinky"), "{text}");
        let got = store.get_task(&task.id).await.unwrap().unwrap();
        assert_eq!(got.last_status.as_deref(), Some("ok"));
        assert!(got.next_run.unwrap() > Utc::now());
        let missing = Executor { golem_exe: dir.join("neni.exe"), ..ex };
        assert_eq!(missing.run(&store, &task).await.status, "failed");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
