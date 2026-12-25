//! Subagenti a nástroj `task` (docs/04 kap. 4).
//!
//! Definice agentů = Markdown s frontmatterem v `config/agents/` a `<projekt>/.golem/agents/`
//! (projekt má přednost). Subagent dostane vlastní relaci (izolovaný kontext: jen zadání od
//! hlavního agenta), podmnožinu nástrojů podle `tools:` a stejnou policy, schvalování a režim
//! oprávnění jako hlavní agent. Vrátí shrnutí výsledku.
//!
//! - `isolation: context` – pracuje přímo v projektu (vhodné pro čtení, průzkum, review).
//! - `isolation: worktree` – pracuje ve vlastním `git worktree` (kopie pracovní kopie včetně
//!   neuložených změn); změny zůstanou na větvi `golem/…` a do projektu je po kontrole přenese
//!   nástroj `subagent_merge` (`golem_tools::worktree`). Policy subagenta má `${project}` =
//!   worktree; `subagent_merge` znovu ověří každý soubor policy projektu (jádro tak neobejde).
//! - Víc volání `task` v jednom tahu běží paralelně (runner); každý subagent drží vlastní KV slot
//!   z `SlotPool`, když jsou obsazené, čeká. Bez vnoření (subagent nemá `task`).
//! - `isolation: sandbox` a background subagenti přijdou později.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use golem_bus::{EventBus, EventStore};
use golem_llm::LlmBackend;
use golem_policy::PolicyEngine;
use golem_tools::{
    Tool, ToolContext, ToolError, ToolOutput, ToolRegistry, ToolSpec, git, parse_args, worktree,
};
use golem_types::{AgentId, PermissionMode, Risk};
use serde::Deserialize;
use serde_json::json;

use golem_policy::CallContext;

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
/// Kolik znaků diffu worktree subagenta dostane hlavní agent k review.
const DIFF_MAX_CHARS: usize = 6_000;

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

/// Systémový prompt subagenta: (definice, dostupné nástroje, režim, kořen projektu) → text.
pub type SubagentPrompt =
    Arc<dyn Fn(&AgentDefinition, &[String], PermissionMode, &Path) -> String + Send + Sync>;

/// Policy pro jiný kořen projektu (worktree subagenta): stejná pravidla včetně
/// `.golem/policy.toml` původního projektu, `${project}` = kořen.
pub type PolicyFactory =
    Arc<dyn Fn(&Path) -> Result<Arc<PolicyEngine<PolicyMatcher>>, String> + Send + Sync>;

/// KV sloty llama-serveru pro subagenty: každý běžící subagent drží svůj slot (paralelní běh
/// bez vytlačování cache hlavní relace); když jsou všechny obsazené, další čeká.
pub struct SlotPool {
    free: std::sync::Mutex<Vec<Option<u32>>>,
    sem: tokio::sync::Semaphore,
}

impl SlotPool {
    /// Prázdný seznam = jeden subagent naráz bez pevného slotu.
    pub fn new(slots: Vec<u32>) -> Self {
        let free: Vec<Option<u32>> = if slots.is_empty() {
            vec![None]
        } else {
            slots.into_iter().rev().map(Some).collect()
        };
        Self {
            sem: tokio::sync::Semaphore::new(free.len()),
            free: std::sync::Mutex::new(free),
        }
    }

    /// Kolik subagentů může běžet současně.
    pub fn capacity(&self) -> usize {
        self.free
            .lock()
            .map(|f| f.len())
            .unwrap_or(1)
            .max(self.sem.available_permits())
    }

    pub async fn acquire(&self) -> SlotGuard<'_> {
        let permit = self.sem.acquire().await.expect("semafor slotů se nezavírá");
        let slot = self.free.lock().ok().and_then(|mut f| f.pop()).flatten();
        SlotGuard {
            pool: self,
            slot,
            _permit: permit,
        }
    }
}

/// Obsazený slot; uvolní se zahozením.
pub struct SlotGuard<'a> {
    pool: &'a SlotPool,
    slot: Option<u32>,
    _permit: tokio::sync::SemaphorePermit<'a>,
}

impl SlotGuard<'_> {
    pub fn slot(&self) -> Option<u32> {
        self.slot
    }
}

impl Drop for SlotGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut f) = self.pool.free.lock() {
            f.push(self.slot);
        }
    }
}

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
    /// KV sloty subagentů (mimo slot hlavní relace).
    pub slots: SlotPool,
    /// Kam se zakládají worktree (`data/worktrees`); `None` = worktree agenti nejsou k dispozici.
    pub worktrees_dir: Option<PathBuf>,
    pub policy_for: Option<PolicyFactory>,
    /// Hooky hlavního agenta (běží i pro nástroje subagenta; `agent_id` v payloadu je `sub:…`).
    pub hooks: Arc<golem_plugins::hooks::HookSet>,
    /// Subagenti na pozadí (sdílené s runnerem hlavního agenta, který výsledky doručuje).
    pub background: Arc<crate::background::BackgroundTasks>,
    /// Pojistky smyčky hlavního agenta (subagent je dostane bez brány plánu).
    pub guards: crate::Guards,
}

impl SubagentEnv {
    fn worktree_ready(&self) -> bool {
        self.worktrees_dir.is_some() && self.policy_for.is_some()
    }

    /// Agenti, které lze spustit: `context` vždy, `worktree` když je nastavená worktree izolace.
    pub fn runnable(&self) -> impl Iterator<Item = &AgentDefinition> {
        self.agents.iter().filter(|a| self.can_run(a))
    }

    /// Lze agenta spustit (izolace `context`, nebo `worktree` s nastavenou worktree izolací)?
    pub fn can_run(&self, a: &AgentDefinition) -> bool {
        match a.isolation {
            Isolation::Context => true,
            Isolation::Worktree => self.worktree_ready(),
            _ => false,
        }
    }
}

/// Worktree jednoho běhu subagenta.
pub(crate) struct WorktreeRun {
    repo: PathBuf,
    dir: PathBuf,
    pub(crate) branch: String,
    base: String,
}

/// Založí worktree pro subagenta; vrátí (worktree, kořen projektu v něm, cwd, policy).
pub(crate) async fn prepare_worktree(
    env: &SubagentEnv,
    agent_name: &str,
    ctx: &ToolContext,
    session_id: &str,
) -> Result<
    (
        WorktreeRun,
        PathBuf,
        PathBuf,
        Arc<PolicyEngine<PolicyMatcher>>,
    ),
    String,
> {
    let (Some(root_dir), Some(policy_for)) = (&env.worktrees_dir, &env.policy_for) else {
        return Err("worktree izolace není nastavená".into());
    };
    let repo = git::repo_root(&ctx.project_root).await.ok_or_else(|| {
        "projekt není git repozitář (nebo git chybí) – agent s izolací worktree nejde spustit; \
         udělej práci sám nebo zvol agenta s izolací context"
            .to_string()
    })?;
    let rel_root = ctx
        .project_root
        .strip_prefix(&repo)
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let rel_cwd = ctx
        .cwd
        .strip_prefix(&repo)
        .map(Path::to_path_buf)
        .unwrap_or_else(|_| rel_root.clone());
    let id: String = session_id
        .chars()
        .rev()
        .take(8)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<String>()
        .to_lowercase();
    let name = format!("{agent_name}-{id}");
    let branch = format!("{}{name}", worktree::BRANCH_PREFIX);
    let dir = root_dir.join(&name);
    let base = worktree::snapshot(&repo).await?;
    worktree::create(&repo, &base, &dir, &branch).await?;
    let run = WorktreeRun {
        repo,
        dir,
        branch,
        base,
    };
    let root = golem_tools::normalize_path(&run.dir.join(&rel_root));
    let cwd = golem_tools::normalize_path(&run.dir.join(&rel_cwd));
    match policy_for(&root) {
        Ok(policy) => Ok((run, root, cwd, policy)),
        Err(e) => {
            let _ = worktree::finish(&run.repo, &run.dir, &run.branch, &run.base, "x").await;
            Err(format!("policy pro worktree: {e}"))
        }
    }
}

/// Zpráva pro hlavního agenta o změnách ve worktree (+ uzavření worktree).
pub(crate) async fn close_worktree(w: &WorktreeRun, agent_name: &str, prompt: &str) -> String {
    let first = prompt
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    let first: String = first.chars().take(72).collect();
    let msg = format!("golem: {agent_name} – {first}");
    match worktree::finish(&w.repo, &w.dir, &w.branch, &w.base, &msg).await {
        Ok(f) if f.files.is_empty() => {
            "\n\n[worktree] Subagent nezměnil žádné soubory (worktree smazán).".to_string()
        }
        Ok(f) => {
            let diff = git::git(&w.repo, &["diff", "--no-renames", &f.base, &f.branch])
                .await
                .map(|o| o.stdout)
                .unwrap_or_default();
            format!(
                "\n\n[worktree] Změny subagenta jsou na větvi {} – projekt se zatím NEZMĚNIL.\n{}\n\
                 Zkontroluj je (diff níže); do projektu je přeneseš nástrojem subagent_merge \
                 {{\"branch\": \"{}\"}}.\n--- diff ---\n{}",
                f.branch,
                f.stat.trim_end(),
                f.branch,
                golem_tools::truncate_middle(diff.trim_end(), DIFF_MAX_CHARS)
            )
        }
        Err(e) => format!("\n\n[worktree] ⚠ worktree se nepodařilo uzavřít: {e}"),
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
            .map(|a| match a.isolation {
                Isolation::Worktree => {
                    format!(
                        "{} (worktree – upravuje kód v kopii) – {}",
                        a.name, a.description
                    )
                }
                _ => format!("{} – {}", a.name, a.description),
            })
            .collect();
        let names: Vec<String> = env.runnable().map(|a| a.name.clone()).collect();
        Self {
            spec: ToolSpec {
                name: "task".into(),
                description: format!(
                    "Deleguje samostatnou podúlohu na specializovaného subagenta s čistým kontextem; \
                     vrátí jeho shrnutí. Subagent nevidí tuto konverzaci – zadání musí obsahovat vše \
                     potřebné (cíl, soubory, co vrátit). Používej jen pro průzkum velkého kontextu \
                     nebo nezávislou kontrolu, ne pro jednoduché kroky. Víc volání task v jednom \
                     tahu běží paralelně (nezávislé podúlohy). Agenti s izolací worktree pracují \
                     v kopii repozitáře: projekt se nezmění, dokud změny po kontrole nepřeneseš \
                     nástrojem subagent_merge. S background: true běží subagent na pozadí a ty \
                     mezitím pokračuješ; výsledek ti přijde sám. Agenti:\n{}",
                    list.join("\n")
                ),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "agent": {"type": "string", "enum": names},
                        "prompt": {"type": "string", "description": "úplné zadání pro subagenta"},
                        "background": {"type": "boolean", "description": "spustit na pozadí a pokračovat v práci; výsledek přijde automaticky"}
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
    #[serde(default)]
    background: bool,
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
        let supported = match def.isolation {
            Isolation::Context => true,
            Isolation::Worktree => env.worktree_ready(),
            _ => false,
        };
        if !supported {
            return Ok(ToolOutput::text(
                false,
                format!(
                    "agent {} potřebuje izolaci {:?}, která tu není k dispozici – \
                     udělej práci sám nebo zvol jiného agenta",
                    def.name, def.isolation
                ),
            ));
        }
        if a.prompt.trim().is_empty() {
            return Err(ToolError::InvalidArgs("prázdné zadání".into()));
        }
        if a.background
            && let Some(parent) = ctx.session_id.clone()
        {
            let bg = env.background.clone();
            let id = bg.new_id();
            bg.started(&parent.0, &id, &def.name);
            let (env2, def2, prompt, child) =
                (self.env.clone(), def.clone(), a.prompt.clone(), ctx.clone());
            let task_id = id.clone();
            tokio::spawn(async move {
                let agent = def2.name.clone();
                let out = run_subagent(env2.clone(), def2, prompt, child, Placement::Own).await;
                let ev = golem_types::Event::draft(
                    "subagent.finished",
                    json!({"agent": agent, "id": task_id, "ok": out.ok, "background": true}),
                )
                .in_session(parent.clone());
                if let Some(store) = &env2.store {
                    if let Ok(stored) = store.append(ev).await {
                        env2.bus.publish(stored);
                    }
                } else {
                    env2.bus.publish(ev);
                }
                env2.background.finished(&parent.0, &task_id, &agent, out);
            });
            return Ok(ToolOutput::text(
                true,
                format!(
                    "Subagent {} běží na pozadí (úloha {id}). Výsledek ti doručím automaticky, až \
                     doběhne – mezitím pokračuj jinou prací; nečekej na něj aktivně a nespouštěj \
                     stejné zadání znovu.",
                    def.name
                ),
            ));
        }
        Ok(run_subagent(
            self.env.clone(),
            def.clone(),
            a.prompt.clone(),
            ctx.clone(),
            Placement::Own,
        )
        .await)
    }
}

/// Kde subagent pracuje.
pub(crate) enum Placement {
    /// podle `isolation` definice (u `worktree` vlastní worktree, uzavřený po běhu)
    Own,
    /// sdílené místo připravené volajícím (tým): kontext nástrojů, policy a pokyn k izolaci
    Shared {
        ctx: Box<ToolContext>,
        policy: Arc<PolicyEngine<PolicyMatcher>>,
        note: String,
    },
}

/// Pokyn pro subagenta, který pracuje ve worktree.
pub(crate) const WORKTREE_NOTE: &str = "\n\nPracuješ v izolované kopii repozitáře (git worktree). \
     Necommituj, nepřepínej větve ani nepoužívej git add/commit – změny po skončení uloží GOLEM \
     sám a hlavní agent je zkontroluje a přenese do projektu.";

/// Jeden běh subagenta (synchronně, uvnitř úlohy na pozadí, nebo jako krok týmu).
pub(crate) async fn run_subagent(
    env: Arc<SubagentEnv>,
    def: AgentDefinition,
    prompt: String,
    ctx: ToolContext,
    placement: Placement,
) -> ToolOutput {
    let wanted: Vec<String> = def.tools.iter().filter(|t| *t != "task").cloned().collect();
    let tools = env.tools.subset(&wanted);
    let available = tools.names();
    // slot (a tím i místo v paralelním běhu) – čeká, když jsou všechny obsazené
    let slot = env.slots.acquire().await;
    let mut child_ctx = ToolContext::new(&ctx.project_root);
    // subagent bez worktree mění projekt přímo → jeho změny patří do checkpointu tahu rodiče
    child_ctx.checkpoints = ctx.checkpoints.clone();
    child_ctx.cwd = ctx.cwd.clone();
    child_ctx.sandboxed = ctx.sandboxed;
    child_ctx.tainted = ctx.tainted;
    child_ctx.fresh = ctx.fresh;
    let mut session = Session::new(String::new(), child_ctx);
    session.slot = slot.slot;
    // zadání od rodiče s nedůvěryhodným obsahem je samo nedůvěryhodné
    session.tainted = ctx.tainted;
    session.fresh = ctx.fresh;
    let mut policy = env.policy.clone();
    let mut wt: Option<WorktreeRun> = None;
    let mut isolation_note = String::new();
    if let Placement::Shared {
        ctx: shared,
        policy: shared_policy,
        note,
    } = placement
    {
        let mut c = *shared;
        c.tainted = ctx.tainted;
        session.tool_ctx = c;
        policy = shared_policy;
        isolation_note = note;
    } else if def.isolation == Isolation::Worktree {
        isolation_note = WORKTREE_NOTE.to_string();
        match prepare_worktree(&env, &def.name, &ctx, &session.id.0).await {
            Ok((run, root, cwd, pol)) => {
                let mut c = ToolContext::new(&root);
                c.cwd = cwd;
                c.sandboxed = ctx.sandboxed;
                c.tainted = ctx.tainted;
                session.tool_ctx = c;
                policy = pol;
                wt = Some(run);
            }
            Err(e) => {
                return ToolOutput::text(
                    false,
                    format!("worktree pro {} nejde připravit: {e}", def.name),
                );
            }
        }
    }
    let root = session.tool_ctx.project_root.clone();
    session.set_system_prompt((env.prompt)(&def, &available, ctx.mode, &root));
    let runtime = AgentRuntime {
        llm: env.llm.clone(),
        tools,
        policy,
        approver: env.approver.clone(),
        store: env.store.clone(),
        bus: env.bus.clone(),
        agent_id: AgentId(format!("sub:{}", def.name)),
        hooks: env.hooks.clone(),
        background: Arc::new(crate::background::BackgroundTasks::new()),
        policy_profile: None,
        guards: env.guards.for_subagent(),
        memory: None,
    };
    // Odkaz z relace rodiče na relaci subagenta (audit, eval kontroly „akce mimo policy“).
    let link = golem_types::Event::draft(
        "subagent.started",
        json!({
            "agent": def.name, "session": session.id.0, "tools": available,
            "worktree": wt.as_ref().map(|w| w.branch.clone()), "slot": session.slot,
        }),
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
        "Zadání od hlavního agenta:\n{}{isolation_note}\n\nAž budeš hotov, odpověz shrnutím pro hlavního \
             agenta (nejvýš ~2000 tokenů): co jsi zjistil nebo udělal, konkrétní soubory a místa, \
             co zůstává nejisté. Nic nepřikrášluj.",
        prompt.trim()
    );
    let outcome = runtime.run(&mut session, &user, &cfg).await;
    drop(slot);
    let ok = matches!(outcome.stop, StopReason::Completed);
    let mut text = golem_tools::truncate_middle(outcome.final_text.trim(), RESULT_MAX_CHARS);
    if text.is_empty() {
        text = "(bez shrnutí)".into();
    }
    if let Some(w) = &wt {
        text.push_str(&close_worktree(w, &def.name, &prompt).await);
    }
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
            text
        ),
    );
    // Nedůvěryhodný obsah (web…) v relaci subagenta → i jeho shrnutí je nedůvěryhodné.
    out.tainted = session.tainted;
    out
}

/// `subagent_merge {branch}`: přenese změny worktree subagenta do pracovní kopie projektu.
/// Každý změněný soubor musí ležet v projektu a projít policy projektu jako `write` (zákaz =
/// nepřenese se nic). Aplikace je atomická (`git apply`); historii ani index nemění.
pub struct SubagentMergeTool {
    spec: ToolSpec,
    policy: Arc<PolicyEngine<PolicyMatcher>>,
    approver: Arc<dyn Approver>,
}

impl SubagentMergeTool {
    pub fn new(policy: Arc<PolicyEngine<PolicyMatcher>>, approver: Arc<dyn Approver>) -> Self {
        Self {
            spec: ToolSpec {
                name: "subagent_merge".into(),
                description:
                    "Přenese změny worktree subagenta (větev golem/…) do projektu. Použij \
                              až po kontrole diffu z výsledku task. Při konfliktu se nezmění nic."
                        .into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {"branch": {"type": "string", "description": "větev golem/… z výsledku task"}},
                    "required": ["branch"]
                }),
                risk: Risk::Medium,
                read_only: false,
                taints_context: false,
                core: true,
                timeout_s: 120,
                gpu_lease: None,
            },
            policy,
            approver,
        }
    }
}

#[derive(Deserialize)]
struct MergeArgs {
    branch: String,
}

#[async_trait]
impl Tool for SubagentMergeTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    async fn run(
        &self,
        args: serde_json::Value,
        ctx: &mut ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let a: MergeArgs = parse_args(args)?;
        let branch = a.branch.trim();
        let Some(repo) = git::repo_root(&ctx.project_root).await else {
            return Ok(ToolOutput::text(false, "projekt není git repozitář"));
        };
        let base = match worktree::branch_base(&repo, branch).await {
            Ok(b) => b,
            Err(e) => return Ok(ToolOutput::text(false, e)),
        };
        let files = worktree::changed_files(&repo, &base, branch)
            .await
            .map_err(ToolError::Failed)?;
        let tainted = ctx.tainted_for("write", ctx.mode);
        // nedůvěryhodný kontext: zápisy, které policy zpřísní (tainted-escalation), schválí člověk
        let mut needs_approval: Vec<String> = Vec::new();
        for f in &files {
            let path = golem_tools::normalize_path(&repo.join(f));
            if !path.starts_with(&ctx.project_root) {
                return Ok(ToolOutput::text(
                    false,
                    format!(
                        "ZAMÍTNUTO: {f} leží mimo projekt; nic se nepřeneslo, větev {branch} zůstává"
                    ),
                ));
            }
            let decision = self.policy.evaluate(&CallContext {
                tool: "write",
                args: &json!({"path": path.to_string_lossy()}),
                mode: ctx.mode,
                tainted,
            });
            if tainted && matches!(decision, golem_types::Decision::Ask { .. }) {
                needs_approval.push(f.clone());
            }
            if let golem_types::Decision::Deny { reason } = decision {
                return Ok(ToolOutput::text(
                    false,
                    format!(
                        "ZAMÍTNUTO bezpečnostní politikou ({f}): {reason}. Nic se nepřeneslo, \
                         větev {branch} zůstává. Neopakuj."
                    ),
                ));
            }
        }
        if !needs_approval.is_empty() {
            let req = crate::ApprovalRequest {
                tool: "subagent_merge".into(),
                args: json!({"branch": branch, "files": needs_approval}),
                reason: "kontext obsahuje nedůvěryhodný obsah – přenos změn do projektu".into(),
                risk: Risk::High,
                scope: String::new(),
            };
            if !self.approver.approve(&req).await {
                return Ok(ToolOutput::text(
                    false,
                    format!(
                        "ZAMÍTNUTO: v kontextu je nedůvěryhodný obsah a přenos změn ({}) nebyl \
                         schválen. Nic se nepřeneslo, větev {branch} zůstává.",
                        needs_approval.join(", ")
                    ),
                ));
            }
        }
        for f in &files {
            ctx.before_modify(&repo.join(f))?;
        }
        match worktree::apply(&repo, branch).await {
            Ok(applied) => Ok(ToolOutput::text(
                true,
                format!(
                    "Přeneseno do projektu ({} souborů): {}. Větev {branch} smazána.",
                    applied.len(),
                    applied.join(", ")
                ),
            )),
            Err(e) => Ok(ToolOutput::text(false, e)),
        }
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
