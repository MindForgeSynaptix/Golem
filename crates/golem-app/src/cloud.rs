//! Připojení ke cloudovým modelům (docs/03 kap. 7): klíče, seznam modelů a útrata.
//!
//! Klíč leží jen ve Windows Credential Manageru (`secrets`), v `data/cloud.json` je jen seznam
//! modelů, na které účet dosáhne. Útratu po dnech drží `data/cloud-usage.json`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, bail};
use golem_llm::cloud::{
    ClaudeClient, CloudModel, Meter, Price, Provider, ResponsesClient, Tokens,
    openai::{is_chat_model, unknown_model},
};
use golem_llm::{LlmBackend, LlmError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::setup::GolemEnv;

/// Na co cloud slouží; každý účel má vlastní denní limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Chat,
    Advisor,
}

impl Purpose {
    fn id(self) -> &'static str {
        match self {
            Purpose::Chat => "chat",
            Purpose::Advisor => "advisor",
        }
    }
}

fn account(p: Provider) -> String {
    format!("golem-{}", p.id())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    models: Vec<CloudModel>,
    #[serde(default)]
    checked_at: String,
}

type State = BTreeMap<String, Saved>;

fn state_file(env: &GolemEnv) -> PathBuf {
    env.data_dir().join("cloud.json")
}

fn read_state(env: &GolemEnv) -> State {
    std::fs::read_to_string(state_file(env))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Přes dočasný soubor: přerušený zápis nenechá půlku souboru.
fn write_json(path: &Path, v: &impl Serialize) -> anyhow::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(v)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[derive(Deserialize)]
struct Known {
    id: String,
    context: Option<u32>,
    max_output: Option<u32>,
    #[serde(flatten)]
    price: Price,
}

#[derive(Deserialize)]
struct Prices {
    unknown: Price,
    #[serde(default)]
    model: Vec<Known>,
}

fn prices(root: &Path) -> anyhow::Result<Prices> {
    let f = root.join("config/cloud.toml");
    let text = std::fs::read_to_string(&f).with_context(|| f.display().to_string())?;
    Ok(toml::from_str(&text)?)
}

/// Doplní cenu a rozměry, které API neuvádí.
fn enrich(m: &mut CloudModel, p: &Prices) {
    match p.model.iter().find(|k| k.id == m.id) {
        Some(k) => {
            m.price = Some(k.price);
            m.context = k.context.unwrap_or(m.context);
            m.max_output = k.max_output.unwrap_or(m.max_output);
        }
        None => m.price = None,
    }
}

fn base_url(env: &GolemEnv, p: Provider) -> Option<String> {
    env.get(&["cloud", p.id(), "base_url"])
        .and_then(|v| v.as_str())
        .filter(|u| !u.trim().is_empty())
        .map(String::from)
}

fn friendly(p: Provider, e: LlmError) -> anyhow::Error {
    match e {
        LlmError::Http { status: 401 | 403, .. } => {
            anyhow::anyhow!("{} klíč odmítl. Zkontroluj, že je celý a platný.", p.label())
        }
        LlmError::Connection(e) => anyhow::anyhow!("{} neodpovídá: {e}", p.label()),
        e => anyhow::anyhow!("{}: {e}", p.label()),
    }
}

/// Stáhne seznam modelů účtu; zároveň ověří klíč. Nic nestojí.
async fn fetch_models(env: &GolemEnv, p: Provider, key: &str) -> anyhow::Result<Vec<CloudModel>> {
    let url = base_url(env, p);
    let mut models = match p {
        Provider::Anthropic => ClaudeClient::models(key, url.as_deref()).await.map_err(|e| friendly(p, e))?,
        Provider::Openai => {
            let mut ids = ResponsesClient::models(key, url.as_deref()).await.map_err(|e| friendly(p, e))?;
            ids.retain(|id| is_chat_model(id));
            ids.sort_by(|a, b| b.cmp(a));
            ids.iter().map(|id| unknown_model(id)).collect()
        }
    };
    let known = prices(&env.root)?;
    for m in &mut models {
        enrich(m, &known);
    }
    if models.is_empty() {
        bail!("{}: účet nemá přístup k žádnému modelu pro chat", p.label());
    }
    Ok(models)
}

/// Ověří klíč a uloží ho. Když se ověření nepovede, zůstane původní stav.
pub async fn connect(env: &GolemEnv, p: Provider, key: &str) -> anyhow::Result<()> {
    let key = key.trim();
    if key.len() < 8 || key.chars().any(char::is_whitespace) {
        bail!("tohle nevypadá jako API klíč");
    }
    let models = fetch_models(env, p, key).await?;
    if crate::secrets::get(&account(p))?.as_deref() != Some(key) {
        crate::secrets::set(&account(p), key)?;
    }
    save_models(env, p, models)
}

/// Znovu načte seznam modelů s uloženým klíčem.
pub async fn refresh(env: &GolemEnv, p: Provider) -> anyhow::Result<()> {
    let key = crate::secrets::get(&account(p))?.context("klíč není uložený")?;
    let models = fetch_models(env, p, &key).await?;
    save_models(env, p, models)
}

fn save_models(env: &GolemEnv, p: Provider, models: Vec<CloudModel>) -> anyhow::Result<()> {
    let mut s = read_state(env);
    s.insert(
        p.id().into(),
        Saved { models, checked_at: chrono::Local::now().to_rfc3339() },
    );
    write_json(&state_file(env), &s)
}

pub fn disconnect(env: &GolemEnv, p: Provider) -> anyhow::Result<()> {
    crate::secrets::delete(&account(p))?;
    let mut s = read_state(env);
    s.remove(p.id());
    write_json(&state_file(env), &s)
}

/// Celé jméno modelu ve výběru: `anthropic/claude-opus-5-6`.
pub fn full_id(m: &CloudModel) -> String {
    format!("{}/{}", m.provider.id(), m.id)
}

fn has_key(p: Provider) -> bool {
    crate::secrets::get(&account(p)).ok().flatten().is_some()
}

/// Modely připojených účtů. Klíč mohla odebrat jiná kopie Golema, uložený seznam proto nestačí.
pub fn models(env: &GolemEnv) -> Vec<CloudModel> {
    let mut state = read_state(env);
    Provider::ALL
        .into_iter()
        .filter_map(|p| state.remove(p.id()).filter(|_| has_key(p)))
        .flat_map(|s| s.models)
        .collect()
}

pub fn find(env: &GolemEnv, id: &str) -> anyhow::Result<CloudModel> {
    models(env)
        .into_iter()
        .find(|m| full_id(m) == id)
        .with_context(|| format!("model {id} není připojený (Nastavení, Cloud a poradce)"))
}

/// Klient modelu s hlídáním útraty.
pub fn client(env: &GolemEnv, model: CloudModel, purpose: Purpose) -> anyhow::Result<Arc<dyn LlmBackend>> {
    let p = model.provider;
    let key = crate::secrets::get(&account(p))?
        .with_context(|| format!("chybí klíč k {} (Nastavení, Cloud a poradce)", p.label()))?;
    let live = env.live();
    let effort = str_at(&live, &["cloud", "effort"]).unwrap_or("medium").to_string();
    let blobs = env.data_dir().join("blobs");
    let meter: Arc<dyn Meter> = Arc::new(Budget { env: env.clone(), purpose });
    Ok(match p {
        Provider::Anthropic => {
            let mut c = ClaudeClient::new(&key, model)?;
            if let Some(u) = base_url(env, p) {
                c = c.with_base_url(&key, &u)?;
            }
            Arc::new(c.with_effort(effort).with_blobs(blobs).with_meter(meter))
        }
        Provider::Openai => {
            let mut c = ResponsesClient::new(&key, model)?;
            if let Some(u) = base_url(env, p) {
                c = c.with_base_url(&u);
            }
            Arc::new(c.with_effort(effort).with_blobs(blobs).with_meter(meter))
        }
    })
}

fn str_at<'a>(v: &'a toml::Value, path: &[&str]) -> Option<&'a str> {
    path.iter().try_fold(v, |v, k| v.get(k))?.as_str()
}

pub(crate) fn num_at(v: &toml::Value, path: &[&str]) -> Option<f64> {
    let v = path.iter().try_fold(v, |v, k| v.get(k))?;
    v.as_float().or_else(|| v.as_integer().map(|n| n as f64))
}

// ---------------------------------------------------------------- útrata

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Spent {
    usd: f64,
    calls: u64,
    input: u64,
    output: u64,
}

/// den → účel → model → útrata
type Ledger = BTreeMap<String, BTreeMap<String, BTreeMap<String, Spent>>>;

static LEDGER: Mutex<()> = Mutex::new(());
const LEDGER_DAYS: usize = 400;

fn ledger_file(env: &GolemEnv) -> PathBuf {
    env.data_dir().join("cloud-usage.json")
}

fn read_ledger(env: &GolemEnv) -> anyhow::Result<Ledger> {
    match std::fs::read_to_string(ledger_file(env)) {
        Ok(t) => serde_json::from_str(&t).context("data/cloud-usage.json je poškozený"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Ledger::new()),
        Err(e) => Err(e.into()),
    }
}

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// Dnešní útrata v dolarech.
pub fn spent_today(env: &GolemEnv, purpose: Purpose) -> anyhow::Result<f64> {
    let _g = LEDGER.lock().unwrap_or_else(|e| e.into_inner());
    Ok(read_ledger(env)?
        .get(&today())
        .and_then(|d| d.get(purpose.id()))
        .map_or(0.0, |m| m.values().map(|s| s.usd).fold(0.0, std::ops::Add::add)))
}

/// Denní limit v dolarech; `None` = bez limitu.
pub fn daily_limit(env: &GolemEnv, purpose: Purpose) -> Option<f64> {
    let section = match purpose {
        Purpose::Chat => "cloud",
        Purpose::Advisor => "advisor",
    };
    num_at(&env.live(), &[section, "daily_limit_usd"]).filter(|l| *l > 0.0)
}

struct Budget {
    env: GolemEnv,
    purpose: Purpose,
}

impl Meter for Budget {
    fn allow(&self, _: &CloudModel) -> Result<(), String> {
        let Some(limit) = daily_limit(&self.env, self.purpose) else {
            return Ok(());
        };
        // nečitelná evidence = nevíme, kolik se utratilo → neutrácet
        let spent = spent_today(&self.env, self.purpose).map_err(|e| format!("{e:#}"))?;
        if spent >= limit {
            return Err(format!(
                "Dnešní limit na cloudové modely je vyčerpaný ({spent:.2} z {limit:.2} USD). \
                 Změníš ho v Nastavení, Cloud a poradce."
            ));
        }
        Ok(())
    }

    fn record(&self, m: &CloudModel, t: Tokens) {
        let price = m
            .price
            .or_else(|| prices(&self.env.root).ok().map(|p| p.unknown))
            .unwrap_or(Price { input: 10.0, output: 50.0, cache_read: 1.0, cache_write: 12.5 });
        let _g = LEDGER.lock().unwrap_or_else(|e| e.into_inner());
        let mut ledger = match read_ledger(&self.env) {
            Ok(l) => l,
            Err(e) => {
                tracing::error!("útratu {:.4} USD nejde zapsat: {e:#}", t.cost(&price));
                return;
            }
        };
        let s = ledger
            .entry(today())
            .or_default()
            .entry(self.purpose.id().into())
            .or_default()
            .entry(full_id(m))
            .or_default();
        s.usd += t.cost(&price);
        s.calls += 1;
        s.input += t.input + t.cache_read + t.cache_write;
        s.output += t.output;
        while ledger.len() > LEDGER_DAYS {
            ledger.pop_first();
        }
        if let Err(e) = write_json(&ledger_file(&self.env), &ledger) {
            tracing::error!("útrata se nezapsala: {e:#}");
        }
    }
}

/// Přehled pro nastavení: účty, modely, útrata. Klíč nikdy.
pub fn status(env: &GolemEnv) -> Value {
    let state = read_state(env);
    let providers: Vec<Value> = Provider::ALL
        .into_iter()
        .map(|p| {
            let saved = state.get(p.id());
            json!({
                "id": p.id(), "name": p.label(),
                "connected": saved.is_some() && has_key(p),
                "checked_at": saved.map(|s| s.checked_at.clone()),
                "models": saved.map_or(0, |s| s.models.len()),
            })
        })
        .collect();
    let month = chrono::Local::now().format("%Y-%m").to_string();
    let ledger = read_ledger(env).unwrap_or_default();
    let sum = |day: &dyn Fn(&str) -> bool, purpose: &str| -> f64 {
        ledger
            .iter()
            .filter(|(d, _)| day(d))
            .filter_map(|(_, d)| d.get(purpose))
            .flat_map(|m| m.values())
            .map(|s| s.usd)
            .fold(0.0, std::ops::Add::add) // `sum` prázdného seznamu je -0.0
    };
    let now = today();
    let spend = |p: Purpose| {
        json!({
            "today": sum(&|d| d == now, p.id()),
            "month": sum(&|d| d.starts_with(&month), p.id()),
            "limit": daily_limit(env, p),
        })
    };
    json!({
        "providers": providers,
        "models": models(env).iter().map(summary).collect::<Vec<_>>(),
        "chat": spend(Purpose::Chat),
        "advisor": spend(Purpose::Advisor),
    })
}

pub fn summary(m: &CloudModel) -> Value {
    json!({
        "id": full_id(m), "name": m.name, "provider": m.provider.label(), "context": m.context,
        "input_usd": m.price.map(|p| p.input), "output_usd": m.price.map(|p| p.output),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(tag: &str) -> GolemEnv {
        let root = std::env::temp_dir().join(format!("golem-cloud-{tag}-{}", golem_types::JobId::new()));
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::write(root.join("config/golem.toml"), "[cloud]\ndaily_limit_usd = 1.0\n[advisor]\ndaily_limit_usd = 0\n").unwrap();
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/cloud.toml"),
            root.join("config/cloud.toml"),
        )
        .unwrap();
        GolemEnv::load_from(root).unwrap()
    }

    #[test]
    fn spending_stops_at_the_daily_limit() {
        let env = env("limit");
        let mut m = unknown_model("gpt-6.3-astra");
        enrich(&mut m, &prices(&env.root).unwrap());
        assert_eq!((m.context, m.price.unwrap().output), (922_000, 40.0));
        let chat = Budget { env: env.clone(), purpose: Purpose::Chat };
        assert!(chat.allow(&m).is_ok());
        chat.record(&m, Tokens { output: 25_000, ..Default::default() });
        assert!((spent_today(&env, Purpose::Chat).unwrap() - 1.0).abs() < 1e-9);
        assert!(chat.allow(&m).unwrap_err().contains("limit"));
        // poradce má vlastní limit, 0 = bez limitu
        assert!(Budget { env: env.clone(), purpose: Purpose::Advisor }.allow(&m).is_ok());
        // změna nastavení platí hned
        std::fs::write(env.root.join("config/local.toml"), "[cloud]\ndaily_limit_usd = 3\n").unwrap();
        assert!(chat.allow(&m).is_ok());
        // rozbitá evidence neutrácí
        std::fs::write(ledger_file(&env), "{").unwrap();
        assert!(chat.allow(&m).is_err());
        let _ = std::fs::remove_dir_all(&env.root);
    }

    #[test]
    fn unknown_model_is_counted_as_expensive() {
        let env = env("cena");
        let b = Budget { env: env.clone(), purpose: Purpose::Chat };
        b.record(&unknown_model("gpt-9"), Tokens { input: 100_000, ..Default::default() });
        assert!((spent_today(&env, Purpose::Chat).unwrap() - 1.0).abs() < 1e-9);
        let _ = std::fs::remove_dir_all(&env.root);
    }
}
