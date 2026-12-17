//! Snímky SQLite pro zálohy (docs/11 kap. 6): konzistentní kopie za běhu (`VACUUM INTO` –
//! čte v jedné transakci, zdroj nemění a nevadí mu běžící démon), kontrola integrity a hash
//! řetězu kopie bez migrací a bez zápisu, eventy pro replay po obnově.

use std::path::Path;
use std::time::Duration;

use golem_bus::{StoreError, event_hash};
use golem_types::Event;
use sqlx::Row;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};

fn backend(e: impl std::fmt::Display) -> StoreError {
    StoreError::Backend(e.to_string())
}

/// Spojení na existující databázi bez migrací. `immutable` = soubor se nemění (kopie v záloze):
/// žádné zámky ani `-shm`, jde číst i z adresáře jen pro čtení.
async fn pool(path: &Path, immutable: bool) -> Result<SqlitePool, StoreError> {
    let opts = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(false)
        .read_only(immutable)
        .immutable(immutable)
        .busy_timeout(Duration::from_secs(10));
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await
        .map_err(backend)
}

/// Konzistentní kopie databáze `src` do nového souboru `dest` (nesmí existovat).
pub async fn vacuum_into(src: &Path, dest: &Path) -> Result<(), StoreError> {
    let p = pool(src, false).await?;
    let r = sqlx::query("VACUUM INTO ?")
        .bind(dest.to_string_lossy().to_string())
        .execute(&p)
        .await
        .map_err(backend);
    p.close().await;
    r.map(|_| ())
}

/// `PRAGMA integrity_check` kopie; chyba s popisem, když není „ok“.
pub async fn integrity_check(path: &Path) -> Result<(), StoreError> {
    let p = pool(path, true).await?;
    let rows: Vec<String> = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_all(&p)
        .await
        .map_err(backend)?;
    p.close().await;
    if rows.len() == 1 && rows[0] == "ok" {
        Ok(())
    } else {
        Err(StoreError::Backend(format!("integrity_check: {}", rows.join("; "))))
    }
}

/// Konec řetězu eventů.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChainTip {
    pub seq: u64,
    pub hash: String,
}

async fn has_events(p: &SqlitePool) -> Result<bool, StoreError> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'events'")
        .fetch_one(p)
        .await
        .map_err(backend)?;
    Ok(n > 0)
}

const SELECT: &str = "SELECT seq, id, ts, session_id, agent_id, kind, payload, schema_version, prev_hash, hash FROM events";

/// Ověří celý hash řetěz databáze (jen čtení). `None` = databáze nemá tabulku eventů nebo je
/// prázdná; `BrokenChain(seq)` = první vadný event.
pub async fn verify_chain_at(path: &Path, immutable: bool) -> Result<Option<ChainTip>, StoreError> {
    use futures::StreamExt;
    let p = pool(path, immutable).await?;
    if !has_events(&p).await? {
        p.close().await;
        return Ok(None);
    }
    let mut tip: Option<ChainTip> = None;
    {
        let sql = format!("{SELECT} ORDER BY seq");
        let mut rows = sqlx::query(sqlx::AssertSqlSafe(sql)).fetch(&p);
        let mut expected = 1u64;
        while let Some(row) = rows.next().await {
            let row = row.map_err(backend)?;
            let seq = row.get::<i64, _>("seq") as u64;
            let e = crate::sqlite::row_to_event(&row).map_err(|_| StoreError::BrokenChain(seq))?;
            if e.seq != expected || e.prev_hash != tip.as_ref().map(|t| t.hash.clone()) || event_hash(&e) != e.hash {
                return Err(StoreError::BrokenChain(e.seq));
            }
            tip = Some(ChainTip { seq: e.seq, hash: e.hash });
            expected += 1;
        }
    }
    p.close().await;
    Ok(tip)
}

/// Eventy se `seq > after` (vzestupně) z jiné databáze – replay po obnově ze zálohy.
pub async fn events_after(path: &Path, after: u64) -> Result<Vec<Event>, StoreError> {
    let p = pool(path, false).await?;
    if !has_events(&p).await? {
        p.close().await;
        return Ok(Vec::new());
    }
    let sql = format!("{SELECT} WHERE seq > ? ORDER BY seq");
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(after as i64)
        .fetch_all(&p)
        .await
        .map_err(backend)?;
    p.close().await;
    rows.iter().map(crate::sqlite::row_to_event).collect()
}
