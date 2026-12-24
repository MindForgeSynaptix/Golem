//! Poradce: lokální model se u návrhu nebo ve slepé uličce zeptá silnějšího cloudového modelu.
//!
//! Kdy smí, určuje `[advisor]`: `when_planning`, `when_stuck`, denní limit v dolarech a počet
//! dotazů na chat. Dotaz jde ven, proto o něm rozhoduje i policy (bez pravidla se ptá uživatele).
//! Uživatel může v nastavení dát souhlas dopředu (`approval`): do limitu, nebo do části limitu.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use async_trait::async_trait;
use futures::StreamExt;
use golem_llm::cloud::CloudModel;
use golem_llm::{ChatRequest, Delta};
use golem_tools::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec, parse_args};
use golem_types::{ProfileName, Risk, Role};
use serde::Deserialize;
use serde_json::json;

use crate::cloud::{self, Purpose};
use crate::setup::GolemEnv;

pub const TOOL: &str = "advisor";
/// Nejdelší odpověď poradce včetně přemýšlení.
const MAX_OUTPUT: u32 = 16_000;
/// Pod tolik tokenů odpovědi se neplatí ani dotaz.
const MIN_OUTPUT: u32 = 2_000;
const MAX_QUESTION: usize = 12_000;
const MAX_HISTORY: usize = 40_000;

/// Kolikrát se už který chat ptal (od startu démona).
static ASKED: LazyLock<Mutex<HashMap<String, u32>>> = LazyLock::new(Default::default);

/// Kdy se ptát uživatele na souhlas s dotazem.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Approval {
    /// U každého dotazu.
    Always,
    /// Až od téhle části denního limitu (1.0 = celý limit, dál už se neptá nikdo).
    After(f64),
}

impl Approval {
    /// Smí se teď zeptat bez souhlasu? Bez denního limitu ne: nebylo by, co útratu zastaví.
    fn covers(self, spent: f64, limit: Option<f64>) -> bool {
        match (self, limit) {
            (Self::After(part), Some(limit)) => spent < limit * part,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    pub model: String,
    pub when_planning: bool,
    pub when_stuck: bool,
    pub max_per_chat: u32,
    pub approval: Approval,
}

impl Settings {
    /// Platné nastavení z disku: změna v UI platí hned, bez restartu.
    pub fn live(env: &GolemEnv) -> Self {
        let c = env.live();
        let at = |k: &str| c.get("advisor").and_then(|a| a.get(k)).cloned();
        let flag = |k: &str, d: bool| at(k).and_then(|v| v.as_bool()).unwrap_or(d);
        Self {
            enabled: flag("enabled", true),
            model: at("model").and_then(|v| v.as_str().map(String::from)).unwrap_or_default(),
            when_planning: flag("when_planning", true),
            when_stuck: flag("when_stuck", true),
            max_per_chat: at("max_per_chat")
                .and_then(|v| v.as_integer())
                .map_or(5, |n| n.clamp(0, 1000) as u32),
            approval: match at("approval").as_ref().and_then(|v| v.as_str()) {
                Some("limit") => Approval::After(1.0),
                Some("percent") => Approval::After(
                    at("approval_percent").and_then(|v| v.as_integer()).map_or(0.0, |n| n.clamp(0, 100) as f64 / 100.0),
                ),
                _ => Approval::Always,
            },
        }
    }
}

/// Zvolený model, jinak nejvhodnější z připojených (Opus, Astra, první v seznamu).
pub fn model(env: &GolemEnv, s: &Settings) -> Option<CloudModel> {
    let all = cloud::models(env);
    let pick = |f: &dyn Fn(&CloudModel) -> bool| all.iter().find(|m| f(m)).cloned();
    if !s.model.is_empty() {
        return pick(&|m| cloud::full_id(m) == s.model);
    }
    pick(&|m| m.id.contains("opus"))
        .or_else(|| pick(&|m| m.id.contains("astra")))
        .or_else(|| all.first().cloned())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    reason: String,
    question: String,
    #[serde(default)]
    tried: String,
}

pub struct AdvisorTool {
    env: GolemEnv,
    spec: ToolSpec,
    /// Relace jednoho běhu programu; `check` a `explain` ji jinak neznají.
    system: String,
}

impl AdvisorTool {
    /// `None` = poradce je vypnutý nebo není připojený žádný cloudový model.
    pub fn new(env: &GolemEnv) -> Option<Self> {
        let s = Settings::live(env);
        if !s.enabled || !(s.when_planning || s.when_stuck) {
            return None;
        }
        model(env, &s)?;
        let system = std::fs::read_to_string(env.layered("prompts/context/advisor.md")).ok()?;
        let mut when = Vec::new();
        let mut reasons = Vec::new();
        if s.when_planning {
            reasons.push("plan");
            when.push("`plan` = navrhuješ architekturu, blueprint nebo postup větší práce, ještě než začneš");
        }
        if s.when_stuck {
            reasons.push("stuck");
            when.push("`stuck` = dvakrát ti nevyšla oprava téhož, točíš se v kruhu nebo nevíš jak dál");
        }
        Some(Self {
            env: env.clone(),
            system,
            spec: ToolSpec {
                name: TOOL.into(),
                description: format!(
                    "Zeptá se zkušenějšího modelu na radu. Volej jen v těchto případech: {}. Na běžné \
                     kroky a fakta ho nepoužívej, dotaz stojí peníze. Průběh práce dostane sám, ty \
                     napiš jednu konkrétní otázku. Radu ověř a proveď sám.",
                    when.join("; ")
                ),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "reason": {"type": "string", "enum": reasons, "description": "proč se ptáš"},
                        "question": {"type": "string", "description": "co přesně potřebuješ poradit, s důležitými fakty (chyba, omezení, cíl)"},
                        "tried": {"type": "string", "description": "co už jsi zkusil a jak to dopadlo"}
                    },
                    "required": ["reason", "question"],
                    "additionalProperties": false
                }),
                risk: Risk::Medium,
                read_only: true,
                taints_context: false,
                core: true,
                timeout_s: 900,
                gpu_lease: None,
            },
        })
    }

    /// Proč se teď ptát nejde.
    fn blocked(&self, reason: &str, session: Option<&str>) -> Option<String> {
        let s = Settings::live(&self.env);
        if !s.enabled {
            return Some("Poradce je vypnutý. Pokračuj sám.".into());
        }
        match reason {
            "plan" if s.when_planning => {}
            "stuck" if s.when_stuck => {}
            "plan" => return Some("Na návrhy a postupy se poradce ptát nesmíš. Navrhni to sám.".into()),
            "stuck" => return Some("Poradce je povolený jen u návrhů a postupů. Pokračuj sám.".into()),
            _ => return Some("reason musí být `plan` nebo `stuck`".into()),
        }
        if let Some(id) = session {
            let asked = ASKED.lock().unwrap_or_else(|e| e.into_inner()).get(id).copied().unwrap_or(0);
            if s.max_per_chat > 0 && asked >= s.max_per_chat {
                return Some(format!(
                    "Limit dotazů na poradce v tomhle chatu ({}) je vyčerpaný. Pokračuj sám, nebo řekni uživateli, co ti chybí.",
                    s.max_per_chat
                ));
            }
        }
        let limit = cloud::daily_limit(&self.env, Purpose::Advisor)?;
        match cloud::spent_today(&self.env, Purpose::Advisor) {
            Ok(spent) if spent < limit => None,
            Ok(spent) => Some(format!(
                "Dnešní limit na poradce je vyčerpaný ({spent:.2} z {limit:.2} USD). Pokračuj sám."
            )),
            Err(e) => Some(format!("Útratu poradce nejde ověřit, proto se neptám: {e:#}")),
        }
    }
}

/// Kolik tokenů odpovědi se ještě vejde do limitu.
fn affordable(m: &CloudModel, prompt_chars: usize, left: f64) -> u32 {
    let Some(p) = m.price else {
        return MAX_OUTPUT;
    };
    // čeština má na token i méně než 3 znaky; dolní odhad by limit přelezl
    let input = prompt_chars as f64 / 2.0 * p.cache_write.max(p.input) / 1e6;
    ((left - input).max(0.0) / p.output * 1e6).min(MAX_OUTPUT as f64) as u32
}

#[async_trait]
impl Tool for AdvisorTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn wants_history(&self) -> bool {
        true
    }

    fn check(&self, args: &serde_json::Value) -> Option<String> {
        self.blocked(args.get("reason")?.as_str()?, None)
    }

    fn explain(&self, _: &serde_json::Value) -> Option<(String, String)> {
        let m = model(&self.env, &Settings::live(&self.env))?;
        let spent = cloud::spent_today(&self.env, Purpose::Advisor).unwrap_or(0.0);
        let limit = cloud::daily_limit(&self.env, Purpose::Advisor)
            .map_or(String::new(), |l| format!(" z {l:.2}"));
        Some((
            format!(
                "Zeptá se modelu {} a pošle mu otázku s výtahem dosavadní práce. Dnes utraceno {spent:.2}{limit} USD.",
                m.name
            ),
            TOOL.into(),
        ))
    }

    fn standing_approval(&self, _: &serde_json::Value) -> Option<String> {
        let s = Settings::live(&self.env);
        let limit = cloud::daily_limit(&self.env, Purpose::Advisor);
        let spent = cloud::spent_today(&self.env, Purpose::Advisor).ok()?;
        s.approval
            .covers(spent, limit)
            .then(|| format!("nastavení poradce: bez ptaní, dnes utraceno {spent:.2} USD"))
    }

    async fn run(&self, args: serde_json::Value, ctx: &mut ToolContext) -> Result<ToolOutput, ToolError> {
        let a: Args = parse_args(args)?;
        if a.question.trim().chars().count() < 10 {
            return Err(ToolError::InvalidArgs("question: napiš celou otázku".into()));
        }
        let session = ctx.session_id.as_ref().map(|s| s.0.clone()).unwrap_or_default();
        if let Some(why) = self.blocked(&a.reason, Some(&session)) {
            return Ok(ToolOutput::text(false, why));
        }
        let Some(mut m) = model(&self.env, &Settings::live(&self.env)) else {
            return Ok(ToolOutput::text(false, "Poradce není připojený. Pokračuj sám."));
        };
        let clip = |s: &str, n: usize| s.chars().take(n).collect::<String>();
        let kind = if a.reason == "plan" { "Navrhuje postup nebo architekturu." } else { "Zasekl se." };
        let mut text = format!("{kind}\n\n# Otázka\n{}", clip(a.question.trim(), MAX_QUESTION));
        if !a.tried.trim().is_empty() {
            text.push_str(&format!("\n\n# Co zkusil\n{}", clip(a.tried.trim(), MAX_QUESTION)));
        }
        if let Some(h) = ctx.history.as_deref().filter(|h| !h.trim().is_empty()) {
            text.push_str(&format!("\n\n# Dosavadní práce (zkráceno)\n{}", clip(h, MAX_HISTORY)));
        }
        let text = golem_types::redact::redact(&text);
        m.max_output = m.max_output.min(MAX_OUTPUT);
        if let Some(limit) = cloud::daily_limit(&self.env, Purpose::Advisor) {
            let spent = cloud::spent_today(&self.env, Purpose::Advisor)
                .map_err(|e| ToolError::Failed(format!("{e:#}")))?;
            let fits = affordable(&m, self.system.len() + text.len(), limit - spent);
            if fits < MIN_OUTPUT {
                return Ok(ToolOutput::text(
                    false,
                    format!("Dotaz by překročil dnešní limit poradce ({spent:.2} z {limit:.2} USD). Pokračuj sám."),
                ));
            }
            m.max_output = m.max_output.min(fits);
        }
        let name = m.name.clone();
        let fail = |e: String| ToolError::Failed(format!("poradce {name}: {e}"));
        let llm = cloud::client(&self.env, m, Purpose::Advisor).map_err(|e| fail(format!("{e:#}")))?;
        *ASKED.lock().unwrap_or_else(|e| e.into_inner()).entry(session).or_default() += 1;
        let mut stream = llm
            .chat_stream(ChatRequest {
                messages: vec![
                    golem_agent::text_message(Role::System, self.system.trim()),
                    golem_agent::text_message(Role::User, text),
                ],
                tools: vec![],
                profile: ProfileName("think".into()),
                slot: None,
                json_schema: None,
            })
            .await
            .map_err(|e| fail(e.to_string()))?;
        let mut answer = String::new();
        let mut cut = false;
        while let Some(d) = stream.next().await {
            match d.map_err(|e| fail(e.to_string()))? {
                Delta::Text(t) => answer.push_str(&t),
                Delta::Finish(f) => cut = f == "length",
                _ => {}
            }
        }
        if answer.trim().is_empty() {
            return Ok(ToolOutput::text(false, format!("{name} odpověď nestihl. Pokračuj sám.")));
        }
        if cut {
            answer.push_str("\n[odpověď je useknutá]");
        }
        Ok(ToolOutput::text(true, format!("Rada od {name}:\n\n{}", answer.trim())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use golem_llm::cloud::{Price, openai::unknown_model};

    #[test]
    fn asks_according_to_the_setting() {
        let root = std::env::temp_dir().join(format!("golem-advisor-{}", golem_types::JobId::new()));
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::write(root.join("config/golem.toml"), "[advisor]\napproval = \"always\"\n").unwrap();
        let env = GolemEnv::load_from(root.clone()).unwrap();
        let set = |text: &str| {
            std::fs::write(root.join("config/local.toml"), format!("[advisor]\n{text}\n")).unwrap();
            Settings::live(&env).approval
        };
        assert_eq!(Settings::live(&env).approval, Approval::Always);
        assert!(!Approval::Always.covers(0.0, Some(2.0)));

        let limit = set("approval = \"limit\"");
        assert!(limit.covers(1.99, Some(2.0)) && !limit.covers(2.0, Some(2.0)));
        // bez denního limitu se ptá vždy
        assert!(!limit.covers(0.0, None));

        let part = set("approval = \"percent\"\napproval_percent = 25");
        assert!(part.covers(0.49, Some(2.0)) && !part.covers(0.5, Some(2.0)));
        // chybná nebo chybějící hodnota = ptát se
        assert!(!set("approval = \"percent\"").covers(0.0, Some(2.0)));
        assert_eq!(set("approval = \"cokoli\""), Approval::Always);
        assert!(!set("approval = \"percent\"\napproval_percent = 900").covers(2.0, Some(2.0)));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn answer_never_costs_more_than_what_is_left() {
        let mut m = unknown_model("x");
        m.price = Some(Price { input: 4.0, output: 20.0, cache_read: 0.2, cache_write: 5.0 });
        assert_eq!(affordable(&m, 10_000, 5.0), MAX_OUTPUT);
        let n = affordable(&m, 40_000, 0.2);
        assert!(n as f64 * 20.0 / 1e6 + 20_000.0 * 5.0 / 1e6 <= 0.2 && n > 4_000, "{n}");
        assert_eq!(affordable(&m, 40_000, 0.05), 0);
    }
}
