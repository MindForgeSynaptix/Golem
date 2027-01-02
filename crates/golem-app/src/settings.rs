//! Nastavení v aplikaci: čte volby z `config/golem.toml` i s komentáři a změny zapisuje do
//! `config/local.toml`. Hlavní soubor nemění, takže návrat k výchozí hodnotě = smazání řádku.

use std::path::Path;
use std::sync::Mutex;

use anyhow::{Context, bail};
use serde::Serialize;
use serde_json::{Value as Json, json};
use toml_edit::{Array, DocumentMut, Item, Table, TableLike, Value};

/// Co se z aplikace nemění: pravidla oprávnění a brána sebezlepšování patří do souborů.
const LOCKED: &[&str] = &["permissions.policy_files", "server.auth_token_file", "evolve.auto_promote_levels"];

#[derive(Debug, Clone, Serialize)]
pub struct Field {
    pub path: String,
    /// `bool` | `int` | `float` | `text` | `list`
    pub kind: &'static str,
    pub value: Json,
    pub default: Json,
    /// Komentář z golem.toml.
    pub help: String,
}

static WRITE: Mutex<()> = Mutex::new(());

fn kind(v: &Value) -> Option<&'static str> {
    Some(match v {
        Value::Boolean(_) => "bool",
        Value::Integer(_) => "int",
        Value::Float(_) => "float",
        Value::String(_) => "text",
        Value::Array(a) if a.iter().all(|x| x.is_str() || x.is_integer()) => "list",
        _ => return None,
    })
}

fn to_json(v: &toml::Value) -> Json {
    serde_json::to_value(v).unwrap_or(Json::Null)
}

fn comment(line: &str) -> Option<&str> {
    line.trim_start().strip_prefix('#').map(str::trim)
}

struct Walk<'a> {
    live: &'a toml::Value,
    base: &'a toml::Value,
    out: Vec<Field>,
}

fn at<'a>(v: &'a toml::Value, path: &str) -> Option<&'a toml::Value> {
    path.split('.').try_fold(v, |v, k| v.get(k))
}

impl Walk<'_> {
    fn table(&mut self, prefix: &str, t: &dyn TableLike) {
        for (k, item) in t.iter() {
            let path = if prefix.is_empty() { k.to_string() } else { format!("{prefix}.{k}") };
            if let Item::Table(t) = item {
                self.table(&path, t);
                continue;
            }
            let Some(v) = item.as_value() else { continue };
            // komentář nad volbou; odsazené řádky pokračují v komentáři předchozí volby
            let mut help = Vec::new();
            let prefix_text = t.key(k).and_then(|k| k.leaf_decor().prefix()?.as_str()).unwrap_or("");
            for l in prefix_text.lines() {
                match comment(l) {
                    // zakomentovaná ukázka jiné volby, ne vysvětlivka
                    Some(c) if c.split_once(" = ").is_some_and(|(k, _)| !k.contains(' ')) => help.clear(),
                    Some(c) if l.starts_with("          ") => {
                        if let Some(p) = self.out.last_mut() {
                            p.help = format!("{} {c}", p.help);
                        }
                    }
                    Some(c) => help.push(c),
                    None => help.clear(),
                }
            }
            if let Some(c) = v.decor().suffix().and_then(|s| s.as_str()).and_then(comment) {
                help.push(c);
            }
            let help = help.join(" ");
            if LOCKED.contains(&path.as_str()) {
                continue;
            }
            if let (Some(kind), Some(live), Some(base)) = (kind(v), at(self.live, &path), at(self.base, &path)) {
                self.out.push(Field { path, kind, value: to_json(live), default: to_json(base), help });
            }
        }
    }
}

/// Všechny volby, které se dají měnit, v pořadí ze souboru.
pub fn fields(root: &Path) -> anyhow::Result<Vec<Field>> {
    let main = root.join("config/golem.toml");
    let text = std::fs::read_to_string(&main)?;
    let doc: DocumentMut = text.parse()?;
    let (_, live) = crate::setup::read_config(root, &main)?;
    // výchozí hodnota = to, co by platilo bez ručního nastavení (včetně voleb zvoleného modelu)
    let mut base: toml::Value = toml::from_str(&text)?;
    let preset = at(&live, "llm.main.preset").and_then(|v| v.as_str());
    if let Some(l) = preset.and_then(|p| crate::catalog::launch(root, p)) {
        for (k, v) in l {
            base["llm"]["main"].as_table_mut().map(|t| t.insert(k, v));
        }
    }
    let mut w = Walk { live: &live, base: &base, out: vec![] };
    w.table("", doc.as_table());
    Ok(w.out)
}

fn convert(kind: &str, v: &Json) -> anyhow::Result<Value> {
    Ok(match (kind, v) {
        ("bool", Json::Bool(b)) => (*b).into(),
        ("int", Json::Number(n)) => n.as_i64().context("čekám celé číslo")?.into(),
        ("float", Json::Number(n)) => n.as_f64().context("čekám číslo")?.into(),
        ("text", Json::String(s)) => s.as_str().into(),
        ("list", Json::Array(a)) => {
            let mut out = Array::new();
            for x in a {
                match x {
                    Json::String(s) => out.push(s.as_str()),
                    Json::Number(n) => out.push(n.as_i64().context("čekám celé číslo")?),
                    _ => bail!("v seznamu smí být jen text a celá čísla"),
                }
            }
            out.into()
        }
        _ => bail!("sem patří jiný druh hodnoty ({kind})"),
    })
}

fn table<'a>(doc: &'a mut DocumentMut, path: &[&str]) -> anyhow::Result<&'a mut Table> {
    let mut t = doc.as_table_mut();
    for k in path {
        t = t
            .entry(k)
            .or_insert_with(|| {
                let mut t = Table::new();
                t.set_implicit(true);
                Item::Table(t)
            })
            .as_table_mut()
            .with_context(|| format!("config/local.toml: {k} není sekce"))?;
    }
    Ok(t)
}

/// Uloží jednu volbu; `null` nebo výchozí hodnota řádek z `local.toml` odebere.
pub fn set(root: &Path, path: &str, value: Json) -> anyhow::Result<()> {
    let _g = lock();
    let field = fields(root)?
        .into_iter()
        .find(|f| f.path == path)
        .with_context(|| format!("volba {path} neexistuje nebo se z aplikace nemění"))?;
    let keys: Vec<&str> = path.split('.').collect();
    let (leaf, section) = keys.split_last().context("prázdná volba")?;
    let value = match value.is_null() || value == field.default {
        true => None,
        false => Some(convert(field.kind, &value).with_context(|| path.to_string())?),
    };
    write(root, section, leaf, value)
}

/// Engine modelu z katalogu; `None` = automaticky.
pub fn set_engine(root: &Path, model: &str, engine: Option<&str>) -> anyhow::Result<()> {
    let _g = lock();
    write(root, &["llm", "engines"], model, engine.map(Value::from))
}

/// `[inference]` a `[llm.engines]` tak, jak je uživatel uložil ([`crate::setup::read_config`] z nich
/// nechá jen engine zvoleného modelu).
pub fn engines(root: &Path) -> toml::Value {
    let read = |f: &str| std::fs::read_to_string(root.join(f)).ok().and_then(|t| toml::from_str::<toml::Value>(&t).ok());
    let (main, local) = (read("config/golem.toml"), read("config/local.toml"));
    let first = |path: &str| [&local, &main].into_iter().find_map(|c| at(c.as_ref()?, path).cloned());
    let mut out = toml::Table::new();
    for (section, path) in [("inference", "inference"), ("llm", "llm.engines")] {
        if let Some(v) = first(path) {
            let v = if section == "llm" { toml::Table::from_iter([("engines".into(), v)]).into() } else { v };
            out.insert(section.into(), v);
        }
    }
    out.into()
}

fn lock() -> std::sync::MutexGuard<'static, ()> {
    WRITE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Zapíše jednu hodnotu do `config/local.toml`; `None` ji odebere.
fn write(root: &Path, section: &[&str], leaf: &str, value: Option<Value>) -> anyhow::Result<()> {
    let file = root.join("config/local.toml");
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };
    let mut doc: DocumentMut = text.parse().context("config/local.toml má chybu, oprav ji ručně")?;
    if let Some(mut new) = value {
        let t = table(&mut doc, section)?;
        // komentář za hodnotou zůstane
        if let Some(old) = t.get(leaf).and_then(Item::as_value) {
            *new.decor_mut() = old.decor().clone();
        }
        t.insert(leaf, Item::Value(new));
    } else {
        if let Ok(t) = table(&mut doc, section) {
            t.remove(leaf);
        }
        prune(doc.as_table_mut());
    }
    let new = doc.to_string();
    let _: toml::Value = toml::from_str(&new)?;
    let tmp = file.with_extension("toml.tmp");
    std::fs::write(&tmp, new)?;
    std::fs::rename(&tmp, &file)?;
    Ok(())
}

/// Prázdné sekce pryč; s komentářem uživatele zůstanou.
fn prune(t: &mut Table) {
    let empty: Vec<String> = t
        .iter_mut()
        .filter_map(|(k, v)| {
            let sub = v.as_table_mut()?;
            prune(sub);
            let noted = sub.decor().prefix().and_then(|p| p.as_str()).is_some_and(|p| p.contains('#'));
            (sub.is_empty() && !noted).then(|| k.get().to_string())
        })
        .collect();
    for k in empty {
        t.remove(&k);
    }
}

/// Volby, které se od startu démona změnily a projeví se až po restartu.
/// Útratu, poradce, jazyk, zálohy, telefon a výchozí osobnost čte Golem průběžně.
pub fn needs_restart(root: &Path, running: &toml::Value) -> bool {
    let Ok((_, now)) = crate::setup::read_config(root, &root.join("config/golem.toml")) else {
        return false;
    };
    let strip = |v: &toml::Value| {
        let mut v = v.clone();
        if let Some(t) = v.as_table_mut() {
            for k in ["cloud", "advisor", "app", "backup", "phone"] {
                t.remove(k);
            }
            // boty server po změně spustí znovu sám
            if let Some(c) = t.get_mut("connectors").and_then(|c| c.as_table_mut()) {
                c.remove("telegram");
                c.remove("discord");
            }
            if let Some(p) = t.get_mut("permissions").and_then(|p| p.as_table_mut()) {
                p.remove("default_mode");
            }
            if let Some(a) = t.get_mut("agent").and_then(|a| a.as_table_mut()) {
                a.remove("default_persona");
            }
        }
        v
    };
    strip(&now) != strip(running)
}

pub fn view(root: &Path, running: &toml::Value) -> anyhow::Result<Json> {
    Ok(json!({ "fields": fields(root)?, "restart": needs_restart(root, running) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Engine patří k modelu: změna u zvoleného čeká na restart, u jiného ne.
    #[test]
    fn engine_is_chosen_per_model() {
        let root = std::env::temp_dir().join(format!("golem-engine-{}", golem_types::JobId::new()));
        std::fs::create_dir_all(root.join("config")).unwrap();
        let main = root.join("config/golem.toml");
        std::fs::write(&main, "[inference]\nbackend = \"llama.cpp\"\n[llm.main]\npreset = \"a\"\n").unwrap();
        let model = |id: &str| format!("[{id}]\nkind = \"model\"\nlaunch = {{ model = \"{id}.gguf\" }}\nstrata = {{ shape = \"q\", arch = \"q\", bytes = 1 }}\n");
        std::fs::write(root.join("config/downloads.toml"), model("a") + &model("b")).unwrap();
        let engine = || crate::setup::read_config(&root, &main).unwrap().1["llm"]["main"]["engine"].as_str().unwrap().to_string();
        let (_, running) = crate::setup::read_config(&root, &main).unwrap();
        assert_eq!(engine(), "llama.cpp");

        set_engine(&root, "b", Some("strata")).unwrap();
        assert!(!needs_restart(&root, &running), "běží jiný model");
        set_engine(&root, "a", Some("strata")).unwrap();
        assert!(needs_restart(&root, &running));
        assert_eq!(engine(), "strata");
        assert_eq!(crate::strata::chosen(&engines(&root), "a"), Some("strata"));

        set_engine(&root, "a", None).unwrap();
        assert_eq!(engine(), "llama.cpp");
        assert!(!needs_restart(&root, &running));
        // přepnutí modelu vezme i jeho engine
        set(&root, "llm.main.preset", json!("b")).unwrap();
        assert_eq!(engine(), "strata");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn writes_only_local_file_and_keeps_its_comments() {
        let root = std::env::temp_dir().join(format!("golem-settings-{}", golem_types::JobId::new()));
        std::fs::create_dir_all(root.join("config")).unwrap();
        let main = "[web]\n# hledání\nenabled = true  # zapnuto\ntimeout_s = 30           # sekundy\n                         # nejvýš minuta\nhosts = []\n[permissions]\npolicy_files = [\"x\"]\n[a.b]\nr = 0.5\n";
        std::fs::write(root.join("config/golem.toml"), main).unwrap();
        std::fs::write(root.join("config/local.toml"), "# moje\n[web]\ntimeout_s = 5  # rychle\n").unwrap();
        let f = fields(&root).unwrap();
        assert_eq!(f.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["web.enabled", "web.timeout_s", "web.hosts", "a.b.r"]);
        assert_eq!(f[0].help, "hledání zapnuto");
        assert_eq!(f[1].help, "sekundy nejvýš minuta");
        assert_eq!((&f[1].value, &f[1].default), (&json!(5), &json!(30)));

        let (_, before) = crate::setup::read_config(&root, &root.join("config/golem.toml")).unwrap();
        assert!(!needs_restart(&root, &before));
        set(&root, "web.timeout_s", json!(9)).unwrap();
        set(&root, "web.hosts", json!(["a"])).unwrap();
        set(&root, "a.b.r", json!(1)).unwrap();
        assert!(needs_restart(&root, &before));
        let local = std::fs::read_to_string(root.join("config/local.toml")).unwrap();
        assert!(local.contains("# moje") && local.contains("timeout_s = 9  # rychle"), "{local}");
        assert!(local.contains("[a.b]\nr = 1.0"), "{local}");
        assert_eq!(std::fs::read_to_string(root.join("config/golem.toml")).unwrap(), main);

        // výchozí hodnota řádek smaže
        set(&root, "a.b.r", json!(0.5)).unwrap();
        set(&root, "web.hosts", Json::Null).unwrap();
        let local = std::fs::read_to_string(root.join("config/local.toml")).unwrap();
        assert!(!local.contains("[a") && !local.contains("hosts"), "{local}");

        assert!(set(&root, "web.enabled", json!("ano")).is_err());
        assert!(set(&root, "permissions.policy_files", json!([])).is_err());
        assert!(set(&root, "web.neni", json!(1)).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn repo_settings_are_readable() {
        let env = crate::GolemEnv::load().unwrap();
        let f = fields(&env.root).unwrap();
        assert!(f.len() > 200, "{}", f.len());
        assert!(f.iter().any(|f| f.path == "advisor.daily_limit_usd"));
        assert!(!f.iter().any(|f| LOCKED.contains(&f.path.as_str())));
    }
}
