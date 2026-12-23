//! Úložiště GOLEMu (docs/13 kap. 1).
//! - `sqlite`: SQLite přes `sqlx` (WAL, migrace v `migrations/`), `SqliteStore` implementuje `EventStore`.
//! - blob store (BLAKE3): velké výstupy nástrojů, obrázky, audio, checkpointy.
//! - F3: LanceDB (vektory + FTS) pro NCM a knowledge base.

pub mod eval;
pub mod gaps;
pub mod sessions;
pub mod skills;
pub mod snapshot;
pub mod sqlite;
pub mod tasks;
pub mod traces;

pub use eval::EvalResultRow;
pub use sessions::{SessionRecord, SessionSummary};
pub use sqlite::SqliteStore;
pub use traces::SessionTrace;
pub use tasks::{Executor, TaskRecord, TaskRun, TaskSpec};

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Bloby v `data/blobs/ab/cd/<hash>`; stejný obsah = stejný soubor (deduplikace zdarma).
pub struct BlobStore {
    root: PathBuf,
}

impl BlobStore {
    pub fn new(root: impl Into<PathBuf>) -> io::Result<Self> {
        let root = root.into();
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    fn path_for(&self, hash_hex: &str) -> PathBuf {
        self.root
            .join(&hash_hex[0..2])
            .join(&hash_hex[2..4])
            .join(hash_hex)
    }

    /// Uloží data a vrátí adresu `b3:<hex>`.
    pub fn put(&self, data: &[u8]) -> io::Result<String> {
        let hex = blake3::hash(data).to_hex().to_string();
        let path = self.path_for(&hex);
        if !path.exists() {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            let tmp = path.with_extension("tmp");
            fs::write(&tmp, data)?;
            fs::rename(&tmp, &path)?; // atomické zveřejnění
        }
        Ok(format!("b3:{hex}"))
    }

    pub fn get(&self, address: &str) -> io::Result<Vec<u8>> {
        let hex = address.strip_prefix("b3:").unwrap_or(address);
        fs::read(self.path_for(hex))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_get_roundtrip_and_dedup() {
        let dir = std::env::temp_dir().join(format!("golem-blob-test-{}", std::process::id()));
        let store = BlobStore::new(&dir).unwrap();
        let a = store.put(b"ahoj golem").unwrap();
        let b = store.put(b"ahoj golem").unwrap();
        assert_eq!(a, b);
        assert_eq!(store.get(&a).unwrap(), b"ahoj golem");
        let _ = fs::remove_dir_all(dir);
    }
}
