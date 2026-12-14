//! Nástroje (docs/04 kap. 3). Každý nástroj má JSON Schema argumentů, riziko a příznaky
//! (read-only = smí běžet paralelně; taints = výstup je nedůvěryhodný).
//! Executor nástroje volá VŽDY až po rozhodnutí policy enginu (vynuceno v golem-agent).

use async_trait::async_trait;
use golem_types::{ContentPart, Risk};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
    pub risk: Risk,
    pub read_only: bool,
    pub taints_context: bool,
    /// Jádro je vždy v kontextu; ostatní se zpřístupní přes `tool_search`.
    pub core: bool,
    pub timeout_s: u64,
    pub gpu_lease: Option<String>,
}

/// Prostředí běhu nástroje.
#[derive(Debug, Clone)]
pub struct ToolContext {
    pub project_root: PathBuf,
    pub cwd: PathBuf,
    pub sandboxed: bool,
    /// Hash verzí souborů, které agent viděl (pravidlo „přečti než přepíšeš“ s auto-obnovou).
    pub seen_file_hashes: std::collections::HashMap<PathBuf, String>,
}

#[derive(Debug, Clone)]
pub struct ToolOutput {
    pub ok: bool,
    pub content: Vec<ContentPart>,
    pub tainted: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("neplatné argumenty: {0}")]
    InvalidArgs(String),
    #[error("soubor se od přečtení změnil: {path} (diff přiložen)")]
    StaleFile { path: String, diff: String },
    #[error("časový limit {0} s")]
    Timeout(u64),
    #[error("{0}")]
    Failed(String),
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn spec(&self) -> &ToolSpec;
    async fn run(
        &self,
        args: serde_json::Value,
        ctx: &mut ToolContext,
    ) -> Result<ToolOutput, ToolError>;
}

/// Jádro nástrojů (vždy v kontextu, ≤ 3K tokenů schémat). Implementace ve F1.
pub const CORE_TOOLS: &[&str] = &[
    "read",
    "write",
    "edit",
    "grep",
    "glob",
    "shell",
    "todo",
    "task",
    "skill",
    "memory",
    "web",
    "tool_search",
];

/// Režimy nástroje `write`. Výchozí: nový soubor jedním voláním (`Create`/`Overwrite`), pak `edit`.
/// `Append` je záchrana, když se výstup usekne o strop n_predict (`finish_reason = length`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WriteMode {
    Create,
    Overwrite,
    Append,
}
