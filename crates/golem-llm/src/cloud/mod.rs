//! Cloudové modely (docs/03 kap. 7): Claude přes oficiální SDK, OpenAI přes Responses API.
//!
//! - `CloudModel`: co o modelu ví poskytovatel (okno, výstup, co umí) + cena z `config/cloud.toml`.
//! - `Meter`: hlídá útratu; ptá se ho každý požadavek a po odpovědi dostane skutečnou spotřebu.
//! - `Replay`: odpovědi v původní podobě (přemýšlení s podpisem). Poskytovatel je chce zpět beze
//!   změny; `Message` je neuchová, proto si je klient pamatuje po dobu běhu.

pub mod anthropic;
pub mod openai;

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use golem_types::Message;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::LlmError;

pub use anthropic::ClaudeClient;
pub use openai::ResponsesClient;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Anthropic,
    Openai,
}

impl Provider {
    pub const ALL: [Provider; 2] = [Provider::Anthropic, Provider::Openai];

    pub fn id(self) -> &'static str {
        match self {
            Provider::Anthropic => "anthropic",
            Provider::Openai => "openai",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Provider::Anthropic => "Anthropic",
            Provider::Openai => "OpenAI",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == s)
    }
}

/// Cena v dolarech za milion tokenů.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudModel {
    pub provider: Provider,
    pub id: String,
    pub name: String,
    pub context: u32,
    pub max_output: u32,
    /// Umí přemýšlet podle potřeby a poslouchá `effort`.
    #[serde(default = "yes")]
    pub thinking: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<Price>,
}

fn yes() -> bool {
    true
}

/// Spotřeba jedné odpovědi. `input` = tokeny mimo cache.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tokens {
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
}

impl Tokens {
    pub fn cost(&self, p: &Price) -> f64 {
        (self.input as f64 * p.input
            + self.cache_read as f64 * p.cache_read
            + self.cache_write as f64 * p.cache_write
            + self.output as f64 * p.output)
            / 1e6
    }

    pub(crate) fn usage(&self, seconds: f32) -> crate::Usage {
        let n = |v: u64| u32::try_from(v).unwrap_or(u32::MAX);
        crate::Usage {
            prompt_tokens: n(self.input + self.cache_read + self.cache_write),
            cached_tokens: n(self.cache_read),
            completion_tokens: n(self.output),
            prefill_tok_s: 0.0,
            gen_tok_s: if seconds > 0.0 {
                self.output as f32 / seconds
            } else {
                0.0
            },
        }
    }
}

/// Hlídač útraty. `allow` smí požadavek zastavit dřív, než se cokoli odešle.
pub trait Meter: Send + Sync {
    fn allow(&self, model: &CloudModel) -> Result<(), String>;
    fn record(&self, model: &CloudModel, tokens: Tokens);
}

pub(crate) fn check(meter: &Option<Arc<dyn Meter>>, model: &CloudModel) -> Result<(), LlmError> {
    match meter {
        Some(m) => m.allow(model).map_err(LlmError::Busy),
        None => Ok(()),
    }
}

/// Jak důkladně přemýšlet: profily bez přemýšlení (shrnutí, paměť, strojové výstupy) stačí nízko.
pub(crate) fn effort<'a>(profile: &str, configured: &'a str) -> &'a str {
    match profile {
        "fast" | "precise" | "write" | "summary" | "voice" => "low",
        _ => configured,
    }
}

const REPLAY_MAX: usize = 1000;

/// Původní podoba odpovědí podle toho, co z nich zbylo v `Message`.
#[derive(Clone, Default)]
pub(crate) struct Replay(Arc<Mutex<ReplayInner>>);

#[derive(Default)]
struct ReplayInner {
    raw: HashMap<String, Value>,
    order: VecDeque<String>,
}

impl Replay {
    /// Klíč = text a volání nástrojů; stejný obsah znamená, že zprávu mezitím nikdo neupravil.
    fn key<'a>(text: &str, calls: impl Iterator<Item = &'a str>) -> String {
        let mut k = calls.collect::<Vec<_>>().join("\u{1}");
        k.push('\u{2}');
        k.push_str(text.trim());
        k
    }

    pub fn put<'a>(&self, text: &str, calls: impl Iterator<Item = &'a str>, raw: Value) {
        let k = Self::key(text, calls);
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if s.raw.insert(k.clone(), raw).is_none() {
            s.order.push_back(k);
        }
        while s.order.len() > REPLAY_MAX {
            if let Some(old) = s.order.pop_front() {
                s.raw.remove(&old);
            }
        }
    }

    pub fn get(&self, m: &Message) -> Option<Value> {
        let k = Self::key(&text_of(m), m.tool_calls.iter().map(|c| c.id.as_str()));
        let s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        s.raw.get(&k).cloned()
    }
}

/// Text zprávy bez obrázků.
pub(crate) fn text_of(m: &Message) -> String {
    m.content
        .iter()
        .filter_map(crate::openai::part_to_text)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Obrázek uložený jako `data:` URL → (mime, base64).
pub(crate) fn data_url(blob: &str) -> Option<(&str, &str)> {
    blob.strip_prefix("data:")?.split_once(";base64,")
}

/// Nástroj ve tvaru chat/completions → (jméno, popis, schéma).
pub(crate) fn tool_parts(t: &Value) -> Option<(&str, &str, Value)> {
    let f = t.get("function")?;
    Some((
        f.get("name")?.as_str()?,
        f.get("description").and_then(Value::as_str).unwrap_or(""),
        f.get("parameters")
            .cloned()
            .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
    ))
}

/// Schéma pro vynucený výstup: cloud chce u každého objektu `additionalProperties: false`
/// a nezná omezení hodnot. Ta stejně kontroluje volající.
pub(crate) fn strict_schema(v: &Value) -> Value {
    const DROP: [&str; 13] = [
        "minimum",
        "maximum",
        "exclusiveMinimum",
        "exclusiveMaximum",
        "multipleOf",
        "minLength",
        "maxLength",
        "pattern",
        "minItems",
        "maxItems",
        "uniqueItems",
        "default",
        "$schema",
    ];
    fn walk(v: &Value, names: bool) -> Value {
        match v {
            Value::Object(o) => {
                let mut out: serde_json::Map<String, Value> = o
                    .iter()
                    // uvnitř `properties` jsou klíče jména polí, ne klíčová slova schématu
                    .filter(|(k, _)| names || !DROP.contains(&k.as_str()))
                    .map(|(k, v)| (k.clone(), walk(v, !names && k == "properties")))
                    .collect();
                if !names && (o.get("type") == Some(&json!("object")) || o.contains_key("properties")) {
                    out.insert("additionalProperties".into(), Value::Bool(false));
                }
                Value::Object(out)
            }
            Value::Array(a) => Value::Array(a.iter().map(|v| walk(v, false)).collect()),
            v => v.clone(),
        }
    }
    walk(v, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_for_cloud_is_closed_and_plain() {
        let s = json!({"type": "object", "properties": {
            "pattern": {"type": "string", "maxLength": 5},
            "list": {"type": "array", "maxItems": 3, "items": {"type": "object", "properties": {"a": {"type": "integer", "minimum": 1}}}}
        }, "required": ["pattern"]});
        let out = strict_schema(&s);
        assert_eq!(out["additionalProperties"], false);
        assert_eq!(out["properties"]["pattern"], json!({"type": "string"}));
        assert!(out["properties"].get("additionalProperties").is_none());
        assert_eq!(
            out["properties"]["list"],
            json!({"type": "array", "items": {"type": "object", "properties": {"a": {"type": "integer"}}, "additionalProperties": false}})
        );
    }

    #[test]
    fn cost_counts_cache_separately() {
        let p = Price { input: 4.0, output: 20.0, cache_read: 0.2, cache_write: 5.0 };
        let t = Tokens { input: 1_000_000, cache_read: 1_000_000, cache_write: 1_000_000, output: 100_000 };
        assert!((t.cost(&p) - 11.2).abs() < 1e-9);
        assert_eq!(t.usage(2.0).prompt_tokens, 3_000_000);
    }
}
