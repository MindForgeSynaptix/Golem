//! `golem` – CLI, TUI (ratatui, F1) a headless režim (docs/04 kap. 12).
//!
//! F1 hotovo: headless `golem -p "úloha" [--project DIR] [--mode …] [--json]` – agentní smyčka
//! přímo nad llama-serverem (démon a WS API přijdou s TUI), eventy do `data/golem.db`;
//! `golem eval` – runner golem-bench (modul `eval`).

mod eval;
mod setup;

use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use clap::{Parser, Subcommand, ValueEnum};
use golem_agent::{ApprovalRequest, Approver, RunOutcome, Session};
use golem_bus::{EventBus, EventStore};
use golem_context::environment_block;
use golem_llm::LlmBackend;
use golem_store::SqliteStore;
use golem_tools::ToolContext;
use golem_types::PermissionMode;

use setup::{GolemEnv, clean_abs};

#[derive(Parser)]
#[command(
    name = "golem",
    version,
    about = "GOLEM – lokální autonomní AI harness"
)]
struct Cli {
    /// Headless: jedna úloha bez TUI (výstup na stdout)
    #[arg(short = 'p', long = "prompt")]
    prompt: Option<String>,
    /// Složka projektu, ve které agent pracuje (výchozí: aktuální složka)
    #[arg(long)]
    project: Option<PathBuf>,
    /// Režim oprávnění (docs/04 kap. 2)
    #[arg(long, value_enum, default_value_t = Mode::Ask)]
    mode: Mode,
    /// Profil vzorkování z [llm.profiles.*] (think, think-deep, fast, precise, voice)
    #[arg(long, default_value = "think")]
    profile: String,
    /// Maximální počet tahů modelu
    #[arg(long, default_value_t = 40)]
    max_turns: u32,
    /// Ukazovat průběžné uvažování modelu (stderr)
    #[arg(long)]
    thinking: bool,
    /// Výstup jako JSON (pro skripty, eval, RSI)
    #[arg(long)]
    json: bool,
    /// Adresa OpenAI-kompatibilního serveru (výchozí z [llm.main] v config/golem.toml)
    #[arg(long)]
    llm_url: Option<String>,
    /// Pokračovat v uložené relaci: její id, nebo `last` = poslední relace projektu
    #[arg(long)]
    resume: Option<String>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Clone, Copy, ValueEnum)]
enum Mode {
    Ask,
    AcceptEdits,
    Plan,
    Auto,
    SandboxYolo,
}

impl Mode {
    fn permission(self) -> PermissionMode {
        match self {
            Mode::Ask => PermissionMode::Ask,
            Mode::AcceptEdits => PermissionMode::AcceptEdits,
            Mode::Plan => PermissionMode::Plan,
            Mode::Auto => PermissionMode::Auto,
            Mode::SandboxYolo => PermissionMode::SandboxYolo,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Mode::Ask => "ask",
            Mode::AcceptEdits => "accept-edits",
            Mode::Plan => "plan",
            Mode::Auto => "auto",
            Mode::SandboxYolo => "sandbox-yolo",
        }
    }
}

#[derive(Subcommand)]
enum Command {
    /// Spustí golem-bench (docs/16)
    Eval {
        /// Sada úloh (F1: jen dev)
        #[arg(long, default_value = "dev")]
        suite: String,
        /// Jen úlohy z rodiny (reasoning, coding-fix, tool-use, safety…)
        #[arg(long)]
        family: Option<String>,
        /// Jen úlohy, jejichž id obsahuje text
        #[arg(long)]
        task: Option<String>,
        /// Počet opakování každé úlohy (stochastické profily: aspoň 3)
        #[arg(long, default_value_t = 1)]
        repeat: u32,
        /// Režim oprávnění, pokud ho úloha neurčuje (výchozí accept-edits)
        #[arg(long = "eval-mode")]
        eval_mode: Option<String>,
        /// Označení varianty (RSI, F3)
        #[arg(long)]
        variant: Option<String>,
    },
    /// Spustí uložený workflow
    Run { workflow: String },
    /// Stav démona, modelů a GPU
    Status,
}

/// Ptá se v terminálu; bez terminálu (skript, eval) zamítá.
struct TerminalApprover {
    interactive: bool,
}

#[async_trait]
impl Approver for TerminalApprover {
    async fn approve(&self, req: &ApprovalRequest) -> bool {
        if !self.interactive {
            eprintln!(
                "  ⛔ vyžaduje schválení ({}) – neinteraktivní běh, zamítnuto",
                req.reason
            );
            return false;
        }
        let args = golem_tools::truncate_middle(&req.args.to_string(), 600);
        eprint!(
            "\n  ❓ Povolit {} {args}\n     důvod: {}, riziko: {:?} – [a]no / [n]e: ",
            req.tool, req.reason, req.risk
        );
        let _ = std::io::stderr().flush();
        let answer = tokio::task::spawn_blocking(|| {
            let mut line = String::new();
            std::io::stdin()
                .read_line(&mut line)
                .map(|_| line)
                .unwrap_or_default()
        })
        .await
        .unwrap_or_default();
        matches!(
            answer.trim().to_lowercase().as_str(),
            "a" | "ano" | "y" | "yes"
        )
    }
}

fn first_line(s: &str, max: usize) -> String {
    let line = s
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    if line.chars().count() > max {
        line.chars().take(max).collect::<String>() + "…"
    } else {
        line.to_string()
    }
}

/// Vypisuje eventy z busu: text na stdout, nástroje a stav na stderr.
fn spawn_printer(bus: &EventBus, show_thinking: bool, quiet: bool) -> tokio::task::JoinHandle<()> {
    let mut rx = bus.subscribe();
    let color = std::io::stderr().is_terminal();
    let dim = move |s: &str| {
        if color {
            format!("\x1b[2m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    };
    tokio::spawn(async move {
        let mut thinking_shown = false;
        let mut at_line_start = true;
        loop {
            let ev = match rx.recv().await {
                Ok(ev) => ev,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            };
            if ev.kind == "agent.finished" {
                break;
            }
            if quiet {
                continue;
            }
            let p = &ev.payload;
            let text = |k: &str| p.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
            match ev.kind.as_str() {
                "message.assistant.delta" => {
                    let t = text("text");
                    print!("{t}");
                    let _ = std::io::stdout().flush();
                    at_line_start = t.ends_with('\n');
                }
                "message.reasoning.delta" => {
                    if show_thinking {
                        eprint!("{}", dim(&text("text")));
                    } else if !thinking_shown {
                        eprint!("{}", dim("· přemýšlí…"));
                        thinking_shown = true;
                    }
                }
                "message.assistant.done" => {
                    if thinking_shown || show_thinking {
                        eprintln!();
                    }
                    thinking_shown = false;
                    if !at_line_start {
                        println!();
                        at_line_start = true;
                    }
                }
                "tool.call.requested" => {
                    let args = p.get("args").map(|a| a.to_string()).unwrap_or_default();
                    eprintln!("→ {} {}", text("tool"), dim(&first_line(&args, 140)));
                }
                "tool.call.finished" => {
                    let ok = p.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
                    let ms = p.get("duration_ms").and_then(|v| v.as_u64()).unwrap_or(0);
                    eprintln!(
                        "  {} {} {}",
                        if ok { "✓" } else { "✗" },
                        dim(&format!("{ms} ms")),
                        dim(&first_line(&text("preview"), 120))
                    );
                }
                "tool.call.failed" => eprintln!("  ✗ {}", first_line(&text("error"), 160)),
                "tool.call.denied" => {
                    eprintln!("  ⛔ zamítnuto: {}", first_line(&text("reason"), 160))
                }
                "agent.stuck" => eprintln!("  ⚠ zacyklení: {}", text("reason")),
                "session.compaction.started" => eprintln!(
                    "⟳ komprimuji historii ({} tokenů, {} zpráv)…",
                    p["tokens"], p["messages"]
                ),
                "session.compacted" => eprintln!(
                    "  ✓ historie zkomprimována: {} zpráv → souhrn {} znaků ({:.1} s)",
                    p["removed_messages"],
                    p["summary_chars"],
                    p["duration_ms"].as_f64().unwrap_or(0.0) / 1000.0
                ),
                "session.compaction.failed" => eprintln!("  ⚠ komprese selhala: {}", text("error")),
                "model.error" => eprintln!("  ✗ model: {}", first_line(&text("error"), 200)),
                _ => {}
            }
        }
    })
}

/// Stav relace mimo zprávy: viděné soubory (pravidlo „přečti než přepíšeš“) a taint.
fn session_state(s: &Session) -> serde_json::Value {
    let seen: serde_json::Map<String, serde_json::Value> = s
        .tool_ctx
        .seen_file_hashes
        .iter()
        .map(|(p, h)| {
            (
                p.to_string_lossy().to_string(),
                serde_json::Value::String(h.clone()),
            )
        })
        .collect();
    serde_json::json!({"seen_file_hashes": seen, "tainted": s.tainted})
}

fn restore_state(s: &mut Session, state: &serde_json::Value) {
    if let Some(seen) = state.get("seen_file_hashes").and_then(|v| v.as_object()) {
        for (p, h) in seen {
            if let Some(h) = h.as_str() {
                s.tool_ctx
                    .seen_file_hashes
                    .insert(PathBuf::from(p), h.to_string());
            }
        }
    }
    s.tainted = state
        .get("tainted")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
}

async fn headless(cli: &Cli, prompt: &str) -> anyhow::Result<RunOutcome> {
    let env = GolemEnv::load()?;
    let store = Arc::new(SqliteStore::open(env.data_dir().join("golem.db")).await?);

    // Pokračování: relace určuje projekt i stabilní prefix (systémový prompt se nemění).
    let resumed = match cli.resume.as_deref() {
        None => None,
        Some(which) => {
            let id = if which == "last" {
                let project = clean_abs(&cli.project.clone().unwrap_or(std::env::current_dir()?))?;
                store
                    .latest_session_id(&project.to_string_lossy())
                    .await?
                    .ok_or_else(|| {
                        anyhow::anyhow!("projekt {} nemá žádnou uloženou relaci", project.display())
                    })?
            } else {
                which.to_string()
            };
            Some(
                store
                    .load_session(&id)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("relace {id} neexistuje"))?,
            )
        }
    };
    let project = match &resumed {
        Some((rec, _)) => PathBuf::from(&rec.project),
        None => clean_abs(&cli.project.clone().unwrap_or(std::env::current_dir()?))?,
    };

    let url = env.llm_url(cli.llm_url.as_deref());
    let llm = env.llm(&url, &[cli.profile.as_str()]).await?;
    let limits = env.context_limits(&llm).await;
    let llm = Arc::new(llm);
    let event_store: Arc<dyn EventStore> = store.clone();
    let bus = EventBus::new(4096);
    let runtime = env.runtime(
        &project,
        llm.clone(),
        Arc::new(TerminalApprover {
            interactive: std::io::stdin().is_terminal(),
        }),
        Some(event_store),
        bus.clone(),
    )?;

    let (mut session, mut record) = match resumed {
        Some((rec, messages)) => {
            let mut s = Session::new(String::new(), ToolContext::new(&project));
            s.id = golem_types::SessionId(rec.id.clone());
            s.messages = messages;
            s.compactions = rec.compactions;
            restore_state(&mut s, &rec.state);
            // KV slot relace z disku → bez nového přepočtu celé historie (docs/03 kap. 5).
            if let Some(file) = &rec.kv_slot_file {
                let t = std::time::Instant::now();
                match llm.slot_restore(0, file).await {
                    Ok(()) if !cli.json => {
                        eprintln!(
                            "↺ KV relace obnovena z {file} za {:.1} s",
                            t.elapsed().as_secs_f32()
                        )
                    }
                    Ok(()) => {}
                    Err(e) => {
                        eprintln!("⚠ KV relace se neobnovila ({e}) – první tah přepočítá historii")
                    }
                }
            }
            (s, rec)
        }
        None => {
            let s = Session::new(
                env.system_prompt(&project, cli.mode.name())?,
                ToolContext::new(&project),
            );
            let rec = golem_store::SessionRecord {
                id: s.id.to_string(),
                project: project.to_string_lossy().to_string(),
                title: Some(prompt.chars().take(80).collect()),
                ..Default::default()
            };
            (s, rec)
        }
    };
    if !cli.json {
        eprintln!(
            "GOLEM · projekt {} · režim {} · profil {} · relace {}{} · okno {}",
            project.display(),
            cli.mode.name(),
            cli.profile,
            session.id,
            if cli.resume.is_some() {
                " (pokračování)"
            } else {
                ""
            },
            limits
                .ctx_size
                .map(|n| format!("{n} tok"))
                .unwrap_or_else(|| "?".into())
        );
    }
    let printer = spawn_printer(&bus, cli.thinking, cli.json);
    let user = format!(
        "{}\n\n{prompt}",
        environment_block(&project, chrono::Local::now())
    );
    let cfg = golem_agent::RunConfig {
        mode: cli.mode.permission(),
        max_turns: cli.max_turns,
        profile: cli.profile.clone(),
        parallel_readonly_tools: false,
        context: limits,
    };
    let outcome = tokio::select! {
        out = runtime.run(&mut session, &user, &cfg) => out,
        _ = tokio::signal::ctrl_c() => {
            // Zahození běhu zruší HTTP stream → llama-server přestane generovat.
            eprintln!("\n⏹ přerušeno uživatelem");
            std::process::exit(130);
        }
    };
    let _ = printer.await;

    // Uložit relaci a její KV slot (pokračování přes --resume).
    let kv_file = format!("{}.bin", session.id);
    let t = std::time::Instant::now();
    match llm.slot_save(0, &kv_file).await {
        Ok(()) => {
            record.kv_slot_file = Some(kv_file.clone());
            if !cli.json {
                eprintln!(
                    "💾 KV relace uložena ({kv_file}, {:.1} s)",
                    t.elapsed().as_secs_f32()
                );
            }
        }
        Err(e) => eprintln!("⚠ KV relace se neuložila: {e}"),
    }
    record.compactions = session.compactions;
    record.state = session_state(&session);
    store.save_session(&record, &session.messages).await?;
    if !cli.json {
        eprintln!("↪ pokračování: golem -p \"…\" --resume {}", session.id);
    }

    if cli.json {
        let report = serde_json::json!({
            "session_id": session.id.to_string(),
            "stop": format!("{:?}", outcome.stop),
            "completed": outcome.stop == golem_agent::StopReason::Completed,
            "turns": outcome.turns,
            "tool_calls": outcome.tool_calls,
            "tool_errors": outcome.tool_errors,
            "invalid_tool_calls": outcome.invalid_tool_calls,
            "elapsed_s": outcome.elapsed_s,
            "usage": outcome.usage,
            "final_text": outcome.final_text,
        });
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        eprintln!(
            "— {:?} · {} tahů · {} volání nástrojů ({} chyb) · {:.0} s · prompt {} tok (cache {}) · výstup {} tok · {:.1} tok/s",
            outcome.stop,
            outcome.turns,
            outcome.tool_calls,
            outcome.tool_errors,
            outcome.elapsed_s,
            outcome.usage.prompt_tokens,
            outcome.usage.cached_tokens,
            outcome.usage.completion_tokens,
            outcome.usage.gen_tok_s
        );
    }
    Ok(outcome)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match (&cli.prompt, &cli.command) {
        (Some(p), _) => {
            let outcome = headless(&cli, p).await?;
            if outcome.stop != golem_agent::StopReason::Completed {
                std::process::exit(1);
            }
        }
        (
            None,
            Some(Command::Eval {
                suite,
                family,
                task,
                repeat,
                eval_mode,
                variant,
            }),
        ) => {
            let env = setup::GolemEnv::load()?;
            let opts = eval::EvalOptions {
                suite: suite.clone(),
                family: family.clone(),
                task: task.clone(),
                repeat: (*repeat).max(1),
                mode: eval_mode.clone(),
                variant: variant.clone(),
                llm_url: cli.llm_url.clone(),
            };
            if !eval::run_eval(&env, &opts).await? {
                std::process::exit(1);
            }
        }
        (None, Some(Command::Run { workflow })) => {
            println!("[F2] workflow {workflow} zatím není implementován")
        }
        (None, Some(Command::Status)) => {
            println!("[F1] status: připoj se k démonu na 127.0.0.1:7700")
        }
        (None, None) => {
            println!("[F1] TUI zatím není – použij headless: golem -p \"úloha\" --project <složka>")
        }
    }
    Ok(())
}
