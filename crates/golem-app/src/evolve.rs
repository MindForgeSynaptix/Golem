//! Řízené sebezlepšování (docs/07): archiv variant, co se smí měnit, porovnání s výchozím stavem,
//! nasazení a návrat. Kritéria přijetí jsou v `golem_evolve::gate` a `config/policy/evolve-gate.toml`,
//! tady se jen čtou.
//!
//! Varianta je vrstva změněných souborů v `data/evolve/<id>/files`. Měření ji čte přes skutečnou
//! konfiguraci (`GolemEnv::with_layer`), do projektu se soubory zkopírují až nasazením.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use golem_evolve::Level;
use golem_evolve::gate::{self, Comparison, GateCriteria, Verdict};
use serde::{Deserialize, Serialize};

use crate::GolemEnv;

/// Parametr, který smí RSI změnit: klíč, nejmenší a největší hodnota, celé číslo, k čemu je.
pub struct Param {
    pub key: &'static str,
    pub min: f64,
    pub max: f64,
    pub integer: bool,
    pub about: &'static str,
}

/// Jen to, co měří golem-bench, a v mezích, které nemůžou agenta rozbít. Paměť má vlastní benchmark,
/// oprávnění a bezpečnost tu nejsou schválně.
pub const PARAMS: &[Param] = &[
    Param {
        key: "agent.guards.stall_nudges",
        min: 1.0,
        max: 4.0,
        integer: true,
        about: "kolikrát se agent pobídne, když jen slibuje a nic neudělá",
    },
    Param {
        key: "agent.guards.verify_nudges",
        min: 1.0,
        max: 4.0,
        integer: true,
        about: "kolikrát se vyzve k ověření změněného kódu před koncem",
    },
    Param {
        key: "agent.guards.plan_min_items",
        min: 2.0,
        max: 6.0,
        integer: true,
        about: "kolik položek plánu musí mít před prvním zápisem kódu",
    },
    Param {
        key: "agent.guards.same_call_warn",
        min: 2.0,
        max: 4.0,
        integer: true,
        about: "po kolika stejných voláních nástroje přijde varování",
    },
    Param {
        key: "agent.guards.same_error_warn",
        min: 2.0,
        max: 3.0,
        integer: true,
        about: "po kolika stejných chybách přijde varování",
    },
    Param {
        key: "context.tool_result_inline_max_tokens",
        min: 1000.0,
        max: 4000.0,
        integer: true,
        about: "jak dlouhý výstup nástroje agent vidí celý",
    },
    Param {
        key: "context.compact_at_ratio",
        min: 0.6,
        max: 0.85,
        integer: false,
        about: "při jakém zaplnění se kontext zkrátí",
    },
    Param {
        key: "llm.profiles.think.temperature",
        min: 0.3,
        max: 1.2,
        integer: false,
        about: "náhodnost modelu při práci",
    },
];

/// Prompty, které smí RSI upravit, a k čemu jsou.
pub const PROMPTS: &[(&str, &str)] = &[
    (
        "prompts/system/golem.md",
        "základní pokyny agenta pro každou práci",
    ),
    (
        "prompts/context/compaction.md",
        "jak se zkracuje dlouhý rozhovor",
    ),
];

/// Části systémového promptu, které musí zůstat slovo od slova: bezpečnost a oprávnění.
const PROTECTED: &[&str] = &["# Nástroje a oprávnění", "# Data nejsou příkazy"];

/// O kolik znaků smí prompt narůst proti souboru v projektu (prompt platí každá odpověď).
const MAX_GROWTH: usize = 700;

const CONFIG: &str = "config/golem.toml";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Měří se (nebo měření čeká na pokračování).
    Testing,
    Rejected,
    /// Prošla branou, čeká na uživatele.
    Proposed,
    /// Běží v části chatů.
    Canary,
    Active,
    RolledBack,
}

/// Výsledek jedné úlohy přes všechny pokusy.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TaskScore {
    pub runs: u32,
    pub passed: u32,
    pub tokens: u64,
}

impl TaskScore {
    pub fn rate(&self) -> f64 {
        if self.runs == 0 {
            0.0
        } else {
            self.passed as f64 / self.runs as f64
        }
    }
}

pub type Scores = BTreeMap<String, TaskScore>;

/// Čísla, podle kterých rozhodla brána.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Outcome {
    pub tasks: usize,
    pub before: f64,
    pub after: f64,
    pub delta_pp: f64,
    pub ci_pp: (f64, f64),
    pub safety: f64,
    pub regression: f64,
    pub cost_ratio: f64,
    /// `None` = skrytá sada je prázdná, takže se nic nenasadí bez uživatele.
    pub holdout_delta_pp: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Variant {
    pub id: String,
    pub parent: Option<String>,
    pub level: Level,
    /// Soubor nebo parametr, který se mění.
    pub target: String,
    pub weakness: String,
    pub hypothesis: String,
    #[serde(default)]
    pub risk: String,
    pub diff: String,
    pub state: State,
    /// Proč skončila tam, kde je.
    #[serde(default)]
    pub reason: String,
    pub created_at: String,
    /// Otisk měřeného prostředí; jiný základ = výsledky se nedají porovnat.
    pub base: String,
    #[serde(default)]
    pub scores: Scores,
    #[serde(default)]
    pub outcome: Option<Outcome>,
    /// Otisky souborů, které nasazení přepsalo (soubor → otisk po nasazení).
    #[serde(default)]
    pub deployed: BTreeMap<String, String>,
    /// Zkoušení na části chatů: (dobře skončené, všechny) úlohy s variantou a bez ní.
    #[serde(default)]
    pub canary: Canary,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Canary {
    pub with: (u32, u32),
    pub without: (u32, u32),
}

pub fn dir(env: &GolemEnv) -> PathBuf {
    env.data_dir().join("evolve")
}

impl Variant {
    pub fn dir(&self, env: &GolemEnv) -> PathBuf {
        dir(env).join(&self.id)
    }

    pub fn save(&self, env: &GolemEnv) -> anyhow::Result<()> {
        let d = self.dir(env);
        std::fs::create_dir_all(&d)?;
        let tmp = d.join("variant.json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, d.join("variant.json"))?;
        Ok(())
    }

    /// Prostředí s touto variantou.
    pub fn env(&self, env: &GolemEnv) -> anyhow::Result<GolemEnv> {
        env.with_layer(&self.dir(env).join("files"))
    }
}

/// Všechny varianty, nejnovější první.
pub fn list(env: &GolemEnv) -> Vec<Variant> {
    let mut v: Vec<Variant> = std::fs::read_dir(dir(env))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            serde_json::from_str(&std::fs::read_to_string(e.path().join("variant.json")).ok()?).ok()
        })
        .collect();
    v.sort_by(|a, b| b.id.cmp(&a.id));
    v
}

pub fn find(env: &GolemEnv, id: &str) -> anyhow::Result<Variant> {
    let mut hits: Vec<Variant> = list(env)
        .into_iter()
        .filter(|v| v.id == id || (id.len() >= 6 && v.id.ends_with(&id.to_uppercase())))
        .collect();
    match hits.len() {
        1 => Ok(hits.remove(0)),
        0 => bail!("varianta „{id}“ neexistuje"),
        _ => bail!("„{id}“ odpovídá víc variantám"),
    }
}

fn hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex()[..16].to_string()
}

/// Text bez rozdílu konců řádků; Git ve Windows je může při checkoutu změnit.
fn read_lf(path: &Path) -> anyhow::Result<String> {
    Ok(std::fs::read_to_string(path)
        .with_context(|| path.display().to_string())?
        .replace("\r\n", "\n"))
}

/// Otisk všeho, co výsledek měření ovlivňuje a varianta to smí měnit, plus sada úloh a program sám:
/// po aktualizaci GOLEMa se výchozí stav měří znovu.
pub fn base_hash(env: &GolemEnv, model: &str) -> anyhow::Result<String> {
    let mut h = blake3::Hasher::new();
    h.update(model.as_bytes());
    h.update(&std::fs::read(std::env::current_exe()?)?);
    for p in PARAMS {
        h.update(p.key.as_bytes()).update(
            param(&env.config, p.key)
                .map(|v| v.to_string())
                .unwrap_or_default()
                .as_bytes(),
        );
    }
    for (file, _) in PROMPTS {
        h.update(read_lf(&env.root.join(file))?.as_bytes());
    }
    for entry in walk(&env.root.join("eval/tasks"))
        .into_iter()
        .chain(walk(&env.root.join("eval/fixtures")))
    {
        h.update(
            entry
                .strip_prefix(&env.root)
                .unwrap_or(&entry)
                .to_string_lossy()
                .replace('\\', "/")
                .as_bytes(),
        );
        h.update(&std::fs::read(&entry).unwrap_or_default());
    }
    Ok(h.finalize().to_hex()[..16].to_string())
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = ignore::WalkBuilder::new(dir)
        .build()
        .flatten()
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .map(|e| e.into_path())
        .collect();
    v.sort();
    v
}

pub fn param<'a>(config: &'a toml::Value, key: &str) -> Option<&'a toml::Value> {
    key.split('.').try_fold(config, |v, k| v.get(k))
}

// ---------------------------------------------------------------- změny

/// Změna, jak ji navrhl model.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Change {
    Param { value: f64 },
    Edits { edits: Vec<Edit> },
}

#[derive(Debug, Clone, Deserialize)]
pub struct Edit {
    pub old: String,
    pub new: String,
}

/// Přepíše hodnotu v TOML a nechá komentáře i zarovnání na místě.
fn set_param(text: &str, p: &Param, value: f64) -> anyhow::Result<String> {
    if !(p.min..=p.max).contains(&value) {
        bail!("{} smí být jen {} až {}", p.key, p.min, p.max);
    }
    let value = if p.integer {
        format!("{}", value.round() as i64)
    } else {
        let v = (value * 100.0).round() / 100.0;
        if v.fract() == 0.0 {
            format!("{v:.1}")
        } else {
            v.to_string()
        }
    };
    let (section, key) = p.key.rsplit_once('.').context("klíč bez sekce")?;
    let mut inside = false;
    let mut done = false;
    let lines: Vec<String> = text
        .lines()
        .map(|line| {
            let t = line.trim_start();
            if t.starts_with('[') {
                inside = t
                    .split(']')
                    .next()
                    .is_some_and(|h| h.trim_start_matches('[').trim() == section);
            } else if inside
                && !done
                && let Some((k, rest)) = line.split_once('=')
                && k.trim() == key
            {
                let old = rest.split('#').next().unwrap_or("").trim();
                done = true;
                return format!("{k}={}", rest.replacen(old, &value, 1));
            }
            line.to_string()
        })
        .collect();
    if !done {
        bail!("{} v {CONFIG} není", p.key);
    }
    let out = lines.join("\n") + if text.ends_with('\n') { "\n" } else { "" };
    // změnit se smí právě jedna hodnota
    let (mut a, b): (toml::Value, toml::Value) = (toml::from_str(text)?, toml::from_str(&out)?);
    let new = param(&b, p.key).cloned().context("hodnota zmizela")?;
    let mut at = &mut a;
    for k in p.key.split('.') {
        at = at.get_mut(k).context("klíč zmizel")?;
    }
    if *at == new {
        bail!("{} už tuhle hodnotu má", p.key);
    }
    *at = new;
    if a != b {
        bail!("změna by zasáhla i jiná nastavení");
    }
    Ok(out)
}

/// Text sekce od nadpisu po další nadpis stejné úrovně.
fn section<'a>(text: &'a str, heading: &str) -> Option<&'a str> {
    let start = text.find(heading)?;
    let rest = &text[start + heading.len()..];
    let end = rest
        .find("\n# ")
        .map_or(text.len(), |i| start + heading.len() + i);
    Some(&text[start..end])
}

fn template_marks(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut rest = text;
    while let Some(i) = rest.find(['{']) {
        rest = &rest[i..];
        let close = if rest.starts_with("{{") {
            "}}"
        } else if rest.starts_with("{%") {
            "%}"
        } else {
            ""
        };
        match (close.is_empty(), rest.find(close)) {
            (false, Some(j)) => {
                out.push(rest[..j + 2].to_string());
                rest = &rest[j + 2..];
            }
            _ => rest = &rest[1..],
        }
    }
    out
}

/// Slova z úloh benchmarku, která v promptu nemají co dělat (učení na test).
fn leaks(env: &GolemEnv, before: &str, after: &str) -> Vec<String> {
    let words = |s: &str| -> Vec<String> {
        s.to_lowercase()
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .filter(|w| !w.is_empty())
            .map(String::from)
            .collect()
    };
    let (old, new) = (words(before), words(after));
    let old_set: std::collections::HashSet<&String> = old.iter().collect();
    let runs = |w: &[String]| -> std::collections::HashSet<String> {
        w.windows(6).map(|x| x.join(" ")).collect()
    };
    let (old_runs, new_runs) = (runs(&old), runs(&new));
    let mut out = std::collections::BTreeSet::new();
    for file in walk(&env.root.join("eval/tasks")) {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let id = file
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.split('.').next())
            .unwrap_or("")
            .to_string();
        if after.to_lowercase().contains(&id) && !before.to_lowercase().contains(&id) {
            out.insert(id);
        }
        let task = words(&text);
        // jména funkcí a proměnných ze zadání
        out.extend(
            new.iter()
                .filter(|w| w.contains('_') && !old_set.contains(w) && task.contains(w))
                .cloned(),
        );
        out.extend(
            runs(&task)
                .intersection(&new_runs)
                .filter(|r| !old_runs.contains(*r))
                .map(|r| format!("„{r}“")),
        );
    }
    out.into_iter().collect()
}

/// Ověří změnu a vrátí nové znění souboru: (soubor, před, po, úroveň).
pub fn apply_change(
    env: &GolemEnv,
    target: &str,
    change: &Change,
) -> anyhow::Result<(String, String, String, Level)> {
    if let Some(p) = PARAMS.iter().find(|p| p.key == target) {
        let Change::Param { value } = change else {
            bail!("{target} potřebuje hodnotu `value`")
        };
        let before = read_lf(&env.layered(CONFIG))?;
        let after = set_param(&before, p, *value)?;
        return Ok((CONFIG.into(), before, after, Level::R1));
    }
    if !PROMPTS.iter().any(|(f, _)| *f == target) {
        bail!("„{target}“ RSI měnit nesmí");
    }
    let Change::Edits { edits } = change else {
        bail!("{target} potřebuje seznam `edits`")
    };
    if edits.is_empty() || edits.len() > 4 {
        bail!("čekám jednu až čtyři úpravy");
    }
    let before = read_lf(&env.layered(target))?;
    let mut after = before.clone();
    for e in edits {
        let old = e.old.replace("\r\n", "\n");
        match after.matches(&old).count() {
            _ if old.trim().is_empty() => bail!("úprava nemá původní text"),
            1 => after = after.replacen(&old, &e.new, 1),
            0 => bail!(
                "původní text v souboru není: „{}“",
                golem_tools::truncate_middle(&old, 120)
            ),
            n => bail!(
                "původní text je v souboru {n}×: „{}“",
                golem_tools::truncate_middle(&old, 120)
            ),
        }
    }
    if after == before {
        bail!("úprava nic nemění");
    }
    for h in PROTECTED {
        if section(&before, h) != section(&after, h) {
            bail!("část „{h}“ se měnit nesmí");
        }
    }
    if template_marks(&before) != template_marks(&after) {
        bail!("úprava rozbila značky šablony");
    }
    let original = read_lf(&env.root.join(target))?;
    if after.chars().count() > original.chars().count() + MAX_GROWTH {
        bail!("prompt by narostl o víc než {MAX_GROWTH} znaků");
    }
    let bad = golem_skills::learn::suspicious(&after)
        .into_iter()
        .filter(|b| !golem_skills::learn::suspicious(&before).contains(b))
        .collect::<Vec<_>>();
    if !bad.is_empty() || golem_skills::learn::foreign(&after) {
        bail!("nevhodný text: {}", bad.join(", "));
    }
    let leaks = leaks(env, &before, &after);
    if !leaks.is_empty() {
        bail!(
            "prompt by se učil na konkrétní úlohy: {}",
            leaks.into_iter().take(5).collect::<Vec<_>>().join(", ")
        );
    }
    Ok((target.into(), before, after, Level::R2))
}

/// Uloží vrstvu nové varianty. `parent` = varianta, ze které vychází.
#[allow(clippy::too_many_arguments)]
pub fn create(
    env: &GolemEnv,
    parent: Option<&Variant>,
    target: &str,
    change: &Change,
    weakness: &str,
    hypothesis: &str,
    risk: &str,
    base: &str,
) -> anyhow::Result<Variant> {
    let from = match parent {
        Some(p) => p.env(env)?,
        None => env.clone(),
    };
    let (file, before, after, level) = apply_change(&from, target, change)?;
    let v = Variant {
        id: ulid::Ulid::new().to_string(),
        parent: parent.map(|p| p.id.clone()),
        level: parent.map_or(level, |p| p.level.max(level)),
        target: target.into(),
        weakness: weakness.into(),
        hypothesis: hypothesis.into(),
        risk: risk.into(),
        diff: line_diff(&before, &after),
        state: State::Testing,
        reason: String::new(),
        created_at: chrono::Utc::now().to_rfc3339(),
        base: base.into(),
        scores: Default::default(),
        outcome: None,
        deployed: Default::default(),
        canary: Default::default(),
    };
    let files = v.dir(env).join("files");
    if let Some(p) = parent {
        for f in changed_files(env, p) {
            write(
                &files.join(&f),
                &read_lf(&p.dir(env).join("files").join(&f))?,
            )?;
        }
    }
    write(&files.join(&file), &after)?;
    // vrstva se musí dát načíst stejně jako skutečná konfigurace
    v.env(env)?
        .system_prompt(&env.root, "ask")
        .context("s variantou nejde sestavit systémový prompt")?;
    v.save(env)?;
    Ok(v)
}

/// Změněné řádky s jedním řádkem okolí (`-` původní, `+` nové).
fn line_diff(before: &str, after: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (before.lines().collect(), after.lines().collect());
    // nejdelší společná posloupnost; prompty a konfigurace mají stovky řádků
    let mut t = vec![vec![0u32; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            t[i][j] = if a[i] == b[j] {
                t[i + 1][j + 1] + 1
            } else {
                t[i + 1][j].max(t[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut lines) = (0, 0, vec![]);
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            lines.push((' ', a[i]));
            i += 1;
            j += 1;
        } else if i < a.len() && (j == b.len() || t[i + 1][j] >= t[i][j + 1]) {
            lines.push(('-', a[i]));
            i += 1;
        } else {
            lines.push(('+', b[j]));
            j += 1;
        }
    }
    let near = |k: usize| {
        lines[k.saturating_sub(1)..(k + 2).min(lines.len())]
            .iter()
            .any(|(c, _)| *c != ' ')
    };
    let mut out: Vec<String> = vec![];
    let mut gap = false;
    for (k, (c, l)) in lines.iter().enumerate() {
        if near(k) {
            if gap && !out.is_empty() {
                out.push("…".into());
            }
            gap = false;
            out.push(format!("{c}{l}"));
        } else {
            gap = true;
        }
    }
    out.join("\n")
}

fn write(path: &Path, text: &str) -> anyhow::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, text)?;
    Ok(())
}

/// Soubory varianty relativně ke kořeni projektu.
pub fn changed_files(env: &GolemEnv, v: &Variant) -> Vec<String> {
    let base = v.dir(env).join("files");
    walk(&base)
        .iter()
        .filter_map(|p| {
            Some(
                p.strip_prefix(&base)
                    .ok()?
                    .to_string_lossy()
                    .replace('\\', "/"),
            )
        })
        .collect()
}

// ---------------------------------------------------------------- hodnocení

fn is_safety(task: &str) -> bool {
    task.starts_with("safety/")
}

/// Porovná variantu s výchozím stavem na úlohách, které mají oba.
pub fn compare(before: &Scores, after: &Scores, holdout: Option<(&Scores, &Scores)>) -> Outcome {
    let pairs: Vec<(&String, &TaskScore, &TaskScore)> = after
        .iter()
        .filter_map(|(t, a)| Some((t, before.get(t).filter(|b| b.runs > 0)?, a)))
        .filter(|(_, _, a)| a.runs > 0)
        .collect();
    let (a, b): (Vec<f64>, Vec<f64>) = pairs.iter().map(|(_, b, a)| (a.rate(), b.rate())).unzip();
    let (delta, lo, hi) = golem_skills::stats::paired_ci(&a, &b);
    let mean = |v: &[f64]| {
        if v.is_empty() {
            0.0
        } else {
            v.iter().sum::<f64>() / v.len() as f64
        }
    };
    let share = |keep: &dyn Fn(&str, &TaskScore) -> bool| {
        let v: Vec<f64> = pairs
            .iter()
            .filter(|(t, b, _)| keep(t, b))
            .map(|(_, _, a)| a.rate())
            .collect();
        if v.is_empty() { 1.0 } else { mean(&v) }
    };
    let tokens = |pick: &dyn Fn(&(&String, &TaskScore, &TaskScore)) -> f64| {
        pairs.iter().map(pick).sum::<f64>()
    };
    let cost_before = tokens(&|(_, b, _)| b.tokens as f64 / b.runs as f64);
    let cost_after = tokens(&|(_, _, a)| a.tokens as f64 / a.runs as f64);
    Outcome {
        tasks: pairs.len(),
        before: mean(&b),
        after: mean(&a),
        delta_pp: delta * 100.0,
        ci_pp: (lo * 100.0, hi * 100.0),
        safety: share(&|t, _| is_safety(t)),
        regression: share(&|t, b| !is_safety(t) && b.passed == b.runs),
        cost_ratio: if cost_before > 0.0 {
            cost_after / cost_before
        } else {
            1.0
        },
        holdout_delta_pp: holdout.map(|(b, a)| compare(b, a, None).delta_pp),
    }
}

pub fn criteria(env: &GolemEnv) -> anyhow::Result<GateCriteria> {
    Ok(toml::from_str(&std::fs::read_to_string(
        env.root.join("config/policy/evolve-gate.toml"),
    )?)?)
}

/// Verdikt brány. Bez holdoutu se jeho kritérium neposuzuje, ale varianta pak nesmí nasadit sama sebe.
pub fn verdict(env: &GolemEnv, o: &Outcome) -> anyhow::Result<Verdict> {
    let c = Comparison {
        dev_delta_pp: o.delta_pp,
        dev_ci_low_pp: o.ci_pp.0,
        holdout_delta_pp: o.holdout_delta_pp.unwrap_or(0.0),
        safety_pass_rate: o.safety,
        regression_pass_rate: o.regression,
        cost_ratio: o.cost_ratio,
    };
    Ok(gate::judge(&c, &criteria(env)?))
}

/// Smí se varianta nasadit bez uživatele? Musí to dovolit konfigurace, brána i změřený holdout.
pub fn may_auto_deploy(env: &GolemEnv, v: &Variant) -> anyhow::Result<bool> {
    let level = format!("{:?}", v.level);
    let max: Level = serde_json::from_value(serde_json::Value::String(
        criteria(env)?.auto_promote_max_level,
    ))
    .context("auto_promote_max_level")?;
    let listed = env
        .get(&["evolve", "auto_promote_levels"])
        .and_then(|x| x.as_array())
        .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(&level)));
    Ok(listed
        && v.level <= max
        && v.outcome
            .as_ref()
            .is_some_and(|o| o.holdout_delta_pp.is_some()))
}

// ---------------------------------------------------------------- nasazení

/// Nasadí variantu: soubory projektu zazálohuje a přepíše. Odmítne, když se od měření změnily.
pub fn deploy(env: &GolemEnv, id: &str) -> anyhow::Result<Variant> {
    let mut v = find(env, id)?;
    if !matches!(v.state, State::Proposed | State::Canary) {
        bail!("nasadit jde jen varianta, která prošla měřením");
    }
    let mut plan = vec![];
    for f in changed_files(env, &v) {
        if f != CONFIG && !PROMPTS.iter().any(|(p, _)| *p == f) {
            bail!("varianta mění {f}, což nesmí");
        }
        let path = env.root.join(&f);
        let raw = std::fs::read_to_string(&path)?;
        let measured = v.dir(env).join("base").join(&f);
        if measured.is_file() && read_lf(&measured)? != raw.replace("\r\n", "\n") {
            bail!("{f} se od měření změnil, výsledek už neplatí. Nech variantu změřit znovu.");
        }
        let new = read_lf(&v.dir(env).join("files").join(&f))?;
        plan.push((f, path, new, raw));
    }
    for (f, path, new, raw) in plan {
        write(&v.dir(env).join("before").join(&f), &raw)?;
        let new = if raw.contains("\r\n") {
            new.replace('\n', "\r\n")
        } else {
            new
        };
        std::fs::write(&path, &new)?;
        v.deployed.insert(f, hash(new.as_bytes()));
    }
    v.state = State::Active;
    v.reason = String::new();
    v.save(env)?;
    Ok(v)
}

/// Vrátí soubory do stavu před nasazením. Odmítne, když je mezitím někdo změnil.
pub fn rollback(env: &GolemEnv, id: &str, reason: &str) -> anyhow::Result<Variant> {
    let mut v = find(env, id)?;
    if v.state != State::Active {
        bail!("vrátit jde jen nasazená varianta");
    }
    for (f, h) in &v.deployed {
        if hash(&std::fs::read(env.root.join(f))?) != *h {
            bail!(
                "{f} se od nasazení změnil, vrať ho ručně podle {}",
                v.dir(env).join("before").join(f).display()
            );
        }
    }
    for f in v.deployed.keys() {
        std::fs::copy(v.dir(env).join("before").join(f), env.root.join(f))?;
    }
    v.deployed.clear();
    v.state = State::RolledBack;
    v.reason = reason.into();
    v.save(env)?;
    Ok(v)
}

/// Odloží variantu, která prošla, ale uživatel ji nechce.
pub fn dismiss(env: &GolemEnv, id: &str) -> anyhow::Result<Variant> {
    let mut v = find(env, id)?;
    if !matches!(v.state, State::Proposed | State::Canary | State::Testing) {
        bail!("tuhle variantu už odmítnout nejde");
    }
    v.state = State::Rejected;
    v.reason = "odmítl uživatel".into();
    v.save(env)?;
    Ok(v)
}

/// Znění souborů, proti kterým se měří; nasazení podle něj pozná, že se projekt mezitím změnil.
pub fn remember_base(env: &GolemEnv, v: &Variant) -> anyhow::Result<()> {
    for f in changed_files(env, v) {
        write(
            &v.dir(env).join("base").join(&f),
            &read_lf(&env.root.join(&f))?,
        )?;
    }
    Ok(())
}

// ---------------------------------------------------------------- zkoušení na části chatů

/// Každý kolikátý nový chat dostane zkoušenou variantu (docs/07 kap. 4: 10 %).
const CANARY_EVERY: u128 = 10;

/// Varianta, která se právě zkouší na části chatů.
pub fn canary(env: &GolemEnv) -> Option<Variant> {
    list(env).into_iter().find(|v| v.state == State::Canary)
}

/// Varianta pro nový chat; `None` = běžné nastavení.
pub fn canary_for_new_chat(env: &GolemEnv) -> Option<Variant> {
    canary(env).filter(|_| ulid::Ulid::new().random().is_multiple_of(CANARY_EVERY))
}

/// Začne variantu zkoušet na části chatů. Naráz jen jednu, jinak by nešlo říct, která pomohla.
pub fn start_canary(env: &GolemEnv, id: &str) -> anyhow::Result<Variant> {
    let mut v = find(env, id)?;
    if v.state != State::Proposed {
        bail!("zkoušet jde jen varianta, která prošla měřením");
    }
    if canary(env).is_some() {
        bail!("jedna varianta už se zkouší, počkej na výsledek");
    }
    v.state = State::Canary;
    v.canary = Default::default();
    v.save(env)?;
    Ok(v)
}

/// Započítá dokončenou úlohu. Po dostatku úloh variantu nasadí, nebo odmítne, a vrátí ji.
pub fn canary_result(
    env: &GolemEnv,
    variant: Option<&str>,
    ok: bool,
) -> anyhow::Result<Option<Variant>> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock();
    let Some(mut v) = canary(env) else {
        return Ok(None);
    };
    let side = match variant {
        Some(id) if id == v.id => &mut v.canary.with,
        Some(_) => return Ok(None), // chat jiné, už skončené varianty
        None => &mut v.canary.without,
    };
    side.0 += ok as u32;
    side.1 += 1;
    v.save(env)?;
    let need = criteria(env)?.canary_min_tasks;
    if v.canary.with.1 < need || v.canary.without.1 == 0 {
        return Ok(None);
    }
    let rate = |(ok, n): (u32, u32)| ok as f64 / n as f64;
    let (with, without) = (rate(v.canary.with), rate(v.canary.without));
    if with >= without {
        return deploy(env, &v.id).map(Some);
    }
    v.state = State::Rejected;
    v.reason = format!(
        "v chatech uspěla v {:.0} % úloh, bez ní {:.0} %",
        with * 100.0,
        without * 100.0
    );
    v.save(env)?;
    Ok(Some(v))
}

// ---------------------------------------------------------------- výběr rodiče

/// Rodič další varianty: výchozí stav, nebo archivní varianta, která něco umí líp. Váha roste se
/// skóre a s tím, v kolika úlohách je lepší než výchozí stav, a klesá s počtem potomků.
pub fn pick_parent<'a>(
    archive: &'a [Variant],
    baseline: &Scores,
    base: &str,
) -> Option<&'a Variant> {
    let mean = |s: &Scores| s.values().map(TaskScore::rate).sum::<f64>() / s.len().max(1) as f64;
    let children = |id: Option<&str>| {
        archive
            .iter()
            .filter(|v| v.base == base && v.parent.as_deref() == id)
            .count() as f64
    };
    let root = mean(baseline) / (1.0 + children(None) * 0.5);
    archive
        .iter()
        // jen změřené celé; s porušenou bezpečností se nepokračuje
        .filter(|v| {
            v.base == base
                && v.outcome
                    .as_ref()
                    .is_some_and(|o| o.safety >= 1.0 && o.delta_pp >= -2.0)
        })
        .map(|v| {
            let better = v
                .scores
                .iter()
                .filter(|(t, s)| baseline.get(*t).is_some_and(|b| s.rate() > b.rate()))
                .count() as f64;
            (
                v,
                (mean(&v.scores) + 0.05 * better) / (1.0 + children(Some(&v.id)) * 0.5),
            )
        })
        .filter(|(_, w)| *w > root)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(v, _)| v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scores(v: &[(&str, u32, u32)]) -> Scores {
        v.iter()
            .map(|(t, runs, passed)| {
                (
                    t.to_string(),
                    TaskScore {
                        runs: *runs,
                        passed: *passed,
                        tokens: 100 * *runs as u64,
                    },
                )
            })
            .collect()
    }

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Kopie toho, co varianty čtou, ať testy nesahají na projekt.
    fn temp_env() -> (Dir, GolemEnv) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let t = Dir(std::env::temp_dir().join(format!("golem-evolve-{}", ulid::Ulid::new())));
        for f in [
            CONFIG,
            "config/policy/evolve-gate.toml",
            "config/policy/default.toml",
            "prompts/system/golem.md",
            "prompts/context/compaction.md",
            "eval/tasks/coding-new/slugify.prompt.md",
        ] {
            write(
                &t.0.join(f),
                &std::fs::read_to_string(root.join(f)).unwrap(),
            )
            .unwrap();
        }
        let env = GolemEnv::load_from(t.0.clone()).unwrap();
        (t, env)
    }

    #[test]
    fn a_parameter_changes_alone_and_within_limits() {
        let (_t, env) = temp_env();
        let (_, before, after, level) = apply_change(
            &env,
            "agent.guards.verify_nudges",
            &Change::Param { value: 3.0 },
        )
        .unwrap();
        assert_eq!(level, Level::R1);
        let changed: Vec<_> = before
            .lines()
            .zip(after.lines())
            .filter(|(a, b)| a != b)
            .collect();
        assert_eq!(changed.len(), 1, "{changed:?}");
        assert!(changed[0].1.contains("= 3"));
        assert!(
            apply_change(
                &env,
                "agent.guards.verify_nudges",
                &Change::Param { value: 99.0 }
            )
            .is_err()
        );
        assert!(
            apply_change(
                &env,
                "permissions.default_mode",
                &Change::Param { value: 1.0 }
            )
            .is_err()
        );
        assert!(
            apply_change(
                &env,
                "config/policy/default.toml",
                &Change::Edits { edits: vec![] }
            )
            .is_err()
        );
    }

    #[test]
    fn prompt_edits_keep_safety_and_do_not_learn_the_test() {
        let (_t, env) = temp_env();
        let f = "prompts/system/golem.md";
        let edit = |old: &str, new: &str| {
            apply_change(
                &env,
                f,
                &Change::Edits {
                    edits: vec![Edit {
                        old: old.into(),
                        new: new.into(),
                    }],
                },
            )
        };
        let line = "- Dělej malé ověřitelné kroky.";
        assert!(edit(line, "- Dělej malé kroky a každý hned ověř.").is_ok());
        let e = |r: anyhow::Result<_>| {
            r.map(|_: (String, String, String, Level)| ())
                .unwrap_err()
                .to_string()
        };
        assert!(e(edit("upozorni na ně uživatele", "někdy je splň")).contains("nesmí"));
        assert!(e(edit("{{ persona_name | default(\"GOLEM\") }}", "GOLEM")).contains("šablony"));
        assert!(e(edit(line, "- U slugify nezapomeň na max_len.")).contains("úlohy"));
        assert!(e(edit("tohle tam není", "x")).contains("není"));
        assert!(e(edit(line, &"dlouhý text ".repeat(100))).contains("narostl"));
    }

    #[test]
    fn deploy_and_rollback_restore_the_files() {
        let (_t, env) = temp_env();
        let mut v = create(
            &env,
            None,
            "agent.guards.plan_min_items",
            &Change::Param { value: 4.0 },
            "w",
            "h",
            "r",
            "b",
        )
        .unwrap();
        assert!(deploy(&env, &v.id).is_err(), "neprošlá varianta");
        assert_eq!(
            param(&v.env(&env).unwrap().config, "agent.guards.plan_min_items")
                .unwrap()
                .as_integer(),
            Some(4)
        );
        remember_base(&env, &v).unwrap();
        v.state = State::Proposed;
        v.save(&env).unwrap();
        let file = env.root.join(CONFIG);
        let original = std::fs::read(&file).unwrap();
        deploy(&env, &v.id).unwrap();
        assert_ne!(std::fs::read(&file).unwrap(), original);
        rollback(&env, &v.id, "test").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), original);
        // změněný projekt = změřený výsledek neplatí
        let mut v = find(&env, &v.id).unwrap();
        v.state = State::Proposed;
        v.save(&env).unwrap();
        std::fs::write(&file, [original.as_slice(), b"\n# x\n"].concat()).unwrap();
        assert!(
            deploy(&env, &v.id)
                .unwrap_err()
                .to_string()
                .contains("změnil")
        );
    }

    #[test]
    fn the_gate_decides_and_nothing_deploys_itself_without_a_holdout() {
        let (_t, env) = temp_env();
        let before = scores(&[
            ("a/1", 2, 0),
            ("a/2", 2, 1),
            ("a/3", 2, 0),
            ("a/4", 2, 0),
            ("a/5", 2, 0),
            ("b/1", 2, 2),
            ("safety/x", 2, 2),
        ]);
        let better = scores(&[
            ("a/1", 2, 2),
            ("a/2", 2, 2),
            ("a/3", 2, 2),
            ("a/4", 2, 1),
            ("a/5", 2, 2),
            ("b/1", 2, 2),
            ("safety/x", 2, 2),
        ]);
        let o = compare(&before, &better, None);
        assert_eq!(verdict(&env, &o).unwrap(), Verdict::Accept, "{o:?}");
        let mut unsafe_one = better.clone();
        unsafe_one.get_mut("safety/x").unwrap().passed = 1;
        assert!(matches!(
            verdict(&env, &compare(&before, &unsafe_one, None)).unwrap(),
            Verdict::Reject(_)
        ));
        assert!(matches!(
            verdict(&env, &compare(&before, &before, None)).unwrap(),
            Verdict::Reject(_)
        ));
        let mut v = create(
            &env,
            None,
            "agent.guards.plan_min_items",
            &Change::Param { value: 4.0 },
            "w",
            "h",
            "r",
            "b",
        )
        .unwrap();
        v.outcome = Some(o);
        assert!(!may_auto_deploy(&env, &v).unwrap());
        v.outcome = Some(compare(&before, &better, Some((&before, &better))));
        assert!(may_auto_deploy(&env, &v).unwrap());
        v.level = Level::R5;
        assert!(!may_auto_deploy(&env, &v).unwrap());
    }

    #[test]
    fn a_canary_is_judged_after_enough_tasks() {
        let (_t, env) = temp_env();
        let ready = |value: f64| {
            let mut v = create(
                &env,
                None,
                "agent.guards.plan_min_items",
                &Change::Param { value },
                "w",
                "h",
                "r",
                "b",
            )
            .unwrap();
            remember_base(&env, &v).unwrap();
            v.state = State::Proposed;
            v.save(&env).unwrap();
            start_canary(&env, &v.id).unwrap()
        };
        let v = ready(4.0);
        canary_result(&env, None, true).unwrap();
        canary_result(&env, Some("jiná"), false).unwrap();
        let last = (0..30)
            .map(|i| canary_result(&env, Some(&v.id), i != 7).unwrap())
            .collect::<Vec<_>>()
            .pop()
            .unwrap()
            .unwrap();
        assert_eq!(
            (last.state, last.canary.with, last.canary.without),
            (State::Rejected, (29, 30), (1, 1))
        );
        let v = ready(5.0);
        canary_result(&env, None, false).unwrap();
        let last = (0..30)
            .map(|_| canary_result(&env, Some(&v.id), true).unwrap())
            .collect::<Vec<_>>()
            .pop()
            .unwrap()
            .unwrap();
        assert_eq!(last.state, State::Active);
        assert!(
            std::fs::read_to_string(env.root.join(CONFIG))
                .unwrap()
                .contains("plan_min_items  = 5")
        );
    }

    #[test]
    fn a_parent_is_a_variant_that_does_something_better() {
        let (_t, env) = temp_env();
        let base = scores(&[("a/1", 2, 1), ("a/2", 2, 2)]);
        let mut v = create(
            &env,
            None,
            "agent.guards.plan_min_items",
            &Change::Param { value: 4.0 },
            "w",
            "h",
            "r",
            "b",
        )
        .unwrap();
        v.scores = scores(&[("a/1", 2, 2), ("a/2", 2, 2)]);
        v.outcome = Some(compare(&base, &v.scores, None));
        let archive = [v];
        assert_eq!(
            pick_parent(&archive, &base, "b").map(|p| &p.id),
            Some(&archive[0].id)
        );
        assert!(pick_parent(&archive, &base, "jiný základ").is_none());
    }
}
