//! Strata jako druhý engine hlavního modelu (docs/03 kap. 3a). Golem ji jen spouští: program si
//! uživatel instaluje sám jejím instalátorem. Model, který ji umí, má v katalogu sekci `strata`;
//! o enginu rozhoduje [`engine`] a když Strata nejde spustit, démon použije llama.cpp.
//!
//! Náš GGUF Strata přímo nepřečte. Jednou se z něj proto jejími nástroji vyrobí vlastní soubory
//! do `model/strata/<model>/` ([`prepare`]); původní model zůstane, llama.cpp ho používá dál.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::catalog::{Group, Progress, Report};

pub const LLAMA: &str = "llama.cpp";
pub const STRATA: &str = "strata";

/// Jak model spustit na Stratě (`[<model>.strata]` v katalogu).
#[derive(Debug, Clone, Deserialize)]
pub struct Profile {
    /// Složka enginu v `components/shapes` Straty.
    pub shape: String,
    pub arch: String,
    /// Kolik zaberou připravené soubory.
    pub bytes: u64,
    /// Volby enginu po cestách k souborům.
    #[serde(default)]
    pub args: Vec<String>,
    /// Kolik slov dopředu navrhuje hlava MTP.
    #[serde(default)]
    pub mtp: u32,
}

/// Nainstalovaná Strata.
#[derive(Debug, Clone, PartialEq)]
pub struct Install {
    /// Složka se serverem, nástroji a Pythonem.
    pub terminal: PathBuf,
    /// Složka s programem enginu.
    pub engine: PathBuf,
}

impl Install {
    fn python(&self) -> PathBuf {
        self.terminal.join("python/python.exe")
    }
}

/// Najde Stratu tam, kam ji dává její instalátor.
pub fn find(shape: &str) -> Option<Install> {
    let dir = |k: &str| std::env::var_os(k).map(PathBuf::from);
    find_in(&dir("USERPROFILE")?.join("Strata"), &dir("LOCALAPPDATA")?.join("Strata"), shape)
}

fn find_in(home: &Path, data: &Path, shape: &str) -> Option<Install> {
    let terminal = home.join("terminal/current");
    let version = |p: &Path| -> Vec<u32> {
        let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
        name.split('-').next().unwrap_or_default().split('.').filter_map(|n| n.parse().ok()).collect()
    };
    let engine = std::fs::read_dir(data.join("components/shapes").join(shape).join("engine"))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("strata.exe").is_file())
        .max_by_key(|p| version(p))?;
    let i = Install { terminal, engine };
    (i.python().is_file() && i.terminal.join("serve/server.py").is_file()).then_some(i)
}

/// Engine zvoleného modelu: volba u modelu, jinak výchozí z `[inference]`. Model bez profilu pro
/// Stratu běží vždy na llama.cpp.
pub fn engine(config: &toml::Value, preset: &str, model: &Group) -> &'static str {
    let wanted = chosen(config, preset).or_else(|| config.get("inference")?.get("backend")?.as_str());
    if wanted == Some(STRATA) && model.strata.is_some() { STRATA } else { LLAMA }
}

/// Co uživatel u modelu zvolil; `None` = automaticky.
pub fn chosen<'a>(config: &'a toml::Value, preset: &str) -> Option<&'a str> {
    config.get("llm")?.get("engines")?.get(preset)?.as_str()
}

// ---------------------------------------------------------------- příprava souborů

pub fn dir(root: &Path, id: &str) -> PathBuf {
    root.join("model/strata").join(id)
}

const STAMP: &str = "golem.json";
/// Model bez hlavy MTP a tabulky slov.
const TRUNK: &str = "trunk.gguf";

/// Z jakého souboru příprava vznikla; po výměně modelu se musí udělat znovu.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Stamp {
    model: String,
    size: u64,
}

fn stamp(root: &Path, model: &Group) -> Option<Stamp> {
    let m = main_file(model)?;
    Some(Stamp { model: m.into(), size: std::fs::metadata(root.join(m)).ok()?.len() })
}

/// První část modelu, tu čte i llama.cpp.
fn main_file(model: &Group) -> Option<&str> {
    model.launch.get("model")?.as_str()
}

/// Část s tabulkou slov, kterou Strata čte z původního souboru.
fn second_file(model: &Group) -> Option<&str> {
    let main = main_file(model)?;
    model.files().map(|f| f.path.as_str()).find(|p| *p != main && p.contains("-00002-of-"))
}

pub fn ready(root: &Path, id: &str, model: &Group) -> bool {
    let d = dir(root, id);
    let text = std::fs::read_to_string(d.join(STAMP)).unwrap_or_default();
    d.join(TRUNK).is_file() && serde_json::from_str::<Stamp>(&text).is_ok_and(|s| Some(s) == stamp(root, model))
}

fn size_of(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => size_of(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

/// Vyrobí soubory pro Stratu (jednou, asi dvě minuty). Nedokončená příprava po sobě uklidí.
pub async fn prepare(root: &Path, id: &str, model: &Group, cancel: &AtomicBool, report: Report<'_>) -> anyhow::Result<()> {
    let p = model.strata.as_ref().context("tenhle model na Stratě běžet neumí")?;
    let install = find(&p.shape).context("Strata na tomhle počítači není nainstalovaná")?;
    let main = root.join(main_file(model).context("model nemá soubor")?);
    if !model.installed(root) {
        bail!("model není stažený");
    }
    if let Some(free) = golem_gpu::telemetry::disk_free(root)
        && free < p.bytes + (2 << 30)
    {
        bail!("na disku je málo místa: potřeba {:.0} GB, volných {:.0} GB", p.bytes as f64 / 1e9 + 2.0, free as f64 / 1e9);
    }
    let (done, part) = (dir(root, id), root.join("model/strata").join(format!("{id}.part")));
    let _ = std::fs::remove_dir_all(&part);
    std::fs::create_dir_all(&part)?;
    let trunk = part.join(TRUNK);
    let tool = |name: &str, args: &[(&str, &Path)], flags: &[&str]| {
        let mut c = vec![install.terminal.join("tools").join(name).into_os_string()];
        for (k, v) in args {
            c.extend([k.into(), v.as_os_str().to_owned()]);
        }
        c.extend(flags.iter().map(|f| f.into()));
        c
    };
    let profile = "import sys; from pathlib import Path; from strata_control import qwen4_family as q; q.write_uniform_profile(Path(sys.argv[1]))";
    let steps = [
        tool("qwen4_split_gguf.py", &[("--gguf", &main), ("--out", &trunk)], &[]),
        tool("iq_pack.py", &[("--gguf", &trunk), ("--out", &part.join("pack"))], &["--compat-bf16"]),
        tool("qwen4_mtp_rt.py", &[("--gguf", &main), ("--out", &part.join("mtp"))], &["--experts", "native"]),
        vec!["-c".into(), profile.into(), part.join("profile.bin").into_os_string()],
    ];
    let mut progress = Progress { state: "running".into(), item: model.name.clone(), step: "prepare".into(), total: p.bytes, ..Default::default() };
    let run = async {
        for args in steps {
            let log = std::fs::File::create(part.join("prepare.log"))?;
            let mut cmd = tokio::process::Command::new(install.python());
            cmd.args(args)
                .current_dir(&install.terminal)
                .env("PYTHONUTF8", "1")
                .stdin(Stdio::null())
                .stdout(log.try_clone()?)
                .stderr(log)
                .kill_on_drop(true);
            #[cfg(windows)]
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            let mut child = cmd.spawn().context("nástroje Straty nejdou spustit")?;
            let status = loop {
                if let Ok(s) = tokio::time::timeout(Duration::from_millis(500), child.wait()).await {
                    break s?;
                }
                if cancel.load(Ordering::Relaxed) {
                    child.kill().await?;
                    bail!("zrušeno");
                }
                progress.done = size_of(&part).min(p.bytes);
                report(&progress);
            };
            if !status.success() {
                let log = std::fs::read(part.join("prepare.log")).unwrap_or_default();
                let log = String::from_utf8_lossy(&log);
                let why = log.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("bez zprávy");
                bail!("Strata soubory nepřipravila: {}", crate::notify::clip(why.trim(), 200));
            }
        }
        Ok(())
    };
    if let Err(e) = run.await {
        let _ = std::fs::remove_dir_all(&part);
        return Err(e);
    }
    let _ = std::fs::remove_file(part.join("prepare.log"));
    std::fs::write(part.join(STAMP), serde_json::to_string(&stamp(root, model))?)?;
    if done.exists() {
        std::fs::remove_dir_all(&done)?;
    }
    std::fs::rename(&part, &done)?;
    Ok(())
}

/// Smaže připravené soubory; vrací, kolik místa se uvolnilo.
pub fn forget(root: &Path, id: &str) -> anyhow::Result<u64> {
    let d = dir(root, id);
    let freed = size_of(&d);
    match std::fs::remove_dir_all(&d) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).context(d.display().to_string()),
        _ => Ok(freed),
    }
}

// ---------------------------------------------------------------- spuštění

/// Jak spustit server Straty.
#[derive(Debug, Clone)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
}

/// Nastavení serveru, které nezávisí na modelu.
#[derive(Debug, Clone)]
pub struct Serve<'a> {
    pub host: &'a str,
    pub port: u16,
    pub context: u32,
    /// Soubor pro čtení obrázků; `None` = bez nich.
    pub vision: Option<PathBuf>,
    /// Sem jde konfigurace serveru a log enginu.
    pub data: &'a Path,
    /// Složka s uloženým stavem rozhovorů, stejná jako pro llama.cpp.
    pub slots: PathBuf,
    /// Kolik tokenů smí model nejvýš přemýšlet.
    pub reasoning_budget: Option<i64>,
}

/// Zapíše konfiguraci serveru Straty a vrátí příkaz. Chyba = proč na Stratě teď běžet nejde.
pub fn launch(root: &Path, id: &str, model: &Group, s: &Serve) -> anyhow::Result<Launch> {
    let p = model.strata.as_ref().context("tenhle model na Stratě běžet neumí")?;
    let install = find(&p.shape).context("Strata na tomhle počítači není nainstalovaná")?;
    if !ready(root, id, model) {
        bail!("soubory pro Stratu nejsou připravené");
    }
    let config = config(root, id, model, p, &install, s)?;
    let file = s.data.join("strata").join(format!("{id}.json"));
    std::fs::create_dir_all(s.data.join("strata"))?;
    std::fs::create_dir_all(s.data.join("logs"))?;
    std::fs::create_dir_all(&s.slots)?;
    std::fs::write(&file, serde_json::to_string_pretty(&config)?)?;
    let text = |p: &Path| p.to_string_lossy().to_string();
    Ok(Launch {
        program: install.python(),
        args: vec![
            text(&install.terminal.join("serve/server.py")),
            "--engine".into(),
            "strata".into(),
            "--config".into(),
            text(&file),
            "--port".into(),
            s.port.to_string(),
            "--offline".into(),
        ],
        // vedlejší dotaz (paměť, název chatu) nesmí přepsat rozečtený rozhovor
        env: vec![("PYTHONUTF8".into(), "1".into()), ("STRATA_SIDE_REQ_INPLACE".into(), "0".into())],
        cwd: install.terminal,
    })
}

fn config(root: &Path, id: &str, model: &Group, p: &Profile, install: &Install, s: &Serve) -> anyhow::Result<serde_json::Value> {
    let d = dir(root, id);
    let main = root.join(main_file(model).context("model nemá soubor")?);
    let second = root.join(second_file(model).context("modelu chybí druhá část")?);
    let (trunk, pack) = (d.join(TRUNK), d.join("pack"));
    let mut args: Vec<String> = vec![];
    for (k, v) in [
        ("--pack", &pack),
        ("--native", &trunk),
        ("--native-dense-gguf", &trunk),
        ("--ple-gguf", &second),
        ("--expert-profile", &d.join("profile.bin")),
    ] {
        args.extend([k.into(), v.to_string_lossy().to_string()]);
    }
    args.extend(p.args.iter().cloned());
    args.extend(["--max-context".into(), s.context.to_string()]);
    let mut c = json!({
        "exe": install.engine.join("strata.exe"), "args": args, "cwd": install.terminal,
        "tokenizer": pack.join("tokenizer"), "model_name": "golem-main", "arch": p.arch, "lib_dirs": [],
        "host": s.host, "port": s.port, "open_browser": false, "state_epoch": 1, "slot_save_path": s.slots,
        "log": s.data.join("logs").join(format!("strata-engine-{}.log", chrono::Local::now().format("%Y-%m-%d"))),
        "drafting": "off", "qwen4_mtp": d.join("mtp"), "qwen4_mtp_mode": if p.mtp > 0 { "on" } else { "off" },
        "qwen4_mtp_spec": p.mtp.max(1),
    });
    if let Some(n) = s.reasoning_budget.filter(|n| *n >= 0) {
        c["reasoning_budget_tokens"] = n.into();
    }
    let reader = install.engine.join("strata-vision.exe");
    if let Some(v) = s.vision.as_ref().filter(|v| v.is_file() && reader.is_file()) {
        // na procesoru: karta je plná expertů
        c["vision"] = json!({"exe": reader, "mmproj": v, "model": main, "gpu": false});
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(p: &Path, text: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn group() -> Group {
        toml::from_str(
            r#"
            kind = "model"
            name = "Zkušební"
            launch = { model = "model/X/a-00001-of-00002.gguf" }
            strata = { shape = "q4", arch = "qwen4", bytes = 10, args = ["--kv", "int8"], mtp = 3 }
            [[file]]
            path = "model/X/a-00001-of-00002.gguf"
            [[file]]
            path = "model/X/a-00002-of-00002.gguf"
            "#,
        )
        .unwrap()
    }

    #[test]
    fn engine_follows_the_model_and_falls_back() {
        let g = group();
        let plain = Group { strata: None, ..g.clone() };
        let cfg = |t: &str| toml::from_str::<toml::Value>(t).unwrap();
        let own = cfg("[inference]\nbackend = \"llama.cpp\"\n[llm.engines]\na = \"strata\"");
        assert_eq!(engine(&own, "a", &g), STRATA);
        assert_eq!(engine(&own, "b", &g), LLAMA);
        assert_eq!(engine(&own, "a", &plain), LLAMA, "model bez profilu");
        let all = cfg("[inference]\nbackend = \"strata\"\n[llm.engines]\na = \"llama.cpp\"");
        assert_eq!(engine(&all, "a", &g), LLAMA, "volba u modelu má přednost");
        assert_eq!(engine(&all, "b", &g), STRATA);
    }

    #[test]
    fn finds_newest_engine_and_writes_its_config() {
        let root = std::env::temp_dir().join(format!("golem-strata-{}", golem_types::JobId::new()));
        let (home, data) = (root.join("home"), root.join("data"));
        assert!(find_in(&home, &data, "q4").is_none());
        for v in ["0.1.9-windows", "0.1.79-windows", "0.2.1-rozbita"] {
            std::fs::create_dir_all(data.join("components/shapes/q4/engine").join(v)).unwrap();
        }
        for v in ["0.1.9-windows", "0.1.79-windows"] {
            touch(&data.join("components/shapes/q4/engine").join(v).join("strata.exe"), "");
        }
        assert!(find_in(&home, &data, "q4").is_none(), "bez serveru nejde spustit");
        touch(&home.join("terminal/current/python/python.exe"), "");
        touch(&home.join("terminal/current/serve/server.py"), "");
        let i = find_in(&home, &data, "q4").unwrap();
        assert!(i.engine.ends_with("0.1.79-windows"), "{}", i.engine.display());

        let g = group();
        touch(&root.join("model/X/a-00001-of-00002.gguf"), "abc");
        assert!(!ready(&root, "x", &g));
        touch(&dir(&root, "x").join(STAMP), &serde_json::to_string(&stamp(&root, &g)).unwrap());
        assert!(!ready(&root, "x", &g), "chybí samotný model");
        touch(&dir(&root, "x").join(TRUNK), "x");
        assert!(ready(&root, "x", &g));
        touch(&root.join("model/X/a-00001-of-00002.gguf"), "jiný model");
        assert!(!ready(&root, "x", &g), "po výměně modelu znovu");

        touch(&root.join("mmproj.gguf"), "");
        let s = Serve { host: "127.0.0.1", port: 7701, context: 65536, vision: Some(root.join("mmproj.gguf")), data: &root, slots: root.join("kv"), reasoning_budget: Some(2048) };
        let c = config(&root, "x", &g, g.strata.as_ref().unwrap(), &i, &s).unwrap();
        let args: Vec<&str> = c["args"].as_array().unwrap().iter().filter_map(|a| a.as_str()).collect();
        assert!(args.windows(2).any(|w| w[0] == "--ple-gguf" && w[1].ends_with("00002-of-00002.gguf")), "{args:?}");
        assert!(args.ends_with(&["--kv", "int8", "--max-context", "65536"]), "{args:?}");
        assert_eq!((&c["qwen4_mtp_spec"], &c["reasoning_budget_tokens"]), (&json!(3), &json!(2048)));
        assert!(c.get("vision").is_none(), "Strata bez čtečky obrázků");
        touch(&i.engine.join("strata-vision.exe"), "");
        let c = config(&root, "x", &g, g.strata.as_ref().unwrap(), &i, &s).unwrap();
        assert_eq!(c["vision"]["gpu"], false);

        assert!(forget(&root, "x").unwrap() > 0);
        assert_eq!(forget(&root, "x").unwrap(), 0);
        std::fs::remove_dir_all(root).unwrap();
    }
}
