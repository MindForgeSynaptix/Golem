//! SQLite úložiště (`data/golem.db`, WAL) a jeho implementace `EventStore` (docs/13 kap. 1–2).
//!
//! Zápis eventů je serializovaný mutexem: `seq` a `prev_hash` se berou z posledního zapsaného
//! eventu, takže dva souběžné `append` nikdy nevytvoří větev v hash řetězu.

use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use golem_bus::{EventStore, StoreError, event_hash};
use golem_types::{AgentId, Event, EventId, SessionId};
use sqlx::Row;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteRow,
    SqliteSynchronous,
};
use tokio::sync::Mutex;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Konec řetězu: (seq, hash) posledního eventu.
type ChainTip = Option<(u64, String)>;

pub struct SqliteStore {
    pool: SqlitePool,
    tip: Mutex<ChainTip>,
}

fn backend(e: impl std::fmt::Display) -> StoreError {
    StoreError::Backend(e.to_string())
}

impl SqliteStore {
    /// Otevře (případně vytvoří) databázi a provede migrace.
    pub async fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        if let Some(parent) = path.as_ref().parent() {
            std::fs::create_dir_all(parent).map_err(backend)?;
        }
        let options = SqliteConnectOptions::new()
            .filename(path.as_ref())
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5));
        Self::connect(options, 8).await
    }

    /// Databáze jen v paměti (testy, eval sandbox).
    pub async fn in_memory() -> Result<Self, StoreError> {
        let options = SqliteConnectOptions::from_str("sqlite::memory:").map_err(backend)?;
        // Jedno spojení: každé nové spojení na :memory: by mělo vlastní prázdnou databázi.
        Self::connect(options, 1).await
    }

    async fn connect(options: SqliteConnectOptions, max: u32) -> Result<Self, StoreError> {
        let pool = SqlitePoolOptions::new()
            .max_connections(max)
            .connect_with(options)
            .await
            .map_err(backend)?;
        MIGRATOR.run(&pool).await.map_err(backend)?;
        let tip = sqlx::query("SELECT seq, hash FROM events ORDER BY seq DESC LIMIT 1")
            .fetch_optional(&pool)
            .await
            .map_err(backend)?
            .map(|row| {
                (
                    row.get::<i64, _>("seq") as u64,
                    row.get::<String, _>("hash"),
                )
            });
        Ok(Self {
            pool,
            tip: Mutex::new(tip),
        })
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Počet eventů v logu.
    pub async fn count(&self) -> Result<u64, StoreError> {
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events")
            .fetch_one(&self.pool)
            .await
            .map_err(backend)?;
        Ok(n as u64)
    }
}

fn row_to_event(row: &SqliteRow) -> Result<Event, StoreError> {
    let ts: String = row.get("ts");
    let payload: String = row.get("payload");
    Ok(Event {
        seq: row.get::<i64, _>("seq") as u64,
        id: EventId(row.get("id")),
        ts: DateTime::parse_from_rfc3339(&ts)
            .map_err(backend)?
            .with_timezone(&Utc),
        session_id: row.get::<Option<String>, _>("session_id").map(SessionId),
        agent_id: row.get::<Option<String>, _>("agent_id").map(AgentId),
        kind: row.get("kind"),
        payload: serde_json::from_str(&payload).map_err(backend)?,
        schema_version: row.get::<i64, _>("schema_version") as u32,
        prev_hash: row.get("prev_hash"),
        hash: row.get("hash"),
    })
}

macro_rules! select_events {
    ($tail:literal) => {
        concat!(
            "SELECT seq, id, ts, session_id, agent_id, kind, payload, schema_version, prev_hash, hash FROM events ",
            $tail
        )
    };
}

#[async_trait]
impl EventStore for SqliteStore {
    async fn append(&self, mut event: Event) -> Result<Event, StoreError> {
        let mut tip = self.tip.lock().await;
        let (last_seq, last_hash) = match tip.as_ref() {
            Some((seq, hash)) => (*seq, Some(hash.clone())),
            None => (0, None),
        };
        event.seq = last_seq + 1;
        event.prev_hash = last_hash;
        // Milisekundy: přesně to, co se uloží a znovu načte → hash jde kdykoli přepočítat.
        event.ts = DateTime::from_timestamp_millis(event.ts.timestamp_millis())
            .ok_or_else(|| backend("čas mimo rozsah"))?;
        if !event.payload.is_object() {
            return Err(backend(format!(
                "payload eventu {} musí být objekt",
                event.kind
            )));
        }
        event.hash = event_hash(&event);

        sqlx::query(
            "INSERT INTO events (seq, id, ts, session_id, agent_id, kind, payload, schema_version, prev_hash, hash)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(event.seq as i64)
        .bind(&event.id.0)
        .bind(event.ts.to_rfc3339_opts(SecondsFormat::Millis, true))
        .bind(event.session_id.as_ref().map(|s| s.0.as_str()))
        .bind(event.agent_id.as_ref().map(|a| a.0.as_str()))
        .bind(&event.kind)
        .bind(event.payload.to_string())
        .bind(event.schema_version as i64)
        .bind(event.prev_hash.as_deref())
        .bind(&event.hash)
        .execute(&self.pool)
        .await
        .map_err(backend)?;

        *tip = Some((event.seq, event.hash.clone()));
        Ok(event)
    }

    async fn read_after(
        &self,
        session: &SessionId,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<Event>, StoreError> {
        let rows = sqlx::query(select_events!(
            "WHERE session_id = ? AND seq > ? ORDER BY seq LIMIT ?"
        ))
        .bind(&session.0)
        .bind(after_seq as i64)
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(backend)?;
        rows.iter().map(row_to_event).collect()
    }

    async fn verify_chain(&self) -> Result<(), StoreError> {
        use futures::StreamExt;
        let mut rows = sqlx::query(select_events!("ORDER BY seq")).fetch(&self.pool);
        let mut expected_seq = 1u64;
        let mut prev: Option<String> = None;
        while let Some(row) = rows.next().await {
            let row = row.map_err(backend)?;
            let seq = row.get::<i64, _>("seq") as u64;
            let event = row_to_event(&row).map_err(|_| StoreError::BrokenChain(seq))?;
            if event.seq != expected_seq
                || event.prev_hash != prev
                || event_hash(&event) != event.hash
            {
                return Err(StoreError::BrokenChain(event.seq));
            }
            prev = Some(event.hash);
            expected_seq += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn append_links_chain_and_reads_back() {
        let store = SqliteStore::in_memory().await.unwrap();
        let s = SessionId::new();
        let a = store
            .append(
                Event::draft("session.created", json!({"title": "Příliš žluťoučký kůň"}))
                    .in_session(s.clone()),
            )
            .await
            .unwrap();
        let b = store
            .append(
                Event::draft("message.user", json!({"text": "ahoj", "n": 0.1}))
                    .in_session(s.clone()),
            )
            .await
            .unwrap();
        store
            .append(Event::draft("system.process.started", json!({"pid": 1})))
            .await
            .unwrap();

        assert_eq!((a.seq, b.seq), (1, 2));
        assert_eq!(a.prev_hash, None);
        assert_eq!(b.prev_hash.as_deref(), Some(a.hash.as_str()));
        store.verify_chain().await.unwrap();

        let read = store.read_after(&s, 0, 100).await.unwrap();
        assert_eq!(read.len(), 2);
        assert_eq!(read[1].hash, b.hash);
        assert_eq!(read[1].payload["n"], json!(0.1));
        assert_eq!(store.read_after(&s, 1, 100).await.unwrap().len(), 1);
        assert_eq!(store.count().await.unwrap(), 3);
    }

    #[tokio::test]
    async fn rejects_update_and_detects_tampering() {
        let store = SqliteStore::in_memory().await.unwrap();
        for i in 0..5 {
            store
                .append(Event::draft("tool.call.finished", json!({"i": i})))
                .await
                .unwrap();
        }
        // Trigger zakáže přepis běžným UPDATE …
        let blocked = sqlx::query("UPDATE events SET payload = '{\"i\":99}' WHERE seq = 3")
            .execute(store.pool())
            .await;
        assert!(blocked.is_err());
        // … a když ho útočník odstraní, přepis odhalí verify_chain.
        sqlx::query("DROP TRIGGER events_no_update")
            .execute(store.pool())
            .await
            .unwrap();
        sqlx::query("UPDATE events SET payload = '{\"i\":99}' WHERE seq = 3")
            .execute(store.pool())
            .await
            .unwrap();
        match store.verify_chain().await {
            Err(StoreError::BrokenChain(3)) => {}
            other => panic!("čekal jsem BrokenChain(3), dostal {other:?}"),
        }
    }

    #[tokio::test]
    async fn reopen_continues_chain_on_disk() {
        let dir = std::env::temp_dir().join(format!("golem-store-test-{}", std::process::id()));
        let path = dir.join("golem.db");
        {
            let store = SqliteStore::open(&path).await.unwrap();
            store
                .append(Event::draft("session.created", json!({})))
                .await
                .unwrap();
            store.pool().close().await;
        }
        let store = SqliteStore::open(&path).await.unwrap();
        let e = store
            .append(Event::draft("session.closed", json!({})))
            .await
            .unwrap();
        assert_eq!(e.seq, 2);
        store.verify_chain().await.unwrap();
        store.pool().close().await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn concurrent_appends_keep_single_chain() {
        let store = std::sync::Arc::new(SqliteStore::in_memory().await.unwrap());
        let mut tasks = Vec::new();
        for i in 0..20 {
            let st = store.clone();
            tasks.push(tokio::spawn(async move {
                st.append(Event::draft("agent.message", json!({"i": i})))
                    .await
                    .unwrap()
            }));
        }
        for t in tasks {
            t.await.unwrap();
        }
        assert_eq!(store.count().await.unwrap(), 20);
        store.verify_chain().await.unwrap();
    }
}
