//! Agentní runtime (docs/04): definice agentů, smyčka, subagenti, detektor zacyklení.
//! Smyčka (F1): ContextEngine → LlmBackend (stream) → oprava tool calls → hooky → Policy → Tool → event.
//! - `runner`: `AgentRuntime::run` – smyčka v1, `Approver`, `Session`, `RunOutcome`.

pub mod runner;
pub mod subagent;

pub use golem_policy::{PolicyMatcher, load_policy};
pub use runner::{
    AgentRuntime, ApprovalRequest, Approver, DenyAll, RunOutcome, Session, text_message,
};
pub use subagent::TaskTool;

use golem_types::{PermissionMode, ToolCall};
use serde::Deserialize;
use std::collections::HashMap;

/// Frontmatter `config/agents/*.md` (kompatibilní s Claude Code, `schemas/agent.schema.json`).
#[derive(Debug, Clone, Deserialize)]
pub struct AgentDefinition {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default = "default_profile")]
    pub profile: String,
    #[serde(default = "default_isolation")]
    pub isolation: Isolation,
    #[serde(default = "default_max_turns")]
    pub max_turns: u32,
    #[serde(default)]
    pub memory_scope: Option<String>,
    /// Tělo Markdownu za frontmatterem = systémový prompt agenta (doplní loader).
    #[serde(skip)]
    pub prompt: String,
}

fn default_profile() -> String {
    "think".into()
}
fn default_isolation() -> Isolation {
    Isolation::Context
}
fn default_max_turns() -> u32 {
    40
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Isolation {
    Context,
    Worktree,
    Sandbox,
}

/// Rozdělí `---\nYAML\n---\ntělo`. YAML parsuje loader (serde_yaml/yaml-rust2 ve F1).
pub fn split_frontmatter(src: &str) -> Option<(&str, &str)> {
    let rest = src.strip_prefix("---")?;
    let end = rest.find("\n---")?;
    let yaml = rest[..end].trim_start_matches(['\r', '\n']);
    let body = rest[end + 4..].trim_start_matches(['\r', '\n']);
    Some((yaml, body))
}

/// Proč smyčka skončila.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    Completed,
    UserCancelled,
    MaxTurns,
    Budget,
    Stuck(String),
    Error(String),
}

/// Detektor zacyklení (lekce z profilu Astra): stejná chyba N×, stejné volání M× → stop + reflexe.
#[derive(Debug)]
pub struct StuckDetector {
    same_error_limit: u32,
    same_call_limit: u32,
    errors: HashMap<String, u32>,
    calls: HashMap<String, u32>,
}

impl StuckDetector {
    pub fn new(same_error_limit: u32, same_call_limit: u32) -> Self {
        Self {
            same_error_limit,
            same_call_limit,
            errors: HashMap::new(),
            calls: HashMap::new(),
        }
    }

    /// Agent udělal pokrok (úspěšně změnil soubor): opakované spuštění téhož příkazu
    /// (typicky testů) po opravě není zacyklení. Počítadlo stejných chyb zůstává.
    pub fn progress(&mut self) {
        self.calls.clear();
    }

    /// Zaznamená volání; vrací `Some(důvod)`, pokud je agent zaseknutý.
    pub fn observe(&mut self, call: &ToolCall, error: Option<&str>) -> Option<String> {
        let key = format!("{}:{}", call.name, call.arguments);
        let n = self.calls.entry(key).or_insert(0);
        *n += 1;
        if *n >= self.same_call_limit {
            return Some(format!(
                "nástroj {} volán {}× se stejnými argumenty",
                call.name, n
            ));
        }
        if let Some(e) = error {
            let short: String = e.chars().take(200).collect();
            let m = self.errors.entry(short).or_insert(0);
            *m += 1;
            if *m >= self.same_error_limit {
                return Some(format!(
                    "stejná chyba {}×: {}",
                    m,
                    e.chars().take(120).collect::<String>()
                ));
            }
        }
        None
    }
}

/// Konfigurace běhu jednoho agenta.
#[derive(Debug, Clone)]
pub struct RunConfig {
    pub mode: PermissionMode,
    pub max_turns: u32,
    pub profile: String,
    pub parallel_readonly_tools: bool,
    /// Rozpočet okna a komprese historie (docs/03 kap. 5).
    pub context: ContextLimits,
}

/// Hlídání velikosti kontextu. Bez `ctx_size` nebo `compaction_prompt` se nekomprimuje.
#[derive(Debug, Clone)]
pub struct ContextLimits {
    /// Okno slotu v tokenech (z `/props` serveru, jinak z konfigurace).
    pub ctx_size: Option<u32>,
    /// Při jakém zaplnění okna komprimovat (`[context] compact_at_ratio`).
    pub compact_at_ratio: f32,
    /// Vykreslený `prompts/context/compaction.md` (systémová zpráva shrnutí).
    pub compaction_prompt: Option<String>,
    /// Profil shrnutí – bez přemýšlení (`[context] compact_profile`).
    pub compact_profile: String,
    /// Slot pro shrnutí (pomocný slot 1, ať se nevytlačí KV hlavní relace).
    pub summary_slot: Option<u32>,
    /// Kam uložit celý přepis zkomprimované části.
    pub transcript_dir: Option<std::path::PathBuf>,
}

impl Default for ContextLimits {
    fn default() -> Self {
        Self {
            ctx_size: None,
            compact_at_ratio: 0.75,
            compaction_prompt: None,
            compact_profile: "fast".into(),
            summary_slot: None,
            transcript_dir: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontmatter_split() {
        let src = "---\nname: coder\ndescription: x\n---\nJsi Coder.";
        let (yaml, body) = split_frontmatter(src).unwrap();
        assert!(yaml.starts_with("name: coder"));
        assert_eq!(body, "Jsi Coder.");
    }

    #[test]
    fn stuck_on_repeated_call() {
        let mut d = StuckDetector::new(3, 4);
        let call = ToolCall {
            id: "1".into(),
            name: "read".into(),
            arguments: serde_json::json!({"path": "a"}),
        };
        for _ in 0..3 {
            assert!(d.observe(&call, None).is_none());
        }
        assert!(d.observe(&call, None).is_some());
    }

    #[test]
    fn progress_resets_repeated_call_count() {
        let mut d = StuckDetector::new(3, 4);
        let tests = ToolCall {
            id: "1".into(),
            name: "shell".into(),
            arguments: serde_json::json!({"command": "python -m pytest -q"}),
        };
        for _ in 0..6 {
            assert!(d.observe(&tests, None).is_none());
            d.progress(); // mezi běhy testů agent opravil kód
        }
        for _ in 0..3 {
            assert!(d.observe(&tests, None).is_none());
        }
        assert!(d.observe(&tests, None).is_some()); // bez oprav 4× → zacyklení
    }
}
