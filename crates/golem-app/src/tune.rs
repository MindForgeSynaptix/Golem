//! Automatické nastavení podle počítače: zjistí sestavu, vybere model a volby a zapíše je do
//! `config/local.toml`. Používá ho Nastavení, chat (`golem_setup`) i `golem tune`.
//!
//! Rozhodují pevná pravidla z měření (eval/reports/F8-nova-llamacpp.md), ne jazykový model. Co se mění
//! podle volné paměti při každém startu (cache expertů, předvídání, umístění pomocných modelů), dopočítá
//! démon; tady se jen ruší ruční hodnoty, které by mu v tom bránily. Každé nastavení jde vrátit.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::catalog::{self, Group};
use crate::{GolemEnv, settings};

/// Paměť karty, kterou zabere plocha Windows a běžné programy, a rezerva ovladače.
const DESKTOP_MIB: u64 = 700 + 400;
/// Nejmenší cache expertů, se kterou má smysl počítat.
const CACHE_MIB: u64 = 500;
const CONTEXTS: [u64; 3] = [131_072, 65_536, 32_768];
/// Volby, které si démon při startu dopočítá sám, když mu je nikdo nepřepíše.
const AUTOMATIC: &[&str] = &[
    "inference.backend",
    "supervisor.ctx_size",
    "llm.main.moe_cache_mib",
    "llm.main.mtp",
    "llm.main.load_mode",
    "llm.main.fit",
    "llm.embed.device",
];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    /// Karty NVIDIA (název, paměť v MiB).
    pub gpus: Vec<(String, u64)>,
    pub cpu: String,
    pub cores: u64,
    pub ram_gb: u64,
    #[serde(skip_deserializing)]
    pub disk_free: Option<u64>,
}

impl Machine {
    pub async fn detect(root: &Path) -> Self {
        use golem_gpu::telemetry as t;
        Self {
            gpus: t::gpus().await.into_iter().map(|g| (g.name, g.vram_total_mib)).collect(),
            cpu: t::cpu_name().unwrap_or_default(),
            cores: t::physical_cores().unwrap_or(0) as u64,
            ram_gb: golem_gpu::ram_gb().unwrap_or(0),
            disk_free: t::disk_free(root),
        }
    }

    /// Stejná sestava? Volné místo na disku se nepočítá.
    fn same(&self, o: &Self) -> bool {
        (&self.gpus, &self.cpu, self.ram_gb) == (&o.gpus, &o.cpu, o.ram_gb)
    }

    pub fn summary(&self) -> String {
        let gpu = match self.gpus.as_slice() {
            [] => "bez karty NVIDIA".into(),
            all => all.iter().map(|(n, m)| format!("{n} ({} GB)", m.div_ceil(1024))).collect::<Vec<_>>().join(", "),
        };
        format!("{gpu}, {} GB RAM, {} ({} jader)", self.ram_gb, self.cpu, self.cores)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Change {
    pub path: String,
    pub from: Value,
    pub to: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct Choice {
    pub id: String,
    pub name: String,
    pub installed: bool,
    /// Kolik se ještě musí stáhnout, i s programem llama.cpp.
    pub missing_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub machine: Machine,
    pub model: Option<Choice>,
    /// Rychlejší model, který by se musel nejdřív stáhnout.
    pub better: Option<Choice>,
    pub changes: Vec<Change>,
    /// `no_nvidia` | `low_vram` | `low_ram` | `many_gpus`
    pub warnings: Vec<&'static str>,
}

/// Co se naposledy nastavilo (`data/tune.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Applied {
    pub at: String,
    pub machine: Machine,
    /// Ruční hodnoty před změnou; `null` = platila výchozí.
    pub previous: BTreeMap<String, Value>,
}

/// Model pro počítač: nejnáročnější, na který stačí RAM; mezi rovnocennými dřív stažený, pak rychlejší.
pub fn pick<'a>(all: &'a [(String, Group)], root: &Path, ram_gb: u64, vram_mib: u64) -> Option<&'a str> {
    // Windows hlásí o kousek méně, než je osazeno
    let ram = ram_gb + 2;
    let fits = |g: &Group| {
        let on_card = g.files().next().is_some_and(|f| vram_mib > (f.size >> 20) + needs(g, CONTEXTS[2]).unwrap_or(u64::MAX >> 1));
        ram >= g.auto.as_ref().map_or(u64::MAX, |a| a.ram_gb) || (g.auto.is_some() && on_card)
    };
    all.iter()
        .filter(|(_, g)| g.is_model() && fits(g))
        .max_by_key(|(_, g)| g.auto.as_ref().map(|a| (a.ram_gb, g.installed(root), a.rank)))
        .map(|(id, _)| id.as_str())
}

/// Kolik MiB karty zabere model s kontextem `ctx` bez cache expertů (naměřené hodnoty z katalogu).
fn needs(g: &Group, ctx: u64) -> Option<u64> {
    let t = g.launch.get("moe_cache")?;
    let num = |k: &str| t.get(k).and_then(|v| v.as_float().or(v.as_integer().map(|n| n as f64)));
    Some((num("base_mib")? + num("per_1k_ctx_mib")? * ctx as f64 / 1024.0) as u64)
}

/// Největší kontext, se kterým se na kartu vejde i cache expertů.
fn context(g: &Group, vram_mib: u64) -> Option<u64> {
    let room = vram_mib.saturating_sub(DESKTOP_MIB);
    needs(g, 0)?;
    Some(CONTEXTS.into_iter().find(|c| needs(g, *c).is_some_and(|n| n + CACHE_MIB <= room)).unwrap_or(CONTEXTS[2]))
}

pub fn plan(root: &Path, machine: Machine) -> anyhow::Result<Plan> {
    let all = catalog::load(root)?;
    let fields: BTreeMap<String, settings::Field> = settings::fields(root)?.into_iter().map(|f| (f.path.clone(), f)).collect();
    let vram = machine.gpus.first().map_or(0, |g| g.1);
    let mut warnings = vec![];
    match machine.gpus.as_slice() {
        [] => warnings.push("no_nvidia"),
        [one] if one.1 < 5_500 => warnings.push("low_vram"),
        [_] => {}
        _ => warnings.push("many_gpus"),
    }
    if machine.ram_gb < 22 {
        warnings.push("low_ram");
    }
    let choice = |id: &str| {
        let (_, g) = all.iter().find(|(i, _)| i == id)?;
        let ids = catalog::with_required(&all, vec![id.to_string()]);
        Some(Choice {
            id: id.into(),
            name: g.name.clone(),
            installed: g.installed(root),
            missing_bytes: catalog::to_download(root, &all, &ids),
        })
    };
    let model = pick(&all, root, machine.ram_gb, vram).and_then(choice);
    let rank = |id: &str| all.iter().find(|(i, _)| i == id).and_then(|(_, g)| g.auto.as_ref()).map(|a| (a.ram_gb, a.rank));
    let better = model.as_ref().filter(|m| m.installed).and_then(|m| {
        let mine = rank(&m.id)?;
        let (id, _) = all.iter().find(|(i, g)| rank(i).is_some_and(|r| r.0 == mine.0 && r.1 > mine.1) && !g.installed(root))?;
        choice(id)
    });
    let mut changes = vec![];
    let mut want = |path: &str, to: Value| {
        if let Some(f) = fields.get(path).filter(|f| f.value != to) {
            changes.push(Change { path: path.into(), from: f.value.clone(), to });
        }
    };
    if let Some(m) = &model {
        want("llm.main.preset", json!(m.id));
    }
    for path in AUTOMATIC {
        if let Some(f) = fields.get(*path) {
            want(path, f.default.clone());
        }
    }
    let group = model.as_ref().and_then(|m| all.iter().find(|(id, _)| *id == m.id)).map(|(_, g)| g);
    if vram > 0
        && let Some(c) = group.and_then(|g| context(g, vram))
    {
        want("llm.main.ctx_size", json!(c));
    }
    if machine.cores > 0 {
        let n = machine.cores.clamp(2, 16);
        want("llm.main.threads", json!(n));
        want("llm.main.threads_batch", json!(n));
    }
    Ok(Plan { machine, model, better, changes, warnings })
}

fn file(env: &GolemEnv) -> PathBuf {
    env.data_dir().join("tune.json")
}

pub fn applied(env: &GolemEnv) -> Option<Applied> {
    serde_json::from_str(&std::fs::read_to_string(file(env)).ok()?).ok()
}

/// Zapíše plán. Model, který ještě není stažený, se nezvolí: Golem by po restartu neměl s čím mluvit.
/// Vrací, jestli je potřeba restart.
pub fn apply(env: &GolemEnv, plan: &Plan) -> anyhow::Result<bool> {
    let ready = plan.model.as_ref().is_some_and(|m| m.installed);
    let old: BTreeMap<String, settings::Field> = settings::fields(&env.root)?.into_iter().map(|f| (f.path.clone(), f)).collect();
    // opakované nastavení nesmí přepsat původní ruční hodnoty těmi, které zvolil Golem sám
    let mut previous = applied(env).map(|a| a.previous).unwrap_or_default();
    for c in plan.changes.iter().filter(|c| ready || c.path != "llm.main.preset") {
        let f = old.get(&c.path).with_context(|| c.path.clone())?;
        let before = if f.value == f.default { Value::Null } else { f.value.clone() };
        settings::set(&env.root, &c.path, c.to.clone())?;
        previous.entry(c.path.clone()).or_insert(before);
    }
    let a = Applied {
        at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        machine: plan.machine.clone(),
        previous,
    };
    std::fs::create_dir_all(env.data_dir())?;
    std::fs::write(file(env), serde_json::to_string_pretty(&a)?)?;
    Ok(settings::needs_restart(&env.root, &env.config))
}

/// Vrátí nastavení, které platilo před prvním automatickým.
pub fn undo(env: &GolemEnv) -> anyhow::Result<bool> {
    let Some(a) = applied(env) else { bail!("není co vracet, automaticky se tu nic nenastavilo") };
    // nejdřív model: jeho volby mění výchozí hodnoty ostatních
    let (preset, rest): (Vec<_>, Vec<_>) = a.previous.iter().partition(|(k, _)| *k == "llm.main.preset");
    for (path, v) in preset.into_iter().chain(rest) {
        settings::set(&env.root, path, v.clone())?;
    }
    std::fs::remove_file(file(env))?;
    Ok(settings::needs_restart(&env.root, &env.config))
}

/// Má smysl nastavení nabídnout? Ještě neproběhlo, nebo se od té doby změnil počítač.
pub fn wanted(env: &GolemEnv, machine: &Machine) -> bool {
    applied(env).is_none_or(|a| !a.machine.same(machine))
}

/// Krátká zkouška rychlosti běžícího modelu (asi 10 až 20 s): tokeny za sekundu při psaní.
pub async fn measure(env: &GolemEnv) -> anyhow::Result<f64> {
    // po startu je cache expertů prázdná a první text vyjde poloviční rychlostí; počítá se až druhý
    write_speed(env, "Popiš souvislým textem, jak funguje jízdní kolo.").await?;
    write_speed(env, "Vysvětli souvislým textem, jak vzniká déšť.").await
}

async fn write_speed(env: &GolemEnv, prompt: &str) -> anyhow::Result<f64> {
    let body = json!({
        "messages": [{"role": "user", "content": prompt}],
        "max_tokens": 220, "temperature": 0.0, "cache_prompt": false, "id_slot": 3,
        "chat_template_kwargs": {"enable_thinking": false, "reasoning_effort": "off"},
    });
    let url = format!("{}/v1/chat/completions", env.llm_url(None));
    let r: Value = reqwest::Client::builder()
        .timeout(Duration::from_secs(90))
        .build()?
        .post(url)
        .json(&body)
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("model neběží"))?
        .error_for_status()?
        .json()
        .await?;
    let v = r["timings"]["predicted_per_second"].as_f64().context("model neposlal měření")?;
    Ok((v * 10.0).round() / 10.0)
}

fn label(path: &str) -> &str {
    match path {
        "llm.main.preset" => "hlavní model",
        "llm.main.ctx_size" => "délka kontextu",
        "llm.main.threads" => "vlákna procesoru při psaní",
        "llm.main.threads_batch" => "vlákna procesoru při čtení",
        "llm.main.moe_cache_mib" => "cache expertů (-1 = sama podle volné paměti)",
        "llm.main.mtp" => "předvídání slov",
        "llm.main.load_mode" => "načítání modelu",
        "llm.main.fit" => "rozdělení modelu mezi kartu a RAM",
        "llm.embed.device" => "kde běží model paměti",
        "inference.backend" => "engine",
        "supervisor.ctx_size" => "ruční délka kontextu",
        p => p,
    }
}

impl Plan {
    /// Plán pro člověka a pro model (chat, příkazový řádek).
    pub fn text(&self) -> String {
        let gb = |b: u64| format!("{:.1} GB", b as f64 / 1e9).replace('.', ",");
        let show = |v: &Value| v.as_str().map_or_else(|| v.to_string(), String::from);
        let mut out = format!("Počítač: {}\n", self.machine.summary());
        for w in &self.warnings {
            out.push_str(match *w {
                "no_nvidia" => "Pozor: bez karty NVIDIA poběží lokální model jen na procesoru, velmi pomalu. Lepší bude připojit cloudový model (Nastavení, Claude a OpenAI).\n",
                "low_vram" => "Pozor: karta má málo paměti, většina modelu poběží v RAM a psaní bude pomalé.\n",
                "low_ram" => "Pozor: s touhle RAM se bude model zčásti číst z disku. Zavři velké programy, nebo použij cloudový model.\n",
                _ => "Karet je víc: rozdělení modelu mezi ně nechávám na llama.cpp, cache expertů se nezapne.\n",
            });
        }
        out.push_str("Engine: llama.cpp (v měření nejrychlejší ze šesti, sám si při startu dopočítá cache expertů, předvídání a rozdělení paměti)\n");
        if let Some(m) = &self.model {
            let state = if m.installed { "stažený".into() } else { format!("ještě není stažený, chybí {}", gb(m.missing_bytes)) };
            out.push_str(&format!("Model: {} ({state})\n", m.name));
        }
        if let Some(b) = &self.better {
            out.push_str(&format!("O něco rychlejší by byl {}, stáhnout se musí {}.\n", b.name, gb(b.missing_bytes)));
        }
        if self.changes.is_empty() {
            out.push_str("Nastavení už tomuhle počítači odpovídá, měnit není co.\n");
        } else {
            out.push_str("Co se změní:\n");
            for c in &self.changes {
                out.push_str(&format!("- {}: {} → {}\n", label(&c.path), show(&c.from), show(&c.to)));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> GolemEnv {
        let repo = GolemEnv::load().unwrap().root;
        let root = std::env::temp_dir().join(format!("golem-tune-{}", golem_types::JobId::new()));
        std::fs::create_dir_all(root.join("config")).unwrap();
        for f in ["golem.toml", "downloads.toml"] {
            std::fs::copy(repo.join("config").join(f), root.join("config").join(f)).unwrap();
        }
        GolemEnv::load_from(root).unwrap()
    }

    fn pc(vram: u64, ram_gb: u64, cores: u64) -> Machine {
        let gpus = if vram > 0 { vec![("RTX".into(), vram)] } else { vec![] };
        Machine { gpus, cpu: "CPU".into(), cores, ram_gb, disk_free: None }
    }

    fn to<'a>(p: &'a Plan, path: &str) -> Option<&'a Value> {
        p.changes.iter().find(|c| c.path == path).map(|c| &c.to)
    }

    #[test]
    fn picks_model_and_context_for_the_machine() {
        let env = home();
        let plan = |m| plan(&env.root, m).unwrap();
        let id = |p: &Plan| p.model.as_ref().unwrap().id.clone();
        // notebook z měření: nic nestaženého → rychlejší z rovnocenných, ostatní volby sedí
        let p = plan(pc(8_188, 31, 8));
        assert_eq!(id(&p), "qwen4-ista");
        assert!(p.warnings.is_empty() && to(&p, "llm.main.ctx_size").is_none() && to(&p, "llm.main.threads").is_none(), "{p:?}");
        // dost RAM, nebo se celý model vejde na kartu → přesnější
        assert_eq!(id(&plan(pc(8_188, 63, 8))), "qwen4-q4");
        assert_eq!(id(&plan(pc(32_607, 31, 8))), "qwen4-q4");
        // malá karta: kratší kontext, aby zbylo místo na cache
        let p = plan(pc(6_144, 31, 6));
        assert_eq!(to(&p, "llm.main.ctx_size"), Some(&json!(32_768)));
        assert_eq!(to(&p, "llm.main.threads"), Some(&json!(6)));
        let p = plan(pc(0, 15, 4));
        assert_eq!(p.warnings, ["no_nvidia", "low_ram"]);
        assert!(p.model.is_some() && to(&p, "llm.main.ctx_size").is_none());
        let _ = std::fs::remove_dir_all(&env.root);
    }

    #[test]
    fn installed_model_wins_over_an_equal_one() {
        let env = home();
        let all = catalog::load(&env.root).unwrap();
        let (_, q2) = all.iter().find(|(id, _)| id == "qwen4-q2").unwrap();
        for f in q2.files() {
            let p = env.root.join(&f.path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::File::create(p).unwrap().set_len(0).unwrap();
        }
        // velikosti souborů v testu nesedí, proto jen přes pravidlo o rovnocenných
        assert_eq!(pick(&all, &env.root, 31, 8_188), Some("qwen4-ista"));
        let mut small = all.clone();
        for (_, g) in &mut small {
            g.file.iter_mut().for_each(|f| f.size = 0);
        }
        assert_eq!(pick(&small, &env.root, 31, 0), Some("qwen4-q2"));
        let _ = std::fs::remove_dir_all(&env.root);
    }

    #[test]
    fn apply_and_undo_keep_manual_values() {
        let env = home();
        let live = |path: &str| settings::fields(&env.root).unwrap().into_iter().find(|f| f.path == path).unwrap().value;
        settings::set(&env.root, "llm.main.moe_cache_mib", json!(0)).unwrap();
        settings::set(&env.root, "llm.main.threads", json!(3)).unwrap();
        let p = plan(&env.root, pc(6_144, 31, 6)).unwrap();
        assert!(wanted(&env, &p.machine));
        assert!(apply(&env, &p).unwrap());
        assert_eq!((live("llm.main.moe_cache_mib"), live("llm.main.threads")), (json!(-1), json!(6)));
        // nestažený model se nezvolí
        assert_eq!(live("llm.main.preset"), "qwen4-q2");
        assert!(!wanted(&env, &p.machine) && wanted(&env, &pc(8_188, 31, 6)));
        // druhé nastavení po změně karty; návrat vede pořád k ručním hodnotám
        apply(&env, &plan(&env.root, pc(8_188, 31, 8)).unwrap()).unwrap();
        assert_eq!(live("llm.main.ctx_size"), json!(131_072));
        undo(&env).unwrap();
        assert_eq!((live("llm.main.moe_cache_mib"), live("llm.main.threads")), (json!(0), json!(3)));
        assert!(undo(&env).is_err());
        let _ = std::fs::remove_dir_all(&env.root);
    }
}
