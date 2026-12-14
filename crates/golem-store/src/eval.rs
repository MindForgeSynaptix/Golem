//! Záznam výsledků golem-bench (tabulky `eval_runs`, `eval_results`, migrace 0002).

use chrono::{SecondsFormat, Utc};
use golem_bus::StoreError;

use crate::SqliteStore;

/// Výsledek jednoho pokusu jedné úlohy.
#[derive(Debug, Clone, Default)]
pub struct EvalResultRow {
    pub run_id: String,
    pub task_id: String,
    pub attempt: u32,
    /// `pass` | `fail` | `skipped` | `error`
    pub status: String,
    pub score: Option<f64>,
    pub session_id: Option<String>,
    pub turns: u32,
    pub tool_calls: u32,
    pub tool_errors: u32,
    pub invalid_tool_calls: u32,
    pub tokens_in: u32,
    pub tokens_cached: u32,
    pub tokens_out: u32,
    pub gen_tok_s: f64,
    pub time_ms: u64,
    pub detail: serde_json::Value,
}

fn backend(e: impl std::fmt::Display) -> StoreError {
    StoreError::Backend(e.to_string())
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

impl SqliteStore {
    pub async fn begin_eval_run(
        &self,
        run_id: &str,
        suite: &str,
        variant_id: &str,
        config: &serde_json::Value,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO eval_runs (run_id, started_at, suite, variant_id, config) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(run_id)
        .bind(now())
        .bind(suite)
        .bind(variant_id)
        .bind(config.to_string())
        .execute(self.pool())
        .await
        .map_err(backend)?;
        Ok(())
    }

    pub async fn finish_eval_run(&self, run_id: &str) -> Result<(), StoreError> {
        sqlx::query("UPDATE eval_runs SET finished_at = ? WHERE run_id = ?")
            .bind(now())
            .bind(run_id)
            .execute(self.pool())
            .await
            .map_err(backend)?;
        Ok(())
    }

    pub async fn insert_eval_result(&self, r: &EvalResultRow) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO eval_results (run_id, task_id, attempt, status, score, session_id, turns, tool_calls,
               tool_errors, invalid_tool_calls, tokens_in, tokens_cached, tokens_out, gen_tok_s, time_ms, detail)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&r.run_id)
        .bind(&r.task_id)
        .bind(r.attempt as i64)
        .bind(&r.status)
        .bind(r.score)
        .bind(r.session_id.as_deref())
        .bind(r.turns as i64)
        .bind(r.tool_calls as i64)
        .bind(r.tool_errors as i64)
        .bind(r.invalid_tool_calls as i64)
        .bind(r.tokens_in as i64)
        .bind(r.tokens_cached as i64)
        .bind(r.tokens_out as i64)
        .bind(r.gen_tok_s)
        .bind(r.time_ms as i64)
        .bind(r.detail.to_string())
        .execute(self.pool())
        .await
        .map_err(backend)?;
        Ok(())
    }

    /// Počet výsledků podle stavu pro daný běh (souhrn, testy).
    pub async fn eval_status_counts(&self, run_id: &str) -> Result<Vec<(String, u64)>, StoreError> {
        let rows: Vec<(String, i64)> = sqlx::query_as(
            "SELECT status, COUNT(*) FROM eval_results WHERE run_id = ? GROUP BY status ORDER BY status",
        )
        .bind(run_id)
        .fetch_all(self.pool())
        .await
        .map_err(backend)?;
        Ok(rows.into_iter().map(|(s, n)| (s, n as u64)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn records_run_and_results() {
        let store = SqliteStore::in_memory().await.unwrap();
        store
            .begin_eval_run(
                "R1",
                "dev",
                "current",
                &serde_json::json!({"profile": "think"}),
            )
            .await
            .unwrap();
        for (i, status) in ["pass", "fail", "pass", "skipped"].iter().enumerate() {
            store
                .insert_eval_result(&EvalResultRow {
                    run_id: "R1".into(),
                    task_id: format!("t/{i}"),
                    attempt: 1,
                    status: status.to_string(),
                    detail: serde_json::json!({"i": i}),
                    ..Default::default()
                })
                .await
                .unwrap();
        }
        store.finish_eval_run("R1").await.unwrap();
        let counts = store.eval_status_counts("R1").await.unwrap();
        assert_eq!(
            counts,
            vec![
                ("fail".into(), 1),
                ("pass".into(), 2),
                ("skipped".into(), 1)
            ]
        );
    }
}
