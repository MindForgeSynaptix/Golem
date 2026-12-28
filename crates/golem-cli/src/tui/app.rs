//! Stav TUI a jeho změny – čistá logika bez terminálu (testovatelná):
//! eventy agenta → položky transcriptu, klávesy → akce, editor vstupu.

use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use golem_agent::ApprovalRequest;
use golem_types::Event;
use tokio::sync::oneshot;

/// Položka transcriptu.
#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    User(String),
    Assistant(String),
    Thinking(String),
    Tool {
        id: String,
        tool: String,
        args: String,
        status: ToolStatus,
        detail: String,
        ms: Option<u64>,
    },
    Notice(Level, String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ToolStatus {
    Pending,
    Running,
    Ok,
    Failed,
    Denied,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

/// Odpověď na žádost o schválení.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ApprovalAnswer {
    Once,
    Session,
    Deny,
}

pub struct PendingApproval {
    pub req: ApprovalRequest,
    pub reply: Option<oneshot::Sender<ApprovalAnswer>>,
}

/// Co má smyčka TUI udělat po klávese.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Submit(String),
    Command(SlashCommand),
    Cancel,
    Answer(ApprovalAnswer),
    /// Rozhodnutí o plánu z režimu plan: `Some(režim)` = schválit a provést, `None` = upravit.
    PlanDecision(Option<golem_types::PermissionMode>),
    Quit,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SlashCommand {
    Help,
    Mode(Option<String>),
    Profile(Option<String>),
    Compact,
    Clear,
    /// `/rewind` = výpis, `/rewind N [soubory|konverzace]`.
    Rewind(Option<String>, Option<String>),
    /// `/branch N [soubory]` – větev bez posledních N tahů.
    Branch(Option<String>, Option<String>),
    /// `/edit [N]` – větev před N-tým tahem od konce, jeho zadání do vstupu k úpravě.
    Edit(Option<String>),
    /// `/retry` – větev bez posledního tahu a stejné zadání znovu.
    Retry,
    /// `/sessions` – strom relací projektu.
    Sessions,
    /// `/switch <id>` – přepnout na jinou relaci (větev) projektu.
    Switch(Option<String>),
    Unknown(String),
}

pub fn parse_slash(text: &str) -> Option<Action> {
    let t = text.trim();
    let rest = t.strip_prefix('/')?;
    let mut parts = rest.split_whitespace();
    let name = parts.next().unwrap_or("");
    let arg = parts.next().map(str::to_string);
    Some(match name {
        "quit" | "exit" | "konec" => Action::Quit,
        "help" | "pomoc" | "?" => Action::Command(SlashCommand::Help),
        "mode" | "rezim" | "režim" => Action::Command(SlashCommand::Mode(arg)),
        "plan" | "plán" => Action::Command(SlashCommand::Mode(Some("plan".into()))),
        "profile" | "profil" => Action::Command(SlashCommand::Profile(arg)),
        "compact" | "komprese" => Action::Command(SlashCommand::Compact),
        "clear" => Action::Command(SlashCommand::Clear),
        "rewind" | "zpet" | "zpět" => {
            Action::Command(SlashCommand::Rewind(arg, parts.next().map(str::to_string)))
        }
        "branch" | "vetev" | "větev" => {
            Action::Command(SlashCommand::Branch(arg, parts.next().map(str::to_string)))
        }
        "edit" | "uprav" => Action::Command(SlashCommand::Edit(arg)),
        "retry" | "regenerate" | "znovu" => Action::Command(SlashCommand::Retry),
        "sessions" | "relace" | "branches" | "vetve" | "větve" => {
            Action::Command(SlashCommand::Sessions)
        }
        "switch" | "prepni" | "přepni" => Action::Command(SlashCommand::Switch(arg)),
        other => Action::Command(SlashCommand::Unknown(other.to_string())),
    })
}

/// Jednoduchý víceřádkový editor vstupu (kurzor v počtu znaků).
#[derive(Debug, Default)]
pub struct Input {
    pub text: String,
    pub cursor: usize,
}

impl Input {
    fn byte_idx(&self) -> usize {
        self.text
            .char_indices()
            .nth(self.cursor)
            .map(|(i, _)| i)
            .unwrap_or(self.text.len())
    }
    pub fn insert(&mut self, c: char) {
        let i = self.byte_idx();
        self.text.insert(i, c);
        self.cursor += 1;
    }
    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            let i = self.byte_idx();
            self.text.remove(i);
        }
    }
    pub fn delete(&mut self) {
        if self.cursor < self.text.chars().count() {
            let i = self.byte_idx();
            self.text.remove(i);
        }
    }
    pub fn left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }
    pub fn right(&mut self) {
        self.cursor = (self.cursor + 1).min(self.text.chars().count());
    }
    pub fn home(&mut self) {
        self.cursor = 0;
    }
    pub fn end(&mut self) {
        self.cursor = self.text.chars().count();
    }
    pub fn set(&mut self, t: &str) {
        self.text = t.to_string();
        self.end();
    }
    pub fn take(&mut self) -> String {
        self.cursor = 0;
        std::mem::take(&mut self.text)
    }
    /// Řádek a sloupec kurzoru (ve znacích).
    pub fn cursor_pos(&self) -> (usize, usize) {
        let before: String = self.text.chars().take(self.cursor).collect();
        let row = before.matches('\n').count();
        let col = before.rsplit('\n').next().unwrap_or("").chars().count();
        (row, col)
    }
}

/// Údaje do záhlaví.
#[derive(Debug, Clone, Default)]
pub struct Header {
    pub project: String,
    /// Absolutní cesta projektu (lomítka `/`) – v kartách nástrojů se zkracuje na relativní.
    pub project_root: String,
    pub mode: String,
    pub profile: String,
    pub session: String,
    pub ctx_size: Option<u32>,
}

pub struct App {
    pub entries: Vec<Entry>,
    pub input: Input,
    pub header: Header,
    pub running_since: Option<Instant>,
    pub approval: Option<PendingApproval>,
    /// Běh v režimu plan skončil plánem – čeká na schválení.
    pub plan_review: bool,
    /// Počet řádků posunu od konce (0 = sleduje konec).
    pub scroll_back: usize,
    pub show_thinking: bool,
    pub context_tokens: u32,
    pub gen_tok_s: f32,
    pub last_run: Option<String>,
    history: Vec<String>,
    history_pos: Option<usize>,
    stream_open: bool,
    pub spinner: usize,
}

impl App {
    pub fn new(header: Header, show_thinking: bool) -> Self {
        Self {
            entries: vec![],
            input: Input::default(),
            header,
            running_since: None,
            approval: None,
            plan_review: false,
            scroll_back: 0,
            show_thinking,
            context_tokens: 0,
            gen_tok_s: 0.0,
            last_run: None,
            history: vec![],
            history_pos: None,
            stream_open: false,
            spinner: 0,
        }
    }

    pub fn running(&self) -> bool {
        self.running_since.is_some()
    }

    pub fn notice(&mut self, level: Level, text: impl Into<String>) {
        self.entries.push(Entry::Notice(level, text.into()));
        self.stream_open = false;
    }

    pub fn start_run(&mut self, user_text: &str) {
        self.entries.push(Entry::User(user_text.to_string()));
        self.running_since = Some(Instant::now());
        self.scroll_back = 0;
        self.stream_open = false;
        self.last_run = None;
    }

    pub fn finish_run(&mut self, summary: String) {
        self.running_since = None;
        self.approval = None;
        self.stream_open = false;
        self.last_run = Some(summary);
    }

    /// Zahodí konec textu a uvažování z přerušeného pokusu tahu (`model.retry`), ať se po
    /// opakování text neukáže dvakrát. Sahá jen na poslední souvislé položky streamu.
    fn discard_streamed(&mut self, mut text: usize, mut reasoning: usize) {
        while let Some(last) = self.entries.last_mut() {
            let (buf, budget) = match last {
                Entry::Assistant(b) if text > 0 => (b, &mut text),
                Entry::Thinking(b) if reasoning > 0 => (b, &mut reasoning),
                _ => break,
            };
            let len = buf.chars().count();
            if *budget >= len {
                *budget -= len;
                self.entries.pop();
            } else {
                let keep = len - *budget;
                *buf = buf.chars().take(keep).collect();
                break;
            }
        }
    }

    fn tool_mut(&mut self, id: &str) -> Option<&mut Entry> {
        self.entries
            .iter_mut()
            .rev()
            .find(|e| matches!(e, Entry::Tool { id: i, .. } if i == id))
    }

    /// Event agenta (z busu) → změna transcriptu.
    pub fn on_event(&mut self, ev: &Event) {
        let p = &ev.payload;
        let s = |k: &str| p.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        // Subagent (nástroj `task`): v transcriptu jen jeho nástroje se jménem subagenta.
        let sub = golem_agent::subagent::subagent_of(ev);
        if sub.is_some()
            && !matches!(
                ev.kind.as_str(),
                "tool.call.requested"
                    | "tool.call.started"
                    | "tool.call.finished"
                    | "tool.call.failed"
                    | "tool.call.denied"
                    | "agent.stuck"
            )
        {
            return;
        }
        match ev.kind.as_str() {
            "message.assistant.delta" => {
                let t = s("text");
                match self.entries.last_mut() {
                    Some(Entry::Assistant(buf)) if self.stream_open => buf.push_str(&t),
                    _ => {
                        if t.trim().is_empty() {
                            return; // úvodní prázdné řádky před textem
                        }
                        self.entries
                            .push(Entry::Assistant(t.trim_start().to_string()));
                    }
                }
                self.stream_open = true;
            }
            "message.reasoning.delta" => {
                let t = s("text");
                match self.entries.last_mut() {
                    Some(Entry::Thinking(buf)) if self.stream_open => buf.push_str(&t),
                    _ => self.entries.push(Entry::Thinking(t)),
                }
                self.stream_open = true;
            }
            "message.assistant.corrected" if self.stream_open => {
                self.discard_streamed(p["replace_chars"].as_u64().unwrap_or(0) as usize, 0);
                self.entries.push(Entry::Assistant(s("text")));
            }
            "message.assistant.done" => {
                self.stream_open = false;
                if let Some(Entry::Assistant(buf)) = self.entries.last_mut() {
                    let trimmed = buf.trim_end().to_string();
                    *buf = trimmed;
                }
            }
            "model.usage" => {
                let n = |k: &str| p.get(k).and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                let total = n("prompt_tokens") + n("completion_tokens");
                if total > 0 {
                    self.context_tokens = total;
                }
                if let Some(t) = p.get("gen_tok_s").and_then(|v| v.as_f64()) {
                    self.gen_tok_s = t as f32;
                }
            }
            "tool.call.requested" => {
                self.stream_open = false;
                let args = p.get("args").cloned().unwrap_or_default();
                self.entries.push(Entry::Tool {
                    id: s("id"),
                    tool: match sub {
                        Some(name) => format!("{name} › {}", s("tool")),
                        None => s("tool"),
                    },
                    args: compact_args(&args, &self.header.project_root),
                    status: ToolStatus::Pending,
                    detail: String::new(),
                    ms: None,
                });
            }
            "tool.call.started" => {
                if let Some(Entry::Tool { status, .. }) = self.tool_mut(&s("id")) {
                    *status = ToolStatus::Running;
                }
            }
            "tool.call.finished" | "tool.call.failed" => {
                let ok = ev.kind == "tool.call.finished"
                    && p.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
                let detail = if ev.kind == "tool.call.finished" {
                    s("preview")
                } else {
                    s("error")
                };
                let ms = p.get("duration_ms").and_then(|v| v.as_u64());
                match self.tool_mut(&s("id")) {
                    Some(Entry::Tool {
                        status,
                        detail: d,
                        ms: m,
                        ..
                    }) => {
                        *status = if ok {
                            ToolStatus::Ok
                        } else {
                            ToolStatus::Failed
                        };
                        *d = detail;
                        *m = ms;
                    }
                    _ => self.notice(Level::Error, detail),
                }
            }
            "tool.call.denied" => {
                let reason = s("reason");
                if let Some(Entry::Tool { status, detail, .. }) = self.tool_mut(&s("id")) {
                    *status = ToolStatus::Denied;
                    *detail = format!("zamítnuto: {reason}");
                }
            }
            "agent.stuck" => self.notice(Level::Warn, format!("zacyklení: {}", s("reason"))),
            "agent.waiting" => {
                let list: Vec<&str> = p["background"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
                    .unwrap_or_default();
                self.notice(
                    Level::Info,
                    format!("⏳ čekám na subagenty na pozadí: {}", list.join(", ")),
                )
            }
            "team.started" => self.notice(Level::Info, format!("👥 tým {} začíná", s("team"))),
            "agent.message" => self.notice(
                Level::Info,
                format!(
                    "👥 {} dokončil krok {} týmu {}",
                    s("from"),
                    p["stage"],
                    s("team")
                ),
            ),
            "subagent.finished" => self.notice(
                Level::Info,
                format!(
                    "{} subagent {} ({}) na pozadí doběhl",
                    if p["ok"].as_bool().unwrap_or(false) {
                        "✓"
                    } else {
                        "✗"
                    },
                    s("agent"),
                    s("id")
                ),
            ),
            "model.error" => self.notice(Level::Error, format!("model: {}", s("error"))),
            "memory.retrieved" => self.notice(Level::Info, format!("🧠 z paměti: {} vzpomínek", p["count"])),
            "memory.written" if p.get("error").is_none() => {
                let n = |k: &str| p[k].as_array().map_or(0, Vec::len);
                if n("created") + n("reinforced") + n("superseded") > 0 {
                    self.notice(
                        Level::Info,
                        format!("🧠 zapamatováno: {} nových, {} posíleno, {} nahrazeno", n("created"), n("reinforced"), n("superseded")),
                    );
                }
            }
            "model.retry" => {
                if p["live"].as_bool().unwrap_or(true) && self.stream_open {
                    let n = |k: &str| p["discard"][k].as_u64().unwrap_or(0) as usize;
                    self.discard_streamed(n("text_chars"), n("reasoning_chars"));
                }
                self.notice(
                    Level::Warn,
                    format!(
                        "⟳ spojení s modelem přerušeno ({}) – opakuji {}/{} za {} s",
                        s("error"),
                        p["attempt"],
                        p["max"],
                        p["delay_ms"].as_u64().unwrap_or(0).div_ceil(1000)
                    ),
                );
            }
            "session.compaction.started" => self.notice(
                Level::Info,
                format!(
                    "⟳ komprimuji historii ({} tokenů, {} zpráv)…",
                    p["tokens"], p["messages"]
                ),
            ),
            "session.compacted" => {
                self.notice(
                    Level::Info,
                    format!(
                        "✓ historie zkomprimována: {} zpráv → souhrn {} znaků ({:.1} s)",
                        p["removed_messages"],
                        p["summary_chars"],
                        p["duration_ms"].as_f64().unwrap_or(0.0) / 1000.0
                    ),
                );
                self.context_tokens = 0;
            }
            "session.compaction.failed" => {
                self.notice(Level::Warn, format!("komprese selhala: {}", s("error")))
            }
            _ => {}
        }
    }

    /// Klávesa → akce (nebo jen změna stavu).
    pub fn on_key(&mut self, key: KeyEvent) -> Option<Action> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if self.approval.is_some() {
            return match key.code {
                KeyCode::Char('a') | KeyCode::Char('y') | KeyCode::Enter => {
                    Some(Action::Answer(ApprovalAnswer::Once))
                }
                KeyCode::Char('s') => Some(Action::Answer(ApprovalAnswer::Session)),
                KeyCode::Char('n') | KeyCode::Esc => Some(Action::Answer(ApprovalAnswer::Deny)),
                KeyCode::Char('c') if ctrl => Some(Action::Cancel),
                _ => None,
            };
        }
        if self.plan_review {
            use golem_types::PermissionMode;
            return match key.code {
                KeyCode::Char('a') | KeyCode::Enter => {
                    Some(Action::PlanDecision(Some(PermissionMode::AcceptEdits)))
                }
                KeyCode::Char('k') => Some(Action::PlanDecision(Some(PermissionMode::Ask))),
                KeyCode::Char('n') | KeyCode::Esc => Some(Action::PlanDecision(None)),
                KeyCode::Char('c') if ctrl => Some(Action::Quit),
                _ => None,
            };
        }
        match key.code {
            KeyCode::Char('c') if ctrl => Some(if self.running() {
                Action::Cancel
            } else {
                Action::Quit
            }),
            KeyCode::Char('d') if ctrl && self.input.text.is_empty() => Some(Action::Quit),
            KeyCode::Char('t') if ctrl => {
                self.show_thinking = !self.show_thinking;
                None
            }
            KeyCode::Esc => {
                if self.running() {
                    Some(Action::Cancel)
                } else {
                    self.input.take();
                    None
                }
            }
            KeyCode::Enter if alt => {
                self.input.insert('\n');
                None
            }
            KeyCode::Char('j') if ctrl => {
                self.input.insert('\n');
                None
            }
            KeyCode::Enter => {
                let text = self.input.text.trim().to_string();
                if text.is_empty() {
                    return None;
                }
                if let Some(action) = parse_slash(&text) {
                    self.input.take();
                    return Some(action);
                }
                if self.running() {
                    self.notice(
                        Level::Warn,
                        "agent ještě pracuje – počkej, nebo ho přeruš klávesou Esc",
                    );
                    return None;
                }
                self.input.take();
                self.history.push(text.clone());
                self.history_pos = None;
                Some(Action::Submit(text))
            }
            KeyCode::Char(c) => {
                self.input.insert(c);
                None
            }
            KeyCode::Backspace => {
                self.input.backspace();
                None
            }
            KeyCode::Delete => {
                self.input.delete();
                None
            }
            KeyCode::Left => {
                self.input.left();
                None
            }
            KeyCode::Right => {
                self.input.right();
                None
            }
            KeyCode::Home => {
                self.input.home();
                None
            }
            KeyCode::End => {
                self.input.end();
                None
            }
            KeyCode::Up if !self.input.text.contains('\n') && !self.history.is_empty() => {
                let pos = match self.history_pos {
                    None => self.history.len() - 1,
                    Some(p) => p.saturating_sub(1),
                };
                self.history_pos = Some(pos);
                let t = self.history[pos].clone();
                self.input.set(&t);
                None
            }
            KeyCode::Down if self.history_pos.is_some() => {
                let pos = self.history_pos.unwrap_or(0) + 1;
                if pos >= self.history.len() {
                    self.history_pos = None;
                    self.input.take();
                } else {
                    self.history_pos = Some(pos);
                    let t = self.history[pos].clone();
                    self.input.set(&t);
                }
                None
            }
            KeyCode::PageUp => {
                self.scroll_back += 10;
                None
            }
            KeyCode::PageDown => {
                self.scroll_back = self.scroll_back.saturating_sub(10);
                None
            }
            _ => None,
        }
    }
}

/// Argumenty nástroje na jeden řádek: `path=a.rs limit=40`, u shellu jen příkaz.
pub fn compact_args(args: &serde_json::Value, project_root: &str) -> String {
    let Some(obj) = args.as_object() else {
        return args.to_string();
    };
    if let Some(cmd) = obj.get("command").and_then(|v| v.as_str()) {
        return cmd.to_string();
    }
    if let Some(items) = obj.get("items").and_then(|v| v.as_array()) {
        return format!("({} úkolů)", items.len());
    }
    let relative = |v: &str| -> String {
        let norm = v.replace('\\', "/");
        let root = project_root.trim_end_matches('/');
        if root.is_empty() {
            return v.to_string();
        }
        match norm.get(..root.len()) {
            Some(head) if head.eq_ignore_ascii_case(root) => {
                let rest = norm[root.len()..].trim_start_matches('/');
                if rest.is_empty() {
                    ".".into()
                } else {
                    rest.to_string()
                }
            }
            _ => v.to_string(),
        }
    };
    obj.iter()
        .map(|(k, v)| {
            let v = match v {
                serde_json::Value::String(s) if k == "path" => relative(s),
                serde_json::Value::String(s) => s.replace('\n', "⏎"),
                other => other.to_string(),
            };
            let v: String = if v.chars().count() > 60 {
                v.chars().take(57).collect::<String>() + "…"
            } else {
                v
            };
            format!("{k}={v}")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ev(kind: &str, payload: serde_json::Value) -> Event {
        Event::draft(kind, payload)
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn app() -> App {
        App::new(Header::default(), false)
    }

    /// `model.retry` zahodí text přerušeného pokusu (i rozdělený do více delt) a přidá upozornění.
    #[test]
    fn model_retry_discards_partial_stream() {
        let mut a = app();
        a.start_run("úkol");
        a.on_event(&ev(
            "message.assistant.delta",
            json!({"text": "Hotovo dřív."}),
        ));
        a.on_event(&ev("message.assistant.done", json!({})));
        a.on_event(&ev("message.reasoning.delta", json!({"text": "úvaha"})));
        a.on_event(&ev("message.assistant.delta", json!({"text": "Čtu"})));
        a.on_event(&ev("message.assistant.delta", json!({"text": " sou"})));
        a.on_event(&ev(
            "model.retry",
            json!({"attempt": 1, "max": 3, "delay_ms": 2000, "error": "spojení: x", "live": true,
                   "discard": {"text_chars": 7, "reasoning_chars": 5}}),
        ));
        a.on_event(&ev(
            "message.assistant.delta",
            json!({"text": "Čtu soubor."}),
        ));
        let texts: Vec<String> = a
            .entries
            .iter()
            .filter_map(|e| match e {
                Entry::Assistant(t) | Entry::Thinking(t) => Some(t.clone()),
                Entry::Notice(_, t) => Some(format!("! {t}")),
                _ => None,
            })
            .collect();
        assert_eq!(texts.len(), 3, "{texts:?}");
        assert_eq!(texts[0], "Hotovo dřív.");
        assert!(
            texts[1].starts_with("! ⟳") && texts[1].contains("1/3 za 2 s"),
            "{texts:?}"
        );
        assert_eq!(texts[2], "Čtu soubor.");
    }

    #[test]
    fn events_build_transcript() {
        let mut a = app();
        a.start_run("oprav chybu");
        a.on_event(&ev("message.reasoning.delta", json!({"text": "hmm"})));
        a.on_event(&ev("message.reasoning.delta", json!({"text": " ok"})));
        a.on_event(&ev("message.assistant.delta", json!({"text": "\n\nČtu"})));
        a.on_event(&ev(
            "message.assistant.delta",
            json!({"text": " soubor.\n"}),
        ));
        a.on_event(&ev("message.assistant.done", json!({})));
        a.header.project_root = "C:/proj".into();
        a.on_event(&ev(
            "tool.call.requested",
            json!({"id": "c1", "tool": "read", "args": {"path": "c:\\proj\\a.rs"}}),
        ));
        a.on_event(&ev("tool.call.started", json!({"id": "c1"})));
        a.on_event(&ev(
            "tool.call.finished",
            json!({"id": "c1", "ok": true, "duration_ms": 3, "preview": "1\tfn main"}),
        ));
        a.on_event(&ev(
            "tool.call.requested",
            json!({"id": "c2", "tool": "shell", "args": {"command": "rm -rf x"}}),
        ));
        a.on_event(&ev(
            "tool.call.denied",
            json!({"id": "c2", "reason": "nevratné"}),
        ));
        a.on_event(&ev(
            "model.usage",
            json!({"prompt_tokens": 1000, "completion_tokens": 50, "gen_tok_s": 22.5}),
        ));
        a.on_event(&ev("message.assistant.delta", json!({"text": "Hotovo."})));
        assert_eq!(
            a.entries,
            vec![
                Entry::User("oprav chybu".into()),
                Entry::Thinking("hmm ok".into()),
                Entry::Assistant("Čtu soubor.".into()),
                Entry::Tool {
                    id: "c1".into(),
                    tool: "read".into(),
                    args: "path=a.rs".into(),
                    status: ToolStatus::Ok,
                    detail: "1\tfn main".into(),
                    ms: Some(3)
                },
                Entry::Tool {
                    id: "c2".into(),
                    tool: "shell".into(),
                    args: "rm -rf x".into(),
                    status: ToolStatus::Denied,
                    detail: "zamítnuto: nevratné".into(),
                    ms: None
                },
                Entry::Assistant("Hotovo.".into()),
            ]
        );
        assert_eq!((a.context_tokens, a.gen_tok_s), (1050, 22.5));
    }

    #[test]
    fn keys_edit_submit_and_history() {
        let mut a = app();
        for c in "ahój".chars() {
            a.on_key(key(KeyCode::Char(c)));
        }
        a.on_key(key(KeyCode::Left));
        a.on_key(key(KeyCode::Backspace));
        assert_eq!(a.input.text, "ahj");
        a.on_key(key(KeyCode::End));
        a.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT));
        a.on_key(key(KeyCode::Char('x')));
        assert_eq!(a.input.cursor_pos(), (1, 1));
        assert_eq!(
            a.on_key(key(KeyCode::Enter)),
            Some(Action::Submit("ahj\nx".into()))
        );
        assert!(a.input.text.is_empty());
        a.on_key(key(KeyCode::Up));
        assert_eq!(a.input.text, "ahj\nx");
        // během běhu se další zpráva neodešle, Esc přeruší
        a.start_run("ahj\nx");
        assert_eq!(a.on_key(key(KeyCode::Enter)), None);
        assert_eq!(a.on_key(key(KeyCode::Esc)), Some(Action::Cancel));
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(a.on_key(ctrl_c), Some(Action::Cancel));
        a.finish_run("hotovo".into());
        assert_eq!(a.on_key(ctrl_c), Some(Action::Quit));
    }

    #[test]
    fn approval_keys_and_slash_commands() {
        let mut a = app();
        a.approval = Some(PendingApproval {
            req: ApprovalRequest {
                tool: "shell".into(),
                args: json!({"command": "cargo test"}),
                reason: "shell".into(),
                risk: golem_types::Risk::Medium,
                scope: String::new(),
            },
            reply: None,
        });
        assert_eq!(a.on_key(key(KeyCode::Char('x'))), None);
        assert!(
            a.input.text.is_empty(),
            "při schvalování se nepíše do vstupu"
        );
        assert_eq!(
            a.on_key(key(KeyCode::Char('s'))),
            Some(Action::Answer(ApprovalAnswer::Session))
        );
        assert_eq!(
            a.on_key(key(KeyCode::Esc)),
            Some(Action::Answer(ApprovalAnswer::Deny))
        );
        assert_eq!(
            parse_slash("/mode auto"),
            Some(Action::Command(SlashCommand::Mode(Some("auto".into()))))
        );
        assert_eq!(parse_slash("/quit"), Some(Action::Quit));
        assert_eq!(
            parse_slash("/xyz"),
            Some(Action::Command(SlashCommand::Unknown("xyz".into())))
        );
        assert_eq!(parse_slash("ahoj /mode"), None);
    }

    #[test]
    fn plan_review_keys() {
        use golem_types::PermissionMode;
        let mut a = app();
        a.plan_review = true;
        assert_eq!(a.on_key(key(KeyCode::Char('x'))), None);
        assert!(a.input.text.is_empty());
        assert_eq!(
            a.on_key(key(KeyCode::Char('a'))),
            Some(Action::PlanDecision(Some(PermissionMode::AcceptEdits)))
        );
        assert_eq!(
            a.on_key(key(KeyCode::Char('k'))),
            Some(Action::PlanDecision(Some(PermissionMode::Ask)))
        );
        assert_eq!(
            a.on_key(key(KeyCode::Esc)),
            Some(Action::PlanDecision(None))
        );
        assert_eq!(
            parse_slash("/edit 2"),
            Some(Action::Command(SlashCommand::Edit(Some("2".into()))))
        );
        assert_eq!(
            parse_slash("/retry"),
            Some(Action::Command(SlashCommand::Retry))
        );
        assert_eq!(
            parse_slash("/switch 01M9"),
            Some(Action::Command(SlashCommand::Switch(Some("01M9".into()))))
        );
        assert_eq!(
            parse_slash("/plan"),
            Some(Action::Command(SlashCommand::Mode(Some("plan".into()))))
        );
        assert_eq!(
            parse_slash("/rewind 2 soubory"),
            Some(Action::Command(SlashCommand::Rewind(
                Some("2".into()),
                Some("soubory".into())
            )))
        );
    }

    #[test]
    fn subagent_events_show_only_tools() {
        let mut a = app();
        let sub = |kind: &str, payload: serde_json::Value| {
            ev(kind, payload).by_agent(golem_types::AgentId("sub:reviewer".into()))
        };
        a.on_event(&sub(
            "message.assistant.delta",
            json!({"text": "interní text"}),
        ));
        a.on_event(&sub(
            "tool.call.requested",
            json!({"id": "s1", "tool": "read", "args": {"path": "x.py"}}),
        ));
        a.on_event(&sub("agent.finished", json!({})));
        assert_eq!(a.entries.len(), 1);
        assert!(matches!(&a.entries[0], Entry::Tool { tool, .. } if tool == "reviewer › read"));
    }
}
