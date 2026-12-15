//! Agentní smyčka v1 (docs/04 kap. 1).
//!
//! ```text
//! tah: model.stream(historie, nástroje, profil) → text/uvažování do UI (bus)
//!      tool calls → [neznámý nástroj?] → [režim plan?] → Policy (allow/ask/deny)
//!                 → Approver (ask) → Tool.run → výsledek do historie → StuckDetector
//!      bez tool calls → hotovo (při finish_reason=length záchrana: „pokračuj / write append“)
//! ```
//!
//! Každý krok jde jako event: trvalé (`message.user`, `tool.call.*`, `model.usage`, …) do event
//! storu i na bus, delty (`message.assistant.delta`, `message.reasoning.delta`) jen na bus.

use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use futures::StreamExt;
use golem_bus::{EventBus, EventStore};
use golem_llm::{ChatRequest, Delta, LlmBackend, LlmError, Usage};
use golem_policy::{CallContext, PolicyEngine, PolicyMatcher};
use golem_tools::{ToolContext, ToolRegistry, truncate_middle};
use golem_types::{
    AgentId, ContentPart, Decision, Event, Message, PermissionMode, ProfileName, Risk, Role,
    SessionId, ToolCall,
};
use serde_json::{Value, json};

use crate::{RunConfig, StopReason, StuckDetector};

/// Kolik znaků výstupu nástroje jde do kontextu (rozpočet `tool_result_inline_max_tokens`).
const TOOL_RESULT_MAX_CHARS: usize = 16_000;

/// Žádost o schválení akce (policy rozhodla `ask`).
#[derive(Debug, Clone)]
pub struct ApprovalRequest {
    pub tool: String,
    pub args: Value,
    pub reason: String,
    pub risk: Risk,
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
        }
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
}

/// Výsledek jednoho tahu modelu.
#[derive(Default)]
struct ModelTurn {
    text: String,
    reasoning: String,
    calls: Vec<ToolCall>,
    invalid_calls: Vec<String>,
    usage: Usage,
    finish: String,
}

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

    /// Jeden úkol uživatele: smyčka tahů až do odpovědi bez nástrojů nebo zastavení.
    pub async fn run(&self, session: &mut Session, user_text: &str, cfg: &RunConfig) -> RunOutcome {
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
        session.messages.push(text_message(Role::User, user_text));
        session.tool_ctx.mode = cfg.mode;
        session.tool_ctx.session_id = Some(session.id.clone());
        self.emit(session, "message.user", json!({"text": user_text}), true)
            .await;

        let mut stuck = StuckDetector::new(3, 4);
        let tools = self.tools.openai_schemas();
        'turns: while out.turns < cfg.max_turns {
            out.turns += 1;
            if let Some(limit) = cfg.context.ctx_size
                && session.context_tokens > 0
                && session.estimated_tokens() as f32 >= cfg.context.compact_at_ratio * limit as f32
            {
                self.compact(session, cfg).await;
            }
            let req = ChatRequest {
                messages: session.messages.clone(),
                tools: tools.clone(),
                profile: ProfileName(cfg.profile.clone()),
                slot: session.slot,
                json_schema: None,
            };
            let turn = match self.model_turn(session, req).await {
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
            self.emit(
                session,
                "model.usage",
                json!({
                    "prompt_tokens": turn.usage.prompt_tokens,
                    "cached_tokens": turn.usage.cached_tokens,
                    "completion_tokens": turn.usage.completion_tokens,
                    "prefill_tok_s": turn.usage.prefill_tok_s,
                    "gen_tok_s": turn.usage.gen_tok_s,
                }),
                true,
            )
            .await;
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
                out.final_text = turn.text;
                out.stop = StopReason::Completed;
                break;
            }

            for call in &turn.calls {
                out.tool_calls += 1;
                let (ok, result) = self.execute(session, call, cfg).await;
                if !ok {
                    out.tool_errors += 1;
                }
                session.messages.push(Message {
                    role: Role::Tool,
                    content: vec![ContentPart::Text {
                        text: result.clone(),
                    }],
                    tool_calls: vec![],
                    tool_call_id: Some(call.id.clone()),
                    reasoning: None,
                });
                if ok && matches!(call.name.as_str(), "write" | "edit") {
                    stuck.progress();
                }
                if let Some(reason) = stuck.observe(call, (!ok).then_some(result.as_str())) {
                    self.emit(session, "agent.stuck", json!({"reason": reason}), true)
                        .await;
                    // Stop + reflexe (docs/04 kap. 1): poslední tah bez nástrojů na shrnutí.
                    out.final_text = self.summarize_after_stop(session, cfg, &reason).await;
                    out.stop = StopReason::Stuck(reason);
                    break 'turns;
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
        out
    }

    /// Regexy shell příkazů, které policy v daném režimu povolí bez dotazu (nápověda modelu).
    fn allowed_shell_patterns(&self, mode: PermissionMode) -> Vec<String> {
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
    async fn model_turn_opts(
        &self,
        session: &Session,
        req: ChatRequest,
        live: bool,
    ) -> Result<ModelTurn, LlmError> {
        let mut stream = self.llm.chat_stream(req).await?;
        let mut turn = ModelTurn::default();
        while let Some(delta) = stream.next().await {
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
                Err(e) => return Err(e),
            }
        }
        Ok(turn)
    }

    /// Provede jedno volání nástroje přes policy. Vrací (ok, text pro model).
    async fn execute(
        &self,
        session: &mut Session,
        call: &ToolCall,
        cfg: &RunConfig,
    ) -> (bool, String) {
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
            return (false, msg);
        };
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
            return (false, format!("ZAMÍTNUTO: {reason}"));
        }

        let decision = self.policy.evaluate(&CallContext {
            tool: &call.name,
            args: &call.arguments,
            mode: cfg.mode,
            tainted: session.tainted,
        });
        match decision {
            Decision::Allow => {}
            Decision::Ask { reason, risk } => {
                let req = ApprovalRequest {
                    tool: call.name.clone(),
                    args: call.arguments.clone(),
                    reason: reason.clone(),
                    risk,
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
                    return (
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
                return (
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
        let started = Instant::now();
        let result = tool
            .run(call.arguments.clone(), &mut session.tool_ctx)
            .await;
        let duration_ms = started.elapsed().as_millis() as u64;
        match result {
            Ok(output) => {
                if output.tainted || tool.spec().taints_context {
                    session.tainted = true;
                }
                let text = truncate_middle(&output.as_text(), TOOL_RESULT_MAX_CHARS);
                self.emit(
                    session,
                    "tool.call.finished",
                    json!({
                        "id": call.id, "tool": call.name, "ok": output.ok, "duration_ms": duration_ms,
                        "preview": truncate_middle(&text, 400),
                    }),
                    true,
                )
                .await;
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

    fn usage(prompt: u32) -> Result<Delta, LlmError> {
        Ok(Delta::Usage(Usage {
            prompt_tokens: prompt,
            completion_tokens: 20,
            ..Default::default()
        }))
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
            assert_eq!(seen[0].tools.len(), 6);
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

    #[tokio::test]
    async fn stuck_detector_stops_repeated_failing_call() {
        let dir = temp("stuck");
        let failing = || {
            vec![
                call("c", "read", json!({"path": "neni.txt"})),
                Ok(Delta::Done),
            ]
        };
        let mut turns: Vec<_> = (0..3).map(|_| failing()).collect();
        turns.push(vec![
            Ok(Delta::Text("Shrnutí: soubor neexistuje.".into())),
            Ok(Delta::Done),
        ]);
        let (rt, llm, _) = runtime(turns, &dir).await;
        let mut s = Session::new("systém".into(), ToolContext::new(&dir));
        let out = rt.run(&mut s, "čti", &cfg(PermissionMode::Ask)).await;
        assert!(matches!(out.stop, StopReason::Stuck(_)), "{:?}", out.stop);
        assert_eq!(out.turns, 3);
        // stop + reflexe: závěrečný tah bez nástrojů
        assert_eq!(out.final_text, "Shrnutí: soubor neexistuje.");
        assert!(llm.seen.lock().unwrap().last().unwrap().tools.is_empty());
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
            prompt: Arc::new(|def, tools, _| {
                format!("Role {} · nástroje {}", def.name, tools.join(","))
            }),
            limits: crate::ContextLimits::default(),
            slot: Some(1),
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
}
