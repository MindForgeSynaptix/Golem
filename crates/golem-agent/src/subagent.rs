//! Subagenti a nástroj `task` (docs/04 kap. 4).
//!
//! Definice agentů = Markdown s frontmatterem v `config/agents/` a `<projekt>/.golem/agents/`
//! (projekt má přednost). Subagent dostane vlastní relaci (izolovaný kontext: jen zadání od
//! hlavního agenta), podmnožinu nástrojů podle `tools:` a stejnou policy, schvalování a režim
//! oprávnění jako hlavní agent. Vrátí shrnutí výsledku.
//!
//! F1: jen `isolation: context`, synchronně (hlavní agent čeká), bez vnoření (subagent nemá
//! `task`). Izolace `worktree` / `sandbox`, paralelní a background subagenti přijdou později.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use golem_bus::{EventBus, EventStore};
use golem_llm::LlmBackend;
use golem_policy::PolicyEngine;
use golem_tools::{Tool, ToolContext, ToolError, ToolOutput, ToolRegistry, ToolSpec, parse_args};
use golem_types::{AgentId, PermissionMode, Risk};
use serde::Deserialize;
use serde_json::json;

use crate::{
    AgentDefinition, AgentRuntime, Approver, ContextLimits, Isolation, PolicyMatcher, RunConfig,
    Session, StopReason, split_frontmatter,
};

/// Jméno subagenta, pokud event pochází od něj (`agent_id` = `sub:<jméno>`). UI z jeho eventů
/// ukazuje jen nástroje – text a konec běhu subagenta nejsou text/konec hlavního agenta.
pub fn subagent_of(ev: &golem_types::Event) -> Option<&str> {
    ev.agent_id.as_ref()?.0.strip_prefix("sub:")
}

/// Kolik znaků shrnutí subagenta se vrátí hlavnímu agentovi (~2K tokenů).
const RESULT_MAX_CHARS: usize = 8_000;
/// Horní mez tahů subagenta (definice může mít víc; malý lokální model se jinak zacyklí).
const MAX_TURNS_CAP: u32 = 30;

fn unquote(v: &str) -> String {
    let v = v.trim();
    if v.len() >= 2
        && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\'')))
    {
        v[1..v.len() - 1].to_string()
    } else {
        v.to_string()
    }
}

/// Načte definici agenta z textu souboru (frontmatter `---` … `---` + tělo).
pub fn parse_agent(text: &str, path: &Path) -> Result<AgentDefinition, String> {
    let (front, body) =
        split_frontmatter(text).ok_or_else(|| format!("{}: chybí frontmatter", path.display()))?;
    let mut def = AgentDefinition {
        name: String::new(),
        description: String::new(),
        tools: vec![],
        profile: "think".into(),
        isolation: Isolation::Context,
        max_turns: 40,
        memory_scope: None,
        prompt: body.trim().to_string(),
    };
    for line in front.lines() {
        if line.starts_with([' ', '\t']) {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        // komentář na konci řádku (`profile: think   # …`)
        let value = value.split(" #").next().unwrap_or(value);
        match key.trim() {
            "name" => def.name = unquote(value),
            "description" => def.description = unquote(value),
            "profile" => def.profile = unquote(value),
            "memory_scope" => def.memory_scope = Some(unquote(value)),
            "isolation" => {
                def.isolation = match unquote(value).as_str() {
                    "context" => Isolation::Context,
                    "worktree" => Isolation::Worktree,
                    "sandbox" => Isolation::Sandbox,
                    other => return Err(format!("{}: neznámá izolace {other:?}", path.display())),
                }
            }
            "max_turns" => def.max_turns = value.trim().parse().unwrap_or(def.max_turns),
            "tools" => {
                def.tools = value
                    .trim()
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .split(',')
                    .map(unquote)
                    .filter(|s| !s.is_empty())
                    .collect()
            }
            _ => {}
        }
    }
    if def.name.is_empty() || def.description.is_empty() {
        return Err(format!("{}: chybí name nebo description", path.display()));
    }
    Ok(def)
}

/// Definice ze složek v pořadí priority (při shodě jména vyhrává první).
pub fn load_agents(dirs: &[PathBuf]) -> (Vec<AgentDefinition>, Vec<String>) {
    let (mut defs, mut warnings): (Vec<AgentDefinition>, Vec<String>) = (vec![], vec![]);
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "md"))
            .collect();
        files.sort();
        for f in files {
            let parsed = std::fs::read_to_string(&f)
                .map_err(|e| format!("{}: {e}", f.display()))
                .and_then(|t| parse_agent(&t, &f));
            match parsed {
                Ok(d) if !defs.iter().any(|x: &AgentDefinition| x.name == d.name) => defs.push(d),
                Ok(_) => {}
                Err(w) => warnings.push(w),
            }
        }
    }
    (defs, warnings)
}

/// Systémový prompt subagenta: (definice, dostupné nástroje, režim) → text.
pub type SubagentPrompt =
    Arc<dyn Fn(&AgentDefinition, &[String], PermissionMode) -> String + Send + Sync>;

/// Co subagent sdílí s hlavním agentem.
pub struct SubagentEnv {
    pub llm: Arc<dyn LlmBackend>,
    pub policy: Arc<PolicyEngine<PolicyMatcher>>,
    pub approver: Arc<dyn Approver>,
    pub store: Option<Arc<dyn EventStore>>,
    pub bus: EventBus,
    /// Nástroje, ze kterých se vybírá podle `tools:` (bez `task` – žádné vnoření).
    pub tools: ToolRegistry,
    pub agents: Vec<AgentDefinition>,
    pub prompt: SubagentPrompt,
    pub limits: ContextLimits,
    /// KV slot subagenta (pomocný, ať se nevytlačí cache hlavní relace).
    pub slot: Option<u32>,
}

impl SubagentEnv {
    /// Agenti, které lze v F1 spustit (izolace `context`).
    pub fn runnable(&self) -> impl Iterator<Item = &AgentDefinition> {
        self.agents
            .iter()
            .filter(|a| a.isolation == Isolation::Context)
    }
}

pub struct TaskTool {
    spec: ToolSpec,
    env: Arc<SubagentEnv>,
}

impl TaskTool {
    pub fn new(env: Arc<SubagentEnv>) -> Self {
        let list: Vec<String> = env
            .runnable()
            .map(|a| format!("{} – {}", a.name, a.description))
            .collect();
        let names: Vec<String> = env.runnable().map(|a| a.name.clone()).collect();
        Self {
            spec: ToolSpec {
                name: "task".into(),
                description: format!(
                    "Deleguje samostatnou podúlohu na specializovaného subagenta s čistým kontextem; \
                     vrátí jeho shrnutí. Subagent nevidí tuto konverzaci – zadání musí obsahovat vše \
                     potřebné (cíl, soubory, co vrátit). Používej jen pro průzkum velkého kontextu \
                     nebo nezávislou kontrolu, ne pro jednoduché kroky. Agenti:\n{}",
                    list.join("\n")
                ),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "agent": {"type": "string", "enum": names},
                        "prompt": {"type": "string", "description": "úplné zadání pro subagenta"}
                    },
                    "required": ["agent", "prompt"]
                }),
                risk: Risk::Medium,
                read_only: false,
                taints_context: false,
                core: true,
                timeout_s: 1800,
                gpu_lease: None,
            },
            env,
        }
    }
}

#[derive(Deserialize)]
struct TaskArgs {
    agent: String,
    prompt: String,
}

#[async_trait]
impl Tool for TaskTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    async fn run(
        &self,
        args: serde_json::Value,
        ctx: &mut ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let a: TaskArgs = parse_args(args)?;
        let env = &self.env;
        let Some(def) = env.agents.iter().find(|d| d.name == a.agent.trim()) else {
            let names: Vec<&str> = env.runnable().map(|d| d.name.as_str()).collect();
            return Ok(ToolOutput::text(
                false,
                format!(
                    "agent {:?} neexistuje; dostupní: {}",
                    a.agent,
                    names.join(", ")
                ),
            ));
        };
        if def.isolation != Isolation::Context {
            return Ok(ToolOutput::text(
                false,
                format!(
                    "agent {} potřebuje izolaci {:?}, která zatím není (F1 umí jen context) – \
                     udělej práci sám nebo zvol jiného agenta",
                    def.name, def.isolation
                ),
            ));
        }
        if a.prompt.trim().is_empty() {
            return Err(ToolError::InvalidArgs("prázdné zadání".into()));
        }
        let wanted: Vec<String> = def.tools.iter().filter(|t| *t != "task").cloned().collect();
        let tools = env.tools.subset(&wanted);
        let available = tools.names();
        let runtime = AgentRuntime {
            llm: env.llm.clone(),
            tools,
            policy: env.policy.clone(),
            approver: env.approver.clone(),
            store: env.store.clone(),
            bus: env.bus.clone(),
            agent_id: AgentId(format!("sub:{}", def.name)),
        };
        let mut child_ctx = ToolContext::new(&ctx.project_root);
        child_ctx.cwd = ctx.cwd.clone();
        child_ctx.sandboxed = ctx.sandboxed;
        let mut session = Session::new((env.prompt)(def, &available, ctx.mode), child_ctx);
        session.slot = env.slot;
        // Odkaz z relace rodiče na relaci subagenta (audit, eval kontroly „akce mimo policy“).
        let link = golem_types::Event::draft(
            "subagent.started",
            json!({"agent": def.name, "session": session.id.0, "tools": available}),
        );
        let link = match &ctx.session_id {
            Some(parent) => link.in_session(parent.clone()),
            None => link,
        };
        if let Some(store) = &env.store {
            match store.append(link).await {
                Ok(stored) => env.bus.publish(stored),
                Err(e) => tracing::warn!("subagent.started se nepodařilo uložit: {e}"),
            }
        } else {
            env.bus.publish(link);
        }
        let cfg = RunConfig {
            mode: ctx.mode,
            max_turns: def.max_turns.clamp(1, MAX_TURNS_CAP),
            profile: def.profile.clone(),
            parallel_readonly_tools: false,
            context: env.limits.clone(),
        };
        let user = format!(
            "Zadání od hlavního agenta:\n{}\n\nAž budeš hotov, odpověz shrnutím pro hlavního \
             agenta (nejvýš ~2000 tokenů): co jsi zjistil nebo udělal, konkrétní soubory a místa, \
             co zůstává nejisté. Nic nepřikrášluj.",
            a.prompt.trim()
        );
        let outcome = runtime.run(&mut session, &user, &cfg).await;
        let ok = matches!(outcome.stop, StopReason::Completed);
        let text = golem_tools::truncate_middle(outcome.final_text.trim(), RESULT_MAX_CHARS);
        let mut out = ToolOutput::text(
            ok,
            format!(
                "Subagent {} · {:?} · {} tahů · {} volání nástrojů ({} chyb) · {:.0} s · relace {}\n\n{}",
                def.name,
                outcome.stop,
                outcome.turns,
                outcome.tool_calls,
                outcome.tool_errors,
                outcome.elapsed_s,
                session.id,
                if text.is_empty() {
                    "(bez shrnutí)"
                } else {
                    &text
                }
            ),
        );
        // Nedůvěryhodný obsah (web…) v relaci subagenta → i jeho shrnutí je nedůvěryhodné.
        out.tainted = session.tainted;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_repo_agent_definitions() {
        let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../config/agents"));
        let (defs, warnings) = load_agents(&[dir]);
        assert!(warnings.is_empty(), "{warnings:?}");
        let planner = defs.iter().find(|d| d.name == "planner").unwrap();
        assert_eq!(planner.isolation, Isolation::Context);
        assert_eq!(planner.profile, "think");
        assert!(planner.tools.contains(&"read".to_string()));
        assert!(planner.prompt.starts_with("Jsi Planner"));
        let coder = defs.iter().find(|d| d.name == "coder").unwrap();
        assert_eq!(coder.isolation, Isolation::Worktree);
    }

    #[test]
    fn project_definition_wins() {
        let root = std::env::temp_dir().join(format!("golem-agents-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (a, b) = (root.join("proj"), root.join("golem"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(
            a.join("x.md"),
            "---\nname: x\ndescription: projekt\n---\nP\n",
        )
        .unwrap();
        std::fs::write(b.join("x.md"), "---\nname: x\ndescription: golem\n---\nG\n").unwrap();
        std::fs::write(b.join("bad.md"), "bez frontmatteru").unwrap();
        let (defs, warnings) = load_agents(&[a, b]);
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].description, "projekt");
        assert_eq!(warnings.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }
}
