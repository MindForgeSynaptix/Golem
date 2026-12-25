//! Zálohy `data/` (docs/11 kap. 6, docs/05 „zálohování, obnova dat“): denní snapshot s rotací
//! a obnova ze zálohy + replay event logu.
//!
//! - Databáze SQLite (`*.db`) přes `VACUUM INTO` – konzistentní kopie i za běhu démona; kopie
//!   musí projít `integrity_check`, u `golem.db` se ověří i hash řetěz eventů.
//! - Ostatní soubory se kopírují. Bloby (`blobs/`, obsahově adresované a neměnné) se při shodě
//!   cesty a BLAKE3 hard-linkují z minulé zálohy, takže obrázky a velké výstupy zabírají místo
//!   jen jednou. Jen bloby: hard link sdílí soubor, poškození by zasáhlo všechny zálohy.
//! - Vynechá se regenerovatelné a tajné: `kv-slots` (cache KV modelu), `logs`, `auth.token`,
//!   samotné zálohy, `-wal`/`-shm` (obsah je ve snímku databáze).
//! - Záloha vzniká v `<id>.partial` a teprve celá se přejmenuje; `manifest.json` drží velikost
//!   a BLAKE3 každého souboru (`golem backup verify`).
//! - Obnova nic nemaže: současná data odsune do `data/.pre-restore-<čas>`, nakopíruje zálohu
//!   a volitelně připojí eventy novější než záloha (replay), pokud navazují na její řetěz.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Instant;

use chrono::{DateTime, Local, Utc};
use golem_store::SqliteStore;
use golem_store::snapshot::{self, ChainTip};
use serde::{Deserialize, Serialize};

use crate::GolemEnv;

const MANIFEST: &str = "manifest.json";
const PREFIX: &str = "golem-";
const ASIDE_PREFIX: &str = ".pre-restore-";
/// Zámek starší než tohle patří spadlému procesu.
const STALE_LOCK_S: u64 = 6 * 3600;

#[derive(Debug, Clone)]
pub struct BackupConfig {
    pub enabled: bool,
    pub cron: String,
    pub keep_days: i64,
    pub keep_min: usize,
    pub dir: PathBuf,
    pub sync_dir: Option<PathBuf>,
    pub include_logs: bool,
    pub data_dir: PathBuf,
}

/// Složka, kterou Golem založí na vybraném místě; pozná ji v obou jazycích.
const FOLDERS: [&str; 2] = ["Golem zálohy", "Golem backups"];

/// Připraví vybrané místo pro zálohy a vrátí složku, do které se bude ukládat. Zálohy dostanou
/// vlastní podsložku, ať se nemíchají s cizími soubory; už používanou složku vezme, jak je.
pub fn prepare_dir(data_dir: &Path, picked: &Path, english: bool) -> anyhow::Result<PathBuf> {
    let picked = crate::setup::clean_abs(picked)?;
    let data = crate::setup::clean_abs(data_dir)?;
    if picked.starts_with(&data) {
        anyhow::bail!("tahle složka patří datům Golema, vyber jinou");
    }
    let own = picked.file_name().is_some_and(|n| FOLDERS.iter().any(|f| n == *f));
    let dir = if own || !list(&picked).is_empty() { picked } else { picked.join(FOLDERS[english as usize]) };
    let probe = dir.join(format!("{PREFIX}zkouska.tmp"));
    fs::create_dir_all(&dir)
        .and_then(|()| fs::write(&probe, "zkouška"))
        .and_then(|()| fs::remove_file(&probe))
        .map_err(|e| anyhow::anyhow!("do složky {} nejde zapisovat: {e}", dir.display()))?;
    Ok(dir)
}

impl BackupConfig {
    /// Jde teď do složky zálohovat? Odpojený disk ne; složka založená z okna na něm musí být,
    /// jinak by zálohy skončily na cizím disku se stejným písmenem.
    pub fn reachable(&self) -> bool {
        let made_by_app = self.dir.file_name().is_some_and(|n| FOLDERS.iter().any(|f| n == *f));
        self.dir.is_dir() || (!made_by_app && self.dir.ancestors().last().is_some_and(Path::exists))
    }

    pub fn from_env(env: &GolemEnv) -> Self {
        // živé nastavení: složku jde změnit z okna bez restartu
        let live = env.live();
        let get = |k: &str| live.get("backup").and_then(|b| b.get(k));
        let path = |k: &str| {
            get(k)
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| {
                    let p = PathBuf::from(s);
                    if p.is_absolute() { p } else { env.root.join(p) }
                })
        };
        let data_dir = env.data_dir();
        Self {
            enabled: get("enabled").and_then(|v| v.as_bool()).unwrap_or(true),
            cron: get("cron").and_then(|v| v.as_str()).unwrap_or("30 2 * * *").to_string(),
            keep_days: get("keep_days").and_then(|v| v.as_integer()).unwrap_or(14),
            keep_min: get("keep_min").and_then(|v| v.as_integer()).unwrap_or(3).max(1) as usize,
            dir: path("dir").unwrap_or_else(|| data_dir.join("backups")),
            sync_dir: path("sync_dir"),
            include_logs: get("include_logs").and_then(|v| v.as_bool()).unwrap_or(false),
            data_dir,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FileEntry {
    pub path: String,
    pub size: u64,
    pub blake3: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub db: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    pub id: String,
    pub created_at: DateTime<Utc>,
    pub golem_version: String,
    pub files: Vec<FileEntry>,
    pub bytes: u64,
    /// Souborů převzatých z minulé zálohy (hard link).
    pub linked: usize,
    /// Konec řetězu eventů `golem.db` v záloze (pro replay).
    pub events: Option<ChainTip>,
    /// Řetěz eventů v záloze prošel kontrolou.
    pub chain_ok: bool,
    pub excluded: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupInfo {
    pub id: String,
    pub path: PathBuf,
    pub created_at: DateTime<Utc>,
    pub files: usize,
    pub bytes: u64,
    pub linked: usize,
    pub events_seq: Option<u64>,
    pub chain_ok: bool,
}

impl BackupInfo {
    fn from_manifest(path: PathBuf, m: &Manifest) -> Self {
        Self {
            id: m.id.clone(),
            path,
            created_at: m.created_at,
            files: m.files.len(),
            bytes: m.bytes,
            linked: m.linked,
            events_seq: m.events.as_ref().map(|t| t.seq),
            chain_ok: m.chain_ok,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupResult {
    pub info: BackupInfo,
    pub elapsed_s: f64,
    /// Zálohy smazané rotací.
    pub removed: Vec<String>,
    /// Kopie ve `sync_dir`.
    pub synced: Option<PathBuf>,
    pub warnings: Vec<String>,
}

fn io_err(e: impl std::fmt::Display) -> anyhow::Error {
    anyhow::anyhow!("{e}")
}

fn rel_string(rel: &Path) -> String {
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect::<Vec<_>>()
        .join("/")
}

fn hash_file(path: &Path) -> io::Result<(u64, String)> {
    let mut f = fs::File::open(path)?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut size = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        h.update(&buf[..n]);
    }
    Ok((size, h.finalize().to_hex().to_string()))
}

/// Co se ze `data/` nezálohuje (relativní cesta s `/`).
fn excluded(cfg: &BackupConfig, rel: &str) -> bool {
    let top = rel.split('/').next().unwrap_or(rel);
    let name = rel.rsplit('/').next().unwrap_or(rel);
    let backups_rel = cfg
        .dir
        .strip_prefix(&cfg.data_dir)
        .ok()
        .map(rel_string)
        .filter(|s| !s.is_empty());
    top == "kv-slots"
        // výchozí složka záloh i po přesunu jinam, ať se staré zálohy nezálohují znovu
        || top == "backups"
        // stažené programy modulů: gigabajty, které jdou kdykoli stáhnout znovu
        || top == "modules"
        || (top == "logs" && !cfg.include_logs)
        || rel == "auth.token"
        // klíč, kterým se počítač prokazuje telefonu
        || rel == "phone/server.key"
        || top.starts_with(ASIDE_PREFIX)
        || backups_rel.as_deref().is_some_and(|b| rel == b || rel.starts_with(&format!("{b}/")))
        || name.ends_with("-wal")
        || name.ends_with("-shm")
        || name.ends_with("-journal")
}

fn excluded_list(cfg: &BackupConfig) -> Vec<String> {
    let mut v = vec!["kv-slots".to_string(), "modules".into(), "auth.token".into(), "*-wal, *-shm".into()];
    if !cfg.include_logs {
        v.push("logs".into());
    }
    v
}

/// Soubory k záloze: (relativní cesta, je to databáze).
fn walk(cfg: &BackupConfig) -> io::Result<Vec<(String, bool)>> {
    let mut out = Vec::new();
    let mut stack = vec![cfg.data_dir.clone()];
    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if dir == cfg.data_dir => return Err(e),
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(rel) = path.strip_prefix(&cfg.data_dir) else { continue };
            let rel = rel_string(rel);
            if excluded(cfg, &rel) {
                continue;
            }
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                stack.push(path);
            } else if ft.is_file() {
                out.push((rel.clone(), rel.ends_with(".db")));
            }
        }
    }
    out.sort();
    Ok(out)
}

fn read_manifest(dir: &Path) -> Option<Manifest> {
    serde_json::from_slice(&fs::read(dir.join(MANIFEST)).ok()?).ok()
}

/// Zálohy v adresáři, nejnovější první (jen dokončené s platným manifestem).
pub fn list(dir: &Path) -> Vec<BackupInfo> {
    let mut v: Vec<BackupInfo> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            n.starts_with(PREFIX) && !n.ends_with(".partial")
        })
        .filter_map(|e| read_manifest(&e.path()).map(|m| BackupInfo::from_manifest(e.path(), &m)))
        .collect();
    v.sort_by_key(|a| std::cmp::Reverse(a.created_at));
    v
}

/// Najde zálohu podle id (`latest` = nejnovější) nebo cesty.
pub fn find(cfg: &BackupConfig, id: &str) -> anyhow::Result<BackupInfo> {
    let all = list(&cfg.dir);
    if id == "latest" {
        return all.into_iter().next().ok_or_else(|| anyhow::anyhow!("v {} není žádná záloha", cfg.dir.display()));
    }
    if let Some(b) = all.iter().find(|b| b.id == id) {
        return Ok(b.clone());
    }
    let p = PathBuf::from(id);
    if let Some(m) = read_manifest(&p) {
        return Ok(BackupInfo::from_manifest(p, &m));
    }
    anyhow::bail!("záloha „{id}“ nenalezena (golem backup list)")
}

/// Je čas na zálohu? Další termín cronu po poslední záloze už minul (dohání i zálohu, kterou
/// zmeškal vypnutý počítač).
pub fn due(cfg: &BackupConfig, newest: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    if !cfg.enabled {
        return false;
    }
    let Some(last) = newest else { return true };
    golem_store::tasks::next_after(&cfg.cron, last.with_timezone(&Local)).is_ok_and(|next| next <= now)
}

/// Rotace: smaže zálohy starší než `keep_days`, ale vždy nechá `keep_min` nejnovějších.
pub fn rotate(dir: &Path, keep_days: i64, keep_min: usize, now: DateTime<Utc>) -> Vec<String> {
    let cutoff = now - chrono::Duration::days(keep_days.max(0));
    list(dir)
        .into_iter()
        .skip(keep_min)
        .filter(|b| b.created_at < cutoff)
        .filter_map(|b| fs::remove_dir_all(&b.path).ok().map(|_| b.id))
        .collect()
}

/// Zámek proti dvěma zálohám naráz (démon + CLI).
struct Lock(PathBuf);

impl Lock {
    fn take(dir: &Path) -> anyhow::Result<Self> {
        fs::create_dir_all(dir).map_err(io_err)?;
        let path = dir.join(".lock");
        let stale = fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age.as_secs() > STALE_LOCK_S);
        if stale {
            let _ = fs::remove_file(&path);
        }
        match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                let _ = io::Write::write_all(&mut f, std::process::id().to_string().as_bytes());
                Ok(Self(path))
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                anyhow::bail!("záloha už běží (zámek {})", path.display())
            }
            Err(e) => Err(io_err(e)),
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn copy_tree(src: &Path, dest: &Path) -> io::Result<()> {
    fs::create_dir_all(dest)?;
    for e in fs::read_dir(src)? {
        let e = e?;
        let to = dest.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_tree(&e.path(), &to)?;
        } else {
            fs::copy(e.path(), to)?;
        }
    }
    Ok(())
}

/// Vytvoří zálohu, provede rotaci a případně kopii do `sync_dir`.
pub async fn create(cfg: &BackupConfig) -> anyhow::Result<BackupResult> {
    let started = Instant::now();
    if !cfg.reachable() {
        anyhow::bail!("složka pro zálohy {} není dostupná; připoj disk, nebo v Monitoringu vyber jiné místo", cfg.dir.display());
    }
    let _lock = Lock::take(&cfg.dir)?;
    let now = Utc::now();
    let mut id = format!("{PREFIX}{}", now.with_timezone(&Local).format("%Y%m%d-%H%M%S"));
    if cfg.dir.join(&id).exists() {
        id.push_str(&format!("-{}", now.timestamp_subsec_millis()));
    }
    // zbytky přerušených záloh (pod zámkem žádná jiná neběží)
    for e in fs::read_dir(&cfg.dir).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if n.starts_with(PREFIX) && n.ends_with(".partial") {
            let _ = fs::remove_dir_all(e.path());
        }
    }
    let tmp = cfg.dir.join(format!("{id}.partial"));
    let result = build(cfg, &id, &tmp, now).await;
    let (manifest, mut warnings) = match result {
        Ok(r) => r,
        Err(e) => {
            let _ = fs::remove_dir_all(&tmp);
            return Err(e);
        }
    };
    let final_dir = cfg.dir.join(&id);
    fs::rename(&tmp, &final_dir).map_err(io_err)?;
    let info = BackupInfo::from_manifest(final_dir.clone(), &manifest);
    let removed = rotate(&cfg.dir, cfg.keep_days, cfg.keep_min, now);
    let mut synced = None;
    if let Some(sync) = &cfg.sync_dir {
        let target = sync.join(&id);
        let (src, dst) = (final_dir.clone(), target.clone());
        match tokio::task::spawn_blocking(move || copy_tree(&src, &dst)).await {
            Ok(Ok(())) => {
                rotate(sync, cfg.keep_days, cfg.keep_min, now);
                synced = Some(target);
            }
            Ok(Err(e)) => warnings.push(format!("kopie do {} selhala: {e}", sync.display())),
            Err(e) => warnings.push(format!("kopie do {} selhala: {e}", sync.display())),
        }
    }
    Ok(BackupResult {
        info,
        elapsed_s: started.elapsed().as_secs_f64(),
        removed,
        synced,
        warnings,
    })
}

async fn build(cfg: &BackupConfig, id: &str, tmp: &Path, now: DateTime<Utc>) -> anyhow::Result<(Manifest, Vec<String>)> {
    let c = cfg.clone();
    let files = tokio::task::spawn_blocking(move || walk(&c)).await?.map_err(|e| {
        anyhow::anyhow!("nejde číst {}: {e}", cfg.data_dir.display())
    })?;
    fs::create_dir_all(tmp).map_err(io_err)?;
    let prev = list(&cfg.dir).into_iter().next();
    let prev_files: std::collections::HashMap<String, FileEntry> = prev
        .as_ref()
        .and_then(|p| read_manifest(&p.path))
        .map(|m| m.files.into_iter().map(|f| (f.path.clone(), f)).collect())
        .unwrap_or_default();
    let mut warnings = Vec::new();
    let mut entries = Vec::new();
    let mut events = None;
    let mut chain_ok = true;

    // databáze: konzistentní snímek, kontrola integrity a řetězu
    for (rel, _) in files.iter().filter(|(_, db)| *db) {
        let src = cfg.data_dir.join(rel);
        let dest = tmp.join(rel);
        if let Some(p) = dest.parent() {
            fs::create_dir_all(p).map_err(io_err)?;
        }
        if let Err(e) = snapshot::vacuum_into(&src, &dest).await {
            // není to SQLite (nebo je poškozená) – zkopírovat, ať se nic neztratí
            warnings.push(format!("{rel}: snímek SQLite selhal ({e}), zkopírováno jako soubor"));
            fs::copy(&src, &dest).map_err(io_err)?;
        } else {
            snapshot::integrity_check(&dest)
                .await
                .map_err(|e| anyhow::anyhow!("{rel}: kopie neprošla kontrolou integrity: {e}"))?;
            if rel == "golem.db" {
                match snapshot::verify_chain_at(&dest, true).await {
                    Ok(tip) => events = tip,
                    Err(e) => {
                        chain_ok = false;
                        warnings.push(format!("golem.db: hash řetěz eventů je porušený ({e}) – záloha přesto uložena"));
                    }
                }
            }
        }
        let (size, hash) = hash_file(&dest).map_err(io_err)?;
        entries.push(FileEntry { path: rel.clone(), size, blake3: hash, db: true });
    }

    // ostatní soubory: kopie, nezměněné jako hard link z minulé zálohy
    let plain: Vec<String> = files.iter().filter(|(_, db)| !*db).map(|(r, _)| r.clone()).collect();
    let (data_dir, tmp2) = (cfg.data_dir.clone(), tmp.to_path_buf());
    let prev_dir = prev.map(|p| p.path);
    let (plain_entries, linked, plain_warn) = tokio::task::spawn_blocking(move || {
        let mut out = Vec::new();
        let mut linked = 0usize;
        let mut warn = Vec::new();
        for rel in plain {
            let src = data_dir.join(&rel);
            let dest = tmp2.join(&rel);
            if let Some(p) = dest.parent()
                && let Err(e) = fs::create_dir_all(p)
            {
                warn.push(format!("{rel}: {e}"));
                continue;
            }
            let (size, hash) = match hash_file(&src) {
                Ok(h) => h,
                // soubor mezitím zmizel nebo je zamčený
                Err(e) => {
                    warn.push(format!("{rel}: přeskočeno ({e})"));
                    continue;
                }
            };
            let same = rel.starts_with("blobs/")
                && prev_files.get(&rel).is_some_and(|f| f.size == size && f.blake3 == hash);
            let mut done = false;
            if same && let Some(pd) = &prev_dir {
                done = fs::hard_link(pd.join(&rel), &dest).is_ok();
                if done {
                    linked += 1;
                }
            }
            if !done {
                if let Err(e) = fs::copy(&src, &dest) {
                    warn.push(format!("{rel}: přeskočeno ({e})"));
                    continue;
                }
                // soubor se mohl změnit mezi hashem a kopií – platí to, co je v záloze
                match hash_file(&dest) {
                    Ok((s, h)) => {
                        out.push(FileEntry { path: rel, size: s, blake3: h, db: false });
                        continue;
                    }
                    Err(e) => {
                        warn.push(format!("{rel}: {e}"));
                        continue;
                    }
                }
            }
            out.push(FileEntry { path: rel, size, blake3: hash, db: false });
        }
        (out, linked, warn)
    })
    .await?;
    entries.extend(plain_entries);
    warnings.extend(plain_warn);
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    let manifest = Manifest {
        format: 1,
        id: id.to_string(),
        created_at: now,
        golem_version: env!("CARGO_PKG_VERSION").to_string(),
        bytes: entries.iter().map(|f| f.size).sum(),
        files: entries,
        linked,
        events,
        chain_ok,
        excluded: excluded_list(cfg),
    };
    fs::write(tmp.join(MANIFEST), serde_json::to_vec_pretty(&manifest)?).map_err(io_err)?;
    Ok((manifest, warnings))
}

/// Záloha se zápisem do audit logu (`system.backup.done` / `system.backup.failed`, docs/13).
pub async fn create_recorded(cfg: &BackupConfig, store: &SqliteStore, trigger: &str) -> anyhow::Result<BackupResult> {
    use golem_bus::EventStore;
    let r = create(cfg).await;
    let event = match &r {
        Ok(r) => golem_types::Event::draft(
            "system.backup.done",
            serde_json::json!({
                "id": r.info.id, "trigger": trigger, "files": r.info.files, "bytes": r.info.bytes,
                "linked": r.info.linked, "events_seq": r.info.events_seq, "chain_ok": r.info.chain_ok,
                "elapsed_s": r.elapsed_s, "removed": r.removed, "synced": r.synced.is_some(),
                "warnings": r.warnings,
            }),
        ),
        Err(e) => golem_types::Event::draft(
            "system.backup.failed",
            serde_json::json!({"trigger": trigger, "error": e.to_string()}),
        ),
    };
    let _ = store.append(event).await;
    r
}

#[derive(Debug, Clone, Serialize)]
pub struct VerifyReport {
    pub id: String,
    pub ok: bool,
    pub files: usize,
    pub problems: Vec<String>,
    pub events_seq: Option<u64>,
}

/// Ověří zálohu: každý soubor (velikost, BLAKE3), integritu databází a řetěz eventů.
pub async fn verify(path: &Path) -> anyhow::Result<VerifyReport> {
    let m = read_manifest(path).ok_or_else(|| anyhow::anyhow!("{}: chybí nebo nečitelný {MANIFEST}", path.display()))?;
    let (p, files) = (path.to_path_buf(), m.files.clone());
    let mut problems = tokio::task::spawn_blocking(move || {
        let mut out = Vec::new();
        for f in &files {
            match hash_file(&p.join(&f.path)) {
                Ok((s, h)) if s == f.size && h == f.blake3 => {}
                Ok(_) => out.push(format!("{}: obsah se liší od manifestu", f.path)),
                Err(e) => out.push(format!("{}: {e}", f.path)),
            }
        }
        out
    })
    .await?;
    let mut events_seq = None;
    for f in m.files.iter().filter(|f| f.db) {
        let db = path.join(&f.path);
        if snapshot::integrity_check(&db).await.is_err() {
            // nejde-li otevřít jako SQLite, byla v záloze jako obyčejný soubor (varování při záloze)
            continue;
        }
        if f.path == "golem.db" {
            match snapshot::verify_chain_at(&db, true).await {
                Ok(tip) => {
                    if tip != m.events && m.chain_ok {
                        problems.push("golem.db: konec řetězu eventů nesedí s manifestem".into());
                    }
                    events_seq = tip.map(|t| t.seq);
                }
                Err(e) => problems.push(format!("golem.db: {e}")),
            }
        }
    }
    Ok(VerifyReport {
        id: m.id,
        ok: problems.is_empty(),
        files: m.files.len(),
        problems,
        events_seq,
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct RestoreReport {
    pub id: String,
    pub files: usize,
    /// Kam se odsunula data před obnovou.
    pub moved_aside: PathBuf,
    /// Eventy připojené z odsunuté databáze (novější než záloha).
    pub replayed: usize,
    pub notes: Vec<String>,
    pub events_seq: Option<u64>,
}

/// Obnoví zálohu do `data/`. Démon a ostatní procesy GOLEMu nad `data/` musí být zastavené
/// (soubory v použití nejdou odsunout – pak se nic nezmění).
pub async fn restore(cfg: &BackupConfig, backup: &Path, replay: bool) -> anyhow::Result<RestoreReport> {
    let report = verify(backup).await?;
    if !report.ok {
        anyhow::bail!("záloha neprošla kontrolou: {}", report.problems.join("; "));
    }
    let m = read_manifest(backup).ok_or_else(|| anyhow::anyhow!("chybí manifest"))?;
    let _lock = Lock::take(&cfg.dir)?;
    let aside = cfg.data_dir.join(format!("{ASIDE_PREFIX}{}", Local::now().format("%Y%m%d-%H%M%S")));
    fs::create_dir_all(&aside).map_err(io_err)?;

    // 1) odsunout současná data (vše, co se zálohuje; cache, logy a token zůstávají)
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for e in fs::read_dir(&cfg.data_dir).map_err(io_err)?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let keep = excluded(cfg, &name) && !name.ends_with("-wal") && !name.ends_with("-shm");
        if keep || e.path() == aside {
            continue;
        }
        let to = aside.join(&name);
        if let Err(err) = fs::rename(e.path(), &to) {
            // vrátit, co už se odsunulo
            for (from, to) in moved.iter().rev() {
                let _ = fs::rename(to, from);
            }
            let _ = fs::remove_dir(&aside);
            anyhow::bail!(
                "{name} nejde odsunout ({err}) – zastav golem-daemon a další procesy GOLEMu (TUI, mcp serve) a zkus to znovu"
            );
        }
        moved.push((e.path(), to));
    }

    // 2) nakopírovat zálohu
    let (src, dest, files) = (backup.to_path_buf(), cfg.data_dir.clone(), m.files.clone());
    tokio::task::spawn_blocking(move || -> io::Result<()> {
        for f in &files {
            let to = dest.join(&f.path);
            if let Some(p) = to.parent() {
                fs::create_dir_all(p)?;
            }
            fs::copy(src.join(&f.path), to)?;
        }
        Ok(())
    })
    .await?
    .map_err(|e| anyhow::anyhow!("kopie ze zálohy selhala: {e} – původní data jsou v {}", aside.display()))?;

    // 3) replay: eventy z odsunuté databáze, které záloha ještě nemá
    let mut notes = Vec::new();
    let mut replayed = 0;
    let old_db = aside.join("golem.db");
    let new_db = cfg.data_dir.join("golem.db");
    if replay && old_db.exists() && new_db.exists() {
        let after = m.events.as_ref().map_or(0, |t| t.seq);
        match snapshot::events_after(&old_db, after).await {
            Ok(evs) if evs.is_empty() => notes.push("replay: odsunutá databáze nemá novější eventy".into()),
            Ok(evs) => {
                let store = SqliteStore::open(&new_db).await.map_err(io_err)?;
                match store.import_events(&evs).await {
                    Ok(n) => {
                        replayed = n;
                        if n < evs.len() {
                            notes.push(format!(
                                "replay: připojeno {n} z {} eventů, dál řetěz nenavazuje (porušený log)",
                                evs.len()
                            ));
                        }
                    }
                    Err(e) => notes.push(format!(
                        "replay: eventy nenavazují na zálohu ({e}) – log v {} zůstává pro audit",
                        old_db.display()
                    )),
                }
                store.pool().close().await;
            }
            Err(e) => notes.push(format!("replay: odsunutá databáze nejde číst ({e})")),
        }
        notes.push("replay doplní jen audit log (eventy); relace a úlohy jsou ve stavu zálohy".into());
    }
    let events_seq = if new_db.exists() {
        match snapshot::verify_chain_at(&new_db, false).await {
            Ok(t) => t.map(|t| t.seq),
            Err(e) => {
                notes.push(format!("kontrola řetězu po obnově: {e}"));
                None
            }
        }
    } else {
        None
    };
    Ok(RestoreReport {
        id: m.id,
        files: m.files.len(),
        moved_aside: aside,
        replayed,
        notes,
        events_seq,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use golem_bus::EventStore;
    use golem_types::Event;
    use serde_json::json;

    fn cfg(root: &Path) -> BackupConfig {
        BackupConfig {
            enabled: true,
            cron: "30 2 * * *".into(),
            keep_days: 14,
            keep_min: 2,
            dir: root.join("data").join("backups"),
            sync_dir: Some(root.join("sync")),
            include_logs: false,
            data_dir: root.join("data"),
        }
    }

    async fn seed(data: &Path, n: usize) -> SqliteStore {
        let store = SqliteStore::open(data.join("golem.db")).await.unwrap();
        for i in 0..n {
            store.append(Event::draft("test.event", json!({"i": i}))).await.unwrap();
        }
        store
    }

    #[tokio::test]
    async fn backup_verify_restore_replay() {
        let root = std::env::temp_dir().join(format!("golem-backup-{}", ulid::Ulid::new()));
        let data = root.join("data");
        for d in ["blobs/ab", "kv-slots", "logs", "sessions", "modules/tools"] {
            fs::create_dir_all(data.join(d)).unwrap();
        }
        fs::write(data.join("blobs/ab/abc"), "blob").unwrap();
        fs::write(data.join("sessions/s.json"), "{}").unwrap();
        fs::write(data.join("kv-slots/x.bin"), vec![0u8; 1000]).unwrap();
        fs::write(data.join("logs/l.log"), "log").unwrap();
        fs::write(data.join("modules/tools/uv.exe"), "program").unwrap();
        fs::write(data.join("auth.token"), "secret").unwrap();
        let store = seed(&data, 3).await; // démon „běží“: databáze je otevřená
        let c = cfg(&root);

        let r = create(&c).await.unwrap();
        let paths: Vec<String> = read_manifest(&r.info.path).unwrap().files.into_iter().map(|f| f.path).collect();
        assert_eq!(paths, ["blobs/ab/abc", "golem.db", "sessions/s.json"], "bez cache, logů, tokenu a WAL");
        assert_eq!(r.info.events_seq, Some(3));
        assert!(r.info.chain_ok);
        assert!(r.synced.as_ref().unwrap().join(MANIFEST).exists());
        assert!(verify(&r.info.path).await.unwrap().ok);

        // druhá záloha: nezměněný blob jako hard link, ostatní kopie
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let r2 = create(&c).await.unwrap();
        assert_eq!(r2.info.linked, 1);
        assert_eq!(list(&c.dir).len(), 2);

        // poškozená záloha neprojde
        fs::write(r2.info.path.join("sessions/s.json"), "{\"x\":1}").unwrap();
        let v = verify(&r2.info.path).await.unwrap();
        assert!(!v.ok && v.problems[0].contains("sessions/s.json"), "{v:?}");

        // po záloze přibydou 2 eventy a soubor; obnova první zálohy + replay
        store.append(Event::draft("test.event", json!({"i": 3}))).await.unwrap();
        store.append(Event::draft("test.event", json!({"i": 4}))).await.unwrap();
        fs::write(data.join("sessions/new.json"), "{}").unwrap();
        // otevřená databáze nejde odsunout → nic se nezmění
        let busy = restore(&c, &r.info.path, true).await;
        if busy.is_err() {
            assert!(data.join("sessions/new.json").exists(), "nepovedená obnova nic nezměnila");
        }
        store.pool().close().await;
        drop(store);
        let rep = restore(&c, &r.info.path, true).await.unwrap();
        assert_eq!(rep.replayed, 2, "{rep:?}");
        assert_eq!(rep.events_seq, Some(5));
        assert!(!data.join("sessions/new.json").exists());
        assert!(rep.moved_aside.join("sessions/new.json").exists(), "původní data odsunutá, ne smazaná");
        assert!(data.join("kv-slots/x.bin").exists() && data.join("modules/tools/uv.exe").exists() && data.join("auth.token").exists());
        let restored = SqliteStore::open(data.join("golem.db")).await.unwrap();
        restored.verify_chain().await.unwrap();
        restored.pool().close().await;

        // další záloha odsunutá data nezahrne
        let r3 = create(&c).await.unwrap();
        let m3 = read_manifest(&r3.info.path).unwrap();
        assert!(m3.files.iter().all(|f| !f.path.starts_with(ASIDE_PREFIX)));
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn chosen_folder_and_missing_drive() {
        let root = std::env::temp_dir().join(format!("golem-bdir-{}", ulid::Ulid::new()));
        let (data, usb) = (root.join("data"), root.join("usb"));
        for d in [&data.join("backups/golem-stara"), &usb.join("fotky")] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(data.join("backups/golem-stara/x"), "stará záloha").unwrap();
        fs::write(data.join("a.json"), "{}").unwrap();
        assert!(prepare_dir(&data, &data.join("backups"), false).is_err(), "do dat ne");
        assert!(prepare_dir(&data, &root.join("neni"), false).is_err());
        let dir = prepare_dir(&data, &usb, false).unwrap();
        assert_eq!(dir.file_name().unwrap(), "Golem zálohy");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "zkušební soubor zmizel");
        assert_eq!(prepare_dir(&data, &dir, true).unwrap(), dir, "založenou složku nevnořuje");
        assert!(prepare_dir(&data, &usb, true).unwrap().ends_with("Golem backups"));

        let c = BackupConfig { dir: dir.clone(), sync_dir: None, ..cfg(&root) };
        let r = create(&c).await.unwrap();
        let files = read_manifest(&r.info.path).unwrap().files;
        assert_eq!(files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["a.json"], "staré zálohy se nezálohují");

        // odpojený disk: srozumitelná chyba a složka nevznikne jinde
        fs::rename(&dir, usb.join("pryc")).unwrap();
        let e = create(&c).await.unwrap_err().to_string();
        assert!(e.contains("není dostupná"), "{e}");
        assert!(!dir.exists());
        assert!(!BackupConfig { dir: PathBuf::from("Q:\\zalohy"), ..c }.reachable() || Path::new("Q:\\").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn due_and_rotation() {
        let root = std::env::temp_dir().join(format!("golem-rot-{}", ulid::Ulid::new()));
        let c = cfg(&root);
        let now = Utc::now();
        assert!(due(&c, None, now));
        assert!(!due(&c, Some(now), now));
        assert!(due(&c, Some(now - chrono::Duration::days(2)), now), "zmeškaná záloha se dohání");
        assert!(!due(&BackupConfig { enabled: false, ..c.clone() }, None, now));
        for (i, days) in [1i64, 20, 30, 40].iter().enumerate() {
            let id = format!("{PREFIX}{i}");
            let d = c.dir.join(&id);
            fs::create_dir_all(&d).unwrap();
            let m = Manifest {
                format: 1,
                id,
                created_at: now - chrono::Duration::days(*days),
                golem_version: "t".into(),
                files: vec![],
                bytes: 0,
                linked: 0,
                events: None,
                chain_ok: true,
                excluded: vec![],
            };
            fs::write(d.join(MANIFEST), serde_json::to_vec(&m).unwrap()).unwrap();
        }
        fs::create_dir_all(c.dir.join("golem-x.partial")).unwrap();
        let mut removed = rotate(&c.dir, 14, 2, now);
        removed.sort();
        assert_eq!(removed, ["golem-2", "golem-3"], "2 nejnovější zůstanou, i když je jedna stará");
        assert_eq!(list(&c.dir).len(), 2);
        assert!(c.dir.join("golem-x.partial").exists(), "cizí/rozdělané adresáře se nemažou");
        let _ = fs::remove_dir_all(&root);
    }
}
