//! Úklid uložených KV slotů relací (`data/kv-slots`, llama-server `--slot-save-path`).
//!
//! Každá relace má jeden soubor `<id relace>.bin` (1–2 GB při 64K kontextu), který se po
//! každém tahu přepíše. Je to jen cache: chybí-li soubor, `--resume` přepočítá historii
//! (prefill), nic se neztratí. Bez úklidu ale adresář roste s každou relací.
//!
//! Pravidla (v tomto pořadí; `keep_recent` nejnovějších se nemaže nikdy):
//! 1. bez relace – soubor, na který žádná relace v `golem.db` neodkazuje (testy, smazané
//!    relace), starší než hodina (aby se nesmazal slot, jehož relace se právě ukládá);
//! 2. stáří – starší než `max_age_days`;
//! 3. limit – dokud je součet nad `max_total_gb`, od nejstaršího.
//!
//! Smazané sloty se v `golem.db` u relací vynulují, takže pozdější `--resume` nevaruje.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use golem_store::SqliteStore;
use serde::Serialize;

use crate::GolemEnv;

/// Osiřelý slot mladší než tohle se nemaže (relace se možná právě ukládá).
const ORPHAN_GRACE: Duration = Duration::from_secs(3600);
/// Uložené začátky chatů (démon, `Hub::load_prefix`); k žádné relaci nepatří.
pub const PREFIX: &str = "zacatek-";
const KEEP_PREFIXES: usize = 3;
const GB: f64 = 1_073_741_824.0;

#[derive(Debug, Clone)]
pub struct KvSlotsConfig {
    pub dir: PathBuf,
    pub gc: bool,
    pub max_total_bytes: u64,
    pub max_age_days: u64,
    pub keep_recent: usize,
}

impl KvSlotsConfig {
    pub fn from_env(env: &GolemEnv) -> Self {
        let get = |k: &str| env.get(&["kv_slots", k]);
        let dir = env
            .get(&["llm", "main", "slot_save_path"])
            .and_then(|v| v.as_str())
            .unwrap_or("data/kv-slots");
        // relativní „data/kv-slots“ po komponentách, ať cesta nemá smíšená lomítka
        let dir: PathBuf = if std::path::Path::new(dir).is_absolute() {
            PathBuf::from(dir)
        } else {
            dir.split(['/', '\\']).filter(|c| !c.is_empty()).collect()
        };
        let num = |v: Option<&toml::Value>| v.and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)));
        Self {
            dir: if dir.is_absolute() { dir } else { env.root.join(dir) },
            gc: get("gc").and_then(|v| v.as_bool()).unwrap_or(true),
            max_total_bytes: (num(get("max_total_gb")).unwrap_or(20.0).max(0.0) * GB) as u64,
            max_age_days: num(get("max_age_days")).unwrap_or(14.0).max(0.0) as u64,
            keep_recent: get("keep_recent").and_then(|v| v.as_integer()).unwrap_or(3).max(0) as usize,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SlotFile {
    pub name: String,
    pub bytes: u64,
    pub modified: chrono::DateTime<chrono::Utc>,
    /// Relace, která na slot odkazuje.
    pub session: Option<String>,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Orphan,
    Age,
    OverLimit,
}

impl Reason {
    pub fn label(self) -> &'static str {
        match self {
            Reason::Orphan => "bez relace",
            Reason::Age => "starý",
            Reason::OverLimit => "nad limit",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct GcPlan {
    pub delete: Vec<(SlotFile, Reason)>,
    pub keep: Vec<SlotFile>,
}

impl GcPlan {
    pub fn freed(&self) -> u64 {
        self.delete.iter().map(|(f, _)| f.bytes).sum()
    }
    pub fn remaining(&self) -> u64 {
        self.keep.iter().map(|f| f.bytes).sum()
    }
}

/// Sloty v adresáři (jen `*.bin`), nejnovější první, s relací z `golem.db`.
pub async fn scan(cfg: &KvSlotsConfig, store: Option<&SqliteStore>) -> Vec<SlotFile> {
    let refs: HashMap<String, (String, Option<String>)> = match store {
        Some(s) => s
            .kv_slot_refs()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|(f, id, t)| (f, (id, t)))
            .collect(),
        None => HashMap::new(),
    };
    let mut v: Vec<SlotFile> = fs::read_dir(&cfg.dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let meta = e.metadata().ok()?;
            if !meta.is_file() || !name.ends_with(".bin") {
                return None;
            }
            let (session, title) = refs.get(&name).cloned().map_or((None, None), |(s, t)| (Some(s), t));
            Some(SlotFile {
                bytes: meta.len(),
                modified: meta.modified().ok()?.into(),
                name,
                session,
                title,
            })
        })
        .collect();
    v.sort_by_key(|f| std::cmp::Reverse(f.modified));
    // poslední začátky chatů úklid nevidí, starší smaže jako osiřelé
    let mut kept = 0;
    v.retain(|f| {
        kept += usize::from(f.name.starts_with(PREFIX));
        !f.name.starts_with(PREFIX) || kept > KEEP_PREFIXES
    });
    v
}

/// Co smazat (čistá funkce, `files` nejnovější první).
pub fn plan(cfg: &KvSlotsConfig, files: Vec<SlotFile>, now: SystemTime) -> GcPlan {
    let now: chrono::DateTime<chrono::Utc> = now.into();
    let age = |f: &SlotFile| (now - f.modified).to_std().unwrap_or_default();
    let max_age = Duration::from_secs(cfg.max_age_days * 86_400);
    let mut keep = Vec::new();
    let mut delete = Vec::new();
    for (i, f) in files.into_iter().enumerate() {
        let reason = if i < cfg.keep_recent {
            None
        } else if f.session.is_none() && age(&f) > ORPHAN_GRACE {
            Some(Reason::Orphan)
        } else if cfg.max_age_days > 0 && age(&f) > max_age {
            Some(Reason::Age)
        } else {
            None
        };
        match reason {
            Some(r) => delete.push((f, r)),
            None => keep.push(f),
        }
    }
    // limit velikosti: od nejstaršího, chráněné nejnovější zůstávají
    let mut total: u64 = keep.iter().map(|f| f.bytes).sum();
    let protected: HashSet<String> = keep.iter().take(cfg.keep_recent).map(|f| f.name.clone()).collect();
    while total > cfg.max_total_bytes {
        let Some(pos) = keep.iter().rposition(|f| !protected.contains(&f.name)) else { break };
        let f = keep.remove(pos);
        total -= f.bytes;
        delete.push((f, Reason::OverLimit));
    }
    delete.sort_by_key(|(f, _)| std::cmp::Reverse(f.modified));
    GcPlan { delete, keep }
}

#[derive(Debug, Clone, Serialize)]
pub struct GcResult {
    pub deleted: usize,
    pub freed: u64,
    pub remaining: u64,
    pub kept: usize,
    pub sessions_cleared: u64,
    pub errors: Vec<String>,
}

/// Provede plán: smaže soubory a vynuluje odkazy v relacích.
pub async fn execute(cfg: &KvSlotsConfig, plan: &GcPlan, store: Option<&SqliteStore>) -> GcResult {
    let mut gone = Vec::new();
    let mut errors = Vec::new();
    let mut freed = 0;
    for (f, _) in &plan.delete {
        match fs::remove_file(cfg.dir.join(&f.name)) {
            Ok(()) => {
                freed += f.bytes;
                gone.push(f.name.clone());
            }
            // llama-server ho právě zapisuje / čte – příště
            Err(e) => errors.push(format!("{}: {e}", f.name)),
        }
    }
    let sessions_cleared = match store {
        Some(s) => s.clear_kv_slots(&gone).await.unwrap_or(0),
        None => 0,
    };
    GcResult {
        deleted: gone.len(),
        freed,
        remaining: plan.remaining() + plan.delete.iter().filter(|(f, _)| !gone.contains(&f.name)).map(|(f, _)| f.bytes).sum::<u64>(),
        kept: plan.keep.len(),
        sessions_cleared,
        errors,
    }
}

/// Úklid s eventem `system.kv_slots.gc` (jen když se něco smazalo nebo selhalo).
pub async fn gc_recorded(cfg: &KvSlotsConfig, store: &SqliteStore) -> GcResult {
    use golem_bus::EventStore;
    let p = plan(cfg, scan(cfg, Some(store)).await, SystemTime::now());
    let r = execute(cfg, &p, Some(store)).await;
    if r.deleted > 0 || !r.errors.is_empty() {
        let _ = store
            .append(golem_types::Event::draft("system.kv_slots.gc", serde_json::to_value(&r).unwrap_or_default()))
            .await;
    }
    r
}

/// Souhrn pro monitoring.
pub fn usage(cfg: &KvSlotsConfig) -> serde_json::Value {
    let (count, bytes) = fs::read_dir(&cfg.dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".bin"))
        .filter_map(|e| e.metadata().ok())
        .fold((0u64, 0u64), |(c, b), m| (c + 1, b + m.len()));
    serde_json::json!({
        "dir": cfg.dir, "count": count, "bytes": bytes,
        "limit_bytes": cfg.max_total_bytes, "gc": cfg.gc,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: u64 = 3600;

    fn cfg() -> KvSlotsConfig {
        KvSlotsConfig {
            dir: PathBuf::new(),
            gc: true,
            max_total_bytes: 10,
            max_age_days: 14,
            keep_recent: 2,
        }
    }

    fn file(name: &str, gb: u64, hours_ago: u64, session: bool, now: SystemTime) -> SlotFile {
        SlotFile {
            name: name.into(),
            bytes: gb,
            modified: (now - Duration::from_secs(hours_ago * H)).into(),
            session: session.then(|| name.into()),
            title: None,
        }
    }

    fn names(p: &GcPlan) -> Vec<(&str, Reason)> {
        p.delete.iter().map(|(f, r)| (f.name.as_str(), *r)).collect()
    }

    #[test]
    fn plan_rules() {
        let now = SystemTime::now();
        // nejnovější první
        let files = vec![
            file("a", 3, 0, false, now),        // chráněný (keep_recent), i když bez relace
            file("b", 3, 1, true, now),         // chráněný
            file("c", 1, 0, false, now),        // bez relace, ale mladší než hodina
            file("d", 2, 5, false, now),        // bez relace → smazat
            file("e", 2, 24, true, now),        // drží se, pokud se vejde
            file("f", 2, 48, true, now),        // nad limit
            file("g", 1, 20 * 24, true, now),   // starší než 14 dní
        ];
        let p = plan(&cfg(), files, now);
        assert_eq!(names(&p), [("d", Reason::Orphan), ("f", Reason::OverLimit), ("g", Reason::Age)]);
        assert_eq!(p.remaining(), 9);
        assert_eq!(p.freed(), 5);

        // limit nesmaže chráněné, ani když je nad ním
        let p = plan(&KvSlotsConfig { max_total_bytes: 0, ..cfg() }, vec![file("a", 5, 0, true, now), file("b", 5, 1, true, now)], now);
        assert!(p.delete.is_empty());
        // keep_recent = 0, max_age_days = 0 (vypnuto)
        let p = plan(
            &KvSlotsConfig { keep_recent: 0, max_age_days: 0, max_total_bytes: 100, ..cfg() },
            vec![file("old", 1, 100 * 24, true, now), file("orphan", 1, 2, false, now)],
            now,
        );
        assert_eq!(names(&p), [("orphan", Reason::Orphan)]);
    }

    #[tokio::test]
    async fn gc_deletes_and_clears_sessions() {
        let root = std::env::temp_dir().join(format!("golem-kv-{}", ulid::Ulid::new()));
        let dir = root.join("kv-slots");
        fs::create_dir_all(&dir).unwrap();
        let store = SqliteStore::open(root.join("golem.db")).await.unwrap();
        for (id, size) in [("S1", 4usize), ("S2", 4), ("S3", 4)] {
            fs::write(dir.join(format!("{id}.bin")), vec![0u8; size]).unwrap();
            let mut rec = golem_store::SessionRecord { id: id.into(), project: "p".into(), ..Default::default() };
            rec.kv_slot_file = Some(format!("{id}.bin"));
            store.save_session(&rec, &[]).await.unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
        fs::write(dir.join("notes.txt"), "x").unwrap();
        let c = KvSlotsConfig { dir: dir.clone(), gc: true, max_total_bytes: 8, max_age_days: 14, keep_recent: 1 };
        let files = scan(&c, Some(&store)).await;
        assert_eq!(files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["S3.bin", "S2.bin", "S1.bin"]);
        assert!(files.iter().all(|f| f.session.is_some()));
        let r = gc_recorded(&c, &store).await;
        assert_eq!((r.deleted, r.freed, r.remaining, r.sessions_cleared), (1, 4, 8, 1), "{r:?}");
        assert!(!dir.join("S1.bin").exists() && dir.join("S3.bin").exists() && dir.join("notes.txt").exists());
        let refs = store.kv_slot_refs().await.unwrap();
        assert_eq!(refs.len(), 2);
        assert_eq!(usage(&c)["bytes"], 8);
        store.pool().close().await;
        let _ = fs::remove_dir_all(&root);
    }
}
