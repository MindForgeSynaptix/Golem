//! TUI (ratatui) – interaktivní práce s agentem v terminálu (docs/12 kap. 1, docs/14 F1).
//!
//! Agent běží v samostatné úloze nad `Arc<Mutex<Session>>`; Esc úlohu zruší (HTTP stream se
//! zavře → llama-server přestane generovat) a relace se opraví (`close_dangling_tool_calls`).
//! Schvalování jde kanálem do UI. Po každém běhu se relace uloží, při ukončení i s KV slotem.

mod app;
mod view;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use crossterm::event::{Event as TermEvent, EventStream, KeyEventKind};
use futures::StreamExt;
use golem_agent::{AgentRuntime, ApprovalRequest, Approver, RunConfig, RunOutcome};
use golem_bus::{EventBus, EventStore};
use golem_context::environment_block;
use golem_store::SqliteStore;
use golem_types::PermissionMode;
use tokio::sync::{mpsc, oneshot};

use crate::session;
use crate::setup::GolemEnv;
use app::{Action, App, ApprovalAnswer, Header, Level, PendingApproval, SlashCommand};

pub struct TuiOptions {
    pub project: Option<PathBuf>,
    pub resume: Option<String>,
    pub persona: Option<String>,
    pub mode: PermissionMode,
    pub profile: String,
    pub max_turns: u32,
    pub show_thinking: bool,
    pub llm_url: Option<String>,
}

type ApprovalMsg = (ApprovalRequest, oneshot::Sender<ApprovalAnswer>);

/// Schvalování přes UI. „V této relaci“ platí pro stejný nástroj (u shellu pro stejný příkaz).
struct TuiApprover {
    tx: mpsc::Sender<ApprovalMsg>,
    allowed: Mutex<HashSet<String>>,
}

fn approval_key(req: &ApprovalRequest) -> String {
    match req.args.get("command").and_then(|v| v.as_str()) {
        Some(cmd) => format!("{}:{cmd}", req.tool),
        None => format!("{}|{}", req.tool, req.scope),
    }
}

#[async_trait]
impl Approver for TuiApprover {
    async fn approve(&self, req: &ApprovalRequest) -> bool {
        let key = approval_key(req);
        if self
            .allowed
            .lock()
            .map(|s| s.contains(&key))
            .unwrap_or(false)
        {
            return true;
        }
        let (tx, rx) = oneshot::channel();
        if self.tx.send((req.clone(), tx)).await.is_err() {
            return false;
        }
        match rx.await {
            Ok(ApprovalAnswer::Once) => true,
            Ok(ApprovalAnswer::Session) => {
                if let Ok(mut s) = self.allowed.lock() {
                    s.insert(key);
                }
                true
            }
            _ => false,
        }
    }
}

const HELP: &str = "Příkazy: /mode <ask|accept-edits|plan|auto> · /profile <think|fast|…> · \
/plan (jen plánovat, plán ke schválení) · /compact (zkomprimovat historii) · /rewind [N] [soubory|konverzace] (vrátit o N tahů) · \
/edit [N] (upravit zprávu → větev) · /retry (znovu poslední) · /branch [N] [soubory] · /sessions · /switch <id> · \
/clear (vyčistit obrazovku) · /quit\n\
Klávesy: Enter odeslat · Alt+Enter / Ctrl+J nový řádek · Esc přerušit agenta · \
PgUp/PgDn posun · ↑/↓ historie · Ctrl+T přemýšlení · Ctrl+C konec";

fn parse_mode(name: &str) -> Option<PermissionMode> {
    Some(match name {
        "ask" => PermissionMode::Ask,
        "accept-edits" => PermissionMode::AcceptEdits,
        "plan" => PermissionMode::Plan,
        "auto" => PermissionMode::Auto,
        _ => return None, // sandbox-yolo jen z příkazové řádky (vědomá volba)
    })
}

pub async fn run(opts: TuiOptions) -> anyhow::Result<()> {
    // Příprava před přepnutím terminálu – chyby se vypíšou normálně.
    let env = GolemEnv::load()?;
    let store = Arc::new(SqliteStore::open(env.data_dir().join("golem.db")).await?);
    let resumed =
        session::find_resumed(&store, opts.resume.as_deref(), opts.project.as_deref()).await?;
    let persona =
        session::resolve_persona(&env, resumed.as_ref().map(|r| &r.0), opts.persona.as_deref())?;
    let mut env = env.with_persona(persona);
    let project = match &resumed {
        Some((rec, _)) => PathBuf::from(&rec.project),
        None => session::project_dir(opts.project.as_deref())?,
    };
    let mcp_warnings = env.connect_mcp(&project).await;
    let url = env.llm_url(opts.llm_url.as_deref());
    eprintln!("GOLEM · připojuji se k modelu {url}…");
    let profiles = [
        "think",
        "think-deep",
        "fast",
        "precise",
        opts.profile.as_str(),
    ];
    let llm = env.llm(&url, &profiles).await?;
    let limits = env.context_limits(&llm).await;
    let skills = env.skills(&project);
    let llm = Arc::new(llm);
    let mut mode = opts.mode;
    let opened = session::open(
        &env,
        llm.as_ref(),
        &project,
        resumed,
        golem_policy::mode_name(mode),
        None,
    )
    .await?;

    let (appr_tx, mut appr_rx) = mpsc::channel::<ApprovalMsg>(4);
    let event_store: Arc<dyn EventStore> = store.clone();
    let bus = EventBus::new(8192);
    let runtime: Arc<AgentRuntime> = Arc::new(env.runtime(
        &project,
        llm.clone(),
        Arc::new(TuiApprover {
            tx: appr_tx,
            allowed: Mutex::new(HashSet::new()),
        }),
        Some(event_store),
        bus.clone(),
        &limits,
    )?);

    let mut app = App::new(
        Header {
            project: project
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| project.display().to_string()),
            project_root: project.to_string_lossy().replace('\\', "/"),
            mode: golem_policy::mode_name(mode).to_string(),
            profile: opts.profile.clone(),
            session: opened.session.id.to_string(),
            ctx_size: limits.ctx_size,
        },
        opts.show_thinking,
    );
    app.notice(
        Level::Info,
        format!(
            "GOLEM · projekt {} · {} · /help = nápověda",
            project.display(),
            if opened.resumed {
                "pokračování relace"
            } else {
                "nová relace"
            }
        ),
    );
    for w in runtime.hooks.warnings.iter().chain(&mcp_warnings) {
        app.notice(Level::Warn, w.clone());
    }
    if opened.resumed {
        let n = opened.session.messages.len();
        app.notice(Level::Info, format!("načteno {n} zpráv z uložené relace"));
        if let Some(Some(t)) = opened
            .session
            .messages
            .iter()
            .rev()
            .find(|m| m.role == golem_types::Role::Assistant && m.tool_calls.is_empty())
            .map(|m| {
                m.content.iter().find_map(|p| match p {
                    golem_types::ContentPart::Text { text } => Some(text.clone()),
                    _ => None,
                })
            })
        {
            app.entries.push(app::Entry::Assistant(format!(
                "(poslední odpověď)\n{}",
                t.trim()
            )));
        }
    }
    match &opened.kv_restore {
        Some(Ok(s)) => app.notice(Level::Info, format!("↺ KV relace obnovena za {s:.1} s")),
        Some(Err(e)) => app.notice(
            Level::Warn,
            format!("KV relace se neobnovila ({e}) – první tah přepočítá historii"),
        ),
        None => {}
    }
    let mut record = opened.record;
    let session = Arc::new(tokio::sync::Mutex::new(opened.session));
    let mut cfg = RunConfig {
        mode,
        max_turns: opts.max_turns,
        profile: opts.profile.clone(),
        parallel_readonly_tools: false,
        context: limits,
    };
    let mut first_message = true;
    let mut pending_note: Option<String> = None;

    let mut terminal = ratatui::init();
    let mut keys = EventStream::new();
    let mut bus_rx = bus.subscribe();
    let mut tick = tokio::time::interval(Duration::from_millis(120));
    let mut task: Option<tokio::task::JoinHandle<RunOutcome>> = None;

    let result: anyhow::Result<()> = async {
        loop {
            terminal.draw(|f| view::render(f, &app))?;
            let mut actions: Vec<Action> = vec![];
            tokio::select! {
                Some(ev) = keys.next() => match ev? {
                    TermEvent::Key(k) if k.kind != KeyEventKind::Release => {
                        if let Some(a) = app.on_key(k) { actions.push(a); }
                    }
                    _ => {}
                },
                ev = bus_rx.recv() => {
                    if let Ok(ev) = ev { app.on_event(&ev); }
                    // dávka: zbytek fronty bez překreslování po každém tokenu
                    while let Ok(ev) = bus_rx.try_recv() { app.on_event(&ev); }
                },
                // další žádost (paralelní subagenti) až po zodpovězení předchozí
                Some((req, reply)) = appr_rx.recv(), if app.approval.is_none() => {
                    app.approval = Some(PendingApproval { req, reply: Some(reply) });
                },
                done = async { task.as_mut().expect("task").await }, if task.is_some() => {
                    task = None;
                    while let Ok(ev) = bus_rx.try_recv() { app.on_event(&ev); }
                    let plan_ready = matches!(&done, Ok(o) if golem_agent::plan::plan_ready(cfg.mode, o));
                    let summary = match done {
                        Ok(o) => format!(
                            "{} · {} tahů · {} nástrojů · {:.0} s",
                            match o.stop {
                                golem_agent::StopReason::Completed => "✓ hotovo".to_string(),
                                other => format!("⚠ {other:?}"),
                            },
                            o.turns, o.tool_calls, o.elapsed_s
                        ),
                        Err(e) => format!("✗ běh selhal: {e}"),
                    };
                    app.finish_run(summary);
                    app.plan_review = plan_ready;
                    let s = session.lock().await;
                    if let Err(e) = session::persist(llm.as_ref(), &store, &s, &mut record, false).await {
                        app.notice(Level::Error, format!("relaci se nepodařilo uložit: {e}"));
                    }
                },
                _ = tick.tick() => { app.spinner = app.spinner.wrapping_add(1); },
            }

            let mut queue: std::collections::VecDeque<Action> = actions.into();
            while let Some(action) = queue.pop_front() {
                match action {
                    Action::Quit => return Ok(()),
                    Action::Cancel => {
                        if let Some(t) = task.take() {
                            t.abort();
                            let _ = t.await;
                            let mut s = session.lock().await;
                            let fixed = s.close_dangling_tool_calls();
                            pending_note = Some(
                                "[runtime] Uživatel tvou předchozí odpověď přerušil (Esc); \
                                 rozepsaný text se neuložil."
                                    .to_string(),
                            );
                            app.finish_run("⏹ přerušeno".into());
                            app.notice(
                                Level::Warn,
                                if fixed > 0 {
                                    format!("⏹ přerušeno ({fixed} nedokončených volání nástrojů)")
                                } else {
                                    "⏹ přerušeno".to_string()
                                },
                            );
                            let _ = session::persist(llm.as_ref(), &store, &s, &mut record, false).await;
                        }
                    }
                    Action::PlanDecision(None) => {
                        app.plan_review = false;
                        app.notice(
                            Level::Info,
                            "Napiš připomínky k plánu – agent ho upraví (stále režim plan).",
                        );
                    }
                    Action::PlanDecision(Some(new)) => {
                        app.plan_review = false;
                        let name = golem_policy::mode_name(new).to_string();
                        mode = new;
                        cfg.mode = new;
                        app.header.mode = name.clone();
                        app.notice(Level::Info, format!("✓ plán schválen · režim → {name}"));
                        let mut user = golem_agent::plan::approved_message(&name);
                        if let Some(note) = pending_note.take() {
                            user = format!("{note}\n\n{user}");
                        }
                        app.start_run("✓ Schvaluji plán – proveď ho.");
                        let rt = runtime.clone();
                        let sess = session.clone();
                        let c = cfg.clone();
                        task = Some(tokio::spawn(async move {
                            let mut s = sess.lock_owned().await;
                            rt.run(&mut s, &user, &c).await
                        }));
                    }
                    Action::Answer(answer) => {
                        if let Some(mut p) = app.approval.take()
                            && let Some(reply) = p.reply.take()
                        {
                            let _ = reply.send(answer);
                        }
                    }
                    Action::Submit(text) => {
                        app.start_run(&text);
                        let (mut user, _) = crate::setup::with_skill_mentions(&skills, &text);
                        if let Some(note) = pending_note.take() {
                            user = format!("{note}\n\n{user}");
                        }
                        if first_message {
                            user = format!(
                                "{}\n\n{user}",
                                environment_block(&project, chrono::Local::now())
                            );
                            first_message = false;
                        }
                        let rt = runtime.clone();
                        let sess = session.clone();
                        let c = cfg.clone();
                        task = Some(tokio::spawn(async move {
                            let mut s = sess.lock_owned().await;
                            s.user_asked();
                            rt.run(&mut s, &user, &c).await
                        }));
                    }
                    Action::Command(cmd) => match cmd {
                        SlashCommand::Help => app.notice(Level::Info, HELP),
                        SlashCommand::Clear => app.entries.clear(),
                        SlashCommand::Mode(None) => app.notice(
                            Level::Info,
                            format!("režim: {} (ask, accept-edits, plan, auto)", golem_policy::mode_name(mode)),
                        ),
                        SlashCommand::Mode(Some(m)) => match parse_mode(&m) {
                            Some(new) if app.running() => {
                                let _ = new;
                                app.notice(Level::Warn, "režim se mění jen mezi běhy agenta")
                            }
                            Some(new) => {
                                mode = new;
                                cfg.mode = new;
                                app.header.mode = m.clone();
                                pending_note = Some(if new == PermissionMode::Plan {
                                    format!(
                                        "[runtime] Uživatel změnil režim oprávnění na plan. {}",
                                        golem_agent::plan::PLAN_GUIDE
                                    )
                                } else {
                                    format!("[runtime] Uživatel změnil režim oprávnění na {m}.")
                                });
                                app.notice(Level::Info, format!("režim → {m}"));
                            }
                            None => app.notice(Level::Warn, format!("neznámý režim {m}")),
                        },
                        SlashCommand::Profile(None) => {
                            app.notice(Level::Info, format!("profil: {}", cfg.profile))
                        }
                        SlashCommand::Profile(Some(p)) => {
                            cfg.profile = p.clone();
                            app.header.profile = p.clone();
                            app.notice(Level::Info, format!("profil → {p}"));
                        }
                        SlashCommand::Compact => {
                            if app.running() {
                                app.notice(Level::Warn, "komprese jde jen mezi běhy agenta");
                            } else {
                                let rt = runtime.clone();
                                let sess = session.clone();
                                let c = cfg.clone();
                                app.start_run("/compact");
                                task = Some(tokio::spawn(async move {
                                    let mut s = sess.lock_owned().await;
                                    let started = std::time::Instant::now();
                                    let ok = rt.compact(&mut s, &c).await;
                                    RunOutcome {
                                        stop: if ok {
                                            golem_agent::StopReason::Completed
                                        } else {
                                            golem_agent::StopReason::Error("nebylo co komprimovat".into())
                                        },
                                        turns: 0,
                                        final_text: String::new(),
                                        usage: Default::default(),
                                        tool_calls: 0,
                                        tool_errors: 0,
                                        invalid_tool_calls: 0,
                                        elapsed_s: started.elapsed().as_secs_f32(),
                                    }
                                }));
                            }
                        }
                        SlashCommand::Rewind(_, _) if app.running() => {
                            app.notice(Level::Warn, "rewind jde jen mezi běhy agenta")
                        }
                        SlashCommand::Rewind(None, _) => {
                            let s = session.lock().await;
                            app.notice(Level::Info, session::checkpoint_list(&s));
                        }
                        SlashCommand::Rewind(Some(n), what) => {
                            let what = what.unwrap_or_default();
                            let (files, chat) = match what.as_str() {
                                "soubory" | "files" => (true, false),
                                "konverzace" | "chat" => (false, true),
                                _ => (true, true),
                            };
                            match n.parse::<usize>() {
                                Ok(turns) => {
                                    let mut s = session.lock().await;
                                    match s.rewind(turns, files, chat) {
                                        Ok(r) => {
                                            session::audit_rewind(&store, &s, &r).await;
                                            app.notice(Level::Info, session::rewind_summary(&r, &project));
                                            if r.messages_removed.is_some() {
                                                pending_note = Some(format!(
                                                    "[runtime] Uživatel vrátil relaci o {turns} tah(ů) \
                                                     (/rewind): soubory i konverzace jsou ve stavu \
                                                     před nimi."
                                                ));
                                                if !s.messages.iter().any(|m| m.role == golem_types::Role::User) {
                                                    first_message = true;
                                                }
                                            } else if files {
                                                pending_note = Some(format!(
                                                    "[runtime] Uživatel vrátil soubory o {turns} tah(ů) \
                                                     zpět (/rewind); znovu je přečti, než je změníš."
                                                ));
                                            }
                                            if let Err(e) = session::persist(llm.as_ref(), &store, &s, &mut record, false).await {
                                                app.notice(Level::Error, format!("relaci se nepodařilo uložit: {e}"));
                                            }
                                        }
                                        Err(e) => app.notice(Level::Warn, format!("rewind: {e}")),
                                    }
                                }
                                Err(_) => app.notice(Level::Warn, "použití: /rewind [N] [soubory|konverzace]"),
                            }
                        }
                        SlashCommand::Branch(..)
                        | SlashCommand::Edit(_)
                        | SlashCommand::Retry
                        | SlashCommand::Switch(_)
                            if app.running() =>
                        {
                            app.notice(Level::Warn, "větve jde měnit jen mezi běhy agenta")
                        }
                        SlashCommand::Sessions => {
                            let id = session.lock().await.id.to_string();
                            match session::sessions_tree(&store, &project, Some(&id)).await {
                                Ok(t) => app.notice(Level::Info, t),
                                Err(e) => app.notice(Level::Error, format!("relace: {e}")),
                            }
                        }
                        cmd @ (SlashCommand::Branch(..) | SlashCommand::Edit(_) | SlashCommand::Retry) => {
                            let (n, files) = match &cmd {
                                SlashCommand::Branch(n, what) => (
                                    n.clone(),
                                    matches!(what.as_deref(), Some("soubory" | "files")),
                                ),
                                SlashCommand::Edit(n) => (n.clone(), false),
                                _ => (None, false),
                            };
                            let Ok(turns) = n.as_deref().unwrap_or("1").parse::<usize>() else {
                                app.notice(Level::Warn, "použití: /branch [N] [soubory] · /edit [N] · /retry");
                                continue;
                            };
                            let mut s = session.lock().await;
                            let prompt = s.turn_prompt(turns);
                            if !matches!(cmd, SlashCommand::Branch(..)) && prompt.is_none() {
                                app.notice(Level::Warn, format!("zadání tahu {turns} není k dispozici (komprese nebo starší relace)"));
                                continue;
                            }
                            // rodič uložený v aktuálním stavu
                            let _ = session::persist(llm.as_ref(), &store, &s, &mut record, false).await;
                            match session::branch(&store, &mut s, &mut record, turns, files).await {
                                Ok(r) => {
                                    app.header.session = s.id.to_string();
                                    let mut msg = format!(
                                        "⑂ větev {} z {} – konverzace bez posledních {turns} tahů (původní relace zůstává: /sessions, /switch)",
                                        s.id,
                                        record.parent_id.as_deref().unwrap_or("?")
                                    );
                                    if files {
                                        msg.push_str(&format!("\n{}", session::rewind_summary(&r, &project)));
                                    } else {
                                        msg.push_str("\nsoubory beze změny (i je vrátit: /branch N soubory)");
                                    }
                                    app.notice(Level::Info, msg);
                                    pending_note = Some(format!(
                                        "[runtime] Uživatel vytvořil větev relace: konverzace je ve stavu před \
                                         posledními {turns} tahy. {}",
                                        if files {
                                            "Soubory jsou vrácené do stejného stavu."
                                        } else {
                                            "Soubory se nevracely – mohou obsahovat změny z vynechaných tahů; \
                                             než je změníš, přečti je."
                                        }
                                    ));
                                    if !s.messages.iter().any(|m| m.role == golem_types::Role::User) {
                                        first_message = true;
                                    }
                                    match (cmd, prompt) {
                                        (SlashCommand::Edit(_), Some(p)) => {
                                            app.input.set(&p);
                                            app.notice(Level::Info, "uprav zadání ve vstupu a odešli (Enter)");
                                        }
                                        (SlashCommand::Retry, Some(p)) => queue.push_back(Action::Submit(p)),
                                        _ => {}
                                    }
                                }
                                Err(e) => app.notice(Level::Warn, format!("větev: {e}")),
                            }
                        }
                        SlashCommand::Switch(None) => {
                            app.notice(Level::Info, "použití: /switch <id> (seznam: /sessions)")
                        }
                        SlashCommand::Switch(Some(id)) => {
                            let found = match session::find_resumed(&store, Some(&id), Some(&project)).await {
                                Ok(Some(f)) if f.0.project == project.to_string_lossy() => f,
                                Ok(_) => {
                                    app.notice(Level::Warn, "relace patří jinému projektu");
                                    continue;
                                }
                                Err(e) => {
                                    app.notice(Level::Warn, format!("přepnutí: {e}"));
                                    continue;
                                }
                            };
                            {
                                let s = session.lock().await;
                                if s.id.0 == found.0.id {
                                    app.notice(Level::Info, "tahle relace už je otevřená");
                                    continue;
                                }
                                let _ = session::persist(llm.as_ref(), &store, &s, &mut record, true).await;
                            }
                            match session::open(&env, llm.as_ref(), &project, Some(found), golem_policy::mode_name(mode), None).await {
                                Ok(o) => {
                                    let n = o.session.messages.len();
                                    let last = o
                                        .session
                                        .messages
                                        .iter()
                                        .rev()
                                        .find(|m| m.role == golem_types::Role::Assistant && m.tool_calls.is_empty())
                                        .and_then(|m| m.content.iter().find_map(|p| match p {
                                            golem_types::ContentPart::Text { text } => Some(text.clone()),
                                            _ => None,
                                        }));
                                    app.header.session = o.session.id.to_string();
                                    *session.lock().await = o.session;
                                    record = o.record;
                                    first_message = true;
                                    pending_note = Some(
                                        "[runtime] Uživatel přepnul na tuto relaci (větev). Soubory projektu \
                                         se při přepnutí nemění – než je změníš, přečti je."
                                            .into(),
                                    );
                                    app.notice(
                                        Level::Info,
                                        format!(
                                            "⇄ relace {} ({n} zpráv{}) · soubory projektu zůstaly, jak jsou",
                                            record.id,
                                            match &o.kv_restore {
                                                Some(Ok(t)) => format!(", KV obnovena za {t:.1} s"),
                                                _ => String::new(),
                                            }
                                        ),
                                    );
                                    if let Some(t) = last {
                                        app.entries.push(app::Entry::Assistant(format!("(poslední odpověď)\n{}", t.trim())));
                                    }
                                }
                                Err(e) => app.notice(Level::Error, format!("přepnutí: {e}")),
                            }
                        }
                        SlashCommand::Unknown(name) => {
                            app.notice(Level::Warn, format!("neznámý příkaz /{name} – /help"))
                        }
                    },
                }
            }
        }
    }
    .await;

    ratatui::restore();
    if let Some(t) = task.take() {
        t.abort();
        let _ = t.await;
    }
    let mut s = session.lock().await;
    s.close_dangling_tool_calls();
    if s.messages.iter().any(|m| m.role == golem_types::Role::User) {
        match session::persist(llm.as_ref(), &store, &s, &mut record, true).await {
            Ok(Some(Ok(t))) => eprintln!("💾 relace uložena (KV {t:.1} s)"),
            Ok(Some(Err(e))) => eprintln!("💾 relace uložena (KV se neuložila: {e})"),
            Ok(None) => {}
            Err(e) => eprintln!("⚠ relaci se nepodařilo uložit: {e}"),
        }
        eprintln!("↪ pokračování: golem --resume {}", s.id);
    }
    // rozdělaný zápis do paměti z posledního běhu
    if let Some(m) = &runtime.memory {
        m.flush(std::time::Duration::from_secs(60)).await;
    }
    result
}
