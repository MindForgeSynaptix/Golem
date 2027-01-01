//! Nástroje (docs/04 kap. 3). Každý nástroj má JSON Schema argumentů, riziko a příznaky
//! (read-only = smí běžet paralelně; taints = výstup je nedůvěryhodný).
//! Executor nástroje volá VŽDY až po rozhodnutí policy enginu (vynuceno v golem-agent).
//!
//! F1 jádro: `read`, `write`, `edit` (modul `fs`), `grep`, `glob` (`search`), `shell` (`shell`).

#[cfg(windows)]
pub mod appcontainer;
pub mod background;
pub mod browser;
pub mod checkpoint;
pub mod doc;
pub mod fs;
pub mod fuzzy;
pub mod git;
pub mod lsp;
pub mod repair;
pub mod sandbox;
pub mod screen;
pub mod search;
pub mod shell;
pub mod skill;
pub mod spell;
pub mod todo;
pub mod web;
pub mod worktree;

use async_trait::async_trait;
use golem_types::{ContentPart, Risk};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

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

impl ToolSpec {
    /// Schéma pro OpenAI-kompatibilní `tools` v požadavku na model.
    pub fn openai_schema(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "function",
            "function": {
                "name": self.name,
                "description": self.description,
                "parameters": self.input_schema,
            }
        })
    }
}

/// Prostředí běhu nástroje.
#[derive(Debug, Clone)]
pub struct ToolContext {
    pub project_root: PathBuf,
    pub cwd: PathBuf,
    pub sandboxed: bool,
    /// Hash verzí souborů, které agent viděl (pravidlo „přečti než přepíšeš“ s auto-obnovou).
    pub seen_file_hashes: HashMap<PathBuf, String>,
    /// Seznam úkolů relace (nástroj `todo`).
    pub todos: Vec<todo::TodoItem>,
    /// Režim oprávnění běžícího tahu (nastaví runner; subagent ho dědí).
    pub mode: golem_types::PermissionMode,
    /// Relace, ve které nástroj běží (nastaví runner; subagent na ni odkáže svou relaci).
    pub session_id: Option<golem_types::SessionId>,
    /// V kontextu relace je nedůvěryhodný obsah (nastaví runner před každým voláním; subagent
    /// ho dědí, aby se přes něj nedalo obejít zpřísnění policy).
    pub tainted: bool,
    /// Snímky souborů před změnou (checkpointy pro rewind); `None` = nesledovat.
    pub checkpoints: Option<Arc<checkpoint::FileCheckpoints>>,
    /// Úložiště blobů pro obrázky, které má model vidět; `None` = model nevidí.
    pub vision: Option<PathBuf>,
    /// Čtečka PDF a dokumentů Office; `None` = není sestavená.
    pub docs: Option<doc::DocReader>,
    /// Zkrácený přepis relace pro nástroje s [`Tool::wants_history`] (nastaví runner).
    pub history: Option<String>,
    /// V tomhle úkolu Golem upravil nějaký soubor (nastaví runner).
    pub edited: bool,
    /// Uživatel v tomhle úkolu chtěl něco otevřít nebo ukázat (nastaví runner).
    pub asked_to_show: bool,
}

impl ToolContext {
    /// Vlastní stránku teď Golem otvírá jen pro svou kontrolu, uživatel ji vidět nechtěl.
    pub fn checks_own_page(&self) -> bool {
        self.edited && !self.asked_to_show
    }

    pub fn new(project_root: impl Into<PathBuf>) -> Self {
        let root = normalize_path(&project_root.into());
        Self {
            cwd: root.clone(),
            project_root: root,
            sandboxed: false,
            seen_file_hashes: HashMap::new(),
            todos: Vec::new(),
            mode: golem_types::PermissionMode::Ask,
            session_id: None,
            tainted: false,
            checkpoints: None,
            vision: None,
            docs: None,
            history: None,
            edited: false,
            asked_to_show: false,
        }
    }

    /// Před změnou souboru: uloží jeho stav pro rewind (když se checkpointy sledují).
    pub fn before_modify(&self, path: &Path) -> Result<(), ToolError> {
        match &self.checkpoints {
            Some(c) => c.before_modify(path).map_err(|e| {
                ToolError::Failed(format!(
                    "checkpoint {} se nepodařilo uložit ({e}) – změnu by nešlo vrátit, neprovádím ji",
                    path.display()
                ))
            }),
            None => Ok(()),
        }
    }

    /// Cesta z argumentu nástroje → absolutní normalizovaná cesta (relativní k `cwd`).
    pub fn resolve(&self, path: &str) -> PathBuf {
        let p = Path::new(path.trim());
        if p.is_absolute() {
            normalize_path(p)
        } else {
            normalize_path(&self.cwd.join(p))
        }
    }

    /// Zobrazení cesty pro model: relativně k `cwd`, když to jde.
    pub fn display(&self, path: &Path) -> String {
        match path.strip_prefix(&self.cwd) {
            Ok(p) if p.as_os_str().is_empty() => ".".to_string(),
            Ok(p) => p.to_string_lossy().replace('\\', "/"),
            Err(_) => path.to_string_lossy().replace('\\', "/"),
        }
    }
}

/// Lexikální normalizace (`.` a `..`) bez přístupu na disk – soubor ještě nemusí existovat.
pub fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct ToolOutput {
    pub ok: bool,
    pub content: Vec<ContentPart>,
    pub tainted: bool,
    /// Nástroj jinak čte cizí obsah, ale tenhle výstup žádný nenese (stránka ze souboru v projektu, zavření prohlížeče).
    pub own_file: bool,
}

impl ToolOutput {
    pub fn text(ok: bool, text: impl Into<String>) -> Self {
        Self {
            ok,
            content: vec![ContentPart::Text { text: text.into() }],
            tainted: false,
            own_file: false,
        }
    }

    pub fn as_text(&self) -> String {
        self.content
            .iter()
            .filter_map(|p| match p {
                ContentPart::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("neplatné argumenty: {0}")]
    InvalidArgs(String),
    #[error("nezapsáno: {path}\n{diff}")]
    StaleFile { path: String, diff: String },
    #[error("časový limit {0} s")]
    Timeout(u64),
    #[error("{0}")]
    Failed(String),
}

/// Deserializace argumentů s čitelnou chybou pro model.
pub fn parse_args<T: serde::de::DeserializeOwned>(args: serde_json::Value) -> Result<T, ToolError> {
    serde_json::from_value(args).map_err(|e| ToolError::InvalidArgs(e.to_string()))
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn spec(&self) -> &ToolSpec;
    async fn run(
        &self,
        args: serde_json::Value,
        ctx: &mut ToolContext,
    ) -> Result<ToolOutput, ToolError>;

    /// Fakta o volání, která zná jen nástroj a má je vidět policy (např. původ URL u `web`).
    /// Runner je vloží do argumentů pod klíč [`POLICY_FACTS_KEY`] jen pro vyhodnocení policy.
    fn policy_facts(&self, _args: &serde_json::Value) -> Option<serde_json::Value> {
        None
    }

    /// Potřebuje nástroj vědět, co se v relaci dělo?
    fn wants_history(&self) -> bool {
        false
    }

    /// Chyba v argumentech, kterou nástroj pozná hned: vrátí se modelu bez dotazu na uživatele.
    fn check(&self, _args: &serde_json::Value) -> Option<String> {
        None
    }

    /// Co volání udělá, řečené uživateli v dotazu na schválení (když to z argumentů nejde poznat),
    /// a rozsah, pro který platí „povolit v relaci“ (např. jedna aplikace).
    fn explain(&self, _args: &serde_json::Value) -> Option<(String, String)> {
        None
    }

    /// Úkol uživatele skončil: nástroj po sobě uklidí, co už není potřeba.
    async fn task_over(&self, _ctx: &ToolContext) {}

    /// Trvalý souhlas z nastavení uživatele: důvod, proč se na tohle volání neptat. Nahrazuje jen
    /// výchozí „ptát se“ (volání bez pravidla); výslovné pravidlo policy platí vždy.
    fn standing_approval(&self, _args: &serde_json::Value) -> Option<String> {
        None
    }
}

/// Klíč, pod kterým policy vidí fakta nástroje (`arg_regex` na `"_golem"`).
pub const POLICY_FACTS_KEY: &str = "_golem";

/// Argumenty tak, jak je posuzuje policy: klíč [`POLICY_FACTS_KEY`] od modelu se vždy zahodí
/// (nesmí fakta podvrhnout) a nahradí fakty nástroje.
pub fn policy_view(tool: &dyn Tool, args: &serde_json::Value) -> serde_json::Value {
    let mut view = args.clone();
    if let Some(obj) = view.as_object_mut() {
        obj.remove(POLICY_FACTS_KEY);
        if let Some(facts) = tool.policy_facts(args) {
            obj.insert(POLICY_FACTS_KEY.into(), facts);
        }
    }
    view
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

/// Sada nástrojů dostupných agentovi (pořadí = pořadí schémat v promptu → stabilní prefix).
#[derive(Clone, Default)]
pub struct ToolRegistry {
    tools: Vec<Arc<dyn Tool>>,
}

impl ToolRegistry {
    /// Implementované nástroje jádra (F1).
    pub fn core() -> Self {
        Self::core_with(sandbox::JobLimits::default())
    }

    /// Jádro nástrojů s limity sandboxu pro `shell` (`[sandbox]` v config/golem.toml).
    pub fn core_with(limits: sandbox::JobLimits) -> Self {
        Self::core_with_isolation(limits, sandbox::Isolation::default())
    }

    /// Jádro nástrojů s limity Job Objectu a izolací AppContainer pro `shell`.
    pub fn core_with_isolation(limits: sandbox::JobLimits, isolation: sandbox::Isolation) -> Self {
        let tools: Vec<Arc<dyn Tool>> = vec![
            Arc::new(fs::ReadTool::new()),
            Arc::new(fs::WriteTool::new()),
            Arc::new(fs::EditTool::new()),
            Arc::new(search::GrepTool::new()),
            Arc::new(search::GlobTool::new()),
            Arc::new(shell::ShellTool::with_isolation(limits, isolation)),
            Arc::new(shell::ShellJobTool::new(shell::ShellJobs::global())),
            Arc::new(git::GitStatusTool::new()),
            Arc::new(git::GitDiffTool::new()),
            Arc::new(git::GitLogTool::new()),
        ];
        Self { tools }
    }

    /// Úkol skončil, nástroje po sobě uklidí ([`Tool::task_over`]).
    pub async fn task_over(&self, ctx: &ToolContext) {
        for t in &self.tools {
            t.task_over(ctx).await;
        }
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.iter().find(|t| t.spec().name == name).cloned()
    }

    /// Přidá nástroj (např. `todo`, když ho policy povoluje).
    pub fn add(&mut self, tool: Arc<dyn Tool>) {
        self.tools.push(tool);
    }

    /// Nahradí nástroj obalem (např. `edit` s diagnostikou LSP po změně).
    pub fn wrap(&mut self, name: &str, f: impl Fn(Arc<dyn Tool>) -> Arc<dyn Tool>) {
        for t in self.tools.iter_mut() {
            if t.spec().name == name {
                *t = f(t.clone());
            }
        }
    }

    /// Podmnožina nástrojů podle jmen (pořadí registru; neznámá jména se ignorují).
    pub fn subset(&self, names: &[String]) -> ToolRegistry {
        ToolRegistry {
            tools: self
                .tools
                .iter()
                .filter(|t| names.iter().any(|n| n == &t.spec().name))
                .cloned()
                .collect(),
        }
    }

    pub fn names(&self) -> Vec<String> {
        self.tools.iter().map(|t| t.spec().name.clone()).collect()
    }

    pub fn openai_schemas(&self) -> Vec<serde_json::Value> {
        self.tools
            .iter()
            .map(|t| t.spec().openai_schema())
            .collect()
    }

    /// Ponechá jen vyjmenované nástroje (seznam `tools` v definici agenta).
    pub fn only(&self, names: &[String]) -> Self {
        Self {
            tools: self
                .tools
                .iter()
                .filter(|t| names.iter().any(|n| n == &t.spec().name))
                .cloned()
                .collect(),
        }
    }
}

/// Zkrátí dlouhý text uprostřed (začátek i konec bývají nejcennější: hlavička a chyba).
pub fn truncate_middle(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let half = max_chars / 2;
    let head: String = text.chars().take(half).collect();
    let tail: String = text.chars().skip(count - half).collect();
    format!("{head}\n… [vynecháno {} znaků] …\n{tail}", count - 2 * half)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_and_resolve() {
        let ctx = ToolContext::new("C:/proj/sub/..");
        assert_eq!(ctx.project_root, PathBuf::from("C:/proj"));
        assert_eq!(
            ctx.resolve("a/./b/../c.txt"),
            PathBuf::from("C:/proj/a/c.txt")
        );
        assert_eq!(ctx.display(&ctx.resolve("x/y.rs")), "x/y.rs");
        assert_eq!(ctx.display(&ctx.resolve(".")), ".");
    }

    #[test]
    fn truncation_keeps_head_and_tail() {
        let s = "a".repeat(50) + &"b".repeat(50);
        let t = truncate_middle(&s, 20);
        assert!(t.starts_with("aaaaaaaaaa\n") && t.ends_with("\nbbbbbbbbbb"));
        assert_eq!(truncate_middle("krátké", 20), "krátké");
    }

    #[test]
    fn core_registry_schemas() {
        let reg = ToolRegistry::core();
        assert_eq!(
            reg.names(),
            [
                "read",
                "write",
                "edit",
                "grep",
                "glob",
                "shell",
                "shell_job",
                "git_status",
                "git_diff",
                "git_log"
            ]
        );
        for s in reg.openai_schemas() {
            assert_eq!(s["function"]["parameters"]["type"], "object");
        }
    }
}
