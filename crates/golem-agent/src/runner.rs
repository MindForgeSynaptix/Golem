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
}

impl Session {
    pub fn new(system_prompt: String, tool_ctx: ToolContext) -> Self {
        Self {
            id: SessionId::new(),
            messages: vec![text_message(Role::System, system_prompt)],
            tool_ctx,
            tainted: false,
            slot: Some(0),
        }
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
        self.emit(session, "message.user", json!({"text": user_text}), true)
            .await;

        let mut stuck = StuckDetector::new(3, 4);
        let tools = self.tools.openai_schemas();
        'turns: while out.turns < cfg.max_turns {
            out.turns += 1;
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

    /// Stream jednoho tahu modelu; delty jdou na bus, výsledek se složí.
    async fn model_turn(&self, session: &Session, req: ChatRequest) -> Result<ModelTurn, LlmError> {
        let mut stream = self.llm.chat_stream(req).await?;
        let mut turn = ModelTurn::default();
        while let Some(delta) = stream.next().await {
            match delta {
                Ok(Delta::Text(t)) => {
                    self.emit(
                        session,
                        "message.assistant.delta",
                        json!({"text": t}),
                        false,
                    )
                    .await;
                    turn.text.push_str(&t);
                }
                Ok(Delta::Reasoning(r)) => {
                    self.emit(
                        session,
                        "message.reasoning.delta",
                        json!({"text": r}),
                        false,
                    )
                    .await;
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
        }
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
}
