//! Checkpointy a rewind (docs/04 kap. 8): před první změnou souboru v tahu (`write`, `edit`,
//! `subagent_merge`) se jeho dosavadní obsah uloží do blob store (`data/blobs`, BLAKE3 – stejné
//! rozložení jako `golem_store::BlobStore`). Každý tah si pamatuje, kde v konverzaci začal;
//! „vrať o N tahů“ obnoví soubory i konverzaci.
//!
//! Změny přes `shell` (a jiné programy) se nesledují – jen soubory, které měnily nástroje GOLEMu.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

/// Stav souboru před změnou: `blob` = obsah, `None` = soubor neexistoval.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileSnapshot {
    pub path: PathBuf,
    pub blob: Option<String>,
}

/// Jeden tah uživatele (zpráva → běh agenta).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnCheckpoint {
    /// Unixový čas začátku tahu (s).
    pub at: u64,
    /// Začátek zprávy uživatele (pro výpis).
    pub prompt: String,
    /// Počet zpráv relace před tahem (rewind konverzace = zkrácení na tento počet).
    pub messages: usize,
    /// Počet kompresí historie před tahem (po další kompresi nejde konverzaci přesně vrátit).
    pub compactions: u32,
    /// Taint relace před tahem.
    pub tainted: bool,
    /// Soubory změněné v tahu (stav před první změnou).
    pub files: Vec<FileSnapshot>,
}

/// Záznam snímků běžícího tahu; sdílený kontexty nástrojů (i subagentů v projektu).
#[derive(Debug)]
pub struct FileCheckpoints {
    blob_root: PathBuf,
    turn: Mutex<Vec<FileSnapshot>>,
}

fn blob_path(root: &Path, hex: &str) -> PathBuf {
    root.join(&hex[0..2]).join(&hex[2..4]).join(hex)
}

/// Uloží data do blob store a vrátí adresu `b3:<hex>`.
pub fn put_blob(root: &Path, data: &[u8]) -> std::io::Result<String> {
    let hex = blake3::hash(data).to_hex().to_string();
    let path = blob_path(root, &hex);
    if !path.exists() {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, data)?;
        std::fs::rename(&tmp, &path)?;
    }
    Ok(format!("b3:{hex}"))
}

pub fn get_blob(root: &Path, address: &str) -> std::io::Result<Vec<u8>> {
    let hex = address.strip_prefix("b3:").unwrap_or(address);
    if hex.len() < 4 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(std::io::Error::other(format!("neplatná adresa blobu {address}")));
    }
    std::fs::read(blob_path(root, hex))
}

impl FileCheckpoints {
    pub fn new(blob_root: impl Into<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            blob_root: blob_root.into(),
            turn: Mutex::new(Vec::new()),
        })
    }

    pub fn blob_root(&self) -> &Path {
        &self.blob_root
    }

    /// Uloží stav souboru před jeho první změnou v tahu. Chyba = změna by nešla vrátit.
    pub fn before_modify(&self, path: &Path) -> std::io::Result<()> {
        let path = crate::normalize_path(path);
        let mut turn = self.turn.lock().map_err(|_| std::io::Error::other("zámek"))?;
        if turn.iter().any(|s| s.path == path) {
            return Ok(());
        }
        let blob = match std::fs::read(&path) {
            Ok(data) => Some(put_blob(&self.blob_root, &data)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        turn.push(FileSnapshot { path, blob });
        Ok(())
    }

    /// Začátek tahu; vrací snímky přerušeného předchozího tahu (patří k němu).
    pub fn begin_turn(&self) -> Vec<FileSnapshot> {
        self.turn
            .lock()
            .map(|mut t| std::mem::take(&mut *t))
            .unwrap_or_default()
    }

    /// Konec tahu: snímky změněných souborů.
    pub fn end_turn(&self) -> Vec<FileSnapshot> {
        self.begin_turn()
    }

    /// Snímky rozběhnutého tahu (pro uložení relace uprostřed tahu / po přerušení).
    pub fn pending(&self) -> Vec<FileSnapshot> {
        self.turn.lock().map(|t| t.clone()).unwrap_or_default()
    }
}

/// Přidá snímky do seznamu; u souboru platí první (nejstarší) stav.
pub fn merge_snapshots(into: &mut Vec<FileSnapshot>, more: Vec<FileSnapshot>) {
    for s in more {
        if !into.iter().any(|x| x.path == s.path) {
            into.push(s);
        }
    }
}

/// Co udělá „vrať o N tahů“.
#[derive(Debug, Clone, PartialEq)]
pub struct RewindPlan {
    /// Kolik checkpointů (tahů) zůstane.
    pub keep: usize,
    /// Počet zpráv po vrácení; `None` = konverzaci nejde přesně vrátit (mezitím komprese).
    pub messages: Option<usize>,
    pub tainted: bool,
    /// Soubory a stav, na který se vrátí (nejstarší snímek z vracených tahů).
    pub files: Vec<FileSnapshot>,
}

/// Plán vrácení o `turns` posledních tahů (`None` = tolik tahů není).
pub fn plan_rewind(
    checkpoints: &[TurnCheckpoint],
    turns: usize,
    current_compactions: u32,
) -> Option<RewindPlan> {
    if turns == 0 || turns > checkpoints.len() {
        return None;
    }
    let keep = checkpoints.len() - turns;
    let target = &checkpoints[keep];
    let mut files = Vec::new();
    for cp in &checkpoints[keep..] {
        merge_snapshots(&mut files, cp.files.clone());
    }
    Some(RewindPlan {
        keep,
        messages: (target.compactions == current_compactions).then_some(target.messages),
        tainted: target.tainted,
        files,
    })
}

/// Výsledek obnovy jednoho souboru.
#[derive(Debug, Clone, PartialEq)]
pub enum FileRestore {
    /// Obsah vrácen; `backup` = blob se stavem před vrácením (aby šel rewind ručně vrátit).
    Restored { backup: Option<String> },
    /// Soubor před tahem neexistoval → smazán.
    Deleted { backup: Option<String> },
    /// Stav už odpovídá (nic se neměnilo).
    Unchanged,
    Failed(String),
}

/// Vrátí soubory na stav ze snímků. Současný obsah se předtím uloží do blob store.
pub fn restore_files(blob_root: &Path, files: &[FileSnapshot]) -> Vec<(PathBuf, FileRestore)> {
    let mut out = Vec::new();
    let mut done = HashSet::new();
    for snap in files {
        if !done.insert(snap.path.clone()) {
            continue;
        }
        let current = std::fs::read(&snap.path).ok();
        let backup = match &current {
            Some(data) => match put_blob(blob_root, data) {
                Ok(b) => Some(b),
                Err(e) => {
                    out.push((snap.path.clone(), FileRestore::Failed(format!("záloha: {e}"))));
                    continue;
                }
            },
            None => None,
        };
        let result = match &snap.blob {
            Some(addr) => {
                if backup.as_deref() == Some(addr.as_str()) {
                    FileRestore::Unchanged
                } else {
                    match get_blob(blob_root, addr).and_then(|data| {
                        if let Some(parent) = snap.path.parent() {
                            std::fs::create_dir_all(parent)?;
                        }
                        std::fs::write(&snap.path, data)
                    }) {
                        Ok(()) => FileRestore::Restored { backup },
                        Err(e) => FileRestore::Failed(e.to_string()),
                    }
                }
            }
            None => match current {
                None => FileRestore::Unchanged,
                Some(_) => match std::fs::remove_file(&snap.path) {
                    Ok(()) => FileRestore::Deleted { backup },
                    Err(e) => FileRestore::Failed(e.to_string()),
                },
            },
        };
        out.push((snap.path.clone(), result));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cp(messages: usize, compactions: u32, files: Vec<FileSnapshot>) -> TurnCheckpoint {
        TurnCheckpoint {
            at: 0,
            prompt: String::new(),
            messages,
            compactions,
            tainted: false,
            files,
        }
    }

    #[test]
    fn snapshots_plan_and_restore() {
        let dir = std::env::temp_dir().join(format!("golem-cp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let blobs = dir.join("blobs");
        let a = dir.join("a.txt");
        let b = dir.join("new/b.txt");
        std::fs::write(&a, "v1").unwrap();
        let fc = FileCheckpoints::new(&blobs);

        // tah 1: a v1 → v2, b vznikne
        assert!(fc.begin_turn().is_empty());
        fc.before_modify(&a).unwrap();
        std::fs::write(&a, "v2").unwrap();
        fc.before_modify(&a).unwrap(); // druhá změna v tahu se nezapisuje
        fc.before_modify(&b).unwrap();
        std::fs::create_dir_all(b.parent().unwrap()).unwrap();
        std::fs::write(&b, "nový").unwrap();
        let t1 = fc.end_turn();
        assert_eq!(t1.len(), 2);
        assert!(t1[0].blob.is_some() && t1[1].blob.is_none());

        // tah 2: a v2 → v3 (přerušený – snímky si vyzvedne další begin_turn)
        fc.before_modify(&a).unwrap();
        std::fs::write(&a, "v3").unwrap();
        assert_eq!(fc.pending().len(), 1);
        let t2 = fc.begin_turn();
        let cps = vec![cp(1, 0, t1), cp(4, 0, t2)];

        // o 1 tah: a → v2, b zůstane
        let p = plan_rewind(&cps, 1, 0).unwrap();
        assert_eq!((p.keep, p.messages), (1, Some(4)));
        let r = restore_files(&blobs, &p.files);
        assert!(matches!(r[0].1, FileRestore::Restored { backup: Some(_) }));
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "v2");

        // o 2 tahy: a → v1, b smazán; konverzace na 1 zprávu
        let p = plan_rewind(&cps, 2, 0).unwrap();
        assert_eq!((p.keep, p.messages), (0, Some(1)));
        let r = restore_files(&blobs, &p.files);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "v1");
        assert!(!b.exists());
        assert!(r.iter().any(|(_, x)| matches!(x, FileRestore::Deleted { .. })));
        // záloha stavu před rewindem jde vrátit
        if let Some((_, FileRestore::Restored { backup: Some(bk) })) =
            r.iter().find(|(p, _)| p == &crate::normalize_path(&a))
        {
            assert_eq!(get_blob(&blobs, bk).unwrap(), b"v2");
        } else {
            panic!("{r:?}");
        }
        // opakovaný rewind už nic nemění
        let again = restore_files(&blobs, &p.files);
        assert!(again.iter().all(|(_, x)| *x == FileRestore::Unchanged), "{again:?}");

        // po kompresi konverzaci vrátit nejde, soubory ano
        assert_eq!(plan_rewind(&cps, 1, 1).unwrap().messages, None);
        assert!(plan_rewind(&cps, 3, 0).is_none() && plan_rewind(&cps, 0, 0).is_none());
        assert!(get_blob(&blobs, "b3:../../x").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
