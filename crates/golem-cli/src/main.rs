//! `golem` – CLI, TUI (ratatui, F1) a headless režim (docs/04 kap. 12).
//!
//! F1 hotovo: TUI (`golem`, modul `tui`), headless `golem -p "úloha" [--project DIR] [--mode …]
//! [--json] [--resume …]` – agentní smyčka přímo nad llama-serverem (démon a WS API přijdou
//! později), eventy do `data/golem.db`; `golem eval` – runner golem-bench (modul `eval`).

mod eval;
mod evolve;
mod judge;
use golem_app::{session, setup};
mod modules;
mod telegram;
mod connect;
mod monitor;
mod backup;
mod kv;
mod membench;
mod memory;
mod models;
mod kb;
mod kbbench;
mod gpu;
mod image;
mod skill;
mod train;
mod sounds;
mod update;
mod tui;
mod workflow;

use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use clap::{Parser, Subcommand, ValueEnum};
use golem_agent::{ApprovalRequest, Approver, RunOutcome};
use golem_bus::{EventBus, EventStore};
use golem_context::environment_block;
use golem_store::SqliteStore;
use golem_types::PermissionMode;

use setup::GolemEnv;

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
    #[arg(long, global = true)]
    project: Option<PathBuf>,
    /// Režim oprávnění (docs/04 kap. 2)
    #[arg(long, global = true, value_enum, default_value_t = Mode::Ask)]
    mode: Mode,
    /// Profil vzorkování z [llm.profiles.*] (think, think-deep, fast, precise, voice)
    #[arg(long, global = true, default_value = "think")]
    profile: String,
    /// Nejvyšší počet tahů modelu; 0 = bez omezení
    #[arg(long, global = true, default_value_t = 0)]
    max_turns: u32,
    /// Ukazovat průběžné uvažování modelu (stderr)
    #[arg(long)]
    thinking: bool,
    /// Výstup jako JSON (pro skripty, eval, RSI)
    #[arg(long, global = true)]
    json: bool,
    /// Adresa OpenAI-kompatibilního serveru (výchozí z [llm.main] v config/golem.toml)
    #[arg(long)]
    llm_url: Option<String>,
    /// Pokračovat v uložené relaci: její id, nebo `last` = poslední relace projektu
    #[arg(long)]
    resume: Option<String>,
    /// Persona nové relace (config/personas/<id>.toml; výchozí [agent] default_persona)
    #[arg(long)]
    persona: Option<String>,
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
        /// Jen úlohy, jejichž id obsahuje text (víc částí odděl čárkou)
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
        /// Srovnávací běh: na co by se agent ptal, se schválí (jen do středního rizika)
        #[arg(long)]
        auto_approve: bool,
        /// Kolik pokusů naráz (rychlejší, ale časy jednotlivých pokusů pak nejsou srovnatelné)
        #[arg(long, default_value_t = 1)]
        parallel: u32,
        /// Místo úloh změří shodu judge se štítky v eval/judge/calibration.toml (cíl ≥ 80 %)
        #[arg(long)]
        calibrate_judge: bool,
    },
    /// Řízené sebezlepšování (docs/07): návrhy změn, měření, schválení, návrat
    Evolve {
        #[command(subcommand)]
        action: Option<evolve::EvolveAction>,
    },
    /// Trenažér: malí specialisté dotrénovaní na tomhle počítači (docs/09)
    Train {
        #[command(subcommand)]
        action: Option<train::TrainAction>,
    },
    /// Spustí uložený workflow
    Run { workflow: String },
    /// Lokální modely a doplňky: přehled, stažení, volba hlavního modelu
    Models {
        #[command(subcommand)]
        action: Option<models::ModelsAction>,
    },
    /// Obchod s moduly: programy, které Golem sám stáhne, nastaví a připojí jako nástroje
    Module {
        #[command(subcommand)]
        action: Option<modules::ModuleAction>,
    },
    /// Nastaví Golema podle tohohle počítače: model, kontext a výkonnostní volby
    Tune {
        /// Nastavit rovnou, jinak jen návrh
        #[arg(long, conflicts_with = "undo")]
        apply: bool,
        /// Vrátit nastavení před prvním automatickým
        #[arg(long)]
        undo: bool,
        /// Změřit rychlost běžícího modelu
        #[arg(long)]
        measure: bool,
    },
    /// Stav démona, modelů a GPU
    Status,
    /// Vypne démona i s modely (jako Ctrl+C v jeho okně)
    Stop {
        /// Vypnout, i když Golem právě pracuje
        #[arg(long)]
        force: bool,
    },
    /// Hooky (docs/04 kap. 5): přehled a potvrzení důvěry
    Hooks {
        #[command(subcommand)]
        action: Option<HooksAction>,
    },
    /// MCP (docs/13): připojené servery, potvrzení důvěry, GOLEM jako MCP server
    Mcp {
        #[command(subcommand)]
        action: Option<McpAction>,
    },
    /// Vrátí uloženou relaci o N tahů: soubory změněné nástroji GOLEMu i konverzaci (docs/04 kap. 8)
    Rewind {
        /// O kolik tahů vrátit (bez čísla jen výpis tahů)
        turns: Option<usize>,
        /// Relace: id, nebo `last` = poslední relace projektu
        #[arg(long, default_value = "last")]
        session: String,
        /// Vrátit jen soubory (konverzace zůstane)
        #[arg(long, conflicts_with = "chat_only")]
        files_only: bool,
        /// Vrátit jen konverzaci (soubory zůstanou)
        #[arg(long)]
        chat_only: bool,
    },
    /// Relace projektu jako strom (větve pod rodičem)
    Sessions,
    /// Persony (config/personas): jméno, nástroje, profil, veřejná/soukromá
    Personas,
    /// Workflow: uložené postupy v YAML (config/workflows, <projekt>/.golem/workflows) – docs/04 kap. 11
    Workflow {
        #[command(subcommand)]
        action: Option<workflow::WorkflowAction>,
    },
    /// Plánované úlohy agenta (cron; spouští je golem-daemon) – docs/04 kap. 11
    Cron {
        #[command(subcommand)]
        action: Option<CronAction>,
    },
    /// Větev relace: nová relace s konverzací bez posledních N tahů; původní zůstane (docs/04 kap. 9)
    Branch {
        /// Kolik posledních tahů větev nepřevezme (výchozí 1 = úprava/regenerace poslední zprávy)
        #[arg(default_value_t = 1)]
        turns: usize,
        /// Relace: id, nebo `last` = poslední relace projektu
        #[arg(long, default_value = "last")]
        session: String,
        /// Vrátit i soubory změněné v těch tazích (jinak zůstanou, jak jsou)
        #[arg(long)]
        files: bool,
    },
    /// Jiné harnessy (Claude Code, Codex, OpenCode, Hermes) na lokálním modelu přes bránu démona
    Connect(connect::ConnectArgs),
    /// Monitoring: GPU/VRAM/teplota, RAM/CPU, model (tok/s, KV), agent (tokeny, latence, chyby nástrojů)
    Monitor(monitor::MonitorArgs),
    /// GPU: kdo ji drží, spuštění programu s GPU jen pro sebe (modely se odloží a vrátí)
    Gpu {
        #[command(subcommand)]
        action: Option<gpu::GpuAction>,
    },
    /// Obrázek podle popisu nebo úprava předlohy (GPU si půjčí a vrátí)
    Image(image::ImageArgs),
    /// Hudba nebo píseň podle popisu (GPU si půjčí a vrátí)
    Music(sounds::MusicArgs),
    /// Zvukový efekt podle popisu (GPU si půjčí a vrátí)
    Sfx(sounds::SfxArgs),
    /// Zálohy data/: přehled, záloha teď, ověření, obnova (plánované zálohy dělá démon)
    Backup {
        #[command(subcommand)]
        action: Option<backup::BackupAction>,
    },
    /// Uložené KV sloty relací (data/kv-slots): přehled a úklid
    Kv {
        #[command(subcommand)]
        action: Option<kv::KvAction>,
    },
    /// Dlouhodobá paměť (NCM): přehled, hledání, archivace, konsolidace, export/import
    Memory {
        #[command(subcommand)]
        action: Option<memory::MemoryAction>,
    },
    /// Dovednosti: seznam, učení z podkladů, měření přínosu, schvalování
    Skill {
        #[command(subcommand)]
        action: Option<skill::SkillAction>,
    },
    /// Knowledge base: dokumenty pro agenta (soubory, složky, weby) – přidání, hledání, odebrání
    Kb {
        #[command(subcommand)]
        action: Option<kb::KbAction>,
    },
    /// Notifikace: `golem notify test` ukáže zkušební systémovou notifikaci
    Notify {
        /// test
        what: String,
    },
    /// Aktualizace: kontrola GOLEMu a llama.cpp, instalace nové verze GOLEMu nebo buildu llama.cpp
    Update {
        #[command(subcommand)]
        action: Option<update::UpdateAction>,
    },
    /// Konektor Telegram (běží v golem-daemonu): token bota, ID uživatelů, stav
    Telegram {
        #[command(subcommand)]
        action: Option<telegram::TelegramAction>,
    },
}

#[derive(Subcommand)]
enum CronAction {
    /// Úlohy, jejich termíny a poslední běh (výchozí)
    List,
    /// Nová úloha nad projektem (`--project`) v režimu `--mode` (výchozí ask = jen čtení)
    Add {
        /// Kdy: cron výraz v místním čase („0 7 * * *“ = denně v 7:00, „30 8 * * 1-5“, „@hourly“)
        schedule: String,
        /// Zadání pro agenta (nebo `--workflow`)
        prompt: Option<String>,
        /// Místo zadání spustit workflow (golem workflow list)
        #[arg(long, conflicts_with = "prompt")]
        workflow: Option<String>,
        /// Název úlohy (výpis, soubor s výsledkem); profil a tahy z `--profile`, `--max-turns`
        #[arg(long)]
        name: Option<String>,
    },
    /// Spustí úlohu hned (v popředí; termín se posune)
    Run { id: String },
    /// Pozastaví úlohu
    Pause { id: String },
    /// Obnoví pozastavenou úlohu (od dalšího termínu)
    Resume { id: String },
    /// Smaže úlohu (výsledky v data/tasks zůstanou)
    Rm { id: String },
}

#[derive(Subcommand)]
enum McpAction {
    /// Soubory se servery, jejich stav a nástroje (servery se připojí; výchozí)
    List,
    /// Potvrdí aktuální obsah souborů se servery (po kontrole!) – jen potvrzené se spouští
    Trust,
    /// GOLEM jako MCP server na stdio: nástroje projektu pod policy (režim `--mode`)
    Serve,
}

#[derive(Subcommand)]
enum HooksAction {
    /// Soubory s hooky, jejich stav a hooky (výchozí)
    List,
    /// Potvrdí aktuální obsah souborů s hooky (po kontrole!) – jen potvrzené hooky běží
    Trust,
}

/// Ptá se v terminálu; bez terminálu (skript, eval) zamítá.
struct TerminalApprover {
    interactive: bool,
    /// Paralelní subagenti: dotazy v terminálu jeden po druhém.
    prompt_lock: tokio::sync::Mutex<()>,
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
        let _turn = self.prompt_lock.lock().await;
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
    spawn_printer_opts(bus, show_thinking, quiet, true)
}

/// Výpis průběhu; `stop_on_finish` = skončit s koncem běhu hlavního agenta (jinak ho ukončí volající).
fn spawn_printer_opts(
    bus: &EventBus,
    show_thinking: bool,
    quiet: bool,
    stop_on_finish: bool,
) -> tokio::task::JoinHandle<()> {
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
        // do souboru nebo roury jde až hotový text, ať je v něm opravený pravopis; v okně se píše průběžně
        let live = std::io::IsTerminal::is_terminal(&std::io::stdout());
        let mut held = String::new();
        loop {
            let ev = match rx.recv().await {
                Ok(ev) => ev,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            };
            let sub = golem_agent::subagent::subagent_of(&ev).map(String::from);
            if ev.kind == "agent.finished" && sub.is_none() && stop_on_finish {
                break;
            }
            if quiet {
                continue;
            }
            let p = &ev.payload;
            let text = |k: &str| p.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
            if let Some(sub) = &sub {
                // subagent: jen jeho nástroje, odsazeně
                match ev.kind.as_str() {
                    "tool.call.requested" => {
                        let args = p.get("args").map(|a| a.to_string()).unwrap_or_default();
                        eprintln!(
                            "  ↳ [{sub}] {} {}",
                            text("tool"),
                            dim(&first_line(&args, 120))
                        );
                    }
                    "tool.call.failed" => {
                        eprintln!("    ✗ {}", first_line(&text("error"), 140))
                    }
                    "tool.call.denied" => {
                        eprintln!("    ⛔ zamítnuto: {}", first_line(&text("reason"), 140))
                    }
                    "agent.stuck" => eprintln!("    ⚠ [{sub}] zacyklení: {}", text("reason")),
                    _ => {}
                }
                continue;
            }
            match ev.kind.as_str() {
                "message.assistant.delta" => {
                    let t = text("text");
                    if live {
                        print!("{t}");
                    } else {
                        held.push_str(&t);
                    }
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
                "message.assistant.corrected" if !live => held = text("text"),
                // text už je vypsaný, stačí ukázat, co se v něm opravilo
                "spelling.checked" if p["fixes"].as_array().is_some_and(|f| !f.is_empty()) => {
                    let fixes: Vec<String> = p["fixes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|f| format!("{} → {}", f["from"].as_str().unwrap_or(""), f["to"].as_str().unwrap_or("")))
                        .collect();
                    eprintln!("\n{}", dim(&format!("✎ pravopis: {}", fixes.join(", "))));
                    at_line_start = true;
                }
                "message.assistant.done" => {
                    print!("{}", std::mem::take(&mut held));
                    let _ = std::io::stdout().flush();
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
                "hook.ran" => {
                    let outcome = p["result"]["outcome"].as_str().unwrap_or("");
                    if let Some(err) = p["error"].as_str() {
                        eprintln!(
                            "  ⚓ hook {} selhal: {}",
                            text("event"),
                            first_line(err, 140)
                        );
                    } else if outcome != "allow" {
                        eprintln!(
                            "  ⚓ hook {} → {outcome} {}",
                            text("event"),
                            dim(&first_line(
                                p["result"]["reason"].as_str().unwrap_or(""),
                                120
                            ))
                        );
                    }
                }
                "tool.call.modified" if text("by") == "hook" => eprintln!("  ⚓ argumenty upravil hook"),
                "team.started" => eprintln!(
                    "👥 tým {} – {} kroků",
                    text("team"),
                    p["stages"].as_array().map(|a| a.len()).unwrap_or(0)
                ),
                "agent.message" => eprintln!(
                    "  👥 [{}] krok {} hotov{} → {}",
                    text("from"),
                    p["stage"],
                    if p["ok"].as_bool().unwrap_or(false) {
                        ""
                    } else {
                        " (s problémy)"
                    },
                    p["to"]
                        .as_array()
                        .map(|a| a
                            .iter()
                            .filter_map(|v| v.as_str())
                            .collect::<Vec<_>>()
                            .join(", "))
                        .unwrap_or_default()
                ),
                "agent.waiting" => eprintln!(
                    "⏳ čekám na subagenty na pozadí: {}",
                    p["background"]
                        .as_array()
                        .map(|a| a
                            .iter()
                            .filter_map(|v| v.as_str())
                            .collect::<Vec<_>>()
                            .join(", "))
                        .unwrap_or_default()
                ),
                "subagent.finished" => eprintln!(
                    "  {} subagent {} ({}) na pozadí doběhl",
                    if p["ok"].as_bool().unwrap_or(false) {
                        "✓"
                    } else {
                        "✗"
                    },
                    text("agent"),
                    text("id")
                ),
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
                "memory.retrieved" => eprintln!("  🧠 z paměti: {} vzpomínek ({:.0} ms)", p["count"], p["ms"].as_f64().unwrap_or(0.0)),
                "memory.written" if p.get("error").is_none() => eprintln!(
                    "  🧠 zapamatováno: {} nových, {} posíleno, {} nahrazeno",
                    p["created"].as_array().map_or(0, Vec::len),
                    p["reinforced"].as_array().map_or(0, Vec::len),
                    p["superseded"].as_array().map_or(0, Vec::len)
                ),
                "model.retry" => {
                    held.clear(); // rozepsaný text se generuje znovu
                    eprintln!(
                    "\n  ⟳ spojení s modelem přerušeno ({}) – opakuji {}/{} za {} s",
                    first_line(&text("error"), 120),
                    p["attempt"],
                    p["max"],
                    p["delay_ms"].as_u64().unwrap_or(0).div_ceil(1000)
                    );
                }
                _ => {}
            }
        }
    })
}

/// `golem hooks [list|trust]`.
fn hooks_cmd(cli: &Cli, action: Option<&HooksAction>) -> anyhow::Result<()> {
    let env = GolemEnv::load()?;
    let project = match &cli.project {
        Some(p) => p.clone(),
        None => std::env::current_dir()?,
    };
    let project = golem_tools::normalize_path(&std::path::absolute(&project)?);
    let trust = env.hook_trust();
    let all = golem_plugins::hooks::HookSet::load(&env.hook_files(&project), &trust);
    if matches!(action, Some(HooksAction::Trust)) {
        let mut n = 0;
        for f in all.files.iter().filter(|f| f.exists) {
            if let Some(e) = &f.error {
                println!("✗ {} – chyba, nepotvrzeno: {e}", f.file.display());
                continue;
            }
            trust.trust(&f.file)?;
            n += 1;
            println!("✓ potvrzeno: {} ({} hooků)", f.file.display(), f.hooks);
        }
        if n == 0 {
            println!("žádný soubor s hooky (config/hooks.toml, <projekt>/.golem/hooks.toml)");
        }
        return Ok(());
    }
    for f in &all.files {
        let state = match (f.exists, f.trusted, &f.error) {
            (false, ..) => "neexistuje".to_string(),
            (true, _, Some(e)) => format!("chyba: {e}"),
            (true, true, None) => format!("potvrzeno · {} hooků", f.hooks),
            (true, false, None) => format!(
                "NEPOTVRZENO (nové nebo změněné) · {} hooků neběží – po kontrole `golem hooks trust`",
                f.hooks
            ),
        };
        println!("{} – {state}", f.file.display());
    }
    let set = env.hooks(&project);
    if set.is_empty() {
        println!("\naktivní hooky: žádné");
    } else {
        println!("\naktivní hooky:");
        for h in set.list() {
            println!(
                "  {:?} · {} · timeout {} s",
                h.event, h.command, h.timeout_s
            );
        }
    }
    Ok(())
}

/// `golem mcp list|trust|serve`.
/// Uložená relace jako `Session` (bez modelu – pro rewind a větvení).
async fn load_saved(
    env: &GolemEnv,
    store: &SqliteStore,
    cli: &Cli,
    which: &str,
) -> anyhow::Result<(golem_agent::Session, golem_store::SessionRecord, PathBuf)> {
    let (record, messages) = session::find_resumed(store, Some(which), cli.project.as_deref())
        .await?
        .ok_or_else(|| anyhow::anyhow!("relace nenalezena"))?;
    let project = PathBuf::from(&record.project);
    let mut s = golem_agent::Session::new(String::new(), session::tool_ctx(env, &project));
    s.id = golem_types::SessionId(record.id.clone());
    s.messages = messages;
    s.compactions = record.compactions;
    session::restore_state(&mut s, &record.state);
    Ok((s, record, project))
}

/// `golem cron`: správa plánovaných úloh.
async fn cron_cmd(cli: &Cli, action: Option<&CronAction>) -> anyhow::Result<()> {
    use golem_store::tasks;
    let env = GolemEnv::load()?;
    let store = SqliteStore::open(env.data_dir().join("golem.db")).await?;
    let find = |id: &str| {
        let store = &store;
        let id = id.to_string();
        async move {
            store
                .get_task(&id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("úloha {id} neexistuje (nebo id není jednoznačné)"))
        }
    };
    let local = |t: Option<chrono::DateTime<chrono::Utc>>| {
        t.map(|t| t.with_timezone(&chrono::Local).format("%d.%m. %H:%M").to_string())
            .unwrap_or_else(|| "–".into())
    };
    match action {
        None | Some(CronAction::List) => {
            let list = store.list_tasks().await?;
            if list.is_empty() {
                println!("Žádné plánované úlohy. Nová: golem cron add \"0 7 * * *\" \"zadání\" --project <složka>");
            }
            for t in &list {
                let Some(spec) = &t.spec else { continue };
                println!(
                    "{} {} · {} ({}) · další {} · {} · {}",
                    if t.state == "active" { "●" } else { "⏸" },
                    t.id,
                    spec.schedule,
                    tasks::describe(&spec.schedule),
                    if t.state == "active" { local(t.next_run) } else { "pozastavena".into() },
                    spec.mode,
                    t.name.as_deref().unwrap_or("")
                );
                println!("    projekt {} · „{}“", spec.project, spec.prompt.chars().take(90).collect::<String>());
                if let Some(st) = &t.last_status {
                    let dir = env.data_dir().join("tasks").join(&t.id);
                    println!("    poslední běh {} · {st} · výsledky {}", local(t.last_run), dir.display());
                }
            }
            let daemon = env
                .get(&["scheduler", "enabled"])
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            if !list.is_empty() {
                println!(
                    "{}",
                    if daemon {
                        "(úlohy spouští golem-daemon – musí běžet; ručně: golem cron run <id>)"
                    } else {
                        "([scheduler] enabled = false – úlohy se spouštějí jen ručně: golem cron run <id>)"
                    }
                );
            }
        }
        Some(CronAction::Add {
            schedule,
            prompt,
            workflow,
            name,
        }) => {
            let project = session::project_dir(cli.project.as_deref())?;
            if !project.is_dir() {
                anyhow::bail!("projekt {} neexistuje", project.display());
            }
            if let Some(w) = workflow {
                workflow::find(&env, &project, w)?;
            } else if prompt.is_none() {
                anyhow::bail!("chybí zadání (nebo --workflow <jméno>)");
            }
            let prompt = match (prompt, workflow) {
                (Some(p), _) => p.clone(),
                (None, Some(w)) => format!("workflow {w}"),
                _ => String::new(),
            };
            let t = store
                .create_task(
                    name.clone(),
                    tasks::TaskSpec {
                        schedule: schedule.clone(),
                        prompt: prompt.clone(),
                        project: project.to_string_lossy().to_string(),
                        mode: cli.mode.name().to_string(),
                        profile: cli.profile.clone(),
                        max_turns: cli.max_turns,
                        workflow: workflow.clone(),
                    },
                )
                .await?;
            store
                .append(golem_types::Event::draft(
                    "task.created",
                    serde_json::json!({"task_id": t.id, "schedule": schedule, "prompt": prompt,
                                       "project": project.to_string_lossy(), "mode": cli.mode.name()}),
                ))
                .await?;
            println!(
                "✓ úloha {} · {schedule} ({}) · první běh {} · režim {}",
                t.id,
                tasks::describe(schedule),
                local(t.next_run),
                cli.mode.name()
            );
            if cli.mode.name() != "ask" && cli.mode.name() != "plan" {
                println!("  ⚠ režim {} – úloha bez dozoru smí měnit soubory podle policy", cli.mode.name());
            }
            println!("  běh bez terminálu: akce, na které se policy ptá, se zamítnou");
        }
        Some(CronAction::Run { id }) => {
            let t = find(id).await?;
            let ex = executor(&env)?;
            println!("▶ spouštím {} …", t.id);
            let run = ex.run(&store, &t).await;
            println!(
                "{} · {:.0} s{}",
                run.status,
                run.elapsed_s,
                run.error.map(|e| format!(" · {e}")).unwrap_or_default()
            );
            if !run.final_text.trim().is_empty() {
                println!("\n{}\n", run.final_text.trim());
            }
            if let Some(f) = run.result_file {
                println!("výsledek: {}", f.display());
            }
        }
        Some(CronAction::Pause { id }) | Some(CronAction::Resume { id }) => {
            let t = find(id).await?;
            let state = if matches!(action, Some(CronAction::Pause { .. })) { "paused" } else { "active" };
            store.set_task_state(&t.id, state).await?;
            println!("{} {}", if state == "paused" { "⏸ pozastavena" } else { "● obnovena" }, t.id);
        }
        Some(CronAction::Rm { id }) => {
            let t = find(id).await?;
            store.delete_task(&t.id).await?;
            store
                .append(golem_types::Event::draft("task.deleted", serde_json::json!({"task_id": t.id})))
                .await?;
            println!("✗ smazána {}", t.id);
        }
    }
    Ok(())
}

/// Spouštění plánovaných úloh tímhle programem (headless, `GOLEM_HOME` = kořen).
fn executor(env: &GolemEnv) -> anyhow::Result<golem_store::Executor> {
    Ok(golem_store::Executor {
        golem_exe: std::env::current_exe()?,
        golem_home: env.root.clone(),
        data_dir: env.data_dir(),
        timeout: std::time::Duration::from_secs(
            env.get(&["scheduler", "run_timeout_min"])
                .and_then(|v| v.as_integer())
                .unwrap_or(60)
                .max(1) as u64
                * 60,
        ),
    })
}

/// `golem branch`: větev uložené relace bez posledních N tahů.
async fn branch_cmd(cli: &Cli, turns: usize, which: &str, files: bool) -> anyhow::Result<()> {
    let env = GolemEnv::load()?;
    let store = SqliteStore::open(env.data_dir().join("golem.db")).await?;
    let (mut s, mut record, project) = load_saved(&env, &store, cli, which).await?;
    let prompt = s.turn_prompt(turns);
    let report = session::branch(&store, &mut s, &mut record, turns, files).await?;
    println!(
        "⑂ větev {} z relace {} (bez posledních {turns} tahů)",
        s.id,
        record.parent_id.as_deref().unwrap_or("?")
    );
    if files {
        println!("{}", session::rewind_summary(&report, &project));
    } else {
        println!("  soubory beze změny (vrátit i je: --files)");
    }
    if let Some(p) = prompt {
        println!("  vynechané zadání: „{}“", p.lines().next().unwrap_or(""));
    }
    println!("↪ pokračování větve: golem -p \"…\" --resume {}", s.id);
    Ok(())
}

/// `golem rewind`: výpis tahů s checkpointem, nebo vrácení relace o N tahů.
async fn rewind_cmd(
    cli: &Cli,
    turns: Option<usize>,
    which: &str,
    files_only: bool,
    chat_only: bool,
) -> anyhow::Result<()> {
    let env = GolemEnv::load()?;
    let store = SqliteStore::open(env.data_dir().join("golem.db")).await?;
    let (mut s, mut record, project) = load_saved(&env, &store, cli, which).await?;
    println!("relace {} · projekt {}", s.id, project.display());
    let Some(turns) = turns else {
        println!("{}", session::checkpoint_list(&s));
        return Ok(());
    };
    let report = s.rewind(turns, !chat_only, !files_only).map_err(anyhow::Error::msg)?;
    session::audit_rewind(&store, &s, &report).await;
    record.state = session::session_state(&s);
    store.save_session(&record, &s.messages).await?;
    println!("{}", session::rewind_summary(&report, &project));
    println!("↪ pokračování: golem -p \"…\" --resume {}", s.id);
    Ok(())
}

async fn mcp_cmd(cli: &Cli, action: Option<&McpAction>) -> anyhow::Result<()> {
    let mut env = GolemEnv::load()?;
    let project = match &cli.project {
        Some(p) => p.clone(),
        None => std::env::current_dir()?,
    };
    let project = golem_tools::normalize_path(&std::path::absolute(&project)?);
    match action {
        Some(McpAction::Trust) => {
            let trust = env.hook_trust();
            let mut n = 0;
            for st in env.mcp_status(&project).into_iter().filter(|s| s.exists) {
                if let Some(e) = &st.error {
                    println!("✗ {} – chyba, nepotvrzeno: {e}", st.file.display());
                    continue;
                }
                trust.trust(&st.file)?;
                n += 1;
                println!(
                    "✓ potvrzeno: {} ({} serverů)",
                    st.file.display(),
                    st.servers.len()
                );
                for (name, c) in &st.servers {
                    println!(
                        "    {name}{}: {} {}",
                        if c.enabled { "" } else { " (vypnutý)" },
                        c.command.as_deref().or(c.url.as_deref()).unwrap_or("?"),
                        c.args.join(" ")
                    );
                }
            }
            if n == 0 {
                println!("žádný soubor se servery (config/mcp.json, <projekt>/.golem/mcp.json)");
            }
        }
        Some(McpAction::Serve) => {
            mcp_serve(&env, &project, cli.mode.permission()).await?;
        }
        Some(McpAction::List) | None => {
            for st in env.mcp_status(&project) {
                let state = match (st.exists, st.trusted, &st.error) {
                    (false, ..) => "neexistuje".to_string(),
                    (true, _, Some(e)) => format!("chyba: {e}"),
                    (true, true, None) => "potvrzeno".to_string(),
                    (true, false, None) => {
                        "NEPOTVRZENO – zkontroluj a spusť `golem mcp trust`".to_string()
                    }
                };
                println!("{} – {state}", st.file.display());
                for (name, c) in &st.servers {
                    println!(
                        "  {name}{}: {} {}",
                        if c.enabled { "" } else { " (vypnutý)" },
                        c.command.as_deref().or(c.url.as_deref()).unwrap_or("?"),
                        c.args.join(" ")
                    );
                }
            }
            for w in env.connect_mcp(&project).await {
                println!("⚠ {w}");
            }
            match &env.mcp {
                None => println!("\npřipojené servery: žádné"),
                Some(hub) => {
                    println!("\npřipojené servery:");
                    for c in &hub.connections {
                        println!("  {} · {} nástrojů", c.name, c.tools.len());
                        for t in &c.tools {
                            println!("    {}", golem_mcp::client::tool_name(&c.name, &t.name));
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// GOLEM jako MCP server (stdio): nástroje projektu, každé volání přes policy, audit do store.
async fn mcp_serve(
    env: &GolemEnv,
    project: &std::path::Path,
    mode: golem_types::PermissionMode,
) -> anyhow::Result<()> {
    let policy =
        Arc::new(golem_policy::load_policy(&env.root, project).map_err(anyhow::Error::msg)?);
    let tools = env.tool_registry(project)?;
    let store = Arc::new(SqliteStore::open(env.data_dir().join("golem.db")).await?);
    let session = golem_types::SessionId::new();
    let gate: golem_mcp::server::Gate = {
        let policy = policy.clone();
        Arc::new(move |tool, args| {
            policy.evaluate(&golem_policy::CallContext {
                tool,
                args,
                mode,
                tainted: false,
            })
        })
    };
    let on_call: golem_mcp::server::OnCall = {
        let store = store.clone();
        let session = session.clone();
        Arc::new(move |tool, args, decision, ok| {
            let ev = golem_types::Event::draft(
                "mcp.server.call",
                serde_json::json!({
                    "tool": tool, "args": args, "decision": decision, "ok": ok,
                }),
            )
            .in_session(session.clone());
            let store = store.clone();
            tokio::spawn(async move {
                let _ = store.append(ev).await;
            });
        })
    };
    let mut ctx = golem_tools::ToolContext::new(project);
    ctx.mode = mode;
    ctx.session_id = Some(session);
    eprintln!(
        "GOLEM MCP server (stdio) · projekt {} · režim {} · {} nástrojů",
        project.display(),
        golem_policy::mode_name(mode),
        tools.names().len()
    );
    let server = golem_mcp::server::GolemMcpServer::new(tools, ctx, gate, Some(on_call));
    golem_mcp::server::serve_stdio(server)
        .await
        .map_err(anyhow::Error::msg)
}

fn personas_cmd() -> anyhow::Result<()> {
    let env = GolemEnv::load()?;
    let (all, warnings) = env.personas();
    let default = env.find_persona(None).map(|p| p.id).unwrap_or_default();
    for p in &all {
        let tools = match &p.tools {
            golem_app::persona::ToolSet::All(_) => "všechny nástroje".to_string(),
            golem_app::persona::ToolSet::List(l) => l.join(", "),
        };
        println!(
            "{}{} – {}{}\n    {}\n    profil {}, nástroje: {tools}",
            p.id,
            if p.id == default { " (výchozí)" } else { "" },
            p.name,
            p.policy_profile
                .as_ref()
                .map(|pp| format!(" · veřejná (policy {pp})"))
                .unwrap_or_default(),
            p.description,
            p.profile(),
        );
    }
    for w in warnings {
        eprintln!("⚠ {w}");
    }
    Ok(())
}

async fn headless(cli: &Cli, prompt: &str) -> anyhow::Result<RunOutcome> {
    let env = GolemEnv::load()?;
    let store = Arc::new(SqliteStore::open(env.data_dir().join("golem.db")).await?);

    // Pokračování: relace určuje projekt i stabilní prefix (systémový prompt se nemění).
    let resumed =
        session::find_resumed(&store, cli.resume.as_deref(), cli.project.as_deref()).await?;
    let persona = session::resolve_persona(&env, resumed.as_ref().map(|r| &r.0), cli.persona.as_deref())?;
    let mut env = env.with_persona(persona);
    let project = match &resumed {
        Some((rec, _)) => PathBuf::from(&rec.project),
        None => session::project_dir(cli.project.as_deref())?,
    };

    let mcp_warnings = env.connect_mcp(&project).await;
    for w in &mcp_warnings {
        eprintln!("⚠ {w}");
    }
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
            prompt_lock: tokio::sync::Mutex::new(()),
        }),
        Some(event_store),
        bus.clone(),
        &limits,
    )?;
    for w in &runtime.hooks.warnings {
        eprintln!("⚠ {w}");
    }

    let opened = session::open(
        &env,
        llm.as_ref(),
        &project,
        resumed,
        cli.mode.name(),
        Some(session::title_from(prompt)),
    )
    .await?;
    match &opened.kv_restore {
        Some(Ok(s)) if !cli.json => eprintln!("↺ KV relace obnovena za {s:.1} s"),
        Some(Err(e)) => eprintln!("⚠ KV relace se neobnovila ({e}) – první tah přepočítá historii"),
        _ => {}
    }
    let session::Opened {
        mut session,
        mut record,
        ..
    } = opened;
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
    let note = golem_context::language_note(prompt, &env.language()).map(|n| format!("{n}\n\n")).unwrap_or_default();
    let (prompt, loaded_skills) = setup::with_skill_mentions(&env.skills(&project), prompt);
    if !loaded_skills.is_empty() && !cli.json {
        eprintln!("📘 skill: {}", loaded_skills.join(", "));
    }
    let user = format!(
        "{}\n\n{note}{prompt}",
        environment_block(&project, chrono::Local::now())
    );
    let cfg = golem_agent::RunConfig {
        mode: cli.mode.permission(),
        max_turns: cli.max_turns,
        profile: cli.profile.clone(),
        parallel_readonly_tools: false,
        context: limits,
    };
    let mut outcome = tokio::select! {
        out = runtime.run(&mut session, &user, &cfg) => out,
        _ = tokio::signal::ctrl_c() => {
            // Zahození běhu zruší HTTP stream → llama-server přestane generovat.
            eprintln!("\n⏹ přerušeno uživatelem");
            std::process::exit(130);
        }
    };
    let _ = printer.await;

    // Režim plan: plán schválí uživatel v terminálu a provede se s novým režimem.
    if golem_agent::plan::plan_ready(cfg.mode, &outcome) && !cli.json {
        let choice = if std::io::stdin().is_terminal() {
            eprint!(
                "\nSchválit plán? [a] provést – úpravy bez ptaní (accept-edits) · [k] provést – \
                 každou změnu potvrdím (ask) · [n] ne: "
            );
            let answer = tokio::task::spawn_blocking(|| {
                let mut s = String::new();
                std::io::stdin().read_line(&mut s).map(|_| s).unwrap_or_default()
            })
            .await
            .unwrap_or_default();
            golem_agent::plan::parse_choice(&answer)
        } else {
            None
        };
        match choice {
            Some(new) => {
                let name = golem_policy::mode_name(new);
                eprintln!("✓ plán schválen · režim → {name}");
                let cfg2 = golem_agent::RunConfig { mode: new, ..cfg.clone() };
                let printer = spawn_printer(&bus, cli.thinking, cli.json);
                let approved = golem_agent::plan::approved_message(name);
                outcome = tokio::select! {
                    out = runtime.run(&mut session, &approved, &cfg2) => out,
                    _ = tokio::signal::ctrl_c() => {
                        eprintln!("\n⏹ přerušeno uživatelem");
                        std::process::exit(130);
                    }
                };
                let _ = printer.await;
            }
            None => eprintln!(
                "↪ plán neschválen; připomínky: golem -p \"…\" --resume {id} --mode plan · \
                 provedení: golem -p \"Schvaluji plán, proveď ho.\" --resume {id} --mode accept-edits",
                id = session.id
            ),
        }
    }

    // Uložit relaci a její KV slot (pokračování přes --resume).
    match session::persist(llm.as_ref(), &store, &session, &mut record, true).await? {
        Some(Ok(s)) if !cli.json => eprintln!("💾 KV relace uložena ({s:.1} s)"),
        Some(Err(e)) => eprintln!("⚠ KV relace se neuložila: {e}"),
        _ => {}
    }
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
    // zápis do paměti běží na pozadí – krátce žijící proces na něj počká
    if let Some(m) = &runtime.memory {
        m.flush(std::time::Duration::from_secs(120)).await;
    }
    Ok(outcome)
}

/// `golem status`: stav démona (`/status`) a hlavního LLM (`/health`, `/props`).
/// Požádá démona o ukončení a počká, až skončí i modely. Návratový kód: 0 = vypnuto (nebo neběžel),
/// 3 = Golem pracuje, 1 = nepovedlo se.
async fn stop(force: bool) -> anyhow::Result<i32> {
    use anyhow::Context;
    let env = GolemEnv::load()?;
    let server = |k: &str| env.get(&["server", k]);
    let host = server("host").and_then(|v| v.as_str()).unwrap_or("127.0.0.1");
    let port = server("port").and_then(|v| v.as_integer()).unwrap_or(7700);
    let token_file = server("auth_token_file").and_then(|v| v.as_str()).unwrap_or("data/auth.token");
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()?;
    let base = format!("http://{host}:{port}");
    if let Err(e) = http.get(format!("{base}/health")).send().await {
        if e.is_connect() {
            println!("Golem neběží.");
            return Ok(0);
        }
        return Err(e.without_url().into());
    }
    let token = std::fs::read_to_string(env.root.join(token_file))
        .with_context(|| format!("token démona {token_file}"))?;
    let r = http
        .post(format!("{base}/api/shutdown?force={force}"))
        .bearer_auth(token.trim())
        .send()
        .await
        .map_err(|e| e.without_url())?;
    if r.status() == reqwest::StatusCode::CONFLICT {
        println!("Golem právě pracuje. Vypnout i tak: golem stop --force");
        return Ok(3);
    }
    if !r.status().is_success() {
        anyhow::bail!("démon vypnutí odmítl ({})", r.status());
    }
    let v: serde_json::Value = r.json().await?;
    let pid = v["pid"].as_u64().context("démon nevrátil PID")? as u32;
    for _ in 0..120 {
        if !golem_tools::sandbox::pid_alive(pid) {
            println!("Golem je vypnutý.");
            return Ok(0);
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    println!("Golem se do minuty nevypnul (PID {pid}).");
    Ok(1)
}

/// `golem tune`: návrh, zápis, návrat a krátké měření.
async fn tune(apply: bool, undo: bool, measure: bool) -> anyhow::Result<()> {
    use golem_app::tune;
    let env = GolemEnv::load()?;
    if undo {
        tune::undo(&env)?;
        println!("Vráceno původní nastavení. Platí po restartu Golema.");
        return Ok(());
    }
    let plan = tune::plan(&env.root, tune::Machine::detect(&env.root).await)?;
    print!("{}", plan.text());
    if apply {
        tune::apply(&env, &plan)?;
        println!("\nZapsáno. Platí po restartu Golema, vrátíš to příkazem golem tune --undo");
        if let Some(m) = plan.model.filter(|m| !m.installed) {
            println!("Model ještě stáhni: golem models install {}, potom znovu golem tune --apply", m.id);
        }
    } else if !plan.changes.is_empty() {
        println!("\nNastavit: golem tune --apply");
    }
    if measure {
        let speed = tune::measure(&env).await?;
        println!("Model teď píše {} tokenů/s.", speed.to_string().replace('.', ","));
    }
    Ok(())
}

async fn status(cli: &Cli) -> anyhow::Result<()> {
    let env = GolemEnv::load()?;
    let host = env
        .get(&["server", "host"])
        .and_then(|v| v.as_str())
        .unwrap_or("127.0.0.1")
        .to_string();
    let port = env
        .get(&["server", "port"])
        .and_then(|v| v.as_integer())
        .unwrap_or(7700);
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(3))
        .build()?;
    match http
        .get(format!("http://{host}:{port}/status"))
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => {
            let v: serde_json::Value = r.json().await?;
            let llm = &v["llm"];
            let detail = match llm["state"].as_str().unwrap_or("?") {
                "ready" => format!(
                    "běží (PID {}, načtení {:.0} s)",
                    llm["pid"],
                    llm["load_s"].as_f64().unwrap_or(0.0)
                ),
                "starting" => format!("načítá se (pokus {})", llm["attempt"]),
                "restarting" => format!(
                    "restart za {:.0} s – {}",
                    llm["in_s"].as_f64().unwrap_or(0.0),
                    llm["reason"].as_str().unwrap_or("")
                ),
                "paused" => format!("odložený – {}", llm["reason"].as_str().unwrap_or("")),
                "failed" => format!("SELHAL – {}", llm["reason"].as_str().unwrap_or("")),
                "external" => "běží mimo démona (jen hlídán)".into(),
                "disabled" => "supervisor vypnutý".into(),
                other => other.to_string(),
            };
            println!(
                "démon   http://{host}:{port} · verze {} · PID {}",
                v["daemon"]["version"].as_str().unwrap_or("?"),
                v["daemon"]["pid"]
            );
            println!("LLM     {detail}");
        }
        _ => println!("démon   neběží (http://{host}:{port}) – spusť golem-daemon"),
    }
    let url = env.llm_url(cli.llm_url.as_deref());
    let llm = golem_llm::OpenAiClient::new("status", url.clone(), Default::default())?;
    match llm.slot_info().await {
        Ok((ctx, slots)) => println!(
            "model   {url} odpovídá · okno {} · slotů {}",
            ctx.map(|c| c.to_string()).unwrap_or("?".into()),
            slots.map(|c| c.to_string()).unwrap_or("?".into())
        ),
        Err(_) => println!("model   {url} neodpovídá"),
    }
    Ok(())
}

/// Hlavní vlákno má ve Windows jen 1 MB zásobníku a stav asynchronního těla se do něj nevejde.
fn main() -> anyhow::Result<()> {
    let body = || tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(run());
    match std::thread::Builder::new().name("main".into()).stack_size(16 << 20).spawn(body)?.join() {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

async fn run() -> anyhow::Result<()> {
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
                auto_approve,
                parallel,
                calibrate_judge,
            }),
        ) => {
            let env = setup::GolemEnv::load()?;
            if *calibrate_judge {
                let ok =
                    eval::calibrate_judge(&env, cli.llm_url.as_deref(), (*repeat).max(1)).await?;
                if !ok {
                    std::process::exit(1);
                }
                return Ok(());
            }
            if suite != "dev" {
                anyhow::bail!("ručně jde spustit jen sada dev; skrytou sadu používá jen brána sebezlepšování");
            }
            let opts = eval::EvalOptions {
                suite: suite.clone(),
                family: family.clone(),
                task: task.clone(),
                repeat: (*repeat).max(1),
                mode: eval_mode.clone(),
                variant: variant.clone(),
                llm_url: cli.llm_url.clone(),
                auto_approve: *auto_approve,
                skill: None,
                parallel: *parallel,
            };
            if !eval::run_eval(&env, &opts).await? {
                std::process::exit(1);
            }
        }
        (None, Some(Command::Run { workflow })) => {
            println!("[F2] workflow {workflow} zatím není implementován")
        }
        (None, Some(Command::Tune { apply, undo, measure })) => tune(*apply, *undo, *measure).await?,
        (None, Some(Command::Module { action })) => modules::run(&GolemEnv::load()?, action.clone()).await?,
        (None, Some(Command::Status)) => status(&cli).await?,
        (None, Some(Command::Models { action })) => {
            let code = models::run(&GolemEnv::load()?, action.clone()).await?;
            if code != 0 {
                std::process::exit(code);
            }
        }
        (None, Some(Command::Stop { force })) => {
            let code = stop(*force).await?;
            if code != 0 {
                std::process::exit(code);
            }
        }
        (None, Some(Command::Hooks { action })) => hooks_cmd(&cli, action.as_ref())?,
        (None, Some(Command::Mcp { action })) => mcp_cmd(&cli, action.as_ref()).await?,
        (
            None,
            Some(Command::Rewind {
                turns,
                session,
                files_only,
                chat_only,
            }),
        ) => rewind_cmd(&cli, *turns, session, *files_only, *chat_only).await?,
        (None, Some(Command::Cron { action })) => cron_cmd(&cli, action.as_ref()).await?,
        (None, Some(Command::Workflow { action })) => workflow::cmd(&cli, action.as_ref()).await?,
        (None, Some(Command::Telegram { action })) => telegram::cmd(action.as_ref()).await?,
        (None, Some(Command::Personas)) => personas_cmd()?,
        (None, Some(Command::Monitor(args))) => monitor::cmd(args).await?,
        (None, Some(Command::Image(args))) => image::cmd(args).await?,
        (None, Some(Command::Music(args))) => sounds::music(args).await?,
        (None, Some(Command::Sfx(args))) => sounds::sfx(args).await?,
        (None, Some(Command::Gpu { action })) => {
            let code = gpu::cmd(action.as_ref()).await?;
            if code != 0 {
                std::process::exit(code);
            }
        }
        (None, Some(Command::Backup { action })) => {
            if !backup::cmd(action.as_ref()).await? {
                std::process::exit(1);
            }
        }
        (None, Some(Command::Kv { action })) => {
            if !kv::cmd(action.as_ref()).await? {
                std::process::exit(1);
            }
        }
        (None, Some(Command::Memory { action })) => {
            if !memory::cmd(action.as_ref()).await? {
                std::process::exit(1);
            }
        }
        (None, Some(Command::Evolve { action })) => evolve::cmd(action.as_ref()).await?,
        (None, Some(Command::Train { action })) => train::cmd(action.as_ref()).await?,
        (None, Some(Command::Skill { action })) => {
            if !skill::cmd(action.as_ref()).await? {
                std::process::exit(1);
            }
        }
        (None, Some(Command::Kb { action })) => {
            if !kb::cmd(action.as_ref()).await? {
                std::process::exit(1);
            }
        }
        (None, Some(Command::Notify { what })) => {
            if what != "test" {
                anyhow::bail!("neznámý příkaz „{what}“ – zkus: golem notify test");
            }
            match golem_app::notify::toast_now("Zkušební notifikace", "Takhle GOLEM dá vědět, že je něco hotové.", true).await {
                Ok(()) => println!("✓ Notifikace odeslána – měla by se ukázat vpravo dole (Windows ji může skrýt v režimu Nerušit)."),
                Err(e) => {
                    eprintln!("✗ Notifikace selhala: {e}");
                    std::process::exit(1);
                }
            }
        }
        (None, Some(Command::Update { action })) => {
            if !update::cmd(action.as_ref()).await? {
                std::process::exit(1);
            }
        }
        (None, Some(Command::Connect(args))) => {
            if !connect::cmd(args).await? {
                std::process::exit(1);
            }
        }
        (None, Some(Command::Sessions)) => {
            let env = GolemEnv::load()?;
            let store = SqliteStore::open(env.data_dir().join("golem.db")).await?;
            let project = session::project_dir(cli.project.as_deref())?;
            println!("{}", session::sessions_tree(&store, &project, None).await?);
        }
        (
            None,
            Some(Command::Branch {
                turns,
                session,
                files,
            }),
        ) => branch_cmd(&cli, *turns, session, *files).await?,
        (None, None) => {
            if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
                anyhow::bail!(
                    "TUI potřebuje terminál – bez něj použij headless: golem -p \"úloha\""
                );
            }
            tui::run(tui::TuiOptions {
                project: cli.project.clone(),
                resume: cli.resume.clone(),
                persona: cli.persona.clone(),
                mode: cli.mode.permission(),
                profile: cli.profile.clone(),
                max_turns: cli.max_turns,
                show_thinking: cli.thinking,
                llm_url: cli.llm_url.clone(),
            })
            .await?;
        }
    }
    Ok(())
}
