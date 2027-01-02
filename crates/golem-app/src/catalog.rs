//! Katalog modelů a doplňků (`config/downloads.toml`): co je stažené, co se hodí k tomuhle
//! počítači a stahování s navázáním a kontrolou SHA-256. Používá ho instalátor (`golem models`),
//! démon i nastavení v UI. Vše míří do složky GOLEMu.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Deserialize)]
pub struct FileEntry {
    #[serde(default)]
    pub url: String,
    /// Repozitář místo souboru; ten stahuje jen `scripts/fetch_models.py`.
    #[serde(default)]
    pub git: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub sha256: String,
    pub path: String,
    #[serde(default)]
    pub unzip: bool,
    /// Z archivu nechat jen tyhle soubory, rovnou v cílové složce.
    #[serde(default)]
    pub only: Vec<String>,
    /// Jen pro sestavení GOLEMu ze zdrojů.
    #[serde(default)]
    pub build: bool,
    #[serde(default)]
    pub license: String,
}

impl FileEntry {
    fn name(&self) -> &str {
        self.url.rsplit('/').next().unwrap_or(&self.url)
    }

    pub(crate) fn stamp(&self, root: &Path) -> PathBuf {
        root.join(&self.path).join(format!(".{}.sha256", self.name()))
    }

    /// Rozbalil do cílové složky něco sám Golem?
    fn stamped(&self, root: &Path) -> bool {
        fs::read_dir(root.join(&self.path)).is_ok_and(|d| d.flatten().any(|e| e.file_name().to_string_lossy().ends_with(".sha256")))
    }

    /// Je na místě? (Velikost, u archivu otisk rozbaleného; celý otisk se ověřuje při stažení.)
    pub fn present(&self, root: &Path) -> bool {
        let target = root.join(&self.path);
        if self.unzip {
            // vlastní llama.cpp bez razítka necháme být; s razítkem jiné verze se stáhne ta z katalogu
            return fs::read_to_string(self.stamp(root)).is_ok_and(|s| s.trim() == self.sha256)
                || (target.join("llama-server.exe").is_file() && !self.stamped(root));
        }
        fs::metadata(target).is_ok_and(|m| m.is_file() && (self.size == 0 || m.len() == self.size))
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Group {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub about: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub ram_gb: u32,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub recommended: bool,
    #[serde(default)]
    pub hidden: bool,
    /// Přidaný uživatelem z Hugging Face (`config/models.local.toml`).
    #[serde(skip)]
    pub custom: bool,
    /// Smí ho Golem vybrat sám ([`crate::tune`])?
    #[serde(default)]
    pub auto: Option<Auto>,
    #[serde(default)]
    pub launch: toml::Table,
    /// Stupně přemýšlení (`reasoning_effort`), které šablona modelu nezná → nejbližší, který zná.
    #[serde(default)]
    pub efforts: BTreeMap<String, String>,
    /// Umí běžet i na Stratě ([`crate::strata`]).
    #[serde(default)]
    pub strata: Option<crate::strata::Profile>,
    #[serde(default)]
    pub file: Vec<FileEntry>,
}

/// Kdy se model hodí pro automatický výběr; hodnoty vycházejí z měření.
#[derive(Debug, Clone, Deserialize)]
pub struct Auto {
    /// RAM, od které je lepší volbou než méně náročné modely.
    pub ram_gb: u64,
    /// Mezi modely se stejnou `ram_gb` je vyšší rychlejší.
    #[serde(default)]
    pub rank: u32,
}

impl Group {
    pub fn is_model(&self) -> bool {
        self.kind == "model"
    }

    /// Soubory pro běh (bez knihoven na sestavení a repozitářů).
    pub fn files(&self) -> impl Iterator<Item = &FileEntry> {
        self.file.iter().filter(|f| !f.build && f.git.is_empty())
    }

    pub fn installed(&self, root: &Path) -> bool {
        self.files().all(|f| f.present(root))
    }

    pub fn size(&self) -> u64 {
        self.files().map(|f| f.size).sum()
    }

    /// Kolik ještě chybí stáhnout. Co už leží v jiné skupině, se nepočítá dvakrát.
    fn missing<'a>(&'a self, root: &'a Path) -> impl Iterator<Item = &'a FileEntry> {
        self.files().filter(move |f| !f.present(root))
    }
}

/// Modely, které si uživatel přidal z Hugging Face; zapisuje [`crate::hf`].
pub const LOCAL: &str = "config/models.local.toml";

/// Nabídka Golema a za ní vlastní modely uživatele.
pub fn load(root: &Path) -> anyhow::Result<Vec<(String, Group)>> {
    let mut all = read(&root.join("config/downloads.toml"))?;
    let local = root.join(LOCAL);
    if local.is_file() {
        // poškozený místní soubor nesmí vzít celou nabídku ani zastavit start
        match read(&local) {
            Ok(own) => all.extend(own.into_iter().filter(|(_, g)| g.is_model()).map(|(id, g)| (id, Group { custom: true, ..g }))),
            Err(e) => tracing::warn!("vlastní modely se nenačetly: {e:#}"),
        }
    }
    Ok(all)
}

/// Skupiny v pořadí ze souboru.
fn read(f: &Path) -> anyhow::Result<Vec<(String, Group)>> {
    let text = fs::read_to_string(f).with_context(|| f.display().to_string())?;
    let mut all: BTreeMap<String, Group> = toml::from_str(&text).with_context(|| f.display().to_string())?;
    // toml::Table pořadí nedrží, vezme se z textu
    let mut order: Vec<String> = Vec::new();
    for l in text.lines() {
        if let Some(id) = l.trim().strip_prefix('[').and_then(|l| l.strip_suffix(']'))
            && all.contains_key(id)
            && !order.iter().any(|o| o == id)
        {
            order.push(id.into());
        }
    }
    Ok(order.into_iter().filter_map(|id| all.remove(&id).map(|g| (id, g))).collect())
}

/// Zvolený model z nabídky.
pub fn model(root: &Path, preset: &str) -> Option<Group> {
    let groups = load(root).ok()?;
    groups.into_iter().find(|(id, g)| id == preset && g.is_model()).map(|(_, g)| g)
}

/// Volby `[llm.main]` zvoleného modelu.
pub fn launch(root: &Path, preset: &str) -> Option<toml::Table> {
    model(root, preset).map(|g| g.launch)
}

// ---------------------------------------------------------------- stahování

#[derive(Debug, Clone, Default, Serialize)]
pub struct Progress {
    /// `running` | `done` | `error` | `canceled`
    pub state: String,
    /// Název skupiny, která se právě stahuje.
    pub item: String,
    pub file: String,
    /// `download` | `verify` | `unpack`
    pub step: String,
    pub done: u64,
    pub total: u64,
    pub bytes_per_s: u64,
    pub error: Option<String>,
}

pub type Report<'a> = &'a (dyn Fn(&Progress) + Send + Sync);

fn hash_file(path: &Path, cancel: &AtomicBool, tick: &mut dyn FnMut(u64)) -> anyhow::Result<Sha256> {
    let mut h = Sha256::new();
    let mut f = File::open(path)?;
    let mut buf = vec![0u8; 4 << 20];
    loop {
        if cancel.load(Ordering::Relaxed) {
            bail!("zrušeno");
        }
        let n = f.read(&mut buf)?;
        if n == 0 {
            return Ok(h);
        }
        h.update(&buf[..n]);
        tick(n as u64);
    }
}

fn hex(h: Sha256) -> String {
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Jen cesty uvnitř cíle.
fn inside(base: &Path, name: &Path) -> anyhow::Result<PathBuf> {
    if name.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
        bail!("archiv míří mimo cíl: {}", name.display());
    }
    Ok(base.join(name))
}

fn unpack(archive: &Path, name: &str, target: &Path, only: &[String]) -> anyhow::Result<()> {
    if !only.is_empty() {
        let all = target.join(".all");
        unpack(archive, name, &all, &[])?;
        pick(&all, target, only)?;
        fs::remove_dir_all(&all)?;
        if let Some(f) = only.iter().find(|f| !target.join(f).is_file()) {
            bail!("{name}: v archivu chybí {f}");
        }
        return Ok(());
    }
    fs::create_dir_all(target)?;
    let file = std::io::BufReader::new(File::open(archive)?);
    if name.ends_with(".zip") {
        let mut z = zip::ZipArchive::new(file)?;
        for i in 0..z.len() {
            let mut e = z.by_index(i)?;
            let out = inside(target, Path::new(&e.name()?.replace('\\', "/")))?;
            if e.is_dir() {
                fs::create_dir_all(&out)?;
                continue;
            }
            if let Some(d) = out.parent() {
                fs::create_dir_all(d)?;
            }
            std::io::copy(&mut e, &mut File::create(&out)?)?;
        }
        return Ok(());
    }
    let reader: Box<dyn Read> = if name.ends_with(".tar.bz2") {
        Box::new(bzip2::read::MultiBzDecoder::new(file))
    } else if name.ends_with(".tgz") || name.ends_with(".tar.gz") {
        Box::new(flate2::read::MultiGzDecoder::new(file))
    } else {
        bail!("neznámý archiv {name}");
    };
    // `unpack_in` sám odmítne cesty a odkazy ven z cíle
    let mut t = tar::Archive::new(reader);
    for e in t.entries()? {
        let mut e = e?;
        if !e.unpack_in(target)? {
            bail!("archiv míří mimo cíl: {}", e.path()?.display());
        }
    }
    Ok(())
}

/// Vybrané soubory z rozbaleného archivu, ať leží v jakékoli podsložce.
fn pick(from: &Path, to: &Path, only: &[String]) -> anyhow::Result<()> {
    for e in fs::read_dir(from)? {
        let e = e?;
        if e.file_type()?.is_dir() {
            pick(&e.path(), to, only)?;
        } else if only.iter().any(|f| e.file_name() == f.as_str()) {
            fs::rename(e.path(), to.join(e.file_name()))?;
        }
    }
    Ok(())
}

/// Přípona souboru, který při výměně ještě používal běžící program.
const REPLACED: &str = "golem-old";

/// Přesune rozbalené soubory na místo. Běžící program Windows přepsat nedovolí, přejmenovat ale ano:
/// doběhne se starým souborem a nový se použije při dalším spuštění.
fn swap_in(from: &Path, to: &Path) -> anyhow::Result<()> {
    fs::create_dir_all(to)?;
    for e in fs::read_dir(to)?.flatten() {
        if e.path().extension().is_some_and(|x| x == REPLACED) {
            let _ = fs::remove_file(e.path());
        }
    }
    for e in fs::read_dir(from)? {
        let e = e?;
        let out = to.join(e.file_name());
        if e.file_type()?.is_dir() {
            swap_in(&e.path(), &out)?;
            continue;
        }
        if out.exists() && fs::remove_file(&out).is_err() {
            let mut old = out.clone().into_os_string();
            old.push(format!(".{REPLACED}"));
            fs::rename(&out, &old).with_context(|| format!("{} nejde vyměnit", out.display()))?;
        }
        fs::rename(e.path(), &out).with_context(|| out.display().to_string())?;
    }
    Ok(())
}

/// Knihovny Visual C++, které instalátor dává vedle programů Golema.
const RUNTIME: [&str; 5] = ["vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll", "msvcp140_1.dll", "vcomp140.dll"];

/// Stažené programy je hledají ve své složce; na počítači bez Visual C++ by se jinak nespustily.
pub(crate) fn add_runtime(root: &Path, dir: &Path) -> std::io::Result<()> {
    let has_exe = fs::read_dir(dir)?.flatten().any(|e| e.path().extension().is_some_and(|x| x == "exe"));
    for dll in RUNTIME {
        let (from, to) = (root.join(dll), dir.join(dll));
        if has_exe && from.is_file() && !to.exists() {
            fs::copy(from, to)?;
        }
    }
    Ok(())
}

/// Zámek proti dvěma stahováním do stejné složky (instalátor a běžící aplikace).
fn lock(root: &Path) -> anyhow::Result<File> {
    let dir = root.join("data");
    fs::create_dir_all(&dir)?;
    let f = OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("downloads.lock"))?;
    f.try_lock().map_err(|_| anyhow::anyhow!("stahování už běží v jiném okně"))?;
    Ok(f)
}

struct Job<'a> {
    root: &'a Path,
    client: reqwest::Client,
    cancel: &'a AtomicBool,
    report: Report<'a>,
    p: Progress,
    /// Hotové soubory; k tomu se přičítá rozdělaný.
    base: u64,
    shown: Instant,
    speed_from: (Instant, u64),
}

impl<'a> Job<'a> {
    fn new(root: &'a Path, cancel: &'a AtomicBool, report: Report<'a>, total: u64) -> anyhow::Result<Self> {
        Ok(Self {
            root,
            client: reqwest::Client::builder().connect_timeout(Duration::from_secs(30)).build()?,
            cancel,
            report,
            p: Progress { state: "running".into(), total, ..Default::default() },
            base: 0,
            shown: Instant::now(),
            speed_from: (Instant::now(), 0),
        })
    }

    fn canceled(&self) -> anyhow::Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            bail!("zrušeno");
        }
        Ok(())
    }

    fn step(&mut self, step: &str) {
        self.p.step = step.into();
        self.p.bytes_per_s = 0;
        self.speed_from = (Instant::now(), self.p.done);
        (self.report)(&self.p);
    }

    fn tick(&mut self, file_done: u64) {
        self.p.done = self.base + file_done;
        if self.shown.elapsed() < Duration::from_millis(500) {
            return;
        }
        self.shown = Instant::now();
        let (t, from) = self.speed_from;
        let secs = t.elapsed().as_secs_f64();
        if secs >= 1.0 {
            self.p.bytes_per_s = (self.p.done.saturating_sub(from) as f64 / secs) as u64;
        }
        if secs > 15.0 {
            self.speed_from = (Instant::now(), self.p.done);
        }
        (self.report)(&self.p);
    }

    /// Stáhne do `part` (naváže) a vrátí otisk celého souboru.
    async fn download(&mut self, f: &FileEntry, part: &Path) -> anyhow::Result<String> {
        let mut last = anyhow::anyhow!("stahování se nepodařilo");
        let mut failures = 0u32;
        while failures < 8 {
            self.canceled()?;
            let mut have = fs::metadata(part).map_or(0, |m| m.len());
            if f.size > 0 && have > f.size {
                fs::remove_file(part)?;
                have = 0;
            }
            let mut hash = Sha256::new();
            if have > 0 {
                self.step("verify");
                let (part, cancel) = (part.to_path_buf(), self.cancel);
                let mut seen = 0;
                hash = hash_file(&part, cancel, &mut |n| {
                    seen += n;
                    self.tick(seen);
                })?;
                if have == f.size {
                    return Ok(hex(hash));
                }
            }
            self.step("download");
            let before = have;
            match self.stream(f, part, &mut have, &mut hash).await {
                Ok(()) if f.size == 0 || have == f.size => return Ok(hex(hash)),
                Ok(()) => last = anyhow::anyhow!("spojení skončilo dřív"),
                Err(e) if e.downcast_ref::<Fatal>().is_some() => return Err(e),
                Err(e) => last = e,
            }
            self.canceled()?;
            // pokrok = síť jen kolísá, pokusy se počítají znovu
            failures = if have > before + (16 << 20) { 1 } else { failures + 1 };
            tokio::time::sleep(Duration::from_secs(2u64.pow(failures.min(5)).min(30))).await;
        }
        Err(last)
    }

    async fn stream(&mut self, f: &FileEntry, part: &Path, have: &mut u64, hash: &mut Sha256) -> anyhow::Result<()> {
        let mut req = self.client.get(&f.url);
        if *have > 0 {
            req = req.header("Range", format!("bytes={have}-"));
        }
        let mut resp = req.send().await?;
        let status = resp.status().as_u16();
        match status {
            200 | 206 => {}
            401 | 403 | 404 | 410 => return Err(Fatal(format!("{}: server vrátil {status}", f.name())).into()),
            s => bail!("server vrátil {s}"),
        }
        let resume = *have > 0 && status == 206;
        if !resume {
            *have = 0;
            *hash = Sha256::new();
        }
        let mut out = OpenOptions::new().create(true).write(true).append(resume).truncate(!resume).open(part)?;
        loop {
            self.canceled()?;
            let next = tokio::time::timeout(Duration::from_secs(60), resp.chunk());
            let Some(chunk) = next.await.map_err(|_| anyhow::anyhow!("server přestal odpovídat"))?? else {
                break;
            };
            out.write_all(&chunk).map_err(|e| Fatal(format!("zápis se nepovedl: {e}")))?;
            hash.update(&chunk);
            *have += chunk.len() as u64;
            self.tick(*have);
        }
        out.sync_all()?;
        Ok(())
    }

    async fn fetch(&mut self, f: &FileEntry, all: &[(String, Group)]) -> anyhow::Result<()> {
        let target = self.root.join(&f.path);
        self.p.file = f.name().into();
        // stejný soubor už leží jinde (sdílená část Q2 a Q4): pevný odkaz, žádná kopie
        if !f.unzip
            && let Some(twin) = all
                .iter()
                .flat_map(|(_, g)| g.files())
                .find(|o| o.sha256 == f.sha256 && o.path != f.path && !o.unzip && o.present(self.root))
        {
            if let Some(d) = target.parent() {
                fs::create_dir_all(d)?;
            }
            let _ = fs::remove_file(&target);
            let from = self.root.join(&twin.path);
            if fs::hard_link(&from, &target).is_ok() || fs::copy(&from, &target).is_ok() {
                self.base += f.size;
                self.tick(0);
                return Ok(());
            }
        }
        let part = if f.unzip {
            target.join(format!("{}.part", f.name()))
        } else {
            PathBuf::from(format!("{}.part", target.display()))
        };
        if let Some(d) = part.parent() {
            fs::create_dir_all(d)?;
        }
        let digest = self.download(f, &part).await?;
        if digest != f.sha256 {
            fs::remove_file(&part)?;
            bail!("{}: stažený soubor nesouhlasí s otiskem, zahodil jsem ho; zkus to znovu", f.name());
        }
        if f.unzip {
            self.step("unpack");
            let (archive, name, dir, only) = (part.clone(), f.name().to_string(), target.clone(), f.only.clone());
            // nejdřív stranou: poškozený archiv nebo plný disk nesmí rozbít verzi, která funguje
            tokio::task::spawn_blocking(move || {
                let fresh = dir.join(".new");
                let _ = fs::remove_dir_all(&fresh);
                let done = unpack(&archive, &name, &fresh, &only).and_then(|()| swap_in(&fresh, &dir));
                let _ = fs::remove_dir_all(&fresh);
                done
            })
            .await??;
            add_runtime(self.root, &target)?;
            fs::remove_file(&part)?;
            fs::write(f.stamp(self.root), &f.sha256)?;
        } else {
            fs::rename(&part, &target)?;
        }
        self.base += f.size;
        self.tick(0);
        Ok(())
    }
}

/// Chyba, kterou opakování nespraví.
#[derive(Debug)]
struct Fatal(String);

impl std::fmt::Display for Fatal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Fatal {}

/// Kolik bajtů se pro skupiny stáhne (bez toho, co už je na disku).
pub fn to_download(root: &Path, all: &[(String, Group)], ids: &[String]) -> u64 {
    let have: HashSet<&str> =
        all.iter().flat_map(|(_, g)| g.files()).filter(|f| f.present(root)).map(|f| f.sha256.as_str()).collect();
    let mut counted = HashSet::new();
    all.iter()
        .filter(|(id, _)| ids.contains(id))
        .flat_map(|(_, g)| g.missing(root))
        .filter(|f| !have.contains(f.sha256.as_str()) && counted.insert(f.sha256.as_str()))
        .map(|f| f.size)
        .sum()
}

/// Vybrané skupiny i s programem llama.cpp, když ho potřebují.
pub fn with_required(all: &[(String, Group)], mut ids: Vec<String>) -> Vec<String> {
    let voice = all.iter().any(|(id, _)| id == "voice") && !ids.iter().any(|i| i == "voice");
    if voice && ids.iter().any(|i| i == "voice-cs") {
        ids.push("voice".into());
    }
    let needs = |(id, g): &(String, Group)| (g.is_model() || id == "memory" || id == "voice-cs") && ids.contains(id);
    if all.iter().any(needs) && !ids.iter().any(|i| i == "llama") {
        ids.insert(0, "llama".into());
    }
    ids
}

/// Stáhne vybrané skupiny. Přerušené stahování příště naváže.
pub async fn install(root: &Path, ids: &[String], cancel: &AtomicBool, report: Report<'_>) -> anyhow::Result<()> {
    let _lock = lock(root)?;
    let all = load(root)?;
    if let Some(bad) = ids.iter().find(|id| !all.iter().any(|(g, _)| g == *id)) {
        bail!("neznámá skupina {bad}; jsou: {}", all.iter().map(|(g, _)| g.as_str()).collect::<Vec<_>>().join(", "));
    }
    let need = to_download(root, &all, ids);
    // rozbalené archivy zaberou víc než stažené
    if let Some(free) = golem_gpu::telemetry::disk_free(root)
        && free < need + need / 20 + (1 << 30)
    {
        bail!("na disku je málo místa: potřeba {:.0} GB, volných {:.0} GB", need as f64 / 1e9 + 1.0, free as f64 / 1e9);
    }
    let total = all
        .iter()
        .filter(|(id, _)| ids.contains(id))
        .flat_map(|(_, g)| g.missing(root))
        .map(|f| f.size)
        .sum();
    let mut job = Job::new(root, cancel, report, total)?;
    for (_, g) in all.iter().filter(|(id, _)| ids.contains(id)) {
        job.p.item = g.name.clone();
        // seznam se počítá postupně: soubor sdílený dvěma skupinami se stáhne jednou
        for f in g.files() {
            if !f.present(root) {
                job.fetch(f, &all).await?;
            }
        }
    }
    job.p.state = "done".into();
    job.p.done = job.p.total;
    report(&job.p);
    Ok(())
}

/// Stáhne a ověří soubory mimo katalog modelů (moduly); co je na místě, přeskočí.
pub(crate) async fn fetch_files(root: &Path, item: &str, files: &[FileEntry], cancel: &AtomicBool, report: Report<'_>) -> anyhow::Result<()> {
    let _lock = lock(root)?;
    let missing: Vec<&FileEntry> = files.iter().filter(|f| !f.present(root)).collect();
    let mut job = Job::new(root, cancel, report, missing.iter().map(|f| f.size).sum())?;
    job.p.item = item.into();
    for f in missing {
        job.fetch(f, &[]).await?;
    }
    Ok(())
}

/// Smaže soubory skupiny, které nepotřebuje jiná stažená skupina. Vrací uvolněné bajty.
pub fn remove(root: &Path, id: &str) -> anyhow::Result<u64> {
    let _lock = lock(root)?;
    let all = load(root)?;
    let (_, g) = all.iter().find(|(g, _)| g == id).with_context(|| format!("neznámá skupina {id}"))?;
    if g.required {
        bail!("{} potřebují všechny lokální modely", g.name);
    }
    let kept: HashSet<&str> = all
        .iter()
        .filter(|(o, og)| o != id && !og.file.is_empty() && og.installed(root))
        .flat_map(|(_, g)| g.files())
        .map(|f| f.path.as_str())
        .collect();
    let mut freed = 0;
    // archivy (programy) zůstávají, jsou malé a sdílejí složku
    for f in g.files().filter(|f| !f.unzip && !kept.contains(f.path.as_str())) {
        let p = root.join(&f.path);
        if let Ok(m) = fs::metadata(&p) {
            fs::remove_file(&p).with_context(|| p.display().to_string())?;
            freed += m.len();
        }
        let _ = fs::remove_file(format!("{}.part", p.display()));
        if g.custom && let Some(d) = p.parent() {
            let _ = fs::remove_dir(d); // jen prázdná
        }
    }
    freed += crate::strata::forget(root, id)?;
    if g.custom {
        crate::hf::forget(root, id)?;
    }
    Ok(freed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, extract::State, http::HeaderMap, response::IntoResponse, routing::get};
    use std::sync::{Arc, atomic::AtomicU32};

    fn sha(b: &[u8]) -> String {
        hex(Sha256::new_with_prefix(b))
    }

    /// Server, který první odpověď utne v půlce.
    async fn serve(body: Vec<u8>) -> (String, Arc<AtomicU32>) {
        let hits = Arc::new(AtomicU32::new(0));
        let st = (Arc::new(body), hits.clone());
        async fn file(State((b, hits)): State<(Arc<Vec<u8>>, Arc<AtomicU32>)>, h: HeaderMap) -> axum::response::Response {
            let from = h
                .get("range")
                .and_then(|v| v.to_str().ok()?.strip_prefix("bytes=")?.strip_suffix('-')?.parse::<usize>().ok());
            let first = hits.fetch_add(1, Ordering::SeqCst) == 0;
            match from {
                Some(n) => (axum::http::StatusCode::PARTIAL_CONTENT, b[n..].to_vec()).into_response(),
                None if first => b[..b.len() / 2].to_vec().into_response(),
                None => b.to_vec().into_response(),
            }
        }
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let app = Router::new().route("/{name}", get(file)).with_state(st);
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (url, hits)
    }

    #[tokio::test]
    async fn resumes_verifies_and_shares_files() {
        let root = std::env::temp_dir().join(format!("golem-catalog-{}", golem_types::JobId::new()));
        fs::create_dir_all(root.join("config")).unwrap();
        let body = vec![7u8; 300_000];
        let (url, hits) = serve(body.clone()).await;
        let good = sha(&body);
        let manifest = format!(
            "[z]\nname='Z'\n[[z.file]]\nurl='{url}/a.gguf'\nsize=300000\nsha256='{good}'\npath='model/z/a.gguf'\n\
             [a]\nname='A'\nkind='model'\nlaunch={{model='x'}}\n[[a.file]]\nurl='{url}/b.gguf'\nsize=300000\nsha256='{good}'\npath='model/a/b.gguf'\n\
             [bad]\n[[bad.file]]\nurl='{url}/c.gguf'\nsize=300000\nsha256='00'\npath='model/c.gguf'\n"
        );
        fs::write(root.join("config/downloads.toml"), manifest).unwrap();
        let all = load(&root).unwrap();
        assert_eq!(all.iter().map(|g| g.0.as_str()).collect::<Vec<_>>(), ["z", "a", "bad"]);
        let ids = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(to_download(&root, &all, &ids(&["z", "a"])), 300_000, "sdílený soubor jednou");

        let go = AtomicBool::new(false);
        install(&root, &ids(&["z", "a"]), &go, &|_| {}).await.unwrap();
        assert_eq!(fs::read(root.join("model/a/b.gguf")).unwrap(), body);
        assert_eq!(hits.load(Ordering::SeqCst), 2, "přerušené navázalo, druhá skupina nestahovala");
        assert!(all[0].1.installed(&root) && all[1].1.installed(&root));

        // špatný otisk se zahodí
        let e = install(&root, &ids(&["bad"]), &go, &|_| {}).await.unwrap_err();
        assert!(e.to_string().contains("nesouhlasí"), "{e}");
        assert!(!root.join("model/c.gguf").exists() && !root.join("model/c.gguf.part").exists());

        // smazání jedné skupiny nechá druhou celou
        remove(&root, "z").unwrap();
        assert!(!root.join("model/z/a.gguf").exists() && root.join("model/a/b.gguf").exists());

        let stop = AtomicBool::new(true);
        assert!(install(&root, &ids(&["z"]), &stop, &|_| {}).await.is_ok(), "stačí odkaz na dvojče");
        remove(&root, "z").unwrap();
        remove(&root, "a").unwrap();
        assert!(install(&root, &ids(&["z"]), &stop, &|_| {}).await.is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn new_version_replaces_the_old_one() {
        let zipped = |text: &str| {
            let mut w = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
            w.start_file("llama-server.exe", zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(text.as_bytes()).unwrap();
            w.finish().unwrap().into_inner()
        };
        let root = std::env::temp_dir().join(format!("golem-archive-{}", golem_types::JobId::new()));
        fs::create_dir_all(root.join("config")).unwrap();
        let publish = async |build: &str| {
            let body = zipped(build);
            let (url, _) = serve(body.clone()).await;
            let manifest = format!(
                "[llama]\nname='L'\n[[llama.file]]\nurl='{url}/llama-{build}.zip'\nsize={}\nsha256='{}'\npath='model/bin'\nunzip=true\n",
                body.len(),
                sha(&body)
            );
            fs::write(root.join("config/downloads.toml"), manifest).unwrap();
        };
        let has = || load(&root).unwrap()[0].1.installed(&root);
        let exe = root.join("model/bin/llama-server.exe");
        let (go, ids) = (AtomicBool::new(false), ["llama".to_string()]);

        // vlastní program bez razítka zůstává
        fs::create_dir_all(root.join("model/bin")).unwrap();
        fs::write(&exe, "vlastni").unwrap();
        publish("b1").await;
        assert!(has());
        fs::remove_file(&exe).unwrap();
        install(&root, &ids, &go, &|_| {}).await.unwrap();
        assert!(has());

        // katalog chce novější, a starý program přitom běží
        publish("b2").await;
        assert!(!has(), "stará verze s razítkem nestačí");
        let running = File::open(&exe).unwrap();
        install(&root, &ids, &go, &|_| {}).await.unwrap();
        drop(running);
        assert!(has());
        assert_eq!(fs::read_to_string(&exe).unwrap(), "b2");
        assert!(!root.join("model/bin/.new").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn only_chosen_files_leave_the_archive() {
        let dir = std::env::temp_dir().join(format!("golem-only-{}", golem_types::JobId::new()));
        fs::create_dir_all(&dir).unwrap();
        let mut w = zip::ZipWriter::new(File::create(dir.join("a.zip")).unwrap());
        for f in ["Release/whisper-server.exe", "Release/ggml.dll", "readme.txt"] {
            w.start_file(f, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(f.as_bytes()).unwrap();
        }
        w.finish().unwrap();
        let out = dir.join("out");
        let only = |n: &str| unpack(&dir.join("a.zip"), "a.zip", &out, &[n.to_string()]);
        only("whisper-server.exe").unwrap();
        let left: Vec<_> = fs::read_dir(&out).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, ["whisper-server.exe"]);
        assert!(only("jiny.dll").unwrap_err().to_string().contains("jiny.dll"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn czech_speech_brings_what_it_needs() {
        let all = read(&crate::GolemEnv::load().unwrap().root.join("config/downloads.toml")).unwrap();
        let mut ids = with_required(&all, vec!["voice-cs".into()]);
        ids.sort();
        assert_eq!(ids, ["llama", "voice", "voice-cs"]);
    }

    #[test]
    fn archives_stay_inside_the_target() {
        assert!(inside(Path::new("x"), Path::new("../a")).is_err());
        assert!(inside(Path::new("x"), Path::new("/a")).is_err());
        assert!(inside(Path::new("x"), Path::new("a/b")).is_ok());
    }

    #[test]
    fn repo_catalogue_is_complete() {
        let env = crate::GolemEnv::load().unwrap();
        // jen nabídka z repozitáře, ne modely přidané na tomhle počítači
        let all = read(&env.root.join("config/downloads.toml")).unwrap();
        assert_eq!(all.iter().filter(|(_, g)| g.is_model()).count(), 5);
        for (id, g) in &all {
            assert!(!g.name.is_empty(), "{id}");
            for f in g.files() {
                assert!(f.size > 0 && f.sha256.len() == 64, "{id}: {}", f.url);
                assert!(f.path.starts_with("model/"), "{id}: vše uvnitř složky GOLEMu");
            }
            if g.is_model() {
                let m = g.launch["model"].as_str().unwrap();
                assert!(g.files().any(|f| f.path == m), "{id}");
                assert!(g.ram_gb > 0 && launch(&env.root, id).is_some());
            }
        }
    }
}
