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
    /// Větev: relace, ze které vznikla, a počet tahů rodiče, které převzala.
    pub parent_id: Option<String>,
    pub branch_turn: Option<u32>,
}

/// Řádek výpisu relací projektu.
#[derive(Debug, Clone, Default)]
pub struct SessionSummary {
    pub id: String,
    pub title: Option<String>,
    pub updated_at: String,
    pub parent_id: Option<String>,
    pub branch_turn: Option<u32>,
    /// Počet tahů (zpráv uživatele).
    pub user_messages: u32,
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
            "INSERT INTO sessions (id, project, title, created_at, updated_at, status, kv_slot_file, compactions, state, parent_session_id, branch_turn)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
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
        .bind(rec.parent_id.as_deref())
        .bind(rec.branch_turn.map(|t| t as i64))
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
            "SELECT id, project, title, created_at, updated_at, status, kv_slot_file, compactions, state,
                    parent_session_id, branch_turn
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
            parent_id: row.get("parent_session_id"),
            branch_turn: row.get::<Option<i64>, _>("branch_turn").map(|t| t as u32),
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

    /// Relace projektu od nejnovější (nejvýš `limit`).
    pub async fn list_sessions(
        &self,
        project: &str,
        limit: u32,
    ) -> Result<Vec<SessionSummary>, StoreError> {
        let rows = sqlx::query(
            "SELECT s.id, s.title, s.updated_at, s.parent_session_id, s.branch_turn,
                    (SELECT COUNT(*) FROM messages m WHERE m.session_id = s.id AND m.role = 'user') AS users
             FROM sessions s WHERE s.project = ? AND s.status != 'archived' ORDER BY s.updated_at DESC, s.id DESC LIMIT ?",
        )
        .bind(project)
        .bind(limit as i64)
        .fetch_all(self.pool())
        .await
        .map_err(backend)?;
        Ok(rows
            .iter()
            .map(|r| SessionSummary {
                id: r.get("id"),
                title: r.get("title"),
                updated_at: r.get("updated_at"),
                parent_id: r.get("parent_session_id"),
                branch_turn: r.get::<Option<i64>, _>("branch_turn").map(|t| t as u32),
                user_messages: r.get::<i64, _>("users") as u32,
            })
            .collect())
    }

    /// Projekty s uloženými relacemi: (cesta, počet relací, poslední změna), nejnovější nahoře.
    pub async fn list_projects(&self) -> Result<Vec<(String, u32, String)>, StoreError> {
        let rows = sqlx::query(
            "SELECT project, COUNT(*) AS n, MAX(updated_at) AS last FROM sessions
             WHERE status != 'archived' GROUP BY project ORDER BY last DESC",
        )
        .fetch_all(self.pool())
        .await
        .map_err(backend)?;
        Ok(rows
            .iter()
            .map(|r| {
                (
                    r.get("project"),
                    r.get::<i64, _>("n") as u32,
                    r.get::<String, _>("last"),
                )
            })
            .collect())
    }

    /// Osobnost posledního chatu projektu.
    pub async fn last_persona(&self, project: &str) -> Result<Option<String>, StoreError> {
        let state: Option<String> = sqlx::query_scalar(
            "SELECT state FROM sessions WHERE project = ? AND status != 'archived' ORDER BY updated_at DESC, id DESC LIMIT 1",
        )
        .bind(project)
        .fetch_optional(self.pool())
        .await
        .map_err(backend)?;
        Ok(state
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .and_then(|v| v["persona"].as_str().map(String::from)))
    }

    /// Přejmenuje relaci (čas poslední změny zůstane, pořadí v seznamu se nemění).
    pub async fn rename_session(&self, id: &str, title: &str) -> Result<bool, StoreError> {
        let r = sqlx::query("UPDATE sessions SET title = ? WHERE id = ?")
            .bind(title)
            .bind(id)
            .execute(self.pool())
            .await
            .map_err(backend)?;
        Ok(r.rows_affected() > 0)
    }

    /// `open` / `archived` (archivovaná relace není ve výpisech, data zůstanou).
    pub async fn set_session_status(&self, id: &str, status: &str) -> Result<bool, StoreError> {
        let r = sqlx::query("UPDATE sessions SET status = ? WHERE id = ?")
            .bind(status)
            .bind(id)
            .execute(self.pool())
            .await
            .map_err(backend)?;
        Ok(r.rows_affected() > 0)
    }

    /// Nearchivované relace projektu.
    pub async fn project_session_ids(&self, project: &str) -> Result<Vec<String>, StoreError> {
        sqlx::query_scalar("SELECT id FROM sessions WHERE project = ? AND status != 'archived'")
            .bind(project)
            .fetch_all(self.pool())
            .await
            .map_err(backend)
    }

    /// Relace podle id nebo jednoznačného začátku id (pro přepínání větví).
    pub async fn resolve_session_id(&self, prefix: &str) -> Result<Option<String>, StoreError> {
        let prefix = prefix.trim().replace(['%', '_'], "");
        if prefix.len() < 4 {
            return Ok(None);
        }
        let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM sessions WHERE id LIKE ? LIMIT 2")
            .bind(format!("{prefix}%"))
            .fetch_all(self.pool())
            .await
            .map_err(backend)?;
        Ok(if ids.len() == 1 { ids.into_iter().next() } else { None })
    }

    /// Relace s uloženým KV slotem: (soubor, id relace, název).
    pub async fn kv_slot_refs(&self) -> Result<Vec<(String, String, Option<String>)>, StoreError> {
        let rows = sqlx::query("SELECT kv_slot_file, id, title FROM sessions WHERE kv_slot_file IS NOT NULL")
            .fetch_all(self.pool())
            .await
            .map_err(backend)?;
        Ok(rows
            .iter()
            .map(|r| (r.get("kv_slot_file"), r.get("id"), r.get("title")))
            .collect())
    }

    /// Zapomene smazané KV sloty (`--resume` pak přepočítá historii bez varování).
    pub async fn clear_kv_slots(&self, files: &[String]) -> Result<u64, StoreError> {
        let mut n = 0;
        for f in files {
            n += sqlx::query("UPDATE sessions SET kv_slot_file = NULL WHERE kv_slot_file = ?")
                .bind(f)
                .execute(self.pool())
                .await
                .map_err(backend)?
                .rows_affected();
        }
        Ok(n)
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
    async fn rename_and_archive() {
        let store = SqliteStore::in_memory().await.unwrap();
        let rec = SessionRecord {
            id: "S1".into(),
            project: "C:/p".into(),
            ..Default::default()
        };
        let msgs = vec![text(Role::System, "sys"), text(Role::User, "ahoj")];
        store.save_session(&rec, &msgs).await.unwrap();
        assert!(store.rename_session("S1", "Nový název").await.unwrap());
        assert!(!store.rename_session("S9", "x").await.unwrap());
        let list = store.list_sessions("C:/p", 10).await.unwrap();
        assert_eq!(list[0].title.as_deref(), Some("Nový název"));

        assert!(store.set_session_status("S1", "archived").await.unwrap());
        assert!(store.list_sessions("C:/p", 10).await.unwrap().is_empty());
        let (_, m) = store.load_session("S1").await.unwrap().unwrap();
        assert_eq!(m.len(), 2, "archivovaná se dál dá načíst");
        assert!(store.set_session_status("S1", "open").await.unwrap());
        assert_eq!(store.list_sessions("C:/p", 10).await.unwrap().len(), 1);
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

    #[tokio::test]
    async fn branches_are_listed_with_parent() {
        let store = SqliteStore::in_memory().await.unwrap();
        let parent = SessionRecord {
            id: "01PARENT".into(),
            project: "C:/p".into(),
            title: Some("rodič".into()),
            ..Default::default()
        };
        let msgs = vec![text(Role::System, "s"), text(Role::User, "a"), text(Role::User, "b")];
        store.save_session(&parent, &msgs).await.unwrap();
        let branch = SessionRecord {
            id: "01BRANCH".into(),
            project: "C:/p".into(),
            parent_id: Some("01PARENT".into()),
            branch_turn: Some(1),
            ..Default::default()
        };
        store.save_session(&branch, &msgs[..2]).await.unwrap();
        let (rec, m) = store.load_session("01BRANCH").await.unwrap().unwrap();
        assert_eq!(rec.parent_id.as_deref(), Some("01PARENT"));
        assert_eq!(rec.branch_turn, Some(1));
        assert_eq!(m.len(), 2);
        let list = store.list_sessions("C:/p", 10).await.unwrap();
        assert_eq!(list.len(), 2);
        let b = list.iter().find(|s| s.id == "01BRANCH").unwrap();
        assert_eq!((b.user_messages, b.parent_id.as_deref()), (1, Some("01PARENT")));
        assert_eq!(list.iter().find(|s| s.id == "01PARENT").unwrap().user_messages, 2);
        assert_eq!(store.resolve_session_id("01BR").await.unwrap().as_deref(), Some("01BRANCH"));
        assert_eq!(store.resolve_session_id("01BRANCH").await.unwrap().as_deref(), Some("01BRANCH"));
        assert_eq!(store.resolve_session_id("01B").await.unwrap(), None, "krátké");
        assert_eq!(store.resolve_session_id("%").await.unwrap(), None);
    }
}
