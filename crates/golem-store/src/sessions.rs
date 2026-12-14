//! Uložené relace (tabulky `sessions`, `messages`, migrace 0003) – pokračování v práci
//! po ukončení programu (`golem -p … --resume`).

use chrono::{SecondsFormat, Utc};
use golem_bus::StoreError;
use golem_types::{Message, Role};
use sqlx::Row;

use crate::SqliteStore;

/// Metadata relace.
#[derive(Debug, Clone, Default)]
pub struct SessionRecord {
    pub id: String,
    pub project: String,
    pub title: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub status: String,
    pub kv_slot_file: Option<String>,
    pub compactions: u32,
    pub state: serde_json::Value,
}

fn backend(e: impl std::fmt::Display) -> StoreError {
    StoreError::Backend(e.to_string())
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn role_name(r: Role) -> &'static str {
    match r {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    }
}

impl SqliteStore {
    /// Uloží snímek relace: metadata (upsert) a celé pole zpráv (atomicky nahradí předchozí).
    pub async fn save_session(
        &self,
        rec: &SessionRecord,
        messages: &[Message],
    ) -> Result<(), StoreError> {
        let mut tx = self.pool().begin().await.map_err(backend)?;
        let ts = now();
        sqlx::query(
            "INSERT INTO sessions (id, project, title, created_at, updated_at, status, kv_slot_file, compactions, state)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET title = excluded.title, updated_at = excluded.updated_at,
               status = excluded.status, kv_slot_file = excluded.kv_slot_file,
               compactions = excluded.compactions, state = excluded.state",
        )
        .bind(&rec.id)
        .bind(&rec.project)
        .bind(rec.title.as_deref())
        .bind(if rec.created_at.is_empty() { &ts } else { &rec.created_at })
        .bind(&ts)
        .bind(if rec.status.is_empty() { "open" } else { rec.status.as_str() })
        .bind(rec.kv_slot_file.as_deref())
        .bind(rec.compactions as i64)
        .bind(rec.state.to_string())
        .execute(&mut *tx)
        .await
        .map_err(backend)?;
        sqlx::query("DELETE FROM messages WHERE session_id = ?")
            .bind(&rec.id)
            .execute(&mut *tx)
            .await
            .map_err(backend)?;
        for (i, m) in messages.iter().enumerate() {
            sqlx::query(
                "INSERT INTO messages (session_id, idx, role, message) VALUES (?, ?, ?, ?)",
            )
            .bind(&rec.id)
            .bind(i as i64)
            .bind(role_name(m.role))
            .bind(serde_json::to_string(m).map_err(backend)?)
            .execute(&mut *tx)
            .await
            .map_err(backend)?;
        }
        tx.commit().await.map_err(backend)?;
        Ok(())
    }

    pub async fn load_session(
        &self,
        id: &str,
    ) -> Result<Option<(SessionRecord, Vec<Message>)>, StoreError> {
        let Some(row) = sqlx::query(
            "SELECT id, project, title, created_at, updated_at, status, kv_slot_file, compactions, state
             FROM sessions WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(self.pool())
        .await
        .map_err(backend)?
        else {
            return Ok(None);
        };
        let state: String = row.get("state");
        let rec = SessionRecord {
            id: row.get("id"),
            project: row.get("project"),
            title: row.get("title"),
            created_at: row.get("created_at"),
            updated_at: row.get("updated_at"),
            status: row.get("status"),
            kv_slot_file: row.get("kv_slot_file"),
            compactions: row.get::<i64, _>("compactions") as u32,
            state: serde_json::from_str(&state).unwrap_or_default(),
        };
        let rows = sqlx::query("SELECT message FROM messages WHERE session_id = ? ORDER BY idx")
            .bind(id)
            .fetch_all(self.pool())
            .await
            .map_err(backend)?;
        let messages = rows
            .iter()
            .map(|r| {
                serde_json::from_str::<Message>(&r.get::<String, _>("message")).map_err(backend)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some((rec, messages)))
    }

    /// Poslední relace projektu (pro `--resume last`).
    pub async fn latest_session_id(&self, project: &str) -> Result<Option<String>, StoreError> {
        sqlx::query_scalar(
            "SELECT id FROM sessions WHERE project = ? ORDER BY updated_at DESC, id DESC LIMIT 1",
        )
        .bind(project)
        .fetch_optional(self.pool())
        .await
        .map_err(backend)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use golem_types::{ContentPart, ToolCall};

    fn text(role: Role, t: &str) -> Message {
        Message {
            role,
            content: vec![ContentPart::Text { text: t.into() }],
            tool_calls: vec![],
            tool_call_id: None,
            reasoning: None,
        }
    }

    #[tokio::test]
    async fn save_load_resave_and_latest() {
        let store = SqliteStore::in_memory().await.unwrap();
        let mut rec = SessionRecord {
            id: "S1".into(),
            project: "C:/p".into(),
            state: serde_json::json!({"tainted": false}),
            ..Default::default()
        };
        let mut msgs = vec![text(Role::System, "sys"), text(Role::User, "ahoj")];
        msgs.push(Message {
            role: Role::Assistant,
            content: vec![],
            tool_calls: vec![ToolCall {
                id: "c1".into(),
                name: "read".into(),
                arguments: serde_json::json!({"path": "a"}),
            }],
            tool_call_id: None,
            reasoning: Some("úvaha".into()),
        });
        store.save_session(&rec, &msgs).await.unwrap();
        let (loaded, m) = store.load_session("S1").await.unwrap().unwrap();
        assert_eq!(loaded.project, "C:/p");
        assert_eq!(m.len(), 3);
        assert_eq!(m[2].tool_calls[0].name, "read");
        assert_eq!(m[2].reasoning.as_deref(), Some("úvaha"));

        // přeuložení s kratší historií (po kompresi) nahradí zprávy
        rec.compactions = 1;
        rec.kv_slot_file = Some("S1.bin".into());
        store.save_session(&rec, &msgs[..2]).await.unwrap();
        let (loaded, m) = store.load_session("S1").await.unwrap().unwrap();
        assert_eq!((m.len(), loaded.compactions), (2, 1));
        assert!(!loaded.created_at.is_empty());

        store
            .save_session(
                &SessionRecord {
                    id: "S2".into(),
                    project: "C:/p".into(),
                    ..Default::default()
                },
                &msgs,
            )
            .await
            .unwrap();
        assert_eq!(
            store.latest_session_id("C:/p").await.unwrap().as_deref(),
            Some("S2")
        );
        assert_eq!(store.latest_session_id("C:/jiny").await.unwrap(), None);
        assert!(store.load_session("nic").await.unwrap().is_none());
    }
}
