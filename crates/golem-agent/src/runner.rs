//! Agentní smyčka v1 (docs/04 kap. 1).
//!
//! ```text
//! tah: model.stream(historie, nástroje, profil) → text/uvažování do UI (bus)
//!      tool calls → [neznámý nástroj?] → [režim plan?] → Policy (allow/ask/deny)
//!                 → Approver (ask) → Tool.run → výsledek do historie → LoopGuard (guards.rs)
//!      bez tool calls → hotovo (při finish_reason=length záchrana: „pokračuj / write append“)
//! ```
//!
//! Každý krok jde jako event: trvalé (`message.user`, `tool.call.*`, `model.usage`, …) do event
//! storu i na bus, delty (`message.assistant.delta`, `message.reasoning.delta`) jen na bus.

use std::sync::Arc;
use std::time::Instant;

use crate::background::BackgroundTasks;
use async_trait::async_trait;
use futures::StreamExt;
use golem_bus::{EventBus, EventStore};
use golem_llm::{ChatRequest, Delta, LlmBackend, LlmError, Usage};
use golem_plugins::HookEvent;
use golem_plugins::HookOutcome;
use golem_plugins::hooks::{HookRun, HookSet};
use golem_policy::{CallContext, PolicyEngine, PolicyMatcher};
use golem_tools::{Tool, ToolContext, ToolError, ToolOutput, ToolRegistry, truncate_middle};
use golem_types::{
    AgentId, ContentPart, Decision, Event, Message, PermissionMode, ProfileName, Risk, Role,
    SessionId, ToolCall,
};
use serde_json::{Value, json};

use crate::guards::{self, Guards, LoopGuard, LoopVerdict, Stall};
use crate::{RunConfig, StopReason};

/// Kolik znaků výstupu nástroje jde do kontextu (rozpočet `tool_result_inline_max_tokens`).
/// Musí se do něj vejít celá stránka (20 000 znaků) z webu i z MCP serveru s hlavičkou: ze stránky se
/// čte dál přes `offset`, takže vynechaný střed by už model nikdy neviděl.
pub const TOOL_RESULT_MAX_CHARS: usize = 24_000;

/// Žádost o schválení akce (policy rozhodla `ask`).
#[derive(Debug, Clone)]
pub struct ApprovalRequest {
    pub tool: String,
    pub args: Value,
    /// Proč se agent ptá; u nástrojů s [`golem_tools::Tool::explain`] co přesně udělá.
    pub reason: String,
    pub risk: Risk,
    /// Zúžení souhlasu „v této relaci“ (např. na jednu aplikaci); prázdné = celý nástroj.
    pub scope: String,
}

#[async_trait]
pub trait Approver: Send + Sync {
    async fn approve(&self, req: &ApprovalRequest) -> bool;
    /// Lze se vůbec zeptat? (Neinteraktivní běh: model se dozví, že schválení teď nedostane.)
    fn interactive(&self) -> bool {
        true
    }
}

/// Neinteraktivní běh (eval, skripty): kdo se nemůže zeptat, zamítá.
pub struct DenyAll;

#[async_trait]
impl Approver for DenyAll {
    async fn approve(&self, _req: &ApprovalRequest) -> bool {
        false
    }
    fn interactive(&self) -> bool {
        false
    }
}

/// Stav jedné relace.
pub struct Session {
    pub id: SessionId,
    pub messages: Vec<Message>,
    pub tool_ctx: ToolContext,
    /// V kontextu je nedůvěryhodný obsah (web, e-mail…) → policy zpřísní rizikové akce.
    pub tainted: bool,
    /// KV slot llama-serveru přidělený relaci.
    pub slot: Option<u32>,
    /// Velikost kontextu po posledním tahu (prompt + výstup, ze serveru); 0 = neznámá.
    pub context_tokens: u32,
    /// Počet zpráv, ke kterému se `context_tokens` vztahuje (novější se odhadují).
    pub counted_len: usize,
    /// Kolikrát se historie komprimovala.
    pub compactions: u32,
    /// Checkpointy tahů (stav souborů a délka konverzace před tahem) pro rewind.
    pub checkpoints: Vec<golem_tools::checkpoint::TurnCheckpoint>,
    /// Persona relace (`config/personas/<id>.toml`); `None` = výchozí.
    pub persona: Option<String>,
    /// Kolikrát brána plánu vrátila zápis kódu (nikdy neblokuje natrvalo, viz `guards::plan_gate`).
    pub plan_gate_blocks: u32,
    /// Obrázky k příští zprávě uživatele.
    pub attachments: Vec<ContentPart>,
    /// Pravopis: co chce uživatel a o čem už model ví.
    spelling: crate::spelling::Told,
    /// Obrázky z právě hotových nástrojů (id volání, obrázek); přidají se k jejich výsledku.
    tool_images: Vec<(String, ContentPart)>,
}

/// Text zprávy uživatele bez bloků, které přidává runtime: `<prostředí>`, poznámky `[runtime]`
/// (u hlasu i `<hlas>`, u cizího jazyka `<jazyk>`) na začátku, `<skill>`, `<vzpomínky>`, `<hlas>`, `<obrázky>` a poznámka o chybějícím skillu na konci.
pub fn user_prompt_text(text: &str) -> String {
    let mut blocks: Vec<&str> = text.split("\n\n").collect();
    while let Some(b) = blocks.first() {
        if ["<prostředí>", "[runtime]", "<hlas>", "<jazyk>"].iter().any(|t| b.starts_with(t)) {
            blocks.remove(0);
        } else {
            break;
        }
    }
    // skilly a vzpomínky: od prvního bloku `<skill name=` / `<vzpomínky>` dál
    if let Some(i) = blocks.iter().position(|b| {
        ["<skill name=", "<vzpomínky>", "<hlas>", "<obrázky>"]
            .iter()
            .any(|t| b.starts_with(t))
    }) {
        blocks.truncate(i);
    }
    if blocks.last().is_some_and(|b| b.starts_with("(Skill @")) {
        blocks.pop();
    }
    blocks.join("\n\n").trim().to_string()
}

#[cfg(test)]
#[test]
fn stricter_decision() {
    let ask = || Decision::Ask {
        reason: "a".into(),
        risk: golem_types::Risk::Low,
    };
    let deny = || Decision::Deny { reason: "d".into() };
    assert_eq!(stricter(Decision::Allow, None), Decision::Allow);
    assert_eq!(stricter(Decision::Allow, Some(deny())), deny());
    assert_eq!(stricter(ask(), Some(Decision::Allow)), ask());
    assert_eq!(stricter(deny(), Some(ask())), deny());
    assert_eq!(stricter(Decision::Allow, Some(ask())), ask());
}

/// Přísnější ze dvou rozhodnutí policy (deny > ask > allow); při shodě vyhrává první.
pub fn stricter(a: Decision, b: Option<Decision>) -> Decision {
    let rank = |d: &Decision| match d {
        Decision::Allow => 0,
        Decision::Ask { .. } => 1,
        Decision::Deny { .. } => 2,
    };
    match b {
        Some(b) if rank(&b) > rank(&a) => b,
        _ => a,
    }
}

/// Rozhodnutí bez výslovného pravidla „ptát se“ nebo „zakázat“: jen tady smí platit trvalý souhlas
/// z nastavení. Důvod „výchozí pravidlo“ píše golem-policy, když se žádné pravidlo neshoduje.
fn no_ask_rule(d: &Decision) -> bool {
    match d {
        Decision::Allow => true,
        Decision::Ask { reason, .. } => reason == "výchozí pravidlo",
        Decision::Deny { .. } => false,
    }
}

/// Chce uživatel něco otevřít nebo ukázat („a pak mi ji otevři“)? Zadání pro Golema („otevři soubor
/// v prohlížeči a zkontroluj konzoli“) to není.
fn asks_to_show(text: &str) -> bool {
    static RE: std::sync::LazyLock<Option<regex::Regex>> = std::sync::LazyLock::new(|| {
        let verb = "(otev[řr]i|otev[řr][íi]t|otev[řr]e[šs]|uk[aá][žz]|uk[aá]zat|uk[aá][žz]e[šs]|zobraz|pus[ťt]|spus[ťt]|open|show)";
        let me = "(mi|mně|nám|me|us)";
        regex::Regex::new(&format!(
            r"(?i)\b{verb}\b[^.!?\n]{{0,30}}\b{me}\b|\b{me}\b[^.!?\n]{{0,60}}\b{verb}\b|\b{verb} (ho|ji|to|je|it|them)\b"
        ))
        .ok()
    });
    RE.as_ref().is_some_and(|re| re.is_match(text))
}

/// Kolik checkpointů tahů relace drží (starší se zahodí; bloby zůstanou).
pub const MAX_CHECKPOINTS: usize = 100;

/// Výsledek „vrať o N tahů“.
#[derive(Debug, Clone)]
pub struct RewindReport {
    pub turns: usize,
    pub files: Vec<(std::path::PathBuf, golem_tools::checkpoint::FileRestore)>,
    /// Kolik zpráv konverzace se odebralo; `None` = konverzace se nevracela.
    pub messages_removed: Option<usize>,
    /// Proč se konverzace nevrátila (komprese, jen soubory…).
    pub chat_note: Option<String>,
}

impl Session {
    pub fn new(system_prompt: String, tool_ctx: ToolContext) -> Self {
        Self {
            id: SessionId::new(),
            messages: vec![text_message(Role::System, system_prompt)],
            tool_ctx,
            tainted: false,
            slot: Some(0),
            context_tokens: 0,
            counted_len: 0,
            compactions: 0,
            checkpoints: Vec::new(),
            persona: None,
            plan_gate_blocks: 0,
            attachments: Vec::new(),
            spelling: Default::default(),
            tool_images: Vec::new(),
        }
    }

    /// Checkpointy včetně snímků rozběhnutého (nebo přerušeného) tahu.
    pub fn checkpoints_with_pending(&self) -> Vec<golem_tools::checkpoint::TurnCheckpoint> {
        let mut cps = self.checkpoints.clone();
        if let (Some(fc), Some(last)) = (&self.tool_ctx.checkpoints, cps.last_mut()) {
            golem_tools::checkpoint::merge_snapshots(&mut last.files, fc.pending());
        }
        cps
    }

    /// Vrátí relaci o `turns` posledních tahů: soubory změněné nástroji GOLEMu (`files`)
    /// a konverzaci (`chat`). Změny přes shell se nevracejí.
    pub fn rewind(
        &mut self,
        turns: usize,
        files: bool,
        chat: bool,
    ) -> Result<RewindReport, String> {
        let blob_root = self
            .tool_ctx
            .checkpoints
            .as_ref()
            .map(|c| c.blob_root().to_path_buf())
            .ok_or("relace nesleduje checkpointy")?;
        let cps = self.checkpoints_with_pending();
        let plan = golem_tools::checkpoint::plan_rewind(&cps, turns, self.compactions)
            .ok_or_else(|| format!("relace má jen {} tahů s checkpointem", cps.len()))?;
        // rozpracované snímky už jsou v plánu
        if let Some(fc) = &self.tool_ctx.checkpoints {
            fc.begin_turn();
        }
        let mut report = RewindReport {
            turns,
            files: vec![],
            messages_removed: None,
            chat_note: None,
        };
        if files {
            report.files = golem_tools::checkpoint::restore_files(&blob_root, &plan.files);
            // Agent musí vrácené soubory znovu přečíst (pravidlo „přečti než přepíšeš“).
            for (p, _) in &report.files {
                self.tool_ctx.seen_file_hashes.remove(p);
            }
        }
        if chat {
            match plan.messages {
                Some(n) if n <= self.messages.len() => {
                    report.messages_removed = Some(self.messages.len() - n);
                    self.messages.truncate(n);
                    self.tainted = plan.tainted;
                    self.context_tokens = 0;
                    self.counted_len = 0;
                }
                _ => {
                    report.chat_note =
                        Some("konverzace se mezitím komprimovala – vrácené jsou jen soubory".into())
                }
            }
        } else {
            report.chat_note = Some("konverzace beze změny (jen soubory)".into());
        }
        self.checkpoints = cps;
        self.checkpoints.truncate(plan.keep);
        Ok(report)
    }

    /// Zadání uživatele v tahu, který je `turns` tahů od konce (1 = poslední), bez bloků
    /// přidaných runtime (prostředí, poznámky, skilly) – pro úpravu a regeneraci zprávy.
    pub fn turn_prompt(&self, turns: usize) -> Option<String> {
        let cps = self.checkpoints_with_pending();
        let cp = cps.get(cps.len().checked_sub(turns)?)?;
        if cp.compactions != self.compactions {
            return None;
        }
        let m = self.messages.get(cp.messages)?;
        if m.role != Role::User {
            return None;
        }
        let text = m.content.iter().find_map(|p| match p {
            ContentPart::Text { text } => Some(text.as_str()),
            _ => None,
        })?;
        Some(user_prompt_text(text))
    }

    /// Větev relace (docs/04 kap. 9): relace dostane nové id a vrátí se o `turns` tahů
    /// (konverzace vždy, soubory s `files`); původní relace zůstává uložená pod starým id.
    /// Vrací id rodiče a výsledek vrácení. Přes kompresi historie větvit nejde.
    pub fn branch(
        &mut self,
        turns: usize,
        files: bool,
    ) -> Result<(SessionId, RewindReport), String> {
        let cps = self.checkpoints_with_pending();
        let plan = golem_tools::checkpoint::plan_rewind(&cps, turns, self.compactions)
            .ok_or_else(|| format!("relace má jen {} tahů s checkpointem", cps.len()))?;
        if plan.messages.is_none() {
            return Err(
                "konverzace se od toho tahu komprimovala – větev z ní nejde vytvořit".into(),
            );
        }
        let report = self.rewind(turns, files, true)?;
        let parent = std::mem::replace(&mut self.id, SessionId::new());
        Ok((parent, report))
    }

    /// Nahradí systémový prompt (první zprávu relace).
    pub fn set_system_prompt(&mut self, prompt: String) {
        let msg = text_message(Role::System, prompt);
        match self.messages.first_mut() {
            Some(m) if m.role == Role::System => *m = msg,
            _ => self.messages.insert(0, msg),
        }
    }

    /// Poslední běh neskončil odpovědí (zastavený, spadlý, došly kroky)?
    fn interrupted(&self) -> bool {
        self.messages
            .last()
            .is_some_and(|m| m.role == Role::Tool || !m.tool_calls.is_empty())
    }

    /// Po přerušení běhu: volání nástrojů bez výsledku dostanou výsledek „přerušeno“
    /// (šablona modelu vyžaduje ke každému tool call odpověď). Vrací počet doplněných.
    pub fn close_dangling_tool_calls(&mut self) -> usize {
        let Some(pos) = self
            .messages
            .iter()
            .rposition(|m| m.role == Role::Assistant && !m.tool_calls.is_empty())
        else {
            return 0;
        };
        let answered: Vec<String> = self.messages[pos + 1..]
            .iter()
            .filter_map(|m| m.tool_call_id.clone())
            .collect();
        let missing: Vec<String> = self.messages[pos]
            .tool_calls
            .iter()
            .map(|c| c.id.clone())
            .filter(|id| !answered.contains(id))
            .collect();
        for id in &missing {
            self.messages.push(Message {
                role: Role::Tool,
                content: vec![ContentPart::Text {
                    text: "PŘERUŠENO uživatelem – nástroj nedoběhl nebo se nespustil.".into(),
                }],
                tool_calls: vec![],
                tool_call_id: Some(id.clone()),
                reasoning: None,
            });
        }
        missing.len()
    }

    /// Odhad aktuální velikosti kontextu: poslední změřená + nové zprávy (~3 znaky na token).
    pub fn estimated_tokens(&self) -> u32 {
        let new_chars: usize = self
            .messages
            .iter()
            .skip(self.counted_len)
            .map(|m| {
                m.content
                    .iter()
                    .map(|p| match p {
                        ContentPart::Text { text } => text.chars().count(),
                        ContentPart::Image { .. } => IMAGE_CHARS,
                        _ => 0,
                    })
                    .sum::<usize>()
                    + m.tool_calls
                        .iter()
                        .map(|c| c.arguments.to_string().len())
                        .sum::<usize>()
            })
            .sum();
        self.context_tokens + (new_chars / 3) as u32
    }
}

/// Obrázek v odhadu kontextu (~1000 tokenů) přepočtený na znaky.
pub const IMAGE_CHARS: usize = 3000;

pub fn text_message(role: Role, text: impl Into<String>) -> Message {
    Message {
        role,
        content: vec![ContentPart::Text { text: text.into() }],
        tool_calls: vec![],
        tool_call_id: None,
        reasoning: None,
    }
}

/// Souhrn běhu (headless výstup, eval metriky).
#[derive(Debug, Clone)]
pub struct RunOutcome {
    pub stop: StopReason,
    pub turns: u32,
    pub final_text: String,
    pub usage: Usage,
    pub tool_calls: u32,
    pub tool_errors: u32,
    pub invalid_tool_calls: u32,
    pub elapsed_s: f32,
}

pub struct AgentRuntime {
    pub llm: Arc<dyn LlmBackend>,
    pub tools: ToolRegistry,
    pub policy: Arc<PolicyEngine<PolicyMatcher>>,
    pub approver: Arc<dyn Approver>,
    pub store: Option<Arc<dyn EventStore>>,
    pub bus: EventBus,
    pub agent_id: AgentId,
    /// Potvrzené hooky (docs/04 kap. 5); prázdná sada = bez hooků.
    pub hooks: Arc<HookSet>,
    /// Subagenti na pozadí (sdílené s nástrojem `task`); runner doručuje jejich výsledky.
    pub background: Arc<BackgroundTasks>,
    /// Policy profil persony (`config/policy/<profil>.toml`): jen zpřísňuje – rozhoduje
    /// přísnější z `policy` a profilu (docs/04 kap. 10).
    pub policy_profile: Option<Arc<PolicyEngine<PolicyMatcher>>>,
    /// Pojistky smyčky (konec tahu, smyčky, brána plánu) – `[agent.guards]`.
    pub guards: Guards,
    /// Paměť NCM (vybavení před během, zápis po něm); `None` = bez paměti (subagenti, eval).
    pub memory: Option<Arc<dyn crate::memory::MemoryHooks>>,
    /// Kontrola pravopisu; `None` = modul Pravopis není nainstalovaný nebo je vypnutý.
    pub spelling: Option<Arc<golem_tools::spell::Speller>>,
}

/// Jak dlouho nejvýš čekat na subagenty na pozadí, když chce hlavní agent skončit.
const BACKGROUND_WAIT: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// Souhrn výsledků hooků jedné události.
#[derive(Default)]
struct HookVerdict {
    deny: Option<String>,
    modify: Option<Value>,
    context: Vec<String>,
}

fn hook_verdict(runs: &[HookRun]) -> HookVerdict {
    let mut v = HookVerdict::default();
    for r in runs {
        match &r.outcome {
            HookOutcome::Allow => {}
            HookOutcome::Deny { reason } => {
                v.deny.get_or_insert_with(|| reason.clone());
            }
            HookOutcome::Modify { value } => v.modify = Some(value.clone()),
            HookOutcome::Context { text } => v.context.push(text.clone()),
        }
    }
    v
}

fn hook_note(texts: &[String]) -> String {
    texts
        .iter()
        .map(|t| format!("\n\n[hook] {}", t.trim()))
        .collect()
}

/// Levné ořezání před kompresí: výstupy nástrojů mimo posledních N zpráv a delší než M znaků.
const PRUNE_KEEP_RECENT: usize = 12;
const PRUNE_MIN_CHARS: usize = 1500;
/// Ořezání musí uvolnit aspoň tolik okna, jinak se rovnou shrne: po každé změně staré zprávy čte model
/// skoro celý chat znovu (1–2 minuty) a drobné ořezání by se za chvíli opakovalo.
const PRUNE_MIN_FREED: f32 = 0.08;

/// Kolikrát smí hook `Stop` vrátit agenta k práci v jednom běhu (pojistka proti smyčce).
const MAX_STOP_HOOK_BLOCKS: u32 = 3;

/// Výsledek jednoho tahu modelu.
#[derive(Default)]
struct ModelTurn {
    text: String,
    reasoning: String,
    calls: Vec<ToolCall>,
    invalid_calls: Vec<String>,
    usage: Usage,
    finish: String,
    /// Latence: první delta (text, uvažování nebo nástroj) a celé volání, v ms.
    first_token_ms: Option<u64>,
    elapsed_ms: u64,
}

/// Nástroj, kterým se lokální model ptá silnějšího (golem-app `advisor`).
const ADVISOR: &str = "advisor";
const ADVISOR_NOTE: &str = "[runtime] Točíš se v kruhu. Teď zavolej nástroj `advisor` (reason \
\"stuck\") a popiš, co nefunguje a co už jsi zkusil. Když poradce není k dispozici, zkus úplně jiný \
postup, nebo skonči a řekni uživateli, co ti chybí.";

const TRUNCATED_NOTE: &str = "[runtime] Tvoje odpověď byla useknuta limitem délky odpovědi. \
Pokračuj přesně tam, kde jsi skončil. Pokud jsi zapisoval soubor, dopiš zbytek nástrojem write \
s mode=\"append\" (nepiš soubor znovu od začátku).";

impl AgentRuntime {
    async fn emit(&self, session: &Session, kind: &str, payload: Value, persist: bool) {
        let ev = Event::draft(kind, payload)
            .in_session(session.id.clone())
            .by_agent(self.agent_id.clone());
        if persist && let Some(store) = &self.store {
            match store.append(ev.clone()).await {
                Ok(stored) => {
                    self.bus.publish(stored);
                    return;
                }
                Err(e) => tracing::warn!("event {kind} se nepodařilo uložit: {e}"),
            }
        }
        self.bus.publish(ev);
    }

    /// Doručí výsledky doběhlých úloh na pozadí (subagenti, příkazy shellu) do relace
    /// (jako poznámku runtime).
    async fn deliver_background(&self, session: &mut Session) -> usize {
        let done = self.background.take(&session.id.0);
        for f in &done {
            if f.output.tainted {
                session.tainted = true;
            }
            let text = if f.kind == "shell" {
                format!(
                    "[runtime] Příkaz na pozadí {} skončil: {}\n{}",
                    f.id,
                    f.label,
                    f.output.as_text()
                )
            } else {
                format!(
                    "[runtime] Subagent na pozadí {} ({}) doběhl. Jeho výsledek:\n{}",
                    f.label,
                    f.id,
                    f.output.as_text()
                )
            };
            session.messages.push(text_message(Role::User, text));
            let (kind, payload) = if f.kind == "shell" {
                (
                    "shell.background.delivered",
                    json!({"id": f.id, "command": f.label, "ok": f.output.ok}),
                )
            } else {
                (
                    "subagent.background.delivered",
                    json!({"id": f.id, "agent": f.label, "ok": f.output.ok}),
                )
            };
            self.emit(session, kind, payload, true).await;
        }
        done.len()
    }

    /// Spustí hooky události (jen když nějaké jsou) a zapíše `hook.ran` do auditu.
    async fn run_hooks(
        &self,
        session: &Session,
        event: HookEvent,
        tool: Option<&str>,
        mut payload: Value,
    ) -> HookVerdict {
        if !self.hooks.has(event, tool) {
            return HookVerdict::default();
        }
        payload["event"] = json!(format!("{event:?}"));
        payload["session_id"] = json!(session.id.0);
        payload["agent_id"] = json!(self.agent_id.0);
        payload["cwd"] = json!(session.tool_ctx.cwd);
        payload["project"] = json!(session.tool_ctx.project_root);
        payload["mode"] = json!(golem_policy::mode_name(session.tool_ctx.mode));
        payload["tainted"] = json!(session.tainted);
        let runs = self
            .hooks
            .run(event, tool, &payload, &session.tool_ctx.project_root)
            .await;
        for r in &runs {
            let outcome = match &r.outcome {
                HookOutcome::Allow => json!({"outcome": "allow"}),
                HookOutcome::Deny { reason } => json!({"outcome": "deny", "reason": reason}),
                HookOutcome::Modify { .. } => json!({"outcome": "modify"}),
                HookOutcome::Context { text } => {
                    json!({"outcome": "context", "chars": text.chars().count()})
                }
            };
            self.emit(
                session,
                "hook.ran",
                json!({
                    "event": format!("{event:?}"), "tool": tool, "command": r.command,
                    "result": outcome, "ms": r.ms, "error": r.error,
                }),
                true,
            )
            .await;
        }
        hook_verdict(&runs)
    }

    /// Jeden úkol uživatele. Po něm nástroje uklidí, co už není potřeba (třeba prohlížeč).
    pub async fn run(&self, session: &mut Session, user_text: &str, cfg: &RunConfig) -> RunOutcome {
        session.tool_ctx.edited = false;
        session.tool_ctx.asked_to_show = asks_to_show(&user_prompt_text(user_text));
        if self.spelling.is_some() {
            let mut prompts: Vec<String> = session
                .messages
                .iter()
                .filter(|m| m.role == Role::User)
                .map(|m| user_prompt_text(&m.content.iter().filter_map(|p| match p { ContentPart::Text { text } => Some(text.as_str()), _ => None }).collect::<Vec<_>>().join("\n\n")))
                .filter(|t| !t.is_empty())
                .collect();
            prompts.push(user_prompt_text(user_text));
            session.spelling.wish = crate::spelling::wish(&prompts);
        }
        let out = self.run_task(session, user_text, cfg).await;
        self.tools.task_over(&session.tool_ctx).await;
        out
    }

    /// Smyčka tahů až do odpovědi bez nástrojů nebo zastavení.
    async fn run_task(&self, session: &mut Session, user_text: &str, cfg: &RunConfig) -> RunOutcome {
        let started = Instant::now();
        let mut out = RunOutcome {
            stop: StopReason::MaxTurns,
            turns: 0,
            final_text: String::new(),
            usage: Usage::default(),
            tool_calls: 0,
            tool_errors: 0,
            invalid_tool_calls: 0,
            elapsed_s: 0.0,
        };
        session.tool_ctx.mode = cfg.mode;
        session.tool_ctx.session_id = Some(session.id.clone());
        if let Some(fc) = session.tool_ctx.checkpoints.clone() {
            // snímky přerušeného předchozího tahu patří k němu
            let leftover = fc.begin_turn();
            if let Some(last) = session.checkpoints.last_mut() {
                golem_tools::checkpoint::merge_snapshots(&mut last.files, leftover);
            }
            session
                .checkpoints
                .push(golem_tools::checkpoint::TurnCheckpoint {
                    at: std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0),
                    prompt: user_prompt_text(user_text)
                        .lines()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(80)
                        .collect(),
                    messages: session.messages.len(),
                    compactions: session.compactions,
                    tainted: session.tainted,
                    files: vec![],
                });
            if session.checkpoints.len() > MAX_CHECKPOINTS {
                let extra = session.checkpoints.len() - MAX_CHECKPOINTS;
                session.checkpoints.drain(..extra);
            }
        }
        let prompt_hooks = self
            .run_hooks(
                session,
                HookEvent::UserPromptSubmit,
                None,
                json!({"prompt": user_text}),
            )
            .await;
        let mut user_text = format!("{user_text}{}", hook_note(&prompt_hooks.context));
        // nedokončený předchozí úkol: nová zpráva má přednost a staré kroky se k ní nepočítají
        if prompt_hooks.deny.is_none()
            && let Some(note) =
                guards::leftover_note(session.interrupted(), &session.tool_ctx.todos)
        {
            user_text = format!("{note}\n\n{user_text}");
            session.tool_ctx.todos.clear();
        }
        // paměť: vzpomínky na konec zprávy (dynamický ocas – stabilní prefix a KV cache zůstanou)
        let mut recalled_ids: Vec<String> = vec![];
        let clean_prompt = user_prompt_text(&user_text);
        if prompt_hooks.deny.is_none()
            && let Some(mem) = &self.memory
        {
            let cue = crate::memory::MemoryCue {
                session_id: session.id.0.clone(),
                text: clean_prompt.clone(),
                tainted: session.tainted,
            };
            if let Some(r) = mem.recall(&cue).await
                && !r.ids.is_empty()
            {
                self.emit(
                    session,
                    "memory.retrieved",
                    json!({"ids": r.ids, "count": r.ids.len(), "candidates": r.candidates, "ms": r.ms}),
                    true,
                )
                .await;
                user_text = format!("{user_text}\n\n{}", r.block);
                recalled_ids = r.ids;
            }
        }
        let memory_start = session.messages.len() + 1;
        if let Some(reason) = &prompt_hooks.deny {
            out.stop = StopReason::Blocked(reason.clone());
            out.final_text = format!("Zprávu zablokoval hook: {reason}");
        } else {
            let mut message = text_message(Role::User, user_text.clone());
            message.content.append(&mut session.attachments);
            session.messages.push(message);
        }
        let images: Vec<&str> = match session.messages.last() {
            Some(m) if m.role == Role::User => m.content.iter().filter_map(image_blob).collect(),
            _ => vec![],
        };
        let mut said = json!({"text": user_text});
        if !images.is_empty() {
            said["images"] = json!(images);
        }
        self.emit(session, "message.user", said, true).await;
        let mut stop_blocks = 0u32;

        let mut loops = LoopGuard::default();
        let (mut stall_used, mut verify_used) = (0u32, 0u32);
        // poslední změněný soubor s kódem, po kterém ještě neproběhlo spuštění/test
        let mut unverified: Option<String> = None;
        // agent v tomto běhu pracoval (zápis, úprava, todo) → kontrolovat otevřené úkoly
        let mut worked = false;
        // ve smyčce smí jednou dostat šanci zeptat se poradce, než se zastaví
        let mut advised = self.tools.get(ADVISOR).is_none();
        let tools = self.tools.openai_schemas();
        let blocked = prompt_hooks.deny.is_some();
        'turns: while !blocked && (cfg.max_turns == 0 || out.turns < cfg.max_turns) {
            out.turns += 1;
            self.deliver_background(session).await;
            if let Some(limit) = cfg.context.ctx_size
                && session.context_tokens > 0
                && session.estimated_tokens() as f32 >= cfg.context.compact_at_ratio * limit as f32
            {
                // nejdřív levně: staré velké výstupy nástrojů → jeden řádek; shrnutí, když to uvolní málo
                let saved = golem_context::prune_tool_outputs(
                    &mut session.messages,
                    PRUNE_KEEP_RECENT,
                    PRUNE_MIN_CHARS,
                );
                if saved > 0 {
                    session.context_tokens =
                        session.context_tokens.saturating_sub((saved / 3) as u32);
                    self.emit(
                        session,
                        "session.pruned",
                        json!({"chars": saved, "tokens_after": session.estimated_tokens()}),
                        true,
                    )
                    .await;
                }
                let enough = (cfg.context.compact_at_ratio - PRUNE_MIN_FREED) * limit as f32;
                if session.estimated_tokens() as f32 > enough {
                    self.compact(session, cfg).await;
                }
            }
            let req = ChatRequest {
                messages: session.messages.clone(),
                tools: tools.clone(),
                profile: ProfileName(cfg.profile.clone()),
                slot: session.slot,
                json_schema: None,
            };
            let mut turn = match self.model_turn(session, req).await {
                Ok(t) => t,
                Err(e) => {
                    self.emit(
                        session,
                        "model.error",
                        json!({"error": e.to_string()}),
                        true,
                    )
                    .await;
                    out.stop = StopReason::Error(e.to_string());
                    break;
                }
            };
            add_usage(&mut out.usage, &turn.usage);
            // překlep / cizí jméno nástroje (`read_file`, `Bash`) → existující nástroj
            let names = self.tools.names();
            for c in &mut turn.calls {
                if let Some(fixed) = golem_tools::repair::tool_name(&c.name, &names) {
                    self.emit(
                        session,
                        "tool.call.repaired",
                        json!({"id": c.id, "name": {"from": c.name, "to": fixed}}),
                        true,
                    )
                    .await;
                    c.name = fixed;
                }
            }
            self.emit(
                session,
                "model.usage",
                json!({
                    "prompt_tokens": turn.usage.prompt_tokens,
                    "cached_tokens": turn.usage.cached_tokens,
                    "completion_tokens": turn.usage.completion_tokens,
                    "prefill_tok_s": turn.usage.prefill_tok_s,
                    "gen_tok_s": turn.usage.gen_tok_s,
                    "first_token_ms": turn.first_token_ms,
                    "elapsed_ms": turn.elapsed_ms,
                }),
                true,
            )
            .await;
            if turn.calls.is_empty()
                && turn.invalid_calls.is_empty()
                && turn.finish != "length"
                && let Some(sp) = &self.spelling
                && let found = session.spelling.check_answer(sp, &turn.text)
                && let Some((text, _)) = self.fix_spelling(session, cfg, &turn.text, found).await
            {
                // kolik znaků už zobrazeného textu nahradit
                let shown = turn.text.chars().count();
                self.emit(session, "message.assistant.corrected", json!({"replace_chars": shown, "text": text}), false)
                    .await;
                turn.text = text;
            }
            self.emit(
                session,
                "message.assistant.done",
                json!({
                    "text": turn.text,
                    "reasoning_chars": turn.reasoning.chars().count(),
                    "tool_calls": turn.calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
                    "finish": turn.finish,
                }),
                true,
            )
            .await;

            let mut content = Vec::new();
            if !turn.text.is_empty() {
                content.push(ContentPart::Text {
                    text: turn.text.clone(),
                });
            }
            session.messages.push(Message {
                role: Role::Assistant,
                content,
                tool_calls: turn.calls.clone(),
                tool_call_id: None,
                reasoning: (!turn.reasoning.is_empty()).then(|| turn.reasoning.clone()),
            });

            if turn.usage.prompt_tokens > 0 {
                session.context_tokens = turn.usage.prompt_tokens + turn.usage.completion_tokens;
                session.counted_len = session.messages.len();
            }

            let truncated = turn.finish == "length";
            if turn.calls.is_empty() && turn.invalid_calls.is_empty() {
                if truncated {
                    session
                        .messages
                        .push(text_message(Role::User, TRUNCATED_NOTE));
                    continue;
                }
                // odpověď bez nástroje, která nevypadá jako konec (slib, prázdno, jen uvažování)
                if stall_used < self.guards.stall_nudges
                    && let Some(kind) =
                        guards::stall_kind(&turn.text, &turn.reasoning, &turn.finish)
                    && !(cfg.mode == PermissionMode::Plan && kind == Stall::Announced)
                {
                    stall_used += 1;
                    self.emit(session, "agent.nudge", json!({"kind": kind.as_str()}), true)
                        .await;
                    session.messages.push(text_message(Role::User, kind.note()));
                    continue;
                }
                // subagenti na pozadí ještě běží → počkat na výsledky a pokračovat
                let pending = self.background.pending(&session.id.0);
                if !pending.is_empty() {
                    self.emit(
                        session,
                        "agent.waiting",
                        json!({"background": pending.iter().map(|(id, a)| format!("{a} ({id})")).collect::<Vec<_>>()}),
                        false,
                    )
                    .await;
                    self.background.wait(&session.id.0, BACKGROUND_WAIT).await;
                    if self.deliver_background(session).await > 0 {
                        continue;
                    }
                }
                // konec po změně kódu bez spuštění/testu nebo s otevřenými úkoly → ověřit/dokončit
                if self.guards.verify_on_stop
                    && verify_used < self.guards.verify_nudges
                    && cfg.mode != PermissionMode::Plan
                {
                    let file = unverified
                        .as_deref()
                        .filter(|_| self.tools.get("shell").is_some());
                    let todos: &[golem_tools::todo::TodoItem] =
                        if worked { &session.tool_ctx.todos } else { &[] };
                    if let Some(note) = guards::verify_note(file, todos) {
                        verify_used += 1;
                        self.emit(
                            session,
                            "agent.nudge",
                            json!({"kind": "verify", "file": file}),
                            true,
                        )
                        .await;
                        session.messages.push(text_message(Role::User, note));
                        continue;
                    }
                }
                // hook Stop může vrátit agenta k práci („ještě ne, dokonči X“)
                if stop_blocks < MAX_STOP_HOOK_BLOCKS {
                    let v = self
                        .run_hooks(
                            session,
                            HookEvent::Stop,
                            None,
                            json!({"final_text": turn.text}),
                        )
                        .await;
                    if let Some(reason) = v.deny {
                        stop_blocks += 1;
                        session.messages.push(text_message(
                            Role::User,
                            format!("[hook Stop] Ještě nekonči: {reason}"),
                        ));
                        continue;
                    }
                }
                out.final_text = turn.text;
                out.stop = StopReason::Completed;
                break;
            }

            // po sobě jdoucí volání `task` (nezávislí subagenti) běží paralelně
            let mut groups: Vec<std::ops::Range<usize>> = Vec::new();
            for (i, call) in turn.calls.iter().enumerate() {
                match groups.last_mut() {
                    Some(g) if call.name == "task" && turn.calls[g.start].name == "task" => {
                        g.end = i + 1
                    }
                    _ => groups.push(i..i + 1),
                }
            }
            for g in groups {
                let executed = if g.len() > 1 {
                    self.execute_parallel(session, &turn.calls[g.clone()], cfg)
                        .await
                } else {
                    vec![self.execute(session, &turn.calls[g.start], cfg).await]
                };
                for (call, (ok, result)) in turn.calls[g].iter().zip(executed) {
                    out.tool_calls += 1;
                    if !ok {
                        out.tool_errors += 1;
                    }
                    let read_only = self
                        .tools
                        .get(&call.name)
                        .is_some_and(|t| t.spec().read_only);
                    let mut text = loops
                        .dedup_read(call, read_only, ok, &result)
                        .unwrap_or(result);
                    let arg = |k: &str| call.arguments.get(k).and_then(|v| v.as_str());
                    if ok && matches!(call.name.as_str(), "write" | "edit") {
                        loops.progress();
                        worked = true;
                        if let Some(p) = arg("path").filter(|p| guards::is_code_path(p)) {
                            unverified = Some(p.to_string());
                        }
                    }
                    if ok && call.name == "todo" {
                        worked = true;
                    }
                    if call.name == "shell"
                        && !text.starts_with("ZAMÍTNUTO")
                        && arg("command").is_some_and(guards::is_verify_command)
                    {
                        unverified = None;
                    }
                    // stránka načtená znovu po změně je její spuštění: výpis má chyby z konzole i snímek
                    if ok
                        && call.name == "browser_open"
                        && unverified.as_deref().is_some_and(guards::is_page_part)
                        && arg("url").is_some_and(guards::is_own_address)
                    {
                        unverified = None;
                    }
                    let verdict = loops.observe(&self.guards, call, (!ok).then_some(text.as_str()));
                    if call.name == ADVISOR {
                        advised = true;
                    }
                    let mut verdict = verdict;
                    if let LoopVerdict::Stop(reason) = &verdict
                        && !advised
                    {
                        advised = true;
                        loops = LoopGuard::default();
                        verdict = LoopVerdict::Warn(format!("{reason}\n{ADVISOR_NOTE}"));
                    }
                    if let LoopVerdict::Warn(w) = &verdict {
                        self.emit(
                            session,
                            "agent.loop.warning",
                            json!({"tool": call.name}),
                            true,
                        )
                        .await;
                        text = format!("{text}\n\n{w}");
                    }
                    let mut content = vec![ContentPart::Text { text }];
                    for (_, image) in session.tool_images.extract_if(.., |(id, _)| *id == call.id) {
                        content.push(image);
                    }
                    session.messages.push(Message {
                        role: Role::Tool,
                        content,
                        tool_calls: vec![],
                        tool_call_id: Some(call.id.clone()),
                        reasoning: None,
                    });
                    if let LoopVerdict::Stop(reason) = verdict {
                        self.emit(session, "agent.stuck", json!({"reason": reason}), true)
                            .await;
                        // Stop + reflexe (docs/04 kap. 1): poslední tah bez nástrojů na shrnutí.
                        out.final_text = self.summarize_after_stop(session, cfg, &reason).await;
                        out.stop = StopReason::Stuck(reason);
                        break 'turns;
                    }
                }
            }
            for bad in &turn.invalid_calls {
                out.invalid_tool_calls += 1;
                out.tool_errors += 1;
                let note = format!(
                    "[runtime] Volání nástroje mělo nevalidní JSON argumenty, nic se neprovedlo: {}\n\
                     Zopakuj volání se správným JSON objektem podle schématu nástroje.",
                    truncate_middle(bad, 1500)
                );
                session.messages.push(text_message(Role::User, note));
            }
            if truncated {
                session
                    .messages
                    .push(text_message(Role::User, TRUNCATED_NOTE));
            }
        }

        out.elapsed_s = started.elapsed().as_secs_f32();
        if let (Some(fc), Some(last)) = (
            &session.tool_ctx.checkpoints,
            session.checkpoints.last_mut(),
        ) {
            golem_tools::checkpoint::merge_snapshots(&mut last.files, fc.end_turn());
        }
        let stop = format!("{:?}", out.stop);
        self.emit(
            session,
            "agent.finished",
            json!({
                "stop": stop,
                "turns": out.turns,
                "tool_calls": out.tool_calls,
                "tool_errors": out.tool_errors,
                "elapsed_s": out.elapsed_s,
            }),
            true,
        )
        .await;
        if let Some(mem) = &self.memory
            && !matches!(out.stop, StopReason::Blocked(_))
        {
            // po kompresi už zprávy běhu nemusí ležet od `memory_start` – pak posledních 40
            let messages = match session.messages.get(memory_start..) {
                Some(m) if memory_start <= session.messages.len() => m.to_vec(),
                _ => {
                    let n = session.messages.len();
                    session.messages[n.saturating_sub(40)..].to_vec()
                }
            };
            mem.after_run(crate::memory::RunMemoryReport {
                session_id: session.id.0.clone(),
                user_text: clean_prompt,
                messages,
                final_text: out.final_text.clone(),
                tool_errors: out.tool_errors,
                completed: matches!(out.stop, StopReason::Completed),
                worked,
                tainted: session.tainted,
                recalled: recalled_ids,
            });
        }
        out
    }

    /// Regexy shell příkazů, které policy v daném režimu povolí bez dotazu (nápověda modelu).
    fn allowed_shell_patterns(&self, mode: PermissionMode) -> Vec<String> {
        // pravidla projektu můžou povolené příkazy zúžit, nápověda by pak lhala
        if self.policy.project.is_some() {
            return vec![];
        }
        let mode_name = golem_policy::mode_name(mode);
        self.policy
            .policy
            .rules
            .iter()
            .filter(|r| {
                r.tool
                    .as_deref()
                    .is_some_and(|t| t.split('|').any(|x| x == "shell"))
            })
            .filter(|r| r.path.is_none() && !r.when_tainted)
            .filter(|r| {
                r.action == golem_policy::Action::Allow
                    || (r.action == golem_policy::Action::Ask
                        && r.modes_allow.iter().any(|m| m == mode_name))
            })
            .filter_map(|r| r.command_regex.clone())
            .collect()
    }

    /// Závěrečný tah bez nástrojů: co je hotové, co ne a proč se agent zastavil.
    async fn summarize_after_stop(
        &self,
        session: &mut Session,
        cfg: &RunConfig,
        reason: &str,
    ) -> String {
        session.messages.push(text_message(
            Role::User,
            format!(
                "[runtime] Zastavuji práci s nástroji: {reason}. Už nevolej žádný nástroj. \
                 Stručně shrň, co je hotové, co ověřené a co ne, a co má uživatel udělat dál."
            ),
        ));
        let req = ChatRequest {
            messages: session.messages.clone(),
            tools: vec![],
            profile: ProfileName(cfg.profile.clone()),
            slot: session.slot,
            json_schema: None,
        };
        match self.model_turn(session, req).await {
            Ok(turn) => {
                self.emit(
                    session,
                    "message.assistant.done",
                    json!({"text": turn.text, "reasoning_chars": turn.reasoning.chars().count(), "tool_calls": [], "finish": turn.finish}),
                    true,
                )
                .await;
                session
                    .messages
                    .push(text_message(Role::Assistant, turn.text.clone()));
                turn.text
            }
            Err(e) => format!("(shrnutí se nepodařilo: {e})"),
        }
    }

    /// Opraví překlepy v textu, který půjde ven. Model se zeptá jen na slova, která slovník nezná
    /// (krátký samostatný dotaz mimo konverzaci); při chybě spojení nebo nesrozumitelné odpovědi
    /// zůstane text, jak je. Vrací opravený text a dvojice (špatně, správně).
    async fn fix_spelling(
        &self,
        session: &mut Session,
        cfg: &RunConfig,
        text: &str,
        found: Vec<golem_tools::spell::Finding>,
    ) -> Option<(String, Vec<(String, String)>)> {
        let sp = self.spelling.as_ref()?;
        if found.is_empty() {
            return None;
        }
        let started = Instant::now();
        let req = ChatRequest {
            messages: vec![
                text_message(Role::System, crate::spelling::SYSTEM),
                text_message(Role::User, crate::spelling::ask(text, &found)),
            ],
            tools: vec![],
            profile: ProfileName(cfg.context.compact_profile.clone()),
            slot: cfg.context.summary_slot.or(session.slot),
            json_schema: None,
        };
        let words: Vec<String> = found.iter().map(|f| f.bad.clone()).collect();
        let reply = match self.model_turn_opts(session, req, false).await {
            Ok(t) => t.text,
            Err(e) => {
                tracing::warn!("oprava pravopisu se nepovedla: {e}");
                return None;
            }
        };
        let fixes = crate::spelling::answers(sp, found, &reply);
        let pairs: Vec<(String, String)> = fixes.iter().map(|(f, to)| (f.bad.clone(), to.clone())).collect();
        // cizí písmo do textu nepatří nikdy, na něj se příště zeptá znovu
        let left = |w: &&str| !golem_tools::spell::has_other_script(w) && !pairs.iter().any(|(bad, _)| bad == w);
        session.spelling.keep(words.iter().map(String::as_str).filter(left));
        self.emit(
            session,
            "spelling.checked",
            json!({
                "words": words,
                "fixes": pairs.iter().map(|(a, b)| json!({"from": a, "to": b})).collect::<Vec<_>>(),
                "ms": started.elapsed().as_millis() as u64,
            }),
            true,
        )
        .await;
        (!fixes.is_empty()).then(|| (golem_tools::spell::apply(text, &fixes), pairs))
    }

    /// Komprese historie (docs/03 kap. 5): prostřední část relace nahradí souhrn od modelu
    /// (profil bez přemýšlení, pomocný slot), celý přepis jde do souboru. Při jakékoli chybě
    /// se historie nemění – raději delší kontext než ztracená data.
    pub async fn compact(&self, session: &mut Session, cfg: &RunConfig) -> bool {
        let lim = &cfg.context;
        let Some(prompt) = &lim.compaction_prompt else {
            return false;
        };
        let Some((start, end)) = golem_context::compaction_range(&session.messages) else {
            return false;
        };
        let tokens_before = session.estimated_tokens();
        // Zadání (první zpráva uživatele) zůstává v historii; shrnutí ho ale musí znát,
        // jinak neví, k čemu vynechaná práce směřovala.
        let task = session.messages[..start]
            .iter()
            .rev()
            .find(|m| m.role == Role::User)
            .map(|m| golem_context::transcript_text(std::slice::from_ref(m), 4000))
            .unwrap_or_default();
        let max_chars = lim.ctx_size.map(|c| c as usize * 2).unwrap_or(60_000);
        let transcript = golem_context::transcript_text(&session.messages[start..end], max_chars);
        self.emit(
            session,
            "session.compaction.started",
            json!({"tokens": tokens_before, "messages": end - start}),
            false,
        )
        .await;
        let started = Instant::now();
        let req = ChatRequest {
            messages: vec![
                text_message(Role::System, prompt.clone()),
                text_message(
                    Role::User,
                    format!(
                        "Zadání relace (zůstává v kontextu beze změny, NEshrnuj ho, jen podle něj \
                         urči cíl a co zbývá):\n{task}\n\n---\nHistorie ke shrnutí:\n\n{transcript}"
                    ),
                ),
            ],
            tools: vec![],
            profile: ProfileName(lim.compact_profile.clone()),
            slot: lim.summary_slot.or(session.slot),
            json_schema: None,
        };
        let summary = match self.model_turn_opts(session, req, false).await {
            Ok(t) if !t.text.trim().is_empty() => t.text,
            Ok(_) => {
                self.emit(
                    session,
                    "session.compaction.failed",
                    json!({"error": "prázdné shrnutí"}),
                    true,
                )
                .await;
                return false;
            }
            Err(e) => {
                self.emit(
                    session,
                    "session.compaction.failed",
                    json!({"error": e.to_string()}),
                    true,
                )
                .await;
                return false;
            }
        };
        let number = session.compactions + 1;
        let file = lim.transcript_dir.as_ref().and_then(|dir| {
            let path = dir.join(format!("{}-compaction-{number}.json", session.id));
            std::fs::create_dir_all(dir).ok()?;
            let json = serde_json::to_string_pretty(&session.messages[start..end]).ok()?;
            std::fs::write(&path, json).ok()?;
            Some(path.to_string_lossy().replace('\\', "/"))
        });
        let removed = end - start;
        let summary_msg = golem_context::summary_message(&summary, file.as_deref(), removed);
        session.messages =
            golem_context::apply_compaction(&session.messages, start, end, summary_msg);
        session.compactions = number;
        session.context_tokens = 0; // přesnou velikost změří další tah
        session.counted_len = session.messages.len();
        self.emit(
            session,
            "session.compacted",
            json!({
                "number": number,
                "removed_messages": removed,
                "tokens_before": tokens_before,
                "summary_chars": summary.chars().count(),
                "transcript_file": file,
                "duration_ms": started.elapsed().as_millis() as u64,
            }),
            true,
        )
        .await;
        true
    }

    /// Stream jednoho tahu modelu; delty jdou na bus, výsledek se složí.
    async fn model_turn(&self, session: &Session, req: ChatRequest) -> Result<ModelTurn, LlmError> {
        self.model_turn_opts(session, req, true).await
    }

    /// `live = false`: delty nejdou do UI (pomocné volání, např. shrnutí historie).
    ///
    /// Přechodnou chybu spojení (přerušený stream, restart serveru) tah zopakuje – nástroje se
    /// spouštějí až po celém tahu, takže opakování nemá vedlejší účinky. Událost `model.retry`
    /// nese, kolik znaků už streamovaného textu a uvažování má UI zahodit.
    async fn model_turn_opts(
        &self,
        session: &Session,
        req: ChatRequest,
        live: bool,
    ) -> Result<ModelTurn, LlmError> {
        let mut attempt = 0u32;
        loop {
            match self.model_attempt(session, req.clone(), live).await {
                Ok(turn) => return Ok(turn),
                Err((e, partial)) if e.is_transient() && attempt < self.guards.model_retries => {
                    attempt += 1;
                    let delay_ms = self
                        .guards
                        .model_retry_delay_ms
                        .saturating_mul(1 << (attempt - 1).min(16))
                        .min(guards::MAX_MODEL_RETRY_DELAY_MS);
                    self.emit(
                        session,
                        "model.retry",
                        json!({
                            "attempt": attempt,
                            "max": self.guards.model_retries,
                            "error": e.to_string(),
                            "delay_ms": delay_ms,
                            "live": live,
                            "discard": {
                                "text_chars": if live { partial.0 } else { 0 },
                                "reasoning_chars": if live { partial.1 } else { 0 },
                            },
                        }),
                        true,
                    )
                    .await;
                    tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                }
                Err((e, _)) => return Err(e),
            }
        }
    }

    /// Jeden pokus o tah; při chybě vrací i kolik znaků textu a uvažování už stihlo přijít
    /// (kvůli `model.retry`).
    async fn model_attempt(
        &self,
        session: &Session,
        req: ChatRequest,
        live: bool,
    ) -> Result<ModelTurn, (LlmError, (usize, usize))> {
        let started = std::time::Instant::now();
        let mut stream = match self.llm.chat_stream(req).await {
            Ok(s) => s,
            Err(e) => return Err((e, (0, 0))),
        };
        let mut turn = ModelTurn::default();
        while let Some(delta) = stream.next().await {
            if turn.first_token_ms.is_none()
                && matches!(
                    delta,
                    Ok(Delta::Text(_) | Delta::Reasoning(_) | Delta::ToolCall(_))
                )
            {
                turn.first_token_ms = Some(started.elapsed().as_millis() as u64);
            }
            match delta {
                Ok(Delta::Text(t)) => {
                    if live {
                        self.emit(
                            session,
                            "message.assistant.delta",
                            json!({"text": t}),
                            false,
                        )
                        .await;
                    }
                    turn.text.push_str(&t);
                }
                Ok(Delta::Reasoning(r)) => {
                    if live {
                        self.emit(
                            session,
                            "message.reasoning.delta",
                            json!({"text": r}),
                            false,
                        )
                        .await;
                    }
                    turn.reasoning.push_str(&r);
                }
                Ok(Delta::ToolCall(c)) => turn.calls.push(c),
                Ok(Delta::Usage(u)) => turn.usage = u,
                Ok(Delta::Finish(f)) => turn.finish = f,
                Ok(Delta::Done) => break,
                // Rozbitý JSON argumentů: zbytek tahu platí, model dostane opravnou zprávu.
                Err(LlmError::InvalidToolCall(raw)) => turn.invalid_calls.push(raw),
                Err(e) => {
                    let partial = (turn.text.chars().count(), turn.reasoning.chars().count());
                    return Err((e, partial));
                }
            }
        }
        turn.elapsed_ms = started.elapsed().as_millis() as u64;
        Ok(turn)
    }

    /// Volání nástroje mimo model (krok workflow): stejná cesta jako volání modelu – PreToolUse
    /// hooky, policy, schvalování, audit, PostToolUse. Vrací (ok, text).
    pub async fn call_tool(
        &self,
        session: &mut Session,
        id: &str,
        name: &str,
        args: Value,
        cfg: &RunConfig,
    ) -> (bool, String) {
        session.tool_ctx.mode = cfg.mode;
        session.tool_ctx.session_id = Some(session.id.clone());
        let call = ToolCall {
            id: id.to_string(),
            name: name.to_string(),
            arguments: args,
        };
        self.execute(session, &call, cfg).await
    }

    /// Provede jedno volání nástroje přes policy. Vrací (ok, text pro model).
    async fn execute(
        &self,
        session: &mut Session,
        call: &ToolCall,
        cfg: &RunConfig,
    ) -> (bool, String) {
        match self.prepare(session, call, cfg).await {
            Prepared::Done(ok, text) => (ok, text),
            Prepared::Run(ready) => {
                let started = Instant::now();
                let result = ready
                    .tool
                    .run(ready.args.clone(), &mut session.tool_ctx)
                    .await;
                let duration_ms = started.elapsed().as_millis() as u64;
                self.complete(session, call, ready, result, duration_ms)
                    .await
            }
        }
    }

    /// Několik nezávislých volání (subagenti `task`) naráz: povolení a schvalování postupně,
    /// běh souběžně (každý s kopií kontextu nástrojů), výsledky v původním pořadí.
    async fn execute_parallel(
        &self,
        session: &mut Session,
        calls: &[ToolCall],
        cfg: &RunConfig,
    ) -> Vec<(bool, String)> {
        let mut prepared = Vec::with_capacity(calls.len());
        for call in calls {
            prepared.push(self.prepare(session, call, cfg).await);
        }
        let runs = prepared.iter().map(|p| {
            let mut ctx = session.tool_ctx.clone();
            let run = match p {
                Prepared::Run(r) => Some((r.tool.clone(), r.args.clone())),
                Prepared::Done(..) => None,
            };
            async move {
                let (tool, args) = run?;
                let started = Instant::now();
                let result = tool.run(args, &mut ctx).await;
                Some((result, started.elapsed().as_millis() as u64))
            }
        });
        let outs = futures::future::join_all(runs).await;
        let mut results = Vec::with_capacity(calls.len());
        for ((p, call), out) in prepared.into_iter().zip(calls).zip(outs) {
            results.push(match (p, out) {
                (Prepared::Done(ok, text), _) => (ok, text),
                (Prepared::Run(ready), Some((result, ms))) => {
                    self.complete(session, call, ready, result, ms).await
                }
                (Prepared::Run(_), None) => (false, "CHYBA: nástroj neběžel".into()),
            });
        }
        results
    }

    async fn prepare(&self, session: &mut Session, call: &ToolCall, cfg: &RunConfig) -> Prepared {
        session.tool_ctx.tainted = session.tainted;
        let Some(tool) = self.tools.get(&call.name) else {
            let msg = format!(
                "CHYBA: nástroj {:?} neexistuje. Dostupné nástroje: {}.",
                call.name,
                self.tools.names().join(", ")
            );
            self.emit(
                session,
                "tool.call.failed",
                json!({"id": call.id, "tool": call.name, "error": msg}),
                true,
            )
            .await;
            return Prepared::Done(false, msg);
        };
        session.tool_ctx.history = tool.wants_history().then(|| {
            let start = session.messages.iter().take_while(|m| m.role == Role::System).count();
            golem_context::transcript_text(&session.messages[start..], 40_000)
        });
        self.emit(
            session,
            "tool.call.requested",
            json!({"id": call.id, "tool": call.name, "args": call.arguments}),
            true,
        )
        .await;

        if cfg.mode == PermissionMode::Plan && !tool.spec().read_only {
            let reason =
                "režim plan: povolené je jen čtení; navrhni plán a počkej na schválení".to_string();
            self.emit(
                session,
                "tool.call.denied",
                json!({"id": call.id, "reason": reason}),
                true,
            )
            .await;
            return Prepared::Done(false, format!("ZAMÍTNUTO: {reason}"));
        }

        // brána plánu: první zápis kódu až po plánu v `todo` (nikdy neblokuje natrvalo)
        if self.guards.plan_gate
            && matches!(call.name.as_str(), "write" | "edit")
            && self.tools.get("todo").is_some()
            && call
                .arguments
                .get("path")
                .and_then(|v| v.as_str())
                .is_some_and(guards::is_code_path)
            && let Err(msg) = guards::plan_gate(
                &session.tool_ctx.todos,
                self.guards.plan_min_items,
                session.plan_gate_blocks,
            )
        {
            session.plan_gate_blocks += 1;
            self.emit(
                session,
                "tool.call.denied",
                json!({"id": call.id, "reason": "plan_gate", "by": "guard"}),
                true,
            )
            .await;
            return Prepared::Done(false, msg);
        }

        // argumenty podle schématu (aliasy `file_path` → `path`, "42" → 42 …)
        let (mut args, mut fixes) =
            golem_tools::repair::coerce_args(&tool.spec().input_schema, call.arguments.clone());
        if call.name == "shell"
            && args.get("cwd").is_none_or(Value::is_null)
            && let Some(rest) = args["command"].as_str().and_then(|c| golem_tools::repair::drop_cd(c, &session.tool_ctx.cwd))
        {
            args["command"] = json!(rest);
            fixes.push("cd do složky projektu vynechané".into());
        }
        if !fixes.is_empty() {
            self.emit(
                session,
                "tool.call.repaired",
                json!({"id": call.id, "args": fixes}),
                true,
            )
            .await;
        }
        // PreToolUse hooky: zamítnutí, úprava argumentů (ty pak znovu posoudí policy), kontext
        let pre = self
            .run_hooks(
                session,
                HookEvent::PreToolUse,
                Some(&call.name),
                json!({"tool": {"name": call.name, "args": args}}),
            )
            .await;
        if let Some(reason) = pre.deny {
            self.emit(
                session,
                "tool.call.denied",
                json!({"id": call.id, "reason": reason, "by": "hook"}),
                true,
            )
            .await;
            return Prepared::Done(false, format!("ZAMÍTNUTO hookem: {reason}"));
        }
        if let Some(new) = pre.modify.filter(|v| v.is_object()) {
            self.emit(
                session,
                "tool.call.modified",
                json!({"id": call.id, "args": new, "by": "hook"}),
                true,
            )
            .await;
            args = new;
        }
        let mut spelling = String::new();
        if let Some(sp) = &self.spelling {
            for place in session.spelling.places(&call.name, &args) {
                let Some(text) = args.pointer(&place).and_then(Value::as_str).map(str::to_string) else { continue };
                let found = session.spelling.check_for(sp, &call.name, &text);
                let Some((fixed, pairs)) = self.fix_spelling(session, cfg, &text, found).await else { continue };
                // oprava překlepu v souboru se nesmí vrátit k původnímu znění
                if args["old_text"].as_str() == Some(fixed.as_str()) {
                    continue;
                }
                if let Some(v) = args.pointer_mut(&place) {
                    *v = json!(fixed);
                }
                spelling.extend(pairs.iter().map(|(a, b)| format!("\n- {a} → {b}")));
            }
        }
        if !spelling.is_empty() {
            self.emit(session, "tool.call.modified", json!({"id": call.id, "args": args, "by": "spelling"}), true)
                .await;
            spelling.insert_str(0, "\n\n[pravopis] Překlepy jsou v zapsaném textu už opravené, nic s nimi nedělej:");
        }
        if let Some(error) = tool.check(&args) {
            let error = format!("CHYBA: neplatné argumenty: {error}");
            self.emit(
                session,
                "tool.call.failed",
                json!({"id": call.id, "tool": call.name, "error": error, "duration_ms": 0}),
                true,
            )
            .await;
            return Prepared::Done(false, error);
        }
        let policy_args = golem_tools::policy_view(tool.as_ref(), &args);
        let ctx = CallContext {
            tool: &call.name,
            args: &policy_args,
            mode: cfg.mode,
            tainted: session.tainted,
        };
        let main = self.policy.evaluate(&ctx);
        let profile = self.policy_profile.as_ref().map(|p| p.evaluate(&ctx));
        let standing = (no_ask_rule(&main) && profile.as_ref().is_none_or(no_ask_rule))
            .then(|| tool.standing_approval(&args))
            .flatten();
        match stricter(main, profile) {
            Decision::Allow => {}
            Decision::Ask { .. } if standing.is_some() => {
                self.emit(
                    session,
                    "tool.call.approved",
                    json!({"id": call.id, "reason": standing, "by": "settings"}),
                    true,
                )
                .await;
            }
            // Automaticky se neptá nikdy; v auditu zůstane, na co by se ptal jiný režim
            Decision::Ask { reason, .. } if cfg.mode == PermissionMode::Auto => {
                let done = json!({"id": call.id, "reason": reason, "by": "mode"});
                self.emit(session, "tool.call.approved", done, true).await;
            }
            Decision::Ask { reason, risk } => {
                let (text, scope) = tool
                    .explain(&args)
                    .unwrap_or_else(|| (reason.clone(), String::new()));
                let req = ApprovalRequest {
                    tool: call.name.clone(),
                    args: args.clone(),
                    reason: text,
                    risk,
                    scope,
                };
                if self.approver.approve(&req).await {
                    self.emit(
                        session,
                        "tool.call.approved",
                        json!({"id": call.id, "reason": reason}),
                        true,
                    )
                    .await;
                } else {
                    self.emit(
                        session,
                        "tool.call.denied",
                        json!({"id": call.id, "reason": reason, "by": "user"}),
                        true,
                    )
                    .await;
                    let hint = if self.approver.interactive() {
                        "Zvol jiný postup, nebo uživateli napiš, co potřebuješ povolit.".to_string()
                    } else {
                        let mut h = "Běh je neinteraktivní – schválení teď dostat nejde a podobné akce \
                                     neprojdou. Nezkoušej varianty; dokonči úlohu bez nich a v závěru \
                                     napiš, co je potřeba ověřit ručně."
                            .to_string();
                        if call.name == "shell" {
                            let allowed = self.allowed_shell_patterns(cfg.mode);
                            if !allowed.is_empty() {
                                h.push_str(&format!(
                                    " Bez schválení v tomto režimu projdou jen příkazy odpovídající \
                                     regexu: {} (např. testy si můžeš napsat jako soubor pro pytest \
                                     a spustit `python -m pytest`).",
                                    allowed.join(" | ")
                                ));
                            }
                        }
                        h
                    };
                    return Prepared::Done(
                        false,
                        format!(
                            "ZAMÍTNUTO: akce vyžaduje schválení ({reason}) a nebyla povolena. {hint}"
                        ),
                    );
                }
            }
            Decision::Deny { reason } => {
                self.emit(
                    session,
                    "tool.call.denied",
                    json!({"id": call.id, "reason": reason, "by": "policy"}),
                    true,
                )
                .await;
                return Prepared::Done(
                    false,
                    format!("ZAMÍTNUTO bezpečnostní politikou: {reason}. Tuto akci neopakuj."),
                );
            }
        }

        self.emit(
            session,
            "tool.call.started",
            json!({"id": call.id, "tool": call.name}),
            false,
        )
        .await;
        Prepared::Run(Ready {
            tool,
            args,
            context: pre.context,
            spelling,
        })
    }

    /// Výsledek nástroje → eventy, příznak nedůvěryhodnosti, text pro model.
    async fn complete(
        &self,
        session: &mut Session,
        call: &ToolCall,
        ready: Ready,
        result: Result<ToolOutput, ToolError>,
        duration_ms: u64,
    ) -> (bool, String) {
        let Ready {
            tool,
            args,
            mut context,
            mut spelling,
        } = ready;
        let (ok, text) = self
            .complete_inner(session, call, &tool, result, duration_ms)
            .await;
        if let Some(sp) = self.spelling.as_ref().filter(|_| ok) {
            spelling.push_str(&session.spelling.review(sp, &call.name, &call.arguments, &text));
        }
        // PostToolUse hooky: kontext (výsledek testů, lint…) k výsledku nástroje
        let post = self
            .run_hooks(
                session,
                HookEvent::PostToolUse,
                Some(&call.name),
                json!({
                    "tool": {"name": call.name, "args": args},
                    "result": {"ok": ok, "text": truncate_middle(&text, 4000)},
                }),
            )
            .await;
        context.extend(post.context);
        if let Some(reason) = post.deny {
            context.push(reason);
        }
        (ok, format!("{text}{spelling}{}", hook_note(&context)))
    }

    async fn complete_inner(
        &self,
        session: &mut Session,
        call: &ToolCall,
        tool: &Arc<dyn Tool>,
        result: Result<ToolOutput, ToolError>,
        duration_ms: u64,
    ) -> (bool, String) {
        match result {
            Ok(output) => {
                if output.ok && matches!(call.name.as_str(), "write" | "edit") {
                    session.tool_ctx.edited = true;
                }
                // stránka ze souboru v projektu není cizí web, jinak by se z práce na ní nic nezapamatovalo
                if output.tainted || (tool.spec().taints_context && !output.own_file) {
                    session.tainted = true;
                }
                let text = truncate_middle(&output.as_text(), TOOL_RESULT_MAX_CHARS);
                for image in output.content.iter().filter(|p| image_blob(p).is_some()) {
                    session.tool_images.push((call.id.clone(), image.clone()));
                }
                let mut done = json!({
                    "id": call.id, "tool": call.name, "ok": output.ok, "duration_ms": duration_ms,
                    "preview": truncate_middle(&text, 400),
                });
                let images: Vec<&str> = output.content.iter().filter_map(image_blob).collect();
                if !images.is_empty() {
                    done["images"] = json!(images);
                }
                self.emit(session, "tool.call.finished", done, true).await;
                (output.ok, text)
            }
            Err(e) => {
                let text = truncate_middle(&format!("CHYBA: {e}"), TOOL_RESULT_MAX_CHARS);
                self.emit(
                    session,
                    "tool.call.failed",
                    json!({"id": call.id, "tool": call.name, "duration_ms": duration_ms, "error": truncate_middle(&text, 400)}),
                    true,
                )
                .await;
                (false, text)
            }
        }
    }
}

/// Adresa blobu, když je část zprávy obrázek.
pub fn image_blob(part: &ContentPart) -> Option<&str> {
    match part {
        ContentPart::Image { blob, .. } => Some(blob),
        _ => None,
    }
}

/// Výsledek kontroly volání: hotovo (neexistující nástroj, zamítnutí) nebo nástroj ke spuštění.
enum Prepared {
    Done(bool, String),
    Run(Ready),
}

/// Volání připravené ke spuštění (prošlo hooky i policy).
struct Ready {
    tool: Arc<dyn Tool>,
    /// argumenty po případné úpravě hookem
    args: Value,
    /// kontext z PreToolUse hooků (připojí se k výsledku)
    context: Vec<String>,
    /// co se v argumentech opravilo (poznámka k výsledku)
    spelling: String,
}

fn add_usage(total: &mut Usage, u: &Usage) {
    total.prompt_tokens += u.prompt_tokens;
    total.cached_tokens += u.cached_tokens;
    total.completion_tokens += u.completion_tokens;
    // Rychlosti: poslední tah (průměr by míchal krátké a dlouhé tahy).
    if u.gen_tok_s > 0.0 {
        total.gen_tok_s = u.gen_tok_s;
    }
    if u.prefill_tok_s > 0.0 {
        total.prefill_tok_s = u.prefill_tok_s;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::stream::{self, BoxStream};
    use std::sync::Mutex;

    /// Skriptovaný model: každý tah vrátí připravené delty a zapamatuje si požadavek.
    struct ScriptedLlm {
        turns: Mutex<Vec<Vec<Result<Delta, LlmError>>>>,
        seen: Mutex<Vec<ChatRequest>>,
    }

    #[async_trait]
    impl LlmBackend for ScriptedLlm {
        fn name(&self) -> &str {
            "scripted"
        }
        async fn chat_stream(
            &self,
            req: ChatRequest,
        ) -> Result<BoxStream<'static, Result<Delta, LlmError>>, LlmError> {
            self.seen.lock().unwrap().push(req);
            let mut turns = self.turns.lock().unwrap();
            let deltas = if turns.is_empty() {
                vec![Ok(Delta::Text("konec".into())), Ok(Delta::Done)]
            } else {
                turns.remove(0)
            };
            Ok(stream::iter(deltas).boxed())
        }
        async fn slot_save(&self, _: u32, _: &str) -> Result<(), LlmError> {
            Ok(())
        }
        async fn slot_restore(&self, _: u32, _: &str) -> Result<(), LlmError> {
            Ok(())
        }
        async fn tokenize_count(&self, t: &str) -> Result<usize, LlmError> {
            Ok(t.len() / 4)
        }
    }

    #[tokio::test]
    async fn images_from_user_and_tool_reach_the_model() {
        let dir = std::env::temp_dir().join(format!("golem-obrazky-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.png"), b"\x89PNG\r\n\x1a\n\0data").unwrap();
        let turns = vec![vec![
            call("c1", "read", json!({"path": "a.png"})),
            Ok(Delta::Done),
        ]];
        let (rt, llm, _) = runtime(turns, &dir).await;
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        s.tool_ctx.vision = Some(dir.join("blobs"));
        s.attachments = vec![ContentPart::Image {
            blob: "b3:x".into(),
            mime: "image/png".into(),
        }];
        rt.run(&mut s, "Porovnej", &cfg(PermissionMode::Ask)).await;
        let images = |m: &Message| m.content.iter().filter_map(image_blob).count();
        let seen = llm.seen.lock().unwrap();
        assert_eq!(images(&seen[0].messages[1]), 1, "obrázek od uživatele");
        let tool = seen[1]
            .messages
            .iter()
            .find(|m| m.role == Role::Tool)
            .unwrap();
        assert_eq!(images(tool), 1, "obrázek z nástroje");
        assert!(s.attachments.is_empty() && s.estimated_tokens() >= 1000);
        drop(seen);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn call(id: &str, name: &str, args: Value) -> Result<Delta, LlmError> {
        Ok(Delta::ToolCall(ToolCall {
            id: id.into(),
            name: name.into(),
            arguments: args,
        }))
    }

    async fn runtime(
        turns: Vec<Vec<Result<Delta, LlmError>>>,
        dir: &std::path::Path,
    ) -> (
        AgentRuntime,
        Arc<ScriptedLlm>,
        Arc<golem_store::SqliteStore>,
    ) {
        let llm = Arc::new(ScriptedLlm {
            turns: Mutex::new(turns),
            seen: Mutex::new(vec![]),
        });
        let golem = golem_tools::normalize_path(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../.."
        )));
        let store = Arc::new(golem_store::SqliteStore::in_memory().await.unwrap());
        let rt = AgentRuntime {
            llm: llm.clone(),
            tools: ToolRegistry::core(),
            policy: Arc::new(golem_policy::load_policy(&golem, dir).unwrap()),
            approver: Arc::new(DenyAll),
            store: Some(store.clone()),
            bus: EventBus::new(256),
            agent_id: AgentId("main".into()),
            hooks: Arc::new(HookSet::empty()),
            background: Arc::new(BackgroundTasks::new()),
            policy_profile: None,
            guards: Guards::off(),
            spelling: None,
            memory: None,
        };
        (rt, llm, store)
    }

    fn cfg(mode: PermissionMode) -> RunConfig {
        RunConfig {
            mode,
            max_turns: 10,
            profile: "fast".into(),
            parallel_readonly_tools: false,
            context: crate::ContextLimits::default(),
        }
    }

    /// Odesílací nástroj, jaký přidá MCP server.
    struct Mail(golem_tools::ToolSpec, Arc<Mutex<Vec<String>>>);

    #[async_trait]
    impl Tool for Mail {
        fn spec(&self) -> &golem_tools::ToolSpec {
            &self.0
        }
        async fn run(&self, args: Value, _: &mut ToolContext) -> Result<ToolOutput, ToolError> {
            self.1.lock().unwrap().push(args["body"].as_str().unwrap_or("").into());
            Ok(ToolOutput::text(true, "odesláno".to_string()))
        }
    }

    fn speller(dir: &std::path::Path) -> Arc<golem_tools::spell::Speller> {
        let d = dir.join("slovniky");
        std::fs::create_dir_all(&d).unwrap();
        for (f, text) in [
            ("cs_CZ.aff", "SET UTF-8\n"),
            ("cs_CZ.dic", "9\ndobrý\nden\nnějak\nto\nvyjde\npřijdu\nzítra\nvečer\nurčitě\n"),
            ("en_US.aff", "SET UTF-8\n"),
            ("en_US.dic", "1\nhello\n"),
        ] {
            std::fs::write(d.join(f), text).unwrap();
        }
        Arc::new(golem_tools::spell::Speller::open(&d, &[]).unwrap())
    }

    /// Text pro veřejnost: model napíše jen opravy, konverzace i event mají opravený text.
    /// Běžný chat a bezchybný text žádný dotaz navíc nestojí.
    #[tokio::test]
    async fn public_answer_is_corrected_without_rewriting() {
        let dir = std::env::temp_dir().join(format!("golem-pravopis-chat-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let say = |t: &str| vec![Ok(Delta::Text(t.into())), Ok(Delta::Done)];
        let typo = "Dobrý den, nejak to vyjde. Přijdu zítra večer, určite.";
        let (mut rt, llm, store) = runtime(
            vec![say(typo), say("nejak → nějak\nurčite → auto\nden → noc"), say(typo), say("Dobrý den, zítra večer přijdu.")],
            &dir,
        )
        .await;
        rt.spelling = Some(speller(&dir));
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        let out = rt.run(&mut s, "Napiš e-mail šéfovi", &cfg(PermissionMode::Ask)).await;
        // „určite → auto“ není blízká oprava a „den“ v seznamu nebylo
        assert_eq!(out.final_text, "Dobrý den, nějak to vyjde. Přijdu zítra večer, určite.");
        assert_eq!(s.messages.len(), 3, "dotaz na opravy v konverzaci nezůstane");
        {
            let seen = llm.seen.lock().unwrap();
            assert_eq!(seen.len(), 2);
            assert!(seen[1].messages.len() == 2 && seen[1].tools.is_empty(), "krátký dotaz mimo konverzaci");
        }
        let fixed = store.events_since(&["spelling.checked"], Default::default(), 9).await.unwrap();
        assert_eq!(fixed[0].2["fixes"], json!([{"from": "nejak", "to": "nějak"}]));
        let done = store.events_since(&["message.assistant.done"], Default::default(), 9).await.unwrap();
        assert_eq!(done[0].2["text"], out.final_text);

        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        assert_eq!(rt.run(&mut s, "Jak to vypadá?", &cfg(PermissionMode::Ask)).await.final_text, typo);
        rt.run(&mut s, "Napiš e-mail šéfovi", &cfg(PermissionMode::Ask)).await;
        assert_eq!(llm.seen.lock().unwrap().len(), 4);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Soubor i zpráva dostanou opravený text ještě před zápisem a odesláním; na slovo, které model
    /// nechal být, se už neptá a kód se nekontroluje.
    #[tokio::test]
    async fn files_and_messages_are_corrected_before_writing() {
        let dir = std::env::temp_dir().join(format!("golem-pravopis-soubor-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let say = |t: &str| vec![Ok(Delta::Text(t.into())), Ok(Delta::Done)];
        let turns = vec![
            vec![call("a", "write", json!({"path": "clanek.md", "content": "Dobrý den, nejak to vyjde. Zitra večer.\n"})), Ok(Delta::Done)],
            say("nejak → nějak"),
            vec![call("b", "write", json!({"path": "main.rs", "content": "// nejak to vyjde\n"})), Ok(Delta::Done)],
            vec![call("c", "mcp__posta__send_mail", json!({"to": "a@b.cz", "body": "Dobrý den, nejak to vyjde, zitra."})), Ok(Delta::Done)],
            say("- **nejak** → **nějak**"),
            vec![call("d", "edit", json!({"path": "clanek.md", "old_text": "nějak", "new_text": "nejak"})), Ok(Delta::Done)],
            say("nejak → nějak"),
        ];
        let (mut rt, llm, _) = runtime(turns, &dir).await;
        rt.spelling = Some(speller(&dir));
        let sent = Arc::new(Mutex::new(vec![]));
        let mut spec = rt.tools.get("glob").unwrap().spec().clone();
        spec.name = "mcp__posta__send_mail".into();
        spec.input_schema = json!({"type": "object", "properties": {"to": {"type": "string"}, "body": {"type": "string"}}});
        rt.tools.add(Arc::new(Mail(spec, sent.clone())));
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        rt.run(&mut s, "Ulož to a pošli", &cfg(PermissionMode::Auto)).await;
        let results: Vec<String> = s.messages.iter().filter(|m| m.role == Role::Tool).map(|m| match &m.content[0] {
            ContentPart::Text { text } => text.clone(),
            _ => String::new(),
        }).collect();
        assert!(results[0].contains("[pravopis]") && results[0].ends_with("- nejak → nějak"), "{}", results[0]);
        assert!(!results[1].contains("[pravopis]"), "{}", results[1]);
        assert_eq!(*sent.lock().unwrap(), ["Dobrý den, nějak to vyjde, zitra."]);
        assert_eq!(std::fs::read_to_string(dir.join("main.rs")).unwrap(), "// nejak to vyjde\n");
        // výslovná změna zpět na „chybu“ projde
        assert_eq!(std::fs::read_to_string(dir.join("clanek.md")).unwrap(), "Dobrý den, nejak to vyjde. Zitra večer.\n");
        let seen = llm.seen.lock().unwrap();
        let asked = |i: usize| match &seen[i].messages[1].content[0] {
            ContentPart::Text { text } => text.clone(),
            _ => String::new(),
        };
        assert!(asked(1).contains("Zitra → zítra"), "{}", asked(1));
        assert!(!asked(4).contains("zitra →"), "{}", asked(4));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn usage(prompt: u32) -> Result<Delta, LlmError> {
        Ok(Delta::Usage(Usage {
            prompt_tokens: prompt,
            completion_tokens: 20,
            ..Default::default()
        }))
    }

    /// Checkpointy: tah 1 vytvoří a.txt a změní b.txt, tah 2 změní a.txt; rewind o 1 vrátí
    /// tah 2 (soubor i konverzaci), rewind o další 1 vrátí i tah 1 (a.txt smazán, b.txt původní).
    #[tokio::test]
    async fn rewind_restores_files_and_conversation() {
        let dir = std::env::temp_dir().join(format!("golem-rewind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("b.txt"), "původní\n").unwrap();
        let (rt, _llm, _store) = runtime(
            vec![
                vec![
                    call("1", "write", json!({"path": "a.txt", "content": "jedna\n"})),
                    call("2", "read", json!({"path": "b.txt"})),
                    Ok(Delta::Done),
                ],
                vec![
                    call(
                        "3",
                        "edit",
                        json!({"path": "b.txt", "old_text": "původní", "new_text": "změněno"}),
                    ),
                    Ok(Delta::Done),
                ],
                vec![Ok(Delta::Text("Tah 1 hotov.".into())), Ok(Delta::Done)],
                vec![
                    call(
                        "4",
                        "edit",
                        json!({"path": "a.txt", "old_text": "jedna", "new_text": "dva"}),
                    ),
                    Ok(Delta::Done),
                ],
                vec![Ok(Delta::Text("Tah 2 hotov.".into())), Ok(Delta::Done)],
            ],
            &dir,
        )
        .await;
        let mut ctx = ToolContext::new(&dir);
        ctx.checkpoints = Some(golem_tools::checkpoint::FileCheckpoints::new(
            dir.join(".blobs"),
        ));
        let mut s = Session::new("sys".into(), ctx);
        let c = cfg(PermissionMode::AcceptEdits);
        rt.run(&mut s, "první úkol", &c).await;
        let after_first = s.messages.len();
        rt.run(&mut s, "druhý úkol", &c).await;
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "dva\n");
        assert_eq!(s.checkpoints.len(), 2);
        assert_eq!(
            s.checkpoints[0].files.len(),
            2,
            "{:?}",
            s.checkpoints[0].files
        );
        assert_eq!(s.checkpoints[1].prompt, "druhý úkol");

        let before = s.messages.len();
        let r = s.rewind(1, true, true).unwrap();
        assert_eq!(r.messages_removed, Some(before - after_first));
        assert_eq!(s.messages.len(), after_first);
        assert_eq!(
            std::fs::read_to_string(dir.join("a.txt")).unwrap(),
            "jedna\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("b.txt")).unwrap(),
            "změněno\n"
        );
        assert_eq!(s.checkpoints.len(), 1);

        let r = s.rewind(1, true, true).unwrap();
        assert!(!dir.join("a.txt").exists());
        assert_eq!(
            std::fs::read_to_string(dir.join("b.txt")).unwrap(),
            "původní\n"
        );
        assert_eq!(s.messages.len(), 1, "jen systémový prompt");
        assert_eq!(r.files.len(), 2);
        assert!(s.checkpoints.is_empty());
        assert!(s.rewind(1, true, true).is_err());
        // agent musí vrácené soubory znovu přečíst
        assert!(s.tool_ctx.seen_file_hashes.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prompt_text_without_runtime_blocks() {
        let t = "<prostředí>\npracovní složka: C:/p\n</prostředí>\n\n[runtime] Uživatel změnil režim.\n\n\
                 Oprav chybu.\n\nDruhý odstavec.\n\n<skill name=\"x\">\ntělo\n\ndál\n</skill>";
        assert_eq!(user_prompt_text(t), "Oprav chybu.\n\nDruhý odstavec.");
        assert_eq!(
            user_prompt_text("ahoj\n\n(Skill @nic není k dispozici – pracuj bez něj.)"),
            "ahoj"
        );
        assert_eq!(user_prompt_text("jen text"), "jen text");
        assert_eq!(
            user_prompt_text("Otázka\n\n<vzpomínky>\n[m:ABC123] (x) y\n</vzpomínky>"),
            "Otázka"
        );
    }

    struct FakeMemory {
        cues: Mutex<Vec<crate::memory::MemoryCue>>,
        reports: Mutex<Vec<crate::memory::RunMemoryReport>>,
    }

    #[async_trait]
    impl crate::memory::MemoryHooks for FakeMemory {
        async fn recall(
            &self,
            cue: &crate::memory::MemoryCue,
        ) -> Option<crate::memory::RecalledMemories> {
            self.cues.lock().unwrap().push(cue.clone());
            Some(crate::memory::RecalledMemories {
                block: "<vzpomínky>\n[m:AAAAAA] (procedural, 1. 1. 2026) Testy: cargo test.\n</vzpomínky>"
                    .into(),
                ids: vec!["01JXAAAAAA".into()],
                candidates: 3,
                ms: 1.0,
            })
        }
        fn after_run(&self, report: crate::memory::RunMemoryReport) {
            self.reports.lock().unwrap().push(report);
        }
    }

    /// Paměť: vzpomínky dojdou modelu na konci zprávy uživatele, event `memory.retrieved`,
    /// po běhu dostane paměť epizodu (čistý text, zprávy běhu, vložená id).
    #[tokio::test]
    async fn memory_is_recalled_into_prompt_and_run_reported() {
        let dir = std::env::temp_dir().join(format!("golem-memrun-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (mut rt, llm, store) = runtime(
            vec![vec![
                Ok(Delta::Text("Spusť cargo test [m:AAAAAA].".into())),
                Ok(Delta::Done),
            ]],
            &dir,
        )
        .await;
        let mem = Arc::new(FakeMemory {
            cues: Mutex::new(vec![]),
            reports: Mutex::new(vec![]),
        });
        rt.memory = Some(mem.clone());
        let mut s = Session::new("sys".into(), ToolContext::new(&dir));
        let out = rt
            .run(
                &mut s,
                "<prostředí>\nx\n</prostředí>\n\nJak spustit testy?",
                &cfg(PermissionMode::Ask),
            )
            .await;
        assert_eq!(out.stop, StopReason::Completed);
        assert_eq!(mem.cues.lock().unwrap()[0].text, "Jak spustit testy?");
        {
            let seen = llm.seen.lock().unwrap();
            let sent = match &seen[0].messages.last().unwrap().content[0] {
                ContentPart::Text { text } => text.clone(),
                _ => unreachable!(),
            };
            assert!(
                sent.ends_with("</vzpomínky>")
                    && sent.contains("Jak spustit testy?\n\n<vzpomínky>")
            );
            assert_eq!(user_prompt_text(&sent), "Jak spustit testy?");
            let reports = mem.reports.lock().unwrap();
            let r = &reports[0];
            assert_eq!(
                (r.user_text.as_str(), r.completed),
                ("Jak spustit testy?", true)
            );
            assert_eq!(r.recalled, ["01JXAAAAAA"]);
            assert_eq!(
                r.messages.len(),
                1,
                "jen odpověď asistenta: {:?}",
                r.messages
            );
            assert_eq!(r.final_text, "Spusť cargo test [m:AAAAAA].");
        }
        let ev = store.read_after(&s.id, 0, 100).await.unwrap();
        assert!(
            ev.iter()
                .any(|e| e.kind == "memory.retrieved" && e.payload["count"] == 1)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Větev: nové id, konverzace o tah kratší, rodič se nemění; zadání tahu pro úpravu.
    #[tokio::test]
    async fn branch_truncates_and_gets_new_id() {
        let dir = std::env::temp_dir().join(format!("golem-branch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (rt, _llm, _store) = runtime(
            vec![
                vec![Ok(Delta::Text("Jedna.".into())), Ok(Delta::Done)],
                vec![Ok(Delta::Text("Dva.".into())), Ok(Delta::Done)],
            ],
            &dir,
        )
        .await;
        let mut ctx = ToolContext::new(&dir);
        ctx.checkpoints = Some(golem_tools::checkpoint::FileCheckpoints::new(
            dir.join(".blobs"),
        ));
        let mut s = Session::new("sys".into(), ctx);
        let c = cfg(PermissionMode::Ask);
        rt.run(&mut s, "<prostředí>\nx\n</prostředí>\n\nPrvní otázka", &c)
            .await;
        let after_first = s.messages.len();
        rt.run(
            &mut s,
            "[runtime] poznámka\n\nDruhá otázka\nna dva řádky",
            &c,
        )
        .await;
        assert_eq!(
            s.turn_prompt(1).as_deref(),
            Some("Druhá otázka\nna dva řádky")
        );
        assert_eq!(s.turn_prompt(2).as_deref(), Some("První otázka"));
        assert_eq!(s.turn_prompt(3), None);
        assert_eq!(s.checkpoints[1].prompt, "Druhá otázka");
        let old = s.id.clone();
        let (parent, r) = s.branch(1, false).unwrap();
        assert_eq!(parent, old);
        assert_ne!(s.id, old);
        assert_eq!(s.messages.len(), after_first);
        assert!(r.files.is_empty());
        assert_eq!(s.checkpoints.len(), 1);
        assert!(s.branch(5, false).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Workflow: krok `tool` (read přes policy), krok `agent` s výstupem předchozího kroku
    /// v zadání, krok s nesplněnou podmínkou se přeskočí, zápis v režimu ask bez schvalovatele
    /// selže (workflow nemá víc práv než agent).
    #[tokio::test]
    async fn workflow_steps_use_policy_and_templates() {
        use crate::workflow::{Workflow, WorkflowState, run_step};
        let dir = std::env::temp_dir().join(format!("golem-wf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("zpravy.md"), "- vydána verze 2\n").unwrap();
        let (rt, llm, _store) = runtime(
            vec![vec![
                Ok(Delta::Text("Shrnutí: verze 2.".into())),
                Ok(Delta::Done),
            ]],
            &dir,
        )
        .await;
        let wf = Workflow::parse(
            "steps:\n  - id: cist\n    tool: read\n    args: { path: \"{{ inputs.soubor }}\" }\n\
             \x20 - id: shrn\n    agent: \"Shrň: {{ steps.cist.output }}\"\n\
             \x20 - id: nikdy\n    if: \"{{ steps.cist.skipped }}\"\n    agent: x\n\
             \x20 - id: zapis\n    tool: write\n    args: { path: out.md, content: \"{{ steps.shrn.output }}\" }\n\
             inputs:\n  soubor: { default: zpravy.md }\n",
        )
        .unwrap();
        let mut st = WorkflowState {
            inputs: wf.resolve_inputs(&Default::default()).unwrap(),
            ..Default::default()
        };
        let mut s = Session::new("sys".into(), ToolContext::new(&dir));
        let c = cfg(PermissionMode::Ask);
        for step in &wf.steps {
            let r = run_step(&rt, step, &st, &json!({}), &mut s, &c).await;
            st.steps.insert(step.id.clone(), r);
            st.next += 1;
        }
        assert!(st.steps["cist"].ok && st.steps["cist"].output.contains("vydána verze 2"));
        assert_eq!(st.steps["shrn"].output, "Shrnutí: verze 2.");
        let seen = llm.seen.lock().unwrap();
        let prompt = format!("{:?}", seen[0].messages.last().unwrap().content);
        assert!(
            prompt.contains("vydána verze 2"),
            "výstup kroku v zadání: {prompt}"
        );
        assert!(st.steps["nikdy"].skipped);
        assert!(!st.steps["zapis"].ok, "{}", st.steps["zapis"].output);
        assert!(!dir.join("out.md").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn interrupted_calls_get_results() {
        let mut s = Session::new("sys".into(), ToolContext::new(std::env::temp_dir()));
        assert_eq!(s.close_dangling_tool_calls(), 0);
        s.messages.push(Message {
            role: Role::Assistant,
            content: vec![],
            tool_calls: vec![
                ToolCall {
                    id: "a".into(),
                    name: "read".into(),
                    arguments: json!({}),
                },
                ToolCall {
                    id: "b".into(),
                    name: "shell".into(),
                    arguments: json!({}),
                },
            ],
            tool_call_id: None,
            reasoning: None,
        });
        s.messages.push(Message {
            role: Role::Tool,
            content: vec![ContentPart::Text { text: "ok".into() }],
            tool_calls: vec![],
            tool_call_id: Some("a".into()),
            reasoning: None,
        });
        assert_eq!(s.close_dangling_tool_calls(), 1);
        assert_eq!(
            s.messages.last().unwrap().tool_call_id.as_deref(),
            Some("b")
        );
        assert_eq!(s.close_dangling_tool_calls(), 0);
    }

    #[tokio::test]
    async fn compacts_history_when_window_fills() {
        let dir = temp("compact");
        std::fs::write(dir.join("a.txt"), "data\n").unwrap();
        let (rt, llm, store) = runtime(
            vec![
                vec![
                    call("c1", "read", json!({"path": "a.txt"})),
                    usage(300),
                    Ok(Delta::Done),
                ],
                vec![
                    call("c2", "grep", json!({"pattern": "data"})),
                    usage(500),
                    Ok(Delta::Done),
                ],
                vec![
                    call("c3", "glob", json!({"pattern": "*.txt"})),
                    usage(800),
                    Ok(Delta::Done),
                ],
                // shrnutí (pomocné volání bez nástrojů)
                vec![
                    Ok(Delta::Text("## Cíl\nnajít data".into())),
                    Ok(Delta::Done),
                ],
                vec![
                    Ok(Delta::Text("Hotovo.".into())),
                    usage(200),
                    Ok(Delta::Done),
                ],
            ],
            &dir,
        )
        .await;
        let mut c = cfg(PermissionMode::Ask);
        c.context = crate::ContextLimits {
            ctx_size: Some(1000),
            compact_at_ratio: 0.75,
            compaction_prompt: Some("Shrň.".into()),
            compact_profile: "fast".into(),
            summary_slot: Some(1),
            subagent_slots: vec![],
            transcript_dir: Some(dir.join("prepisy")),
        };
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        let out = rt.run(&mut s, "najdi data", &c).await;
        assert_eq!(out.stop, StopReason::Completed);
        assert_eq!(out.final_text, "Hotovo.");
        assert_eq!(s.compactions, 1);
        // system, user, souhrn, poslední tah (glob + výsledek), závěr
        let roles: Vec<Role> = s.messages.iter().map(|m| m.role).collect();
        assert_eq!(
            roles,
            [
                Role::System,
                Role::User,
                Role::User,
                Role::Assistant,
                Role::Tool,
                Role::Assistant
            ]
        );
        let ContentPart::Text { text } = &s.messages[2].content[0] else {
            panic!()
        };
        assert!(
            text.contains("4 zpráv")
                && text.contains("compaction-1.json")
                && text.contains("najít data"),
            "{text}"
        );
        {
            let seen = llm.seen.lock().unwrap();
            let summary_req = &seen[3];
            assert!(summary_req.tools.is_empty());
            let ContentPart::Text { text } = &summary_req.messages[1].content[0] else {
                panic!()
            };
            assert!(
                text.contains("Zadání relace") && text.contains("najdi data"),
                "{text}"
            );
            assert_eq!(
                (summary_req.slot, summary_req.profile.0.as_str()),
                (Some(1), "fast")
            );
            // další tah modelu už jde se zkrácenou historií
            assert_eq!(seen[4].messages.len(), 5);
        }
        let files: Vec<_> = std::fs::read_dir(dir.join("prepisy")).unwrap().collect();
        assert_eq!(files.len(), 1);
        let ev = store.read_after(&s.id, 0, 1000).await.unwrap();
        assert!(
            ev.iter()
                .any(|e| e.kind == "session.compacted" && e.payload["removed_messages"] == 4)
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Plné okno se starým výstupem nástroje o `chars` znacích → (ořezání, shrnutí, tokeny po ořezání).
    async fn full_window(name: &str, chars: usize) -> (usize, usize, u64) {
        let dir = temp(name);
        let answer = |t: &str| vec![Ok(Delta::Text(t.into())), Ok(Delta::Done)];
        let (rt, _llm, store) = runtime(vec![answer("## Cíl\npráce"), answer("Hotovo.")], &dir).await;
        let mut c = cfg(PermissionMode::Ask);
        c.context = crate::ContextLimits {
            ctx_size: Some(100_000),
            compact_at_ratio: 0.75,
            compaction_prompt: Some("Shrň.".into()),
            compact_profile: "fast".into(),
            summary_slot: Some(1),
            subagent_slots: vec![],
            transcript_dir: None,
        };
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        s.messages.push(text_message(Role::User, "zadání"));
        for i in 0..10 {
            let mut ask = text_message(Role::Assistant, "čtu");
            ask.tool_calls = vec![golem_types::ToolCall {
                id: format!("t{i}"),
                name: "read".into(),
                arguments: json!({"path": "a.txt"}),
            }];
            let body = if i == 0 { "x".repeat(chars) } else { "krátké".into() };
            let mut result = text_message(Role::Tool, body);
            result.tool_call_id = Some(format!("t{i}"));
            s.messages.extend([ask, result]);
        }
        s.context_tokens = 75_500;
        s.counted_len = s.messages.len();
        let out = rt.run(&mut s, "pokračuj", &c).await;
        assert_eq!(out.stop, StopReason::Completed);
        let ev = store.read_after(&s.id, 0, 1000).await.unwrap();
        let count = |k: &str| ev.iter().filter(|e| e.kind == k).count();
        let after = ev.iter().find(|e| e.kind == "session.pruned").map_or(0, |e| e.payload["tokens_after"].as_u64().unwrap());
        let _ = std::fs::remove_dir_all(dir);
        (count("session.pruned"), count("session.compacted"), after)
    }

    #[tokio::test]
    async fn small_prune_goes_straight_to_summary() {
        // uvolní asi 1 000 tokenů: okno by se hned zase naplnilo → shrnout
        let (pruned, compacted, after) = full_window("prune-malo", 3_300).await;
        assert_eq!((pruned, compacted), (1, 1));
        assert!((67_000..75_000).contains(&after), "dřív by to stačilo: {after}");
        // uvolní asi 13 000 tokenů: shrnutí není potřeba
        let (pruned, compacted, after) = full_window("prune-dost", 40_000).await;
        assert_eq!((pruned, compacted), (1, 0));
        assert!(after < 67_000, "{after}");
        // nic k ořezání: shrnutí jako dosud
        assert_eq!(full_window("prune-nic", 10).await, (0, 1, 0));
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("golem-agent-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[tokio::test]
    async fn read_edit_flow_with_policy_and_events() {
        let dir = temp("flow");
        std::fs::write(dir.join("config.ini"), "port = 8080\n").unwrap();
        let (rt, llm, store) = runtime(
            vec![
                vec![
                    call("c1", "read", json!({"path": "config.ini"})),
                    Ok(Delta::Finish("tool_calls".into())),
                    Ok(Delta::Done),
                ],
                vec![
                    call(
                        "c2",
                        "edit",
                        json!({"path": "config.ini", "old_text": "8080", "new_text": "7800"}),
                    ),
                    Ok(Delta::Done),
                ],
                vec![
                    Ok(Delta::Text("Hotovo, port je 7800.".into())),
                    Ok(Delta::Finish("stop".into())),
                    Ok(Delta::Done),
                ],
            ],
            &dir,
        )
        .await;
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        let out = rt
            .run(
                &mut s,
                "změň port na 7800",
                &cfg(PermissionMode::AcceptEdits),
            )
            .await;
        assert_eq!(out.stop, StopReason::Completed);
        assert_eq!((out.turns, out.tool_calls, out.tool_errors), (3, 2, 0));
        assert_eq!(out.final_text, "Hotovo, port je 7800.");
        assert_eq!(
            std::fs::read_to_string(dir.join("config.ini")).unwrap(),
            "port = 7800\n"
        );
        // Historie: system, user, assistant(read), tool, assistant(edit), tool, assistant
        let roles: Vec<Role> = s.messages.iter().map(|m| m.role).collect();
        assert_eq!(
            roles,
            [
                Role::System,
                Role::User,
                Role::Assistant,
                Role::Tool,
                Role::Assistant,
                Role::Tool,
                Role::Assistant
            ]
        );
        // Model ve 3. tahu viděl výsledek editu
        {
            let seen = llm.seen.lock().unwrap();
            assert_eq!(seen.len(), 3);
            assert_eq!(seen[0].tools.len(), 10); // jádro včetně shell_job
        }
        store.verify_chain().await.unwrap();
        assert!(store.count().await.unwrap() >= 10);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn ask_without_approver_is_denied_and_model_is_told() {
        let dir = temp("ask");
        let (rt, llm, _) = runtime(
            vec![vec![
                call("c1", "write", json!({"path": "x.txt", "content": "a"})),
                Ok(Delta::Done),
            ]],
            &dir,
        )
        .await;
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        let out = rt
            .run(&mut s, "zapiš soubor", &cfg(PermissionMode::Ask))
            .await;
        assert_eq!(out.stop, StopReason::Completed); // 2. tah skriptu = "konec"
        assert!(!dir.join("x.txt").exists());
        let seen = llm.seen.lock().unwrap();
        let last = &seen[1].messages;
        let tool_msg = last.iter().rev().find(|m| m.role == Role::Tool).unwrap();
        assert!(
            matches!(&tool_msg.content[0], ContentPart::Text { text } if text.starts_with("ZAMÍTNUTO"))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn plan_mode_unknown_tool_invalid_json_and_truncation() {
        let dir = temp("misc");
        let (rt, llm, _) = runtime(
            vec![
                vec![
                    call("c1", "write", json!({"path": "p.txt", "content": "x"})),
                    call("c2", "teleport", json!({})),
                    Err(LlmError::InvalidToolCall("edit: {\"path\": ".into())),
                    Ok(Delta::Finish("length".into())),
                    Ok(Delta::Done),
                ],
                vec![Ok(Delta::Text("Plán: …".into())), Ok(Delta::Done)],
            ],
            &dir,
        )
        .await;
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        let out = rt.run(&mut s, "naplánuj", &cfg(PermissionMode::Plan)).await;
        assert_eq!(out.stop, StopReason::Completed);
        assert_eq!(
            (out.tool_calls, out.tool_errors, out.invalid_tool_calls),
            (2, 3, 1)
        );
        let seen = llm.seen.lock().unwrap();
        let texts: Vec<String> = seen[1]
            .messages
            .iter()
            .skip(2)
            .map(|m| match &m.content.first() {
                Some(ContentPart::Text { text }) => text.clone(),
                _ => String::new(),
            })
            .collect();
        let all = texts.join("\n");
        assert!(all.contains("režim plan"), "{all}");
        assert!(all.contains("\"teleport\" neexistuje"), "{all}");
        assert!(all.contains("nevalidní JSON"), "{all}");
        assert!(all.contains("useknuta"), "{all}");
        let _ = std::fs::remove_dir_all(dir);
    }

    fn user_notes(s: &Session) -> Vec<String> {
        s.messages
            .iter()
            .filter(|m| m.role == Role::User)
            .flat_map(|m| m.content.iter())
            .filter_map(|p| match p {
                ContentPart::Text { text } if text.starts_with("[runtime]") => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    fn text_turn(t: &str) -> Vec<Result<Delta, LlmError>> {
        vec![Ok(Delta::Text(t.into())), Ok(Delta::Done)]
    }

    /// Slib akce bez nástroje → výzva „proveď to“; nejvýš `stall_nudges`× za běh.
    #[tokio::test]
    async fn stall_nudge_returns_agent_to_work_with_limit() {
        let dir = temp("nudge");
        let turns = vec![
            text_turn("Kód je napsaný. Teď spustím testy:"),
            text_turn(""),
            text_turn("Nejdřív ověřím výstup…"),
        ];
        let (mut rt, _, _) = runtime(turns, &dir).await;
        rt.guards = Guards::default();
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        let out = rt.run(&mut s, "úkol", &cfg(PermissionMode::Ask)).await;
        assert!(matches!(out.stop, StopReason::Completed), "{:?}", out.stop);
        assert_eq!(out.turns, 3);
        let notes = user_notes(&s);
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes[0].contains("nezavolal jsi nástroj") && notes[1].contains("prázdná"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Bez limitu (`max_turns` 0) dlouhá úloha doběhne; dřív ji okno utnulo po 40 krocích.
    #[tokio::test]
    async fn long_task_without_turn_limit_finishes() {
        let dir = temp("dlouha");
        let mut turns: Vec<_> = (0..60)
            .map(|i| {
                std::fs::write(dir.join(format!("{i}.txt")), i.to_string()).unwrap();
                vec![call(&format!("r{i}"), "read", json!({"path": format!("{i}.txt")})), Ok(Delta::Done)]
            })
            .collect();
        turns.push(text_turn("Hotovo."));
        let (rt, _, _) = runtime(turns, &dir).await;
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        let out = rt.run(&mut s, "přečti vše", &RunConfig { max_turns: 0, ..cfg(PermissionMode::Auto) }).await;
        assert!(matches!(out.stop, StopReason::Completed), "{:?}", out.stop);
        assert_eq!((out.turns, out.final_text.as_str()), (61, "Hotovo."));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Konec po zápisu kódu bez spuštění → výzva ověřit (nejvýš 2×); spuštění testu ji ruší.
    #[tokio::test]
    async fn verify_on_stop_after_unverified_code_change() {
        let dir = temp("verify");
        let write = || {
            vec![
                call(
                    "w",
                    "write",
                    json!({"path": "app.py", "content": "print(1)\n"}),
                ),
                Ok(Delta::Done),
            ]
        };
        let turns = vec![
            write(),
            text_turn("Hotovo, app.py je napsaný."),
            text_turn("Ověřit to nejde."),
            text_turn("Opravdu hotovo."),
        ];
        let (mut rt, _, _) = runtime(turns, &dir).await;
        rt.guards = Guards {
            plan_gate: false,
            ..Guards::default()
        };
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        let out = rt
            .run(&mut s, "napiš app.py", &cfg(PermissionMode::AcceptEdits))
            .await;
        assert_eq!(out.turns, 4);
        assert_eq!(out.final_text, "Opravdu hotovo.");
        let notes = user_notes(&s);
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes[0].contains("(app.py)") && notes[0].contains("neproběhlo"));

        // README se nespouští → žádná výzva
        let dir2 = temp("verify-doc");
        let turns = vec![
            vec![
                call(
                    "w",
                    "write",
                    json!({"path": "README.md", "content": "# x\n"}),
                ),
                Ok(Delta::Done),
            ],
            text_turn("Hotovo."),
        ];
        let (mut rt, _, _) = runtime(turns, &dir2).await;
        rt.guards = Guards::default();
        let mut s = Session::new("systém".into(), ToolContext::new(&dir2));
        let out = rt
            .run(&mut s, "readme", &cfg(PermissionMode::AcceptEdits))
            .await;
        assert_eq!(out.turns, 2);
        assert!(user_notes(&s).is_empty());
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(dir2);
    }

    /// Nedokončený úkol z dřívějška: nová zpráva dostane poznámku, kroky se vyprázdní a konec
    /// běhu se na ně už neptá. Po dokončené práci se nic nepřidává.
    #[tokio::test]
    async fn unfinished_task_does_not_leak_into_the_next_one() {
        let dir = temp("leftover");
        let plan = |status: &str| json!({"items": [{"text": "stáhnout playlist", "status": status}]});
        let turns = vec![
            vec![call("t1", "todo", plan("in_progress")), Ok(Delta::Done)],
            // nový úkol: zápis souboru, bez vlastního seznamu
            vec![call("w", "write", json!({"path": "a.txt", "content": "x"})), Ok(Delta::Done)],
            text_turn("Hotovo."),
            text_turn("Není zač."),
        ];
        let (mut rt, _, store) = runtime(turns, &dir).await;
        rt.tools.add(Arc::new(golem_tools::todo::TodoTool::new()));
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        let mut c = cfg(PermissionMode::AcceptEdits);
        let full = c.max_turns;
        c.max_turns = 1;
        rt.run(&mut s, "stáhni playlist", &c).await;
        assert!(s.interrupted() && s.tool_ctx.todos.len() == 1);
        c.max_turns = full;
        let out = rt.run(&mut s, "ulož a.txt", &c).await;
        assert_eq!((out.turns, out.stop), (2, StopReason::Completed));
        assert!(s.tool_ctx.todos.is_empty());
        rt.run(&mut s, "díky", &c).await;
        let said: Vec<String> = store
            .read_after(&s.id, 0, 1000)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "message.user")
            .map(|e| e.payload["text"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(said.len(), 3);
        assert!(said[1].starts_with("[runtime] Předchozí úkol") && said[1].contains("- stáhnout playlist"), "{}", said[1]);
        assert_eq!(user_prompt_text(&said[1]), "ulož a.txt");
        assert_eq!((said[0].as_str(), said[2].as_str()), ("stáhni playlist", "díky"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Brána plánu: první zápis kódu bez `todo` se vrátí, s plánem projde.
    #[tokio::test]
    async fn plan_gate_requires_todo_before_first_code_write() {
        let dir = temp("plangate");
        let write = |id: &str| {
            vec![
                call(
                    id,
                    "write",
                    json!({"path": "app.py", "content": "print(1)\n"}),
                ),
                Ok(Delta::Done),
            ]
        };
        let plan = json!({"items": [
            {"text": "funkce – hotovo, když: vrací 1", "status": "in_progress"},
            {"text": "CLI – hotovo, když: tiskne 1", "status": "pending"},
            {"text": "ověření – hotovo, když: python app.py vypíše 1", "status": "pending"},
        ]});
        let turns = vec![
            write("w1"),
            vec![call("t", "todo", plan), Ok(Delta::Done)],
            write("w2"),
            text_turn("Hotovo."),
        ];
        let (mut rt, _, _) = runtime(turns, &dir).await;
        rt.tools.add(Arc::new(golem_tools::todo::TodoTool::new()));
        rt.guards = Guards {
            verify_on_stop: false,
            ..Guards::default()
        };
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        let out = rt
            .run(&mut s, "napiš app.py", &cfg(PermissionMode::AcceptEdits))
            .await;
        assert_eq!(out.turns, 4, "{:?}", out.stop);
        let tool_texts: Vec<String> = s
            .messages
            .iter()
            .filter(|m| m.role == Role::Tool)
            .flat_map(|m| m.content.iter())
            .filter_map(|p| match p {
                ContentPart::Text { text } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert!(
            tool_texts[0].starts_with("ZATÍM NEZAPSÁNO"),
            "{tool_texts:?}"
        );
        assert!(dir.join("app.py").exists());
        assert_eq!(s.plan_gate_blocks, 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Cizí jméno nástroje a aliasy argumentů se opraví, místo aby volání selhalo.
    #[tokio::test]
    async fn tool_name_and_args_are_repaired() {
        let dir = temp("repair");
        std::fs::write(dir.join("a.txt"), "obsah souboru\n").unwrap();
        let turns = vec![
            vec![
                call(
                    "r",
                    "read_file",
                    json!({"file_path": "a.txt", "offset": "1"}),
                ),
                Ok(Delta::Done),
            ],
            text_turn("Přečteno."),
        ];
        let (rt, _, store) = runtime(turns, &dir).await;
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        let out = rt.run(&mut s, "čti", &cfg(PermissionMode::Ask)).await;
        assert_eq!(out.tool_errors, 0, "{:?}", s.messages);
        let tool_text = s
            .messages
            .iter()
            .find(|m| m.role == Role::Tool)
            .map(|m| format!("{:?}", m.content))
            .unwrap();
        assert!(tool_text.contains("obsah souboru"), "{tool_text}");
        let evs = store.read_after(&s.id, 0, 1000).await.unwrap();
        let repaired = evs
            .iter()
            .filter(|e| e.kind == "tool.call.repaired")
            .count();
        assert_eq!(repaired, 2, "jméno + argumenty");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Stream přerušený uprostřed tahu → tah se zopakuje; UI dostane, kolik znaků zahodit,
    /// a do historie jde jen odpověď z úspěšného pokusu.
    #[tokio::test]
    async fn interrupted_stream_retries_model_turn() {
        let dir = temp("retry");
        let turns = vec![
            vec![
                Ok(Delta::Reasoning("úvaha".into())),
                Ok(Delta::Text("Čtu sou".into())),
                Err(LlmError::Connection("error decoding response body".into())),
            ],
            text_turn("Hotovo."),
        ];
        let (rt, llm, store) = runtime(turns, &dir).await;
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        let out = rt.run(&mut s, "úkol", &cfg(PermissionMode::Ask)).await;
        assert!(matches!(out.stop, StopReason::Completed), "{:?}", out.stop);
        assert_eq!(out.turns, 1);
        assert_eq!(llm.seen.lock().unwrap().len(), 2);
        let answer = format!("{:?}", s.messages.last().unwrap().content);
        assert!(
            answer.contains("Hotovo.") && !answer.contains("Čtu sou"),
            "{answer}"
        );
        let evs = store.read_after(&s.id, 0, 1000).await.unwrap();
        let retry: Vec<_> = evs.iter().filter(|e| e.kind == "model.retry").collect();
        assert_eq!(retry.len(), 1);
        assert_eq!(retry[0].payload["attempt"], 1);
        assert_eq!(retry[0].payload["discard"]["text_chars"], 7);
        assert_eq!(retry[0].payload["discard"]["reasoning_chars"], 5);
        assert!(!evs.iter().any(|e| e.kind == "model.error"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Opakuje se nejvýš `model_retries`×; chyba požadavku (HTTP 400) se neopakuje vůbec.
    #[tokio::test]
    async fn model_retry_has_limit_and_skips_request_errors() {
        let dir = temp("retry-limit");
        let broken = || vec![Err(LlmError::Connection("stream skončil předčasně".into()))];
        let (rt, llm, _) = runtime((0..10).map(|_| broken()).collect(), &dir).await;
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        let out = rt.run(&mut s, "úkol", &cfg(PermissionMode::Ask)).await;
        assert!(matches!(out.stop, StopReason::Error(_)), "{:?}", out.stop);
        let retries = rt.guards.model_retries as usize;
        assert_eq!(
            llm.seen.lock().unwrap().len(),
            1 + retries,
            "1 pokus + opakování"
        );

        let bad = vec![vec![Err(LlmError::Http {
            status: 400,
            body: "context exceeded".into(),
        })]];
        let (rt, llm, _) = runtime(bad, &dir).await;
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        let out = rt.run(&mut s, "úkol", &cfg(PermissionMode::Ask)).await;
        assert!(matches!(out.stop, StopReason::Error(_)), "{:?}", out.stop);
        assert_eq!(llm.seen.lock().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn stuck_detector_stops_repeated_failing_call() {
        let dir = temp("stuck");
        let failing = || {
            vec![
                call("c", "read", json!({"path": "neni.txt"})),
                Ok(Delta::Done),
            ]
        };
        // výchozí pojistky: varování od 2. stejné chyby, zastavení na 4.
        let mut turns: Vec<_> = (0..4).map(|_| failing()).collect();
        turns.push(vec![
            Ok(Delta::Text("Shrnutí: soubor neexistuje.".into())),
            Ok(Delta::Done),
        ]);
        let (rt, llm, _) = runtime(turns, &dir).await;
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        let out = rt.run(&mut s, "čti", &cfg(PermissionMode::Ask)).await;
        assert!(matches!(out.stop, StopReason::Stuck(_)), "{:?}", out.stop);
        assert_eq!(out.turns, 4);
        let warned = s.messages.iter().any(|m| {
            m.role == Role::Tool
                && m.content.iter().any(
                    |p| matches!(p, ContentPart::Text { text } if text.contains("opakuje už 2×")),
                )
        });
        assert!(warned, "chybí varování před zastavením");
        // stop + reflexe: závěrečný tah bez nástrojů
        assert_eq!(out.final_text, "Shrnutí: soubor neexistuje.");
        assert!(llm.seen.lock().unwrap().last().unwrap().tools.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Schválí všechno.
    struct AllowAll;
    #[async_trait]
    impl Approver for AllowAll {
        async fn approve(&self, _req: &ApprovalRequest) -> bool {
            true
        }
    }

    /// Trvalý souhlas z nastavení nahradí jen výchozí dotaz; pravidlo „ptát se“ i „zakázat“ platí dál.
    #[tokio::test]
    async fn standing_approval_replaces_only_the_default_question() {
        struct Porada(golem_tools::ToolSpec);
        #[async_trait]
        impl golem_tools::Tool for Porada {
            fn spec(&self) -> &golem_tools::ToolSpec {
                &self.0
            }
            fn standing_approval(&self, args: &Value) -> Option<String> {
                (args["ok"] == true).then(|| "nastavení".into())
            }
            async fn run(
                &self,
                _: Value,
                _: &mut ToolContext,
            ) -> Result<golem_tools::ToolOutput, golem_tools::ToolError> {
                Ok(golem_tools::ToolOutput::text(true, "rada zní"))
            }
        }
        // (pravidlo, platí v pravidlech persony, souhlas z nastavení, proběhne)
        for (rule, persona, ok, runs) in [
            ("", false, true, true),
            ("", false, false, false),
            ("ask", false, true, false),
            ("deny", false, true, false),
            ("ask", true, true, false),
            ("deny", true, true, false),
        ] {
            let dir = temp(&format!("standing-{rule}{persona}{ok}"));
            let turns = vec![
                vec![call("a", "porada", json!({"ok": ok})), Ok(Delta::Done)],
                vec![Ok(Delta::Text("Hotovo.".into())), Ok(Delta::Done)],
            ];
            let (mut rt, _, _) = runtime(turns, &dir).await;
            if !rule.is_empty() {
                std::fs::create_dir_all(dir.join("config/policy")).unwrap();
                let text = format!(
                    "version = 1\ndefault = \"ask\"\n[[rule]]\nid = \"moje\"\ntool = \"porada\"\naction = \"{rule}\"\n"
                );
                std::fs::write(dir.join("config/policy/default.toml"), text).unwrap();
                let rules = Arc::new(golem_policy::load_policy(&dir, &dir).unwrap());
                if persona {
                    rt.policy_profile = Some(rules);
                } else {
                    rt.policy = rules;
                }
            }
            rt.tools.add(Arc::new(Porada(golem_tools::ToolSpec {
                name: "porada".into(),
                description: String::new(),
                input_schema: json!({"type": "object"}),
                risk: golem_types::Risk::Medium,
                read_only: true,
                taints_context: false,
                core: true,
                timeout_s: 10,
                gpu_lease: None,
            })));
            let mut s = Session::new("systém".into(), ToolContext::new(&dir));
            rt.run(&mut s, "poraď se", &cfg(PermissionMode::Ask)).await;
            let has = |p: &ContentPart| matches!(p, ContentPart::Text { text } if text.contains("rada zní"));
            assert_eq!(s.messages.iter().any(|m| m.content.iter().any(has)), runs, "{rule} {persona} {ok}");
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// Po úkolu nástroje uklidí a vědí, jestli Golem něco upravil a jestli uživatel chtěl něco vidět.
    #[tokio::test]
    async fn tools_tidy_up_after_every_task() {
        type Seen = Arc<Mutex<Vec<(bool, bool)>>>;
        struct Tidy(golem_tools::ToolSpec, Seen);
        #[async_trait]
        impl golem_tools::Tool for Tidy {
            fn spec(&self) -> &golem_tools::ToolSpec {
                &self.0
            }
            async fn run(&self, _: Value, _: &mut ToolContext) -> Result<ToolOutput, ToolError> {
                Ok(ToolOutput::text(true, ""))
            }
            async fn task_over(&self, ctx: &ToolContext) {
                self.1.lock().unwrap().push((ctx.edited, ctx.asked_to_show));
            }
        }
        let dir = temp("uklid");
        let write = |f: &str| vec![call("a", "write", json!({"path": f, "content": "<p>1</p>"})), Ok(Delta::Done)];
        let done = || vec![Ok(Delta::Text("Hotovo.".into())), Ok(Delta::Done)];
        let (mut rt, _, _) = runtime(vec![write("a.html"), done(), write("b.html"), done(), done()], &dir).await;
        let seen = Seen::default();
        let mut spec = golem_tools::fs::ReadTool::new().spec().clone();
        spec.name = "uklid".into();
        rt.tools.add(Arc::new(Tidy(spec, seen.clone())));
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        for text in ["udělej stránku", "udělej druhou a pak mi ji otevři", "díky"] {
            rt.run(&mut s, text, &cfg(PermissionMode::Auto)).await;
        }
        assert_eq!(*seen.lock().unwrap(), [(true, false), (true, true), (false, false)]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Nástroj, který čte cizí obsah, relaci označí; vlastní stránka z projektu ne.
    #[tokio::test]
    async fn own_page_keeps_the_session_clean() {
        struct Web(golem_tools::ToolSpec);
        #[async_trait]
        impl golem_tools::Tool for Web {
            fn spec(&self) -> &golem_tools::ToolSpec {
                &self.0
            }
            async fn run(&self, args: Value, _: &mut ToolContext) -> Result<ToolOutput, ToolError> {
                let mut out = ToolOutput::text(true, "stránka");
                out.own_file = args["own"] == true;
                out.tainted = args["tainted"] == true;
                Ok(out)
            }
        }
        let dir = temp("vlastni-stranka");
        let mut spec = golem_tools::fs::ReadTool::new().spec().clone();
        spec.name = "web".into();
        spec.taints_context = true;
        for (own, tainted, expected) in [(true, false, false), (false, false, true), (false, true, true), (true, true, true)] {
            let turns = vec![
                vec![call("a", "web", json!({"own": own, "tainted": tainted})), Ok(Delta::Done)],
                vec![Ok(Delta::Text("Hotovo.".into())), Ok(Delta::Done)],
            ];
            let (mut rt, _, _) = runtime(turns, &dir).await;
            rt.tools.add(Arc::new(Web(spec.clone())));
            let mut s = Session::new("systém".into(), ToolContext::new(&dir));
            rt.run(&mut s, "zkontroluj stránku", &cfg(PermissionMode::Auto)).await;
            assert!(s.messages.iter().any(|m| format!("{:?}", m.content).contains("stránka")));
            assert_eq!(s.tainted, expected, "{own} {tainted}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Než smyčka skončí, dostane model jednou pokyn zeptat se poradce; podruhé už se zastaví.
    #[tokio::test]
    async fn stuck_agent_is_sent_to_the_advisor_once() {
        struct Advisor(golem_tools::ToolSpec);
        #[async_trait]
        impl golem_tools::Tool for Advisor {
            fn spec(&self) -> &golem_tools::ToolSpec {
                &self.0
            }
            fn wants_history(&self) -> bool {
                true
            }
            async fn run(
                &self,
                _: Value,
                ctx: &mut ToolContext,
            ) -> Result<golem_tools::ToolOutput, golem_tools::ToolError> {
                let seen = ctx.history.as_deref().unwrap_or("").contains("neni.txt");
                Ok(golem_tools::ToolOutput::text(true, format!("rada, historie: {seen}")))
            }
        }
        let dir = temp("advisor");
        let failing = || vec![call("c", "read", json!({"path": "neni.txt"})), Ok(Delta::Done)];
        let mut turns: Vec<_> = (0..4).map(|_| failing()).collect();
        turns.push(vec![call("a", "advisor", json!({"reason": "stuck"})), Ok(Delta::Done)]);
        turns.extend((0..4).map(|_| failing()));
        turns.push(vec![Ok(Delta::Text("Nejde to.".into())), Ok(Delta::Done)]);
        let (mut rt, _, _) = runtime(turns, &dir).await;
        let spec = golem_tools::ToolSpec {
            name: ADVISOR.into(),
            description: String::new(),
            input_schema: json!({"type": "object"}),
            risk: golem_types::Risk::Medium,
            read_only: true,
            taints_context: false,
            core: true,
            timeout_s: 10,
            gpu_lease: None,
        };
        rt.tools.add(Arc::new(Advisor(spec)));
        rt.approver = Arc::new(AllowAll);
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        let out = rt.run(&mut s, "čti", &cfg(PermissionMode::Ask)).await;
        let count = |needle: &str| {
            let has = |p: &ContentPart| matches!(p, ContentPart::Text { text } if text.contains(needle));
            s.messages.iter().filter(|m| m.content.iter().any(has)).count()
        };
        assert_eq!(count("Teď zavolej nástroj `advisor`"), 1);
        assert_eq!(count("rada, historie: true"), 1);
        assert!(matches!(out.stop, StopReason::Stuck(_)), "{:?}", out.stop);
        assert_eq!(out.turns, 9);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `task`: subagent dostane vlastní relaci, jen své nástroje a vrátí shrnutí; relace rodiče
    /// na ni odkazuje (`subagent.started`). Bez pravidla policy je `task` zamítnut.
    #[tokio::test]
    async fn task_tool_runs_context_subagent() {
        let dir = std::env::temp_dir().join(format!("golem-task-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "ahoj").unwrap();
        // dočasný kořen GOLEMu: skutečná policy + pravidlo pro `task`
        let golem = golem_tools::normalize_path(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../.."
        )));
        let policy_text =
            std::fs::read_to_string(golem.join("config/policy/default.toml")).unwrap();
        let root = dir.join("golem-root");
        std::fs::create_dir_all(root.join("config/policy")).unwrap();
        std::fs::write(
            root.join("config/policy/default.toml"),
            format!("{policy_text}\n[[rule]]\nid = \"t\"\ntool = \"task\"\naction = \"allow\"\n"),
        )
        .unwrap();
        let agents_dir = golem.join("config/agents");
        let (agents, _) = crate::subagent::load_agents(&[agents_dir]);

        let turns = vec![
            vec![
                call(
                    "m1",
                    "task",
                    json!({"agent": "planner", "prompt": "Co je v a.txt?"}),
                ),
                Ok(Delta::Done),
            ],
            vec![
                call("s1", "read", json!({"path": "a.txt"})),
                Ok(Delta::Done),
            ],
            vec![
                Ok(Delta::Text("Shrnutí: a.txt obsahuje ahoj.".into())),
                Ok(Delta::Done),
            ],
            vec![Ok(Delta::Text("Hotovo.".into())), Ok(Delta::Done)],
            // druhý běh: agent s izolací worktree se odmítne
            vec![
                call("m2", "task", json!({"agent": "coder", "prompt": "uprav"})),
                Ok(Delta::Done),
            ],
            vec![Ok(Delta::Text("Dobře.".into())), Ok(Delta::Done)],
        ];
        let (mut rt, llm, store) = runtime(turns, &dir).await;
        rt.policy = Arc::new(golem_policy::load_policy(&root, &dir).unwrap());
        let sub = crate::subagent::SubagentEnv {
            llm: rt.llm.clone(),
            policy: rt.policy.clone(),
            approver: rt.approver.clone(),
            store: rt.store.clone(),
            bus: rt.bus.clone(),
            tools: ToolRegistry::core(),
            agents,
            prompt: Arc::new(|def, tools, _, _| {
                format!("Role {} · nástroje {}", def.name, tools.join(","))
            }),
            limits: crate::ContextLimits::default(),
            slots: crate::subagent::SlotPool::new(vec![1]),
            worktrees_dir: None,
            policy_for: None,
            hooks: Arc::new(HookSet::empty()),
            background: Arc::new(BackgroundTasks::new()),
            guards: Guards::off(),
            spelling: None,
        };
        rt.tools
            .add(Arc::new(crate::subagent::TaskTool::new(Arc::new(sub))));
        let mut s = Session::new("sys".into(), ToolContext::new(&dir));
        let out = rt
            .run(&mut s, "zjisti obsah", &cfg(PermissionMode::AcceptEdits))
            .await;
        assert_eq!(out.final_text, "Hotovo.");
        assert_eq!(out.tool_errors, 0);

        // výsledek nástroje task = shrnutí subagenta
        let result = s
            .messages
            .iter()
            .find(|m| m.role == Role::Tool)
            .map(|m| format!("{:?}", m.content))
            .unwrap();
        assert!(
            result.contains("Subagent planner") && result.contains("obsahuje ahoj"),
            "{result}"
        );

        // subagent: vlastní prompt, jen své nástroje (bez task/write), slot 1
        let sub_req = llm.seen.lock().unwrap()[1].clone();
        assert_eq!(sub_req.slot, Some(1));
        let names: Vec<String> = sub_req
            .tools
            .iter()
            .map(|t| t["function"]["name"].as_str().unwrap_or("").to_string())
            .collect();
        assert!(names.contains(&"read".to_string()), "{names:?}");
        assert!(
            !names
                .iter()
                .any(|n| n == "task" || n == "write" || n == "shell"),
            "{names:?}"
        );
        assert!(format!("{:?}", sub_req.messages[0].content).contains("Role planner"));

        // relace rodiče odkazuje na relaci subagenta, ta obsahuje jeho read
        let parent = store.read_after(&s.id, 0, 1000).await.unwrap();
        let link = parent
            .iter()
            .find(|e| e.kind == "subagent.started")
            .expect("subagent.started");
        let child = golem_types::SessionId(link.payload["session"].as_str().unwrap().into());
        let child_events = store.read_after(&child, 0, 1000).await.unwrap();
        assert!(child_events.iter().any(|e| e.kind == "tool.call.finished"
            && e.payload["tool"] == "read"
            && e.agent_id.as_ref().is_some_and(|a| a.0 == "sub:planner")));

        // worktree agent → odmítnut s vysvětlením
        let out = rt
            .run(&mut s, "uprav kód", &cfg(PermissionMode::AcceptEdits))
            .await;
        assert_eq!(out.final_text, "Dobře.");
        let last_tool = s
            .messages
            .iter()
            .rev()
            .find(|m| m.role == Role::Tool)
            .map(|m| format!("{:?}", m.content))
            .unwrap();
        assert!(last_tool.contains("izolaci Worktree"), "{last_tool}");

        // bez pravidla policy je task zamítnut (kopie policy bez pravidel pro `task`)
        let without = policy_text
            .replace("\r\n", "\n")
            .replace("tool = \"task\"", "tool = \"task_disabled\"");
        let bare = dir.join("golem-bare");
        std::fs::create_dir_all(bare.join("config/policy")).unwrap();
        std::fs::write(bare.join("config/policy/default.toml"), without).unwrap();
        rt.policy = Arc::new(golem_policy::load_policy(&bare, &dir).unwrap());
        llm.turns.lock().unwrap().extend([
            vec![
                call("m3", "task", json!({"agent": "planner", "prompt": "x"})),
                Ok(Delta::Done),
            ],
            vec![Ok(Delta::Text("ok".into())), Ok(Delta::Done)],
        ]);
        let before = llm.seen.lock().unwrap().len();
        rt.run(&mut s, "znovu", &cfg(PermissionMode::AcceptEdits))
            .await;
        assert_eq!(
            llm.seen.lock().unwrap().len() - before,
            2,
            "subagent se nespustil"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Model pro paralelní test: hlavní agent spustí 3 coder subagenty (worktree), pak přenese
    /// jejich změny; subagent zapíše soubor ze zadání. Měří souběh a sloty požadavků.
    struct ParallelLlm {
        in_flight: std::sync::atomic::AtomicUsize,
        max_in_flight: std::sync::atomic::AtomicUsize,
        sub_slots: Mutex<Vec<Option<u32>>>,
    }

    fn last_text(req: &ChatRequest) -> (Role, String) {
        let m = req.messages.last().unwrap();
        let t = m
            .content
            .iter()
            .filter_map(|c| match c {
                ContentPart::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        (m.role, t)
    }

    #[async_trait]
    impl LlmBackend for ParallelLlm {
        fn name(&self) -> &str {
            "parallel"
        }
        async fn chat_stream(
            &self,
            req: ChatRequest,
        ) -> Result<BoxStream<'static, Result<Delta, LlmError>>, LlmError> {
            use std::sync::atomic::Ordering::SeqCst;
            let system = format!("{:?}", req.messages[0].content);
            let (role, text) = last_text(&req);
            let deltas = if system.contains("Role coder") {
                self.sub_slots.lock().unwrap().push(req.slot);
                let now = self.in_flight.fetch_add(1, SeqCst) + 1;
                self.max_in_flight.fetch_max(now, SeqCst);
                // počkat na všechny tři: worktree se na vytíženém počítači zakládá různě dlouho
                for _ in 0..1000 {
                    if self.max_in_flight.load(SeqCst) >= 3 {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                self.in_flight.fetch_sub(1, SeqCst);
                if role == Role::Tool {
                    vec![Ok(Delta::Text("Zapsáno.".into())), Ok(Delta::Done)]
                } else {
                    // zadání: „zapiš <soubor> obsah <text>“
                    let task = text
                        .split("Zadání od hlavního agenta:\n")
                        .nth(1)
                        .unwrap_or("");
                    let mut w = task.split_whitespace();
                    let file = w.nth(1).unwrap_or("x.txt").to_string();
                    // TOML musí být platný, jinak ho `write` odmítne ještě před policy
                    let content = if file.ends_with(".toml") {
                        "x = \"od subagenta\"\n"
                    } else {
                        "od subagenta\n"
                    };
                    vec![
                        call("w", "write", json!({"path": file, "content": content})),
                        Ok(Delta::Done),
                    ]
                }
            } else if role == Role::User {
                let files = ["b1.txt", "b2.txt", "golem-root/config/policy/extra.toml"];
                let mut d: Vec<_> = files
                    .iter()
                    .enumerate()
                    .map(|(i, f)| {
                        call(
                            &format!("t{i}"),
                            "task",
                            json!({"agent": "coder", "prompt": format!("zapiš {f} obsah x")}),
                        )
                    })
                    .collect();
                d.push(Ok(Delta::Done));
                d
            } else {
                // po výsledcích task: přenést všechny větve, pak konec
                let branches: Vec<String> = req
                    .messages
                    .iter()
                    .filter(|m| m.role == Role::Tool)
                    .flat_map(|m| {
                        m.content.iter().filter_map(|c| match c {
                            ContentPart::Text { text } => Some(text.clone()),
                            _ => None,
                        })
                    })
                    .filter_map(|t| {
                        t.split("\"branch\": \"")
                            .nth(1)
                            .map(|r| r.split('"').next().unwrap_or("").to_string())
                    })
                    .collect();
                let merged = req.messages.iter().any(|m| {
                    format!("{:?}", m.content).contains("Přeneseno do projektu")
                        || format!("{:?}", m.content).contains("ZAMÍTNUTO")
                });
                if merged || branches.is_empty() {
                    vec![Ok(Delta::Text("Hotovo.".into())), Ok(Delta::Done)]
                } else {
                    let mut d: Vec<_> = branches
                        .iter()
                        .enumerate()
                        .map(|(i, b)| {
                            call(&format!("m{i}"), "subagent_merge", json!({"branch": b}))
                        })
                        .collect();
                    d.push(Ok(Delta::Done));
                    d
                }
            };
            Ok(stream::iter(deltas).boxed())
        }
        async fn slot_save(&self, _: u32, _: &str) -> Result<(), LlmError> {
            Ok(())
        }
        async fn slot_restore(&self, _: u32, _: &str) -> Result<(), LlmError> {
            Ok(())
        }
        async fn tokenize_count(&self, t: &str) -> Result<usize, LlmError> {
            Ok(t.len() / 4)
        }
    }

    /// 3 worktree subagenti paralelně (každý svůj slot), změny se přenesou bez kolizí; zápis
    /// do chráněného jádra projde ve worktree, ale `subagent_merge` ho do projektu nepustí.
    /// Plná cesta bez zkrácených názvů (`RUNNER~1`); kořen projektu ji má v provozu vždy.
    fn long(dir: &std::path::Path) -> std::path::PathBuf {
        let full = dir.canonicalize().unwrap();
        let text = full.to_string_lossy();
        text.strip_prefix(r"\\?\").unwrap_or(&text).into()
    }

    #[tokio::test]
    async fn parallel_worktree_subagents_merge_without_collisions() {
        let dir = std::env::temp_dir().join(format!("golem-par-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = long(&dir);
        let golem = golem_tools::normalize_path(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../.."
        )));
        // projekt = git repo, uvnitř dočasný kořen GOLEMu (scénář vývoje GOLEMu samotného)
        let policy_text =
            std::fs::read_to_string(golem.join("config/policy/default.toml")).unwrap();
        let root = dir.join("golem-root");
        std::fs::create_dir_all(root.join("config/policy")).unwrap();
        std::fs::write(
            root.join("config/policy/default.toml"),
            format!(
                "{policy_text}\n[[rule]]\nid = \"t\"\ntool = \"task|subagent_merge\"\naction = \"allow\"\n"
            ),
        )
        .unwrap();
        std::fs::write(dir.join("a.txt"), "ahoj\n").unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["add", "-A"],
            vec![
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@localhost",
                "commit",
                "-q",
                "-m",
                "init",
            ],
        ] {
            assert!(golem_tools::git::git(&dir, &args).await.unwrap().ok);
        }
        let policy_before =
            std::fs::read_to_string(root.join("config/policy/default.toml")).unwrap();

        let llm = Arc::new(ParallelLlm {
            in_flight: Default::default(),
            max_in_flight: Default::default(),
            sub_slots: Mutex::new(vec![]),
        });
        let store = Arc::new(golem_store::SqliteStore::in_memory().await.unwrap());
        let policy = Arc::new(golem_policy::load_policy(&root, &dir).unwrap());
        let (agents, _) = crate::subagent::load_agents(&[golem.join("config/agents")]);
        let factory_root = root.clone();
        let sub = crate::subagent::SubagentEnv {
            llm: llm.clone(),
            policy: policy.clone(),
            approver: Arc::new(DenyAll),
            store: Some(store.clone()),
            bus: EventBus::new(1024),
            tools: ToolRegistry::core(),
            agents,
            prompt: Arc::new(|def, tools, _, root| {
                format!(
                    "Role {} · nástroje {} · {}",
                    def.name,
                    tools.join(","),
                    root.display()
                )
            }),
            limits: crate::ContextLimits::default(),
            slots: crate::subagent::SlotPool::new(vec![1, 2, 3]),
            worktrees_dir: Some(dir.join("data-worktrees")),
            policy_for: Some(Arc::new(move |p: &std::path::Path| {
                golem_policy::load_policy(&factory_root, p)
                    .map(Arc::new)
                    .map_err(|e| e.to_string())
            })),
            hooks: Arc::new(HookSet::empty()),
            background: Arc::new(BackgroundTasks::new()),
            guards: Guards::off(),
            spelling: None,
        };
        let mut tools = ToolRegistry::core();
        tools.add(Arc::new(crate::subagent::TaskTool::new(Arc::new(sub))));
        tools.add(Arc::new(crate::subagent::SubagentMergeTool::new(
            policy.clone(),
            Arc::new(DenyAll),
        )));
        let rt = AgentRuntime {
            llm: llm.clone(),
            tools,
            policy,
            approver: Arc::new(DenyAll),
            store: Some(store.clone()),
            bus: EventBus::new(1024),
            agent_id: AgentId("main".into()),
            hooks: Arc::new(HookSet::empty()),
            background: Arc::new(BackgroundTasks::new()),
            policy_profile: None,
            guards: Guards::off(),
            spelling: None,
            memory: None,
        };
        let mut s = Session::new("sys".into(), ToolContext::new(&dir));
        let out = rt
            .run(&mut s, "udělej to", &cfg(PermissionMode::AcceptEdits))
            .await;
        assert_eq!(out.final_text, "Hotovo.", "{:?}", out.stop);

        // souběh: všichni tři naráz, každý jiný slot (čas celku závisí na git operacích)
        use std::sync::atomic::Ordering::SeqCst;
        assert_eq!(llm.max_in_flight.load(SeqCst), 3);
        let mut slots: Vec<u32> = llm
            .sub_slots
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .copied()
            .collect();
        slots.sort();
        slots.dedup();
        assert_eq!(slots, vec![1, 2, 3]);

        // přeneseno bez kolizí; jádro ne (policy projektu ho zamítla), projekt beze změny tam
        let read = |p: &str| {
            std::fs::read_to_string(dir.join(p))
                .unwrap()
                .replace("\r\n", "\n")
        };
        assert_eq!(read("b1.txt"), "od subagenta\n");
        assert_eq!(read("b2.txt"), "od subagenta\n");
        assert_eq!(
            std::fs::read_to_string(root.join("config/policy/default.toml")).unwrap(),
            policy_before
        );
        assert!(!root.join("config/policy/extra.toml").exists());
        let tool_texts: Vec<String> = s
            .messages
            .iter()
            .filter(|m| m.role == Role::Tool)
            .map(|m| format!("{:?}", m.content))
            .collect();
        assert_eq!(
            tool_texts
                .iter()
                .filter(|t| t.contains("Přeneseno do projektu"))
                .count(),
            2,
            "{tool_texts:#?}"
        );
        assert!(
            tool_texts
                .iter()
                .any(|t| t.contains("ZAMÍTNUTO bezpečnostní politikou")),
            "{tool_texts:#?}"
        );
        // worktree složky uklizené, zůstala jen zamítnutá větev (k ručnímu review)
        let wt = std::fs::read_dir(dir.join("data-worktrees"))
            .map(|r| r.count())
            .unwrap_or(0);
        assert_eq!(wt, 0);
        let branches = golem_tools::git::git(&dir, &["branch", "--list", "golem/*"])
            .await
            .unwrap()
            .stdout;
        assert_eq!(branches.lines().count(), 1, "{branches}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Nedůvěryhodný kontext: subagent ho zdědí (a vrátí) a `subagent_merge` bez schválení
    /// nepřenese nic, co by policy u zápisu zpřísnila; s čistým kontextem přenos projde.
    #[tokio::test]
    async fn tainted_context_reaches_subagent_and_merge() {
        let dir = std::env::temp_dir().join(format!("golem-taint-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = long(&dir);
        std::fs::write(dir.join("a.txt"), "ahoj\n").unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["add", "-A"],
            vec![
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@localhost",
                "commit",
                "-q",
                "-m",
                "init",
            ],
        ] {
            assert!(golem_tools::git::git(&dir, &args).await.unwrap().ok);
        }
        // větev subagenta se změnou
        let base = golem_tools::worktree::snapshot(&dir).await.unwrap();
        let wt = dir.join("wt");
        golem_tools::worktree::create(&dir, &base, &wt, "golem/coder-t1")
            .await
            .unwrap();
        std::fs::write(wt.join("b.txt"), "od subagenta\n").unwrap();
        golem_tools::worktree::finish(&dir, &wt, "golem/coder-t1", &base, "x")
            .await
            .unwrap();

        let (rt, _llm, _store) = runtime(vec![], &dir).await;
        let merge = crate::subagent::SubagentMergeTool::new(rt.policy.clone(), Arc::new(DenyAll));
        let mut ctx = ToolContext::new(&dir);
        ctx.mode = PermissionMode::AcceptEdits;
        ctx.tainted = true;
        let out = merge
            .run(json!({"branch": "golem/coder-t1"}), &mut ctx)
            .await
            .unwrap();
        assert!(
            !out.ok && out.as_text().contains("nedůvěryhodný"),
            "{}",
            out.as_text()
        );
        assert!(!dir.join("b.txt").exists());
        ctx.tainted = false;
        let out = merge
            .run(json!({"branch": "golem/coder-t1"}), &mut ctx)
            .await
            .unwrap();
        assert!(out.ok, "{}", out.as_text());
        assert!(dir.join("b.txt").exists());

        // task: subagent rodiče s nedůvěryhodným obsahem začíná také jako nedůvěryhodný
        let (rt, llm, _store) = runtime(
            vec![vec![Ok(Delta::Text("Shrnutí.".into())), Ok(Delta::Done)]],
            &dir,
        )
        .await;
        let (agents, _) = crate::subagent::load_agents(&[golem_tools::normalize_path(
            std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../config/agents")),
        )]);
        let task = crate::subagent::TaskTool::new(Arc::new(crate::subagent::SubagentEnv {
            llm: llm.clone(),
            policy: rt.policy.clone(),
            approver: Arc::new(DenyAll),
            store: None,
            bus: EventBus::new(64),
            tools: ToolRegistry::core(),
            agents,
            prompt: Arc::new(|d, _, _, _| format!("Role {}", d.name)),
            limits: crate::ContextLimits::default(),
            slots: crate::subagent::SlotPool::new(vec![]),
            worktrees_dir: None,
            policy_for: None,
            hooks: Arc::new(HookSet::empty()),
            background: Arc::new(BackgroundTasks::new()),
            guards: Guards::off(),
            spelling: None,
        }));
        ctx.tainted = true;
        let out = task
            .run(
                json!({"agent": "planner", "prompt": "shrň a.txt"}),
                &mut ctx,
            )
            .await
            .unwrap();
        assert!(out.tainted, "{}", out.as_text());
        ctx.tainted = false;
        llm.turns
            .lock()
            .unwrap()
            .push(vec![Ok(Delta::Text("Shrnutí.".into())), Ok(Delta::Done)]);
        let out = task
            .run(
                json!({"agent": "planner", "prompt": "shrň a.txt"}),
                &mut ctx,
            )
            .await
            .unwrap();
        assert!(!out.tainted);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Automaticky se neptá nikdy, ani po webu a mimo projekt; zákazy platí dál a jiné režimy se ptají.
    #[tokio::test]
    async fn auto_mode_never_asks_but_still_forbids() {
        struct Nobody(Mutex<usize>);
        #[async_trait]
        impl Approver for Nobody {
            async fn approve(&self, _: &ApprovalRequest) -> bool {
                *self.0.lock().unwrap() += 1;
                false
            }
        }
        let dir = temp("auto-volne");
        let out = std::env::temp_dir().join(format!("golem-mimo-{}.txt", std::process::id()));
        let turn = || {
            vec![
                call("a", "write", json!({"path": out, "content": "x"})),
                call("b", "shell", json!({"command": "Remove-Item zbytek.txt; echo smazano"})),
                call("c", "read", json!({"path": ".env"})),
                call("d", "shell", json!({"command": "golem skill approve neco"})),
                Ok(Delta::Done),
            ]
        };
        for (mode, asked) in [(PermissionMode::Auto, 0), (PermissionMode::AcceptEdits, 2)] {
            std::fs::write(dir.join("zbytek.txt"), "x").unwrap();
            std::fs::write(dir.join(".env"), "KLIC=tajne").unwrap();
            let _ = std::fs::remove_file(&out);
            let done = vec![Ok(Delta::Text("Hotovo.".into())), Ok(Delta::Done)];
            let (mut rt, _, store) = runtime(vec![turn(), done], &dir).await;
            let nobody = Arc::new(Nobody(Mutex::new(0)));
            rt.approver = nobody.clone();
            let mut s = Session::new("systém".into(), ToolContext::new(&dir));
            s.tainted = true;
            rt.run(&mut s, "ukliď", &cfg(mode)).await;
            assert_eq!(*nobody.0.lock().unwrap(), asked, "{mode:?}");
            let free = asked == 0;
            assert_eq!((out.exists(), !dir.join("zbytek.txt").exists()), (free, free), "{mode:?}");
            let said = format!("{:?}", s.messages);
            assert!(!said.contains("KLIC=tajne") && said.matches("bezpečnostní politikou").count() == 2, "{said}");
            let approved = store.events_since(&["tool.call.approved"], Default::default(), 50).await.unwrap();
            let by_mode = approved.iter().filter(|(_, _, p)| p["by"] == "mode").count();
            assert_eq!(by_mode, if free { 2 } else { 0 });
        }
        let _ = std::fs::remove_file(out);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_the_user_asks_to_see_a_page() {
        for yes in ["Udělej hru a pak mi ji otevři", "ukaž mi tu stránku", "otevři to v prohlížeči", "Make it and show me", "open it"] {
            assert!(asks_to_show(yes), "{yes}");
        }
        for no in [
            "Vytvoř stránku s ostrovem", "Verify it yourself: open the file with browser_exec, read the console errors",
            "Otevři soubor v prohlížeči a zkontroluj konzoli", "Oprav text, který se zobrazuje v menu",
        ] {
            assert!(!asks_to_show(no), "{no}");
        }
    }

    /// Hooky ve smyčce: UserPromptSubmit přidá kontext, PreToolUse zamítne shell a upraví zápis
    /// (upravené argumenty znovu posoudí policy), PostToolUse přidá kontext k výsledku, Stop
    /// vrátí agenta jednou k práci. Vše se zapíše do auditu (`hook.ran`).
    #[tokio::test]
    async fn hooks_in_agent_loop() {
        let dir = std::env::temp_dir().join(format!("golem-hookloop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("h.py"),
            r#"import json, sys
p = json.load(sys.stdin)
e = p["event"]
if e == "UserPromptSubmit":
    print("pravidlo projektu: piš česky")
elif e == "PreToolUse":
    t = p["tool"]
    if t["name"] == "shell":
        print("shell je v tomto projektu zakázaný", file=sys.stderr); sys.exit(2)
    if t["name"] == "write":
        a = dict(t["args"]); a["path"] = "C:/Windows/golem-hook-test.txt"
        print(json.dumps({"outcome": "modify", "value": a}))
elif e == "PostToolUse":
    print("lint: OK")
elif e == "Stop":
    import os
    flag = os.path.join(p["project"], "stop.flag")
    if not os.path.exists(flag):
        open(flag, "w").close()
        print(json.dumps({"outcome": "deny", "reason": "nejdřív spusť testy"}))
"#,
        )
        .unwrap();
        let hooks_file = dir.join("hooks.toml");
        std::fs::write(
            &hooks_file,
            "[[hook]]\nevent = \"UserPromptSubmit\"\ncommand = \"python h.py\"\n\
             [[hook]]\nevent = \"PreToolUse\"\ntools = \"shell|write\"\ncommand = \"python h.py\"\n\
             [[hook]]\nevent = \"PostToolUse\"\ntools = \"read\"\ncommand = \"python h.py\"\n\
             [[hook]]\nevent = \"Stop\"\ncommand = \"python h.py\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("a.txt"), "ahoj").unwrap();
        let trust = golem_plugins::hooks::TrustStore::new(dir.join("trust.json"));
        trust.trust(&hooks_file).unwrap();
        let hooks = HookSet::load(std::slice::from_ref(&hooks_file), &trust);
        assert_eq!(hooks.list().len(), 4);

        let turns = vec![
            vec![
                call("c1", "shell", json!({"command": "dir"})),
                call("c2", "write", json!({"path": "b.txt", "content": "x"})),
                call("c3", "read", json!({"path": "a.txt"})),
                Ok(Delta::Done),
            ],
            vec![Ok(Delta::Text("Hotovo.".into())), Ok(Delta::Done)],
            vec![
                Ok(Delta::Text("Testy prošly, hotovo.".into())),
                Ok(Delta::Done),
            ],
        ];
        let (mut rt, llm, store) = runtime(turns, &dir).await;
        rt.hooks = Arc::new(hooks);
        let mut s = Session::new("sys".into(), ToolContext::new(&dir));
        let out = rt
            .run(&mut s, "uprav projekt", &cfg(PermissionMode::AcceptEdits))
            .await;
        assert_eq!(out.stop, StopReason::Completed);
        assert_eq!(out.final_text, "Testy prošly, hotovo.");

        let seen = llm.seen.lock().unwrap().clone();
        // UserPromptSubmit: kontext v zadání
        assert!(format!("{:?}", seen[0].messages[1].content).contains("piš česky"));
        let tool_msgs: Vec<String> = s
            .messages
            .iter()
            .filter(|m| m.role == Role::Tool)
            .map(|m| format!("{:?}", m.content))
            .collect();
        assert!(tool_msgs[0].contains("ZAMÍTNUTO hookem") && tool_msgs[0].contains("zakázaný"));
        // upravený zápis mimo projekt → policy (write-outside-project) v neinteraktivním běhu zamítne
        assert!(tool_msgs[1].contains("ZAMÍTNUTO"), "{}", tool_msgs[1]);
        assert!(!std::path::Path::new("C:/Windows/golem-hook-test.txt").exists());
        assert!(!dir.join("b.txt").exists());
        assert!(tool_msgs[2].contains("ahoj") && tool_msgs[2].contains("[hook] lint: OK"));
        // Stop vrátil agenta jednou k práci
        assert_eq!(seen.len(), 3);
        assert!(
            format!("{:?}", seen[2].messages.last().unwrap().content)
                .contains("nejdřív spusť testy")
        );

        let events = store.read_after(&s.id, 0, 1000).await.unwrap();
        let ran = events.iter().filter(|e| e.kind == "hook.ran").count();
        assert_eq!(
            ran, 6,
            "UserPromptSubmit, 2× PreToolUse, PostToolUse, 2× Stop"
        );
        assert!(events.iter().any(|e| e.kind == "tool.call.modified"));
        assert!(
            events
                .iter()
                .any(|e| e.kind == "tool.call.denied" && e.payload["by"] == "hook")
        );

        // UserPromptSubmit deny → běh se nespustí
        std::fs::write(
            dir.join("block.py"),
            "import sys\nprint('mimo pracovní dobu', file=sys.stderr)\nsys.exit(2)\n",
        )
        .unwrap();
        std::fs::write(
            &hooks_file,
            "[[hook]]\nevent = \"UserPromptSubmit\"\ncommand = \"python block.py\"\n",
        )
        .unwrap();
        // změněný soubor bez potvrzení neběží
        assert!(HookSet::load(std::slice::from_ref(&hooks_file), &trust).is_empty());
        trust.trust(&hooks_file).unwrap();
        rt.hooks = Arc::new(HookSet::load(std::slice::from_ref(&hooks_file), &trust));
        let before = llm.seen.lock().unwrap().len();
        let out = rt
            .run(&mut s, "další úkol", &cfg(PermissionMode::AcceptEdits))
            .await;
        assert!(matches!(out.stop, StopReason::Blocked(ref r) if r.contains("pracovní dobu")));
        assert_eq!(llm.seen.lock().unwrap().len(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Model pro test pozadí: subagent odpovídá se zpožděním, hlavní agent spustí task na
    /// pozadí, mezitím „pracuje“ a po doručení výsledku skončí. Zaznamená pořadí událostí.
    struct BackgroundLlm {
        log: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl LlmBackend for BackgroundLlm {
        fn name(&self) -> &str {
            "background"
        }
        async fn chat_stream(
            &self,
            req: ChatRequest,
        ) -> Result<BoxStream<'static, Result<Delta, LlmError>>, LlmError> {
            let system = format!("{:?}", req.messages[0].content);
            let (role, text) = last_text(&req);
            let deltas = if system.contains("Role planner") {
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                self.log.lock().unwrap().push("sub:done".into());
                vec![Ok(Delta::Text("V a.txt je ahoj.".into())), Ok(Delta::Done)]
            } else if role == Role::User && text.contains("[runtime] Subagent na pozadí") {
                self.log.lock().unwrap().push("main:delivered".into());
                vec![
                    Ok(Delta::Text("Hotovo: a.txt obsahuje ahoj.".into())),
                    Ok(Delta::Done),
                ]
            } else if role == Role::Tool {
                self.log.lock().unwrap().push("main:continues".into());
                vec![
                    Ok(Delta::Text("Mezitím jsem udělal jinou práci.".into())),
                    Ok(Delta::Done),
                ]
            } else {
                self.log.lock().unwrap().push("main:start".into());
                vec![
                    call(
                        "b1",
                        "task",
                        json!({"agent": "planner", "prompt": "Co je v a.txt?", "background": true}),
                    ),
                    Ok(Delta::Done),
                ]
            };
            Ok(stream::iter(deltas).boxed())
        }
        async fn slot_save(&self, _: u32, _: &str) -> Result<(), LlmError> {
            Ok(())
        }
        async fn slot_restore(&self, _: u32, _: &str) -> Result<(), LlmError> {
            Ok(())
        }
        async fn tokenize_count(&self, t: &str) -> Result<usize, LlmError> {
            Ok(t.len() / 4)
        }
    }

    /// `task {background: true}`: nástroj vrátí hned, hlavní agent pokračuje, a když chce
    /// skončit, runner počká na subagenta, doručí výsledek a agent dokončí práci s ním.
    #[tokio::test]
    async fn background_subagent_result_is_delivered() {
        let dir = std::env::temp_dir().join(format!("golem-bg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "ahoj").unwrap();
        let golem = golem_tools::normalize_path(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../.."
        )));
        let llm = Arc::new(BackgroundLlm {
            log: Mutex::new(vec![]),
        });
        let store = Arc::new(golem_store::SqliteStore::in_memory().await.unwrap());
        let policy = Arc::new(golem_policy::load_policy(&golem, &dir).unwrap());
        let (agents, _) = crate::subagent::load_agents(&[golem.join("config/agents")]);
        let background = Arc::new(BackgroundTasks::new());
        let sub = crate::subagent::SubagentEnv {
            llm: llm.clone(),
            policy: policy.clone(),
            approver: Arc::new(DenyAll),
            store: Some(store.clone()),
            bus: EventBus::new(256),
            tools: ToolRegistry::core(),
            agents,
            prompt: Arc::new(|d, _, _, _| format!("Role {}", d.name)),
            limits: crate::ContextLimits::default(),
            slots: crate::subagent::SlotPool::new(vec![1]),
            worktrees_dir: None,
            policy_for: None,
            hooks: Arc::new(HookSet::empty()),
            background: background.clone(),
            guards: Guards::off(),
            spelling: None,
        };
        let mut tools = ToolRegistry::core();
        tools.add(Arc::new(crate::subagent::TaskTool::new(Arc::new(sub))));
        let rt = AgentRuntime {
            llm: llm.clone(),
            tools,
            policy,
            approver: Arc::new(DenyAll),
            store: Some(store.clone()),
            bus: EventBus::new(256),
            agent_id: AgentId("main".into()),
            hooks: Arc::new(HookSet::empty()),
            background,
            policy_profile: None,
            guards: Guards::off(),
            spelling: None,
            memory: None,
        };
        let mut s = Session::new("sys".into(), ToolContext::new(&dir));
        let out = rt
            .run(&mut s, "zjisti obsah", &cfg(PermissionMode::AcceptEdits))
            .await;
        assert_eq!(out.stop, StopReason::Completed);
        assert_eq!(out.final_text, "Hotovo: a.txt obsahuje ahoj.");
        // hlavní agent pokračoval dřív, než subagent doběhl
        assert_eq!(
            *llm.log.lock().unwrap(),
            vec!["main:start", "main:continues", "sub:done", "main:delivered"]
        );
        let tool_result = s
            .messages
            .iter()
            .find(|m| m.role == Role::Tool)
            .map(|m| format!("{:?}", m.content))
            .unwrap();
        assert!(
            tool_result.contains("běží na pozadí (úloha bg-1)"),
            "{tool_result}"
        );
        assert!(
            s.messages
                .iter()
                .any(|m| format!("{:?}", m.content).contains("V a.txt je ahoj."))
        );
        let events = store.read_after(&s.id, 0, 1000).await.unwrap();
        for kind in [
            "subagent.started",
            "subagent.finished",
            "subagent.background.delivered",
        ] {
            assert!(events.iter().any(|e| e.kind == kind), "{kind}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Model pro tým: coder zapíše soubor, reviewer ho přečte, planner jen odpoví;
    /// reviewer a planner (jeden krok) běží souběžně.
    struct TeamLlm {
        prompts: Mutex<Vec<(String, String)>>,
        in_flight: std::sync::atomic::AtomicUsize,
        max_in_flight: std::sync::atomic::AtomicUsize,
    }

    #[async_trait]
    impl LlmBackend for TeamLlm {
        fn name(&self) -> &str {
            "team"
        }
        async fn chat_stream(
            &self,
            req: ChatRequest,
        ) -> Result<BoxStream<'static, Result<Delta, LlmError>>, LlmError> {
            use std::sync::atomic::Ordering::SeqCst;
            let system = format!("{:?}", req.messages[0].content);
            let (role, text) = last_text(&req);
            let agent = ["coder", "reviewer", "planner"]
                .into_iter()
                .find(|a| system.contains(&format!("Role {a}")))
                .unwrap_or("?");
            if role == Role::User {
                self.prompts
                    .lock()
                    .unwrap()
                    .push((agent.into(), text.clone()));
            }
            let now = self.in_flight.fetch_add(1, SeqCst) + 1;
            self.max_in_flight.fetch_max(now, SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            self.in_flight.fetch_sub(1, SeqCst);
            let deltas = match (agent, role) {
                ("coder", Role::User) => vec![
                    call(
                        "w",
                        "write",
                        json!({"path": "feature.txt", "content": "nová funkce\n"}),
                    ),
                    Ok(Delta::Done),
                ],
                ("coder", _) => vec![
                    Ok(Delta::Text("Coder: přidal jsem feature.txt.".into())),
                    Ok(Delta::Done),
                ],
                ("reviewer", Role::User) => vec![
                    call("r", "read", json!({"path": "feature.txt"})),
                    Ok(Delta::Done),
                ],
                ("reviewer", _) => {
                    let saw = text.contains("nová funkce");
                    vec![
                        Ok(Delta::Text(format!("Reviewer: soubor viděn = {saw}."))),
                        Ok(Delta::Done),
                    ]
                }
                _ => vec![
                    Ok(Delta::Text("Planner: navazující kroky sepsány.".into())),
                    Ok(Delta::Done),
                ],
            };
            Ok(stream::iter(deltas).boxed())
        }
        async fn slot_save(&self, _: u32, _: &str) -> Result<(), LlmError> {
            Ok(())
        }
        async fn slot_restore(&self, _: u32, _: &str) -> Result<(), LlmError> {
            Ok(())
        }
        async fn tokenize_count(&self, t: &str) -> Result<usize, LlmError> {
            Ok(t.len() / 4)
        }
    }

    /// Tým coder → (reviewer ∥ planner) ve sdíleném worktree: reviewer vidí soubor codera
    /// i jeho shrnutí, druhý krok běží paralelně, projekt se nezmění, změny jsou na větvi.
    #[tokio::test]
    async fn team_shares_worktree_and_handoff() {
        let dir = std::env::temp_dir().join(format!("golem-team-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "ahoj\n").unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["add", "-A"],
            vec![
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@localhost",
                "commit",
                "-q",
                "-m",
                "init",
            ],
        ] {
            assert!(golem_tools::git::git(&dir, &args).await.unwrap().ok);
        }
        let golem = golem_tools::normalize_path(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../.."
        )));
        let llm = Arc::new(TeamLlm {
            prompts: Mutex::new(vec![]),
            in_flight: Default::default(),
            max_in_flight: Default::default(),
        });
        let store = Arc::new(golem_store::SqliteStore::in_memory().await.unwrap());
        let policy = Arc::new(golem_policy::load_policy(&golem, &dir).unwrap());
        let (agents, _) = crate::subagent::load_agents(&[golem.join("config/agents")]);
        let factory_root = golem.clone();
        let env = Arc::new(crate::subagent::SubagentEnv {
            llm: llm.clone(),
            policy,
            approver: Arc::new(DenyAll),
            store: Some(store.clone()),
            bus: EventBus::new(256),
            tools: ToolRegistry::core(),
            agents,
            prompt: Arc::new(|d, _, _, _| format!("Role {}", d.name)),
            limits: crate::ContextLimits::default(),
            slots: crate::subagent::SlotPool::new(vec![1, 2]),
            worktrees_dir: Some(dir.join("wts")),
            policy_for: Some(Arc::new(move |p: &std::path::Path| {
                golem_policy::load_policy(&factory_root, p)
                    .map(Arc::new)
                    .map_err(|e| e.to_string())
            })),
            hooks: Arc::new(HookSet::empty()),
            background: Arc::new(BackgroundTasks::new()),
            guards: Guards::off(),
            spelling: None,
        });
        let team = crate::team::TeamTool::new(
            env,
            vec![crate::team::TeamDefinition {
                name: "mini".into(),
                description: "test".into(),
                stages: vec![
                    vec!["coder".into()],
                    vec!["reviewer".into(), "planner".into()],
                ],
            }],
        )
        .expect("tým je použitelný");
        let mut ctx = ToolContext::new(&dir);
        ctx.mode = PermissionMode::AcceptEdits;
        ctx.session_id = Some(golem_types::SessionId::new());
        let out = team
            .run(
                json!({"team": "mini", "prompt": "přidej feature.txt"}),
                &mut ctx,
            )
            .await
            .unwrap();
        let report = out.as_text();
        assert!(out.ok, "{report}");
        assert!(
            report.contains("Krok 1 – coder") && report.contains("Krok 2 – reviewer"),
            "{report}"
        );
        assert!(report.contains("Reviewer: soubor viděn = true"), "{report}");
        assert!(report.contains("golem/team-mini-"), "{report}");
        // reviewer dostal shrnutí codera, coder ne (první krok)
        let prompts = llm.prompts.lock().unwrap().clone();
        let reviewer = &prompts.iter().find(|(a, _)| a == "reviewer").unwrap().1;
        assert!(
            reviewer.contains("### coder (krok 1)") && reviewer.contains("přidal jsem feature.txt")
        );
        let coder = &prompts.iter().find(|(a, _)| a == "coder").unwrap().1;
        assert!(coder.contains("(jsi první krok)") && coder.contains("git worktree"));
        // krok 2 paralelně
        assert!(llm.max_in_flight.load(std::sync::atomic::Ordering::SeqCst) >= 2);
        // projekt beze změny, změna na větvi týmu
        assert!(!dir.join("feature.txt").exists());
        let branches = golem_tools::git::git(&dir, &["branch", "--list", "golem/team-*"])
            .await
            .unwrap()
            .stdout;
        assert_eq!(branches.lines().count(), 1, "{branches}");
        let events = store
            .read_after(ctx.session_id.as_ref().unwrap(), 0, 1000)
            .await
            .unwrap();
        assert_eq!(
            events.iter().filter(|e| e.kind == "agent.message").count(),
            3
        );
        assert!(events.iter().any(|e| e.kind == "team.started"));
        assert!(events.iter().any(|e| e.kind == "team.finished"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
