//! Agentní runtime (docs/04): definice agentů, smyčka, subagenti, detektor zacyklení.
//! Smyčka (F1): ContextEngine → LlmBackend (stream) → oprava tool calls → hooky → Policy → Tool → event.
//! - `runner`: `AgentRuntime::run` – smyčka v1, `Approver`, `Session`, `RunOutcome`.

/// Úlohy na pozadí (subagenti, shell) – v `golem-tools`, aby je sdílel i nástroj shell.
pub use golem_tools::background;
pub mod guards;
pub mod memory;
pub mod plan;
pub mod runner;
pub mod spelling;
pub mod subagent;
pub mod team;
pub mod workflow;

pub use golem_policy::{PolicyMatcher, load_policy};
pub use runner::{
    AgentRuntime, ApprovalRequest, Approver, DenyAll, IMAGE_CHARS, MAX_CHECKPOINTS, RewindReport,
    RunOutcome, Session, image_blob, text_message, user_prompt_text,
};
pub use guards::Guards;
pub use memory::{MemoryCue, MemoryHooks, RecalledMemories, RunMemoryReport};
pub use subagent::TaskTool;

use golem_types::PermissionMode;
use serde::Deserialize;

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
    /// Zprávu uživatele zablokoval hook `UserPromptSubmit`.
    Blocked(String),
}

/// Konfigurace běhu jednoho agenta.
#[derive(Debug, Clone)]
pub struct RunConfig {
    pub mode: PermissionMode,
    /// Nejvyšší počet tahů modelu; 0 = bez omezení (vše kromě benchmarků a veřejných botů).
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
    /// KV sloty pro souběžné subagenty (bez slotu 0 hlavní relace); prázdné = jeden naráz.
    pub subagent_slots: Vec<u32>,
    /// Kam uložit celý přepis zkomprimované části.
    pub transcript_dir: Option<std::path::PathBuf>,
}

impl Default for ContextLimits {
    fn default() -> Self {
        Self {
            ctx_size: None,
            compact_at_ratio: 0.75,
            compaction_prompt: None,
            compact_profile: "summary".into(),
            summary_slot: None,
            subagent_slots: Vec::new(),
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
}
