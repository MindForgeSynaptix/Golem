//! `golem` – CLI, TUI (ratatui, F1) a headless režim (docs/04 kap. 12).
//!
//! F1 hotovo: headless `golem -p "úloha" [--project DIR] [--mode …] [--json]` – agentní smyčka
//! přímo nad llama-serverem (démon a WS API přijdou s TUI), eventy do `data/golem.db`.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, bail};
use async_trait::async_trait;
use clap::{Parser, Subcommand, ValueEnum};
use golem_agent::{AgentRuntime, ApprovalRequest, Approver, RunOutcome, Session, load_policy};
use golem_bus::{EventBus, EventStore};
use golem_context::{SystemVars, environment_block, project_instructions, render_system_prompt};
use golem_llm::{OpenAiClient, profiles_from_toml};
use golem_store::SqliteStore;
use golem_tools::{ToolContext, ToolRegistry};
use golem_types::{AgentId, PermissionMode};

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
        #[arg(long, default_value = "dev")]
        suite: String,
        #[arg(long)]
        variant: Option<String>,
    },
    /// Spustí uložený workflow
    Run { workflow: String },
    /// Stav démona, modelů a GPU
    Status,
}

/// Kořen GOLEMu: `GOLEM_HOME`, jinak hledání `config/golem.toml` nahoru od programu a od cwd.
fn golem_root() -> anyhow::Result<PathBuf> {
    if let Some(home) = std::env::var_os("GOLEM_HOME") {
        return Ok(PathBuf::from(home));
    }
    let mut starts = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        starts.push(exe);
    }
    if let Ok(cwd) = std::env::current_dir() {
        starts.push(cwd);
    }
    for start in starts {
        for dir in start.ancestors() {
            if dir.join("config/golem.toml").is_file() && dir.join("prompts").is_dir() {
                return Ok(dir.to_path_buf());
            }
        }
    }
    bail!("nenašel jsem kořen GOLEMu (config/golem.toml) – nastav proměnnou GOLEM_HOME")
}

/// Absolutní cesta bez Windows prefixu `\\?\` (ten by se propsal do promptu i policy).
fn clean_abs(p: &Path) -> anyhow::Result<PathBuf> {
    let abs =
        std::fs::canonicalize(p).with_context(|| format!("složka {} neexistuje", p.display()))?;
    let s = abs.to_string_lossy();
    Ok(PathBuf::from(
        s.strip_prefix(r"\\?\").unwrap_or(&s).to_string(),
    ))
}

fn config_str<'a>(cfg: &'a toml::Value, path: &[&str]) -> Option<&'a toml::Value> {
    path.iter().try_fold(cfg, |v, k| v.get(k))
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
                "model.error" => eprintln!("  ✗ model: {}", first_line(&text("error"), 200)),
                _ => {}
            }
        }
    })
}

async fn headless(cli: &Cli, prompt: &str) -> anyhow::Result<RunOutcome> {
    let root = clean_abs(&golem_root()?)?;
    let project = clean_abs(&cli.project.clone().unwrap_or(std::env::current_dir()?))?;
    let config_text = std::fs::read_to_string(root.join("config/golem.toml"))?;
    let config: toml::Value = toml::from_str(&config_text)?;

    // Model
    let profiles = profiles_from_toml(&config_text)?;
    if !profiles.contains_key(&cli.profile) {
        bail!(
            "neznámý profil {:?}; dostupné: {:?}",
            cli.profile,
            profiles.keys().collect::<Vec<_>>()
        );
    }
    let url = match &cli.llm_url {
        Some(u) => u.clone(),
        None => {
            let host = config_str(&config, &["llm", "main", "host"])
                .and_then(|v| v.as_str())
                .unwrap_or("127.0.0.1");
            let port = config_str(&config, &["llm", "main", "port"])
                .and_then(|v| v.as_integer())
                .unwrap_or(7701);
            format!("http://{host}:{port}")
        }
    };
    let llm = OpenAiClient::new("llm-main", &url, profiles)?;
    if !llm.health().await.unwrap_or(false) {
        bail!("model na {url} neběží – spusť: python scripts/start_llm.py --detach");
    }

    // Stabilní prefix: systémový prompt + instrukce projektu
    let template = std::fs::read_to_string(root.join("prompts/system/golem.md"))?;
    let mut system = render_system_prompt(
        &template,
        &SystemVars {
            mode: Some(cli.mode.name().into()),
            ..Default::default()
        },
    )
    .map_err(anyhow::Error::msg)?;
    let files: Vec<String> = config_str(&config, &["context", "instruction_files"])
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_else(|| vec!["GOLEM.md".into(), "AGENTS.md".into(), "CLAUDE.md".into()]);
    let file_refs: Vec<&str> = files.iter().map(String::as_str).collect();
    let max_tokens = config_str(&config, &["context", "instructions_max_tokens"])
        .and_then(|v| v.as_integer())
        .unwrap_or(2000);
    if let Some((name, text)) = project_instructions(&project, &file_refs, max_tokens as usize * 4)
    {
        system.push_str(&format!("\n\n# Instrukce projektu ({name})\n{text}"));
    }

    // Úložiště, policy, runtime
    let data_dir = config_str(&config, &["app", "data_dir"])
        .and_then(|v| v.as_str())
        .unwrap_or("data");
    let store: Arc<dyn EventStore> =
        Arc::new(SqliteStore::open(root.join(data_dir).join("golem.db")).await?);
    let policy = load_policy(&root, &project).map_err(anyhow::Error::msg)?;
    let bus = EventBus::new(4096);
    let runtime = AgentRuntime {
        llm: Arc::new(llm),
        tools: ToolRegistry::core(),
        policy: Arc::new(policy),
        approver: Arc::new(TerminalApprover {
            interactive: std::io::stdin().is_terminal(),
        }),
        store: Some(store),
        bus: bus.clone(),
        agent_id: AgentId("main".into()),
    };

    let mut session = Session::new(system, ToolContext::new(&project));
    if !cli.json {
        eprintln!(
            "GOLEM · projekt {} · režim {} · profil {} · relace {}",
            project.display(),
            cli.mode.name(),
            cli.profile,
            session.id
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
        (None, Some(Command::Eval { suite, variant })) => {
            println!(
                "[F1] eval zatím není implementován (suite={suite}, variant={variant:?}); použij scripts/smoke_test.py"
            )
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
