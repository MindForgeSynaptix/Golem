//! Obchod s moduly (`config/modules.toml`): stáhne program v pevné verzi, připraví ho a připojí
//! jako MCP server i s jeho dovednostmi. Vše leží v `data/modules`, do systému se nic neinstaluje.
//! Modul bez serveru (Pravopis) jsou jen data pro funkci, kterou má Golem v sobě.
//!
//! Spustí se jen to, co je v katalogu a souhlasí s otiskem. Souhlas s nástroji dává uživatel tím, že
//! modul nainstaluje (soubor se servery se potvrdí stejně jako `golem mcp trust`); samotná volání dál
//! hlídají pravidla.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead};

use crate::GolemEnv;
use crate::catalog::{self, FileEntry, Progress, Report};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Module {
    pub name: String,
    pub about: String,
    pub version: String,
    pub homepage: String,
    pub license: String,
    /// Kolik se zhruba stáhne a kolik místa zabere.
    pub download: u64,
    pub disk: u64,
    /// Složka programu uvnitř balíčku.
    #[serde(default)]
    pub program: String,
    #[serde(default)]
    pub skills: String,
    /// Kam modul ukládá výsledky; při odebrání zůstávají.
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub examples: Vec<String>,
    pub file: Vec<FileEntry>,
    #[serde(default)]
    pub step: Vec<Step>,
    #[serde(default)]
    pub option: Vec<Choice>,
    pub mcp: Option<Server>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Navíc na počítači bez karty NVIDIA.
    #[serde(default)]
    pub env_cpu: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub name: String,
    pub run: Vec<String>,
    /// Kolik přitom přibude ve složce s knihovnami (pro ukazatel průběhu).
    #[serde(default)]
    pub bytes: u64,
}

/// Volitelná část, kterou uživatel při instalaci zaškrtne.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub id: String,
    pub name: String,
    pub about: String,
    pub step: String,
    pub run: Vec<String>,
    #[serde(default)]
    pub bytes: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    pub timeout_s: Option<u64>,
}

/// Co je nainstalované (`data/modules/state.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Installed {
    pub version: String,
    pub enabled: bool,
    #[serde(default)]
    pub options: Vec<String>,
    /// Kolik nástrojů modul nabídl při zkoušce po instalaci.
    #[serde(default)]
    pub tools: usize,
}

type State = BTreeMap<String, Installed>;

/// Modul se slovníky pro kontrolu pravopisu.
const SPELLING: &str = "pravopis";

fn dir(root: &Path) -> PathBuf {
    root.join("data").join("modules")
}

/// MCP servery nainstalovaných modulů.
pub fn mcp_file(root: &Path) -> PathBuf {
    dir(root).join("mcp.json")
}

pub fn load(root: &Path) -> anyhow::Result<BTreeMap<String, Module>> {
    let f = root.join("config/modules.toml");
    let text = fs::read_to_string(&f).with_context(|| f.display().to_string())?;
    let all: BTreeMap<String, Module> = toml::from_str(&text).with_context(|| f.display().to_string())?;
    Ok(all)
}

pub fn state(root: &Path) -> State {
    fs::read_to_string(dir(root).join("state.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn slashes(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// Složka, kterou rozbalený balíček spravuje.
fn home(root: &Path, id: &str) -> PathBuf {
    dir(root).join(id)
}

impl Module {
    fn program(&self, root: &Path, id: &str) -> PathBuf {
        home(root, id).join(&self.program)
    }

    fn vars(&self, root: &Path, id: &str) -> [(&'static str, String); 4] {
        [
            ("module", slashes(&self.program(root, id))),
            ("tools", slashes(&dir(root).join("tools"))),
            ("cache", slashes(&dir(root).join("cache"))),
            ("golem", slashes(root)),
        ]
    }

    /// Prostředí programu. Knihovny, Python i modely drží ve složce Golema; co už má uživatel
    /// v systému nastavené jinak (vlastní cache), platí dál.
    fn environment(&self, root: &Path, id: &str, nvidia: bool) -> BTreeMap<String, String> {
        let mut env: BTreeMap<String, String> = [
            ("UV_CACHE_DIR", "${cache}/uv"),
            ("UV_PYTHON_INSTALL_DIR", "${cache}/python"),
            ("UV_PYTHON_PREFERENCE", "only-managed"),
            ("HF_HOME", "${cache}/huggingface"),
            ("DENO_DIR", "${cache}/deno"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), std::env::var(k).unwrap_or_else(|_| v.into())))
        .collect();
        env.insert("HF_HUB_DISABLE_SYMLINKS_WARNING".into(), "1".into());
        env.insert("PATH".into(), "${tools};${PATH}".into());
        env.extend(self.env.clone());
        if !nvidia {
            env.extend(self.env_cpu.clone());
        }
        let vars = self.vars(root, id);
        for v in env.values_mut() {
            *v = golem_mcp::client::expand(v, &vars);
        }
        env
    }

    /// Jméno a nastavení MCP serveru; `None` = modul žádný nemá.
    fn server(&self, root: &Path, id: &str, enabled: bool, nvidia: bool) -> Option<(String, Value)> {
        let mcp = self.mcp.as_ref()?;
        let vars = self.vars(root, id);
        let x = |s: &String| golem_mcp::client::expand(s, &vars);
        let config = json!({
            "command": x(&mcp.command),
            "args": mcp.args.iter().map(x).collect::<Vec<_>>(),
            "cwd": slashes(&self.program(root, id)),
            "env": self.environment(root, id, nvidia),
            "timeout_s": mcp.timeout_s,
            "enabled": enabled,
        });
        Some((mcp.name.clone(), config))
    }
}

/// Slovníky pravopisu, když je modul nainstalovaný a zapnutý.
pub fn spelling_dir(root: &Path) -> Option<PathBuf> {
    state(root).get(SPELLING).is_some_and(|s| s.enabled).then(|| home(root, SPELLING))
}

/// Dovednosti zapnutých modulů.
pub fn skill_dirs(root: &Path) -> Vec<PathBuf> {
    let st = state(root);
    if st.is_empty() {
        return vec![];
    }
    load(root)
        .unwrap_or_default()
        .into_iter()
        .filter(|(id, m)| !m.skills.is_empty() && st.get(id).is_some_and(|s| s.enabled))
        .map(|(id, m)| m.program(root, &id).join(&m.skills))
        .collect()
}

async fn nvidia() -> bool {
    !golem_gpu::telemetry::gpus().await.is_empty()
}

/// Zapíše stav a z něj soubor se servery; ten rovnou potvrdí, uživatel o modulech rozhodl v obchodě.
async fn save(env: &GolemEnv, st: &State) -> anyhow::Result<()> {
    let root = &env.root;
    let all = load(root)?;
    let gpu = nvidia().await;
    let servers: serde_json::Map<String, Value> = st
        .iter()
        .filter_map(|(id, s)| all.get(id)?.server(root, id, s.enabled, gpu))
        .collect();
    fs::create_dir_all(dir(root))?;
    fs::write(dir(root).join("state.json"), serde_json::to_string_pretty(st)?)?;
    let file = mcp_file(root);
    fs::write(&file, serde_json::to_string_pretty(&json!({"mcpServers": servers}))?)?;
    env.hook_trust().trust(&file)?;
    Ok(())
}

/// Server modulu, který si uživatel zapojil sám (`config/mcp.local.json` apod.).
fn own_server(env: &GolemEnv, name: &str) -> bool {
    let ours = mcp_file(&env.root);
    env.mcp_status(&env.root)
        .iter()
        .filter(|f| f.file != ours)
        .any(|f| f.servers.iter().any(|(n, c)| n == name && c.enabled))
}

/// Nabídka pro okno, chat a `golem module`.
pub fn list(env: &GolemEnv) -> anyhow::Result<Vec<Value>> {
    let st = state(&env.root);
    Ok(load(&env.root)?
        .iter()
        .map(|(id, m)| {
            let s = st.get(id);
            json!({
                "id": id, "name": m.name, "about": m.about, "version": m.version, "homepage": m.homepage,
                "license": m.license, "download": m.download, "disk": m.disk, "examples": m.examples,
                "options": m.option.iter().map(|o| json!({"id": o.id, "name": o.name, "about": o.about, "bytes": o.bytes})).collect::<Vec<_>>(),
                "installed": s.map(|s| &s.version), "enabled": s.is_some_and(|s| s.enabled), "tools": s.map(|s| s.tools),
                "chosen": s.map(|s| &s.options),
                "own": s.is_none() && m.mcp.as_ref().is_some_and(|s| own_server(env, &s.name)),
                "output": (!m.output.is_empty()).then(|| m.output.split('/').fold(env.root.clone(), |p, d| p.join(d))).filter(|p| p.is_dir()),
            })
        })
        .collect())
}

/// Velikost složky; soubor, který mezitím zmizí, se nepočítá.
fn size(dir: &Path) -> u64 {
    let Ok(d) = fs::read_dir(dir) else { return 0 };
    d.flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => size(&e.path()),
            // výpis složky ukazuje u rozepsaného souboru starou velikost, skutečnou řekne až soubor sám
            Ok(t) if t.is_file() => match e.metadata().map_or(0, |m| m.len()) {
                n if n == 0 || n >= 1 << 20 => fs::metadata(e.path()).map_or(n, |m| m.len()),
                n => n,
            },
            _ => 0,
        })
        .sum()
}

/// Poslední řádky výstupu do chybové zprávy.
async fn tail(pipe: impl AsyncRead + Unpin) -> Vec<String> {
    let mut lines = tokio::io::BufReader::new(pipe).lines();
    let mut last = std::collections::VecDeque::new();
    while let Ok(Some(l)) = lines.next_line().await {
        tracing::debug!(target: "golem_modules", "{l}");
        if !l.trim().is_empty() {
            if last.len() == 12 {
                last.pop_front();
            }
            last.push_back(l.trim().to_string());
        }
    }
    last.into()
}

struct Install<'a> {
    root: &'a Path,
    id: &'a str,
    m: &'a Module,
    env: BTreeMap<String, String>,
    cancel: &'a AtomicBool,
    report: Report<'a>,
}

impl Install<'_> {
    /// Spustí jeden krok přípravy a podle růstu složky s knihovnami ukazuje průběh.
    async fn step(&self, name: &str, run: &[String], bytes: u64) -> anyhow::Result<()> {
        let vars = self.m.vars(self.root, self.id);
        let args: Vec<String> = run.iter().map(|a| golem_mcp::client::expand(a, &vars)).collect();
        let (program, args) = args.split_first().context("krok modulu nemá co spustit")?;
        let path = std::env::var("PATH").unwrap_or_default();
        let mut cmd = tokio::process::Command::new(program);
        cmd.args(args)
            .current_dir(self.m.program(self.root, self.id))
            .envs(self.env.iter().map(|(k, v)| (k, v.replace("${PATH}", &path))))
            .env("NO_COLOR", "1")
            .env("PYTHONUTF8", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // bez okna konzole
        let watched = dir(self.root).join("cache");
        let mut p = Progress { state: "running".into(), item: self.m.name.clone(), file: name.into(), step: "setup".into(), total: bytes, ..Default::default() };
        (self.report)(&p);
        let measure = || {
            let w = watched.clone();
            tokio::task::spawn_blocking(move || size(&w))
        };
        let before = measure().await?;
        let mut child = cmd.spawn().with_context(|| format!("nejde spustit {program}"))?;
        let log = tokio::spawn(tail(child.stderr.take().context("výstup programu")?));
        let status = loop {
            tokio::select! {
                s = child.wait() => break s?,
                _ = tokio::time::sleep(Duration::from_millis(1500)) => {
                    if self.cancel.load(Ordering::Relaxed) {
                        child.kill().await?;
                        bail!("zrušeno");
                    }
                    // odhad, do konce kroku proto nikdy nedojde sám
                    p.done = measure().await?.saturating_sub(before).min(bytes / 100 * 97);
                    (self.report)(&p);
                }
            }
        };
        let log = log.await?;
        if !status.success() {
            bail!("{name}: nepovedlo se\n{}", log.join("\n"));
        }
        Ok(())
    }
}

/// Stáhne, připraví, vyzkouší a připojí modul. Opakovaná instalace ho opraví nebo aktualizuje.
pub async fn install(env: &GolemEnv, id: &str, options: &[String], cancel: &AtomicBool, report: Report<'_>) -> anyhow::Result<()> {
    let root = &env.root;
    let all = load(root)?;
    let m = all.get(id).with_context(|| format!("modul {id} v nabídce není"))?;
    if let Some(bad) = options.iter().find(|o| !m.option.iter().any(|c| c.id == **o)) {
        bail!("modul {id} nemá volbu {bad}");
    }
    let need = m.disk + m.option.iter().filter(|o| options.contains(&o.id)).map(|o| o.bytes).sum::<u64>() + (1 << 30);
    if !state(root).contains_key(id)
        && let Some(free) = golem_gpu::telemetry::disk_free(root)
        && free < need
    {
        bail!("na disku je málo místa: potřeba {:.0} GB, volných {:.0} GB", need as f64 / 1e9, free as f64 / 1e9);
    }
    // nad nainstalovaným modulem: balíček se rozbalí znovu, pomocné programy jen když chybí
    let own = home(root, id);
    for f in m.file.iter().filter(|f| root.join(&f.path) == own) {
        let _ = fs::remove_file(f.stamp(root));
    }
    catalog::fetch_files(root, &m.name, &m.file, cancel, report).await?;
    let gpu = nvidia().await;
    let run = Install { root, id, m, env: m.environment(root, id, gpu), cancel, report };
    for s in &m.step {
        run.step(&s.name, &s.run, s.bytes).await?;
    }
    for o in m.option.iter().filter(|o| options.contains(&o.id)) {
        run.step(&o.step, &o.run, o.bytes).await?;
    }
    report(&Progress { state: "running".into(), item: m.name.clone(), step: "check".into(), ..Default::default() });
    let tools = check(root, id, m, gpu).await?;
    let mut st = state(root);
    st.insert(id.into(), Installed { version: m.version.clone(), enabled: true, options: options.to_vec(), tools });
    save(env, &st).await?;
    report(&Progress { state: "done".into(), item: m.name.clone(), ..Default::default() });
    Ok(())
}

/// Spustí server modulu a zeptá se ho na nástroje.
async fn check(root: &Path, id: &str, m: &Module, gpu: bool) -> anyhow::Result<usize> {
    let Some((server, cfg)) = m.server(root, id, true, gpu) else {
        if id == SPELLING {
            let dir = home(root, id);
            tokio::task::spawn_blocking(move || golem_tools::spell::Speller::open(&dir, &[])).await?.map_err(anyhow::Error::msg)?;
        }
        return Ok(0);
    };
    let cfg = serde_json::from_value(cfg)?;
    let vars = [("PATH", std::env::var("PATH").unwrap_or_default())];
    let c = golem_mcp::McpConnection::connect_stdio(&server, &cfg, &vars, root, Duration::from_secs(90))
        .await
        .map_err(|e| anyhow::anyhow!("{} se nainstaloval, ale nejde spustit: {e}", m.name))?;
    if c.tools.is_empty() {
        bail!("{} běží, ale nenabízí žádné nástroje", m.name);
    }
    Ok(c.tools.len())
}

pub async fn set_enabled(env: &GolemEnv, id: &str, enabled: bool) -> anyhow::Result<()> {
    let mut st = state(&env.root);
    st.get_mut(id).with_context(|| format!("modul {id} není nainstalovaný"))?.enabled = enabled;
    save(env, &st).await
}

/// Smaže složku; ukončený program soubory ještě chvíli drží.
fn delete(dir: &Path) -> anyhow::Result<()> {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        match fs::remove_dir_all(dir) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(400)),
            Err(e) => return Err(e).with_context(|| format!("{} nejde smazat, asi ho něco používá", dir.display())),
        }
    }
}

/// Odpojí modul a smaže ho; výsledky jeho práce (`output`) zůstanou.
pub async fn remove(env: &GolemEnv, id: &str) -> anyhow::Result<()> {
    let root = &env.root;
    if !load(root)?.contains_key(id) {
        bail!("modul {id} v nabídce není");
    }
    let mut st = state(root);
    st.remove(id);
    save(env, &st).await?;
    let mut dirs = vec![home(root, id)];
    if st.is_empty() {
        // pomocné programy a knihovny sdílí všechny moduly
        dirs.extend([dir(root).join("tools"), dir(root).join("cache")]);
    }
    tokio::task::spawn_blocking(move || dirs.iter().try_for_each(|d| delete(d))).await?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> PathBuf {
        GolemEnv::load().unwrap().root
    }

    /// Katalog modulu spouští programy, proto má každý soubor otisk a míří jen do složky modulů.
    #[test]
    fn catalogue_is_pinned_and_stays_in_its_folder() {
        for (id, m) in load(&repo()).unwrap() {
            assert!(id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') && !["tools", "cache"].contains(&id.as_str()));
            assert!(!m.file.is_empty() && m.homepage.starts_with("https://"));
            for f in &m.file {
                assert!(f.url.starts_with("https://") && f.sha256.len() == 64 && f.size > 0, "{id}: {}", f.url);
                let inside = f.path.strip_prefix(&format!("data/modules/{id}/")).is_some_and(|p| {
                    // archiv vedle programu ano, přes jeho soubory ne
                    !p.contains("..") && (!f.unzip || p.split('/').next() != Some(m.program.as_str()))
                });
                assert!(inside || f.path == format!("data/modules/{id}") || f.path == "data/modules/tools", "{id}: {}", f.path);
                assert!(!f.license.is_empty());
            }
            for run in m.step.iter().map(|s| &s.run).chain(m.option.iter().map(|o| &o.run)) {
                assert!(run[0].starts_with("${tools}/") || run[0].starts_with("${module}/"), "{id}: {run:?}");
            }
            assert!(m.mcp.as_ref().is_none_or(|s| s.command.starts_with("${module}/")));
            assert!(m.output.is_empty() || (m.output.starts_with("data/") && !m.output.starts_with("data/modules")));
        }
    }

    /// Ukazatel průběhu se musí hýbat, i když program velký soubor teprve píše.
    #[test]
    fn size_counts_files_being_written() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("golem-size-{}", ulid::Ulid::new()));
        fs::create_dir_all(dir.join("a")).unwrap();
        let mut f = fs::File::create(dir.join("a/velky.dll")).unwrap();
        let mb = vec![1u8; 1 << 20];
        for n in 1..=4u64 {
            f.write_all(&mb).unwrap();
            assert_eq!(size(&dir), n << 20);
        }
        drop(f);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Modul bez serveru: zapnutý dá slovníky, vypnutý nebo odebraný nic, a server nikde nevznikne.
    #[tokio::test]
    async fn module_without_a_server() {
        let root = std::env::temp_dir().join(format!("golem-pravopis-{}", ulid::Ulid::new()));
        fs::create_dir_all(root.join("config")).unwrap();
        for f in ["golem.toml", "modules.toml"] {
            fs::copy(repo().join("config").join(f), root.join("config").join(f)).unwrap();
        }
        let env = GolemEnv::load_from(root.clone()).unwrap();
        assert!(spelling_dir(&root).is_none() && env.spelling().is_none());
        let paths: Vec<_> = load(&root).unwrap()[SPELLING].file.iter().map(|f| f.path.clone()).collect();
        for f in golem_tools::spell::FILES {
            assert!(paths.contains(&format!("data/modules/{SPELLING}/{f}")), "{f}");
        }
        save(&env, &State::from([(SPELLING.into(), Installed { version: "1".into(), enabled: true, options: vec![], tools: 0 })])).await.unwrap();
        assert!(!env.mcp_status(&root).iter().any(|f| !f.servers.is_empty() || f.error.is_some()));
        let dir = spelling_dir(&root).unwrap();
        assert!(env.spelling().is_none(), "bez slovníků se jen nic nekontroluje");
        fs::create_dir_all(&dir).unwrap();
        for (f, text) in [("cs_CZ.aff", "SET UTF-8\n"), ("cs_CZ.dic", "2\nahoj\nsvět\n"), ("en_US.aff", "SET UTF-8\n"), ("en_US.dic", "1\nhello\n")] {
            fs::write(dir.join(f), text).unwrap();
        }
        assert!(env.spelling().is_some());
        set_enabled(&env, SPELLING, false).await.unwrap();
        assert!(env.spelling().is_none());
        remove(&env, SPELLING).await.unwrap();
        assert!(!dir.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn state_makes_a_trusted_server_and_skills() {
        let root = std::env::temp_dir().join(format!("golem-modules-{}", ulid::Ulid::new()));
        fs::create_dir_all(root.join("config")).unwrap();
        for f in ["golem.toml", "modules.toml"] {
            fs::copy(repo().join("config").join(f), root.join("config").join(f)).unwrap();
        }
        let env = GolemEnv::load_from(root.clone()).unwrap();
        assert!(skill_dirs(&root).is_empty());
        assert!(set_enabled(&env, "transcripta", true).await.is_err());
        let st = State::from([("transcripta".into(), Installed { version: "0.9.0".into(), enabled: true, options: vec![], tools: 12 })]);
        save(&env, &st).await.unwrap();

        let file = env.mcp_status(&root).into_iter().find(|f| f.file == mcp_file(&root)).unwrap();
        assert!(file.trusted && file.error.is_none(), "{:?}", file.error);
        let (name, cfg) = &file.servers[0];
        assert_eq!(name, "video-prepis");
        assert!(cfg.enabled && cfg.command.as_deref().unwrap().starts_with(&slashes(&root)), "{cfg:?}");
        // cesta systému se doplní až při spuštění
        assert!(cfg.env["PATH"].ends_with("/data/modules/tools;${PATH}"), "{}", cfg.env["PATH"]);
        assert!(cfg.env["VIDEO_PREPIS_DATA_DIR"].ends_with("/data/transcripta"));
        assert!(skill_dirs(&root)[0].ends_with("Transcripta/skills"));
        let v = &list(&env).unwrap().into_iter().find(|m| m["id"] == "transcripta").unwrap();
        assert_eq!((v["installed"].as_str(), v["own"].as_bool()), (Some("0.9.0"), Some(false)));

        set_enabled(&env, "transcripta", false).await.unwrap();
        assert!(skill_dirs(&root).is_empty());
        assert!(!env.mcp_status(&root).iter().any(|f| f.servers.iter().any(|(_, c)| c.enabled)));

        // výsledky práce odebrání přežijí
        fs::create_dir_all(root.join("data/transcripta/kanal")).unwrap();
        fs::create_dir_all(root.join("data/modules/transcripta/Transcripta")).unwrap();
        fs::create_dir_all(root.join("data/modules/cache/uv")).unwrap();
        remove(&env, "transcripta").await.unwrap();
        assert!(root.join("data/transcripta/kanal").is_dir());
        assert!(!root.join("data/modules/transcripta").exists() && !root.join("data/modules/cache").exists());

        // vlastní zapojení se pozná a nenabízí se instalace přes něj
        fs::write(root.join("config/mcp.local.json"), r#"{"mcpServers": {"video-prepis": {"command": "uv"}}}"#).unwrap();
        assert!(list(&env).unwrap().iter().any(|m| m["id"] == "transcripta" && m["own"] == true));
        let _ = fs::remove_dir_all(&root);
    }
}
