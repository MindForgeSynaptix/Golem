//! `golem` – CLI, TUI (ratatui, F1) a headless režim (docs/04 kap. 12).

use clap::{Parser, Subcommand};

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
    /// Výstup jako JSON (pro skripty, eval, RSI)
    #[arg(long)]
    json: bool,
    #[command(subcommand)]
    command: Option<Command>,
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

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match (&cli.prompt, &cli.command) {
        (Some(p), _) => println!(
            "[F1] headless úloha zatím není implementována: {p} (json={})",
            cli.json
        ),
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
        (None, None) => println!("[F1] TUI zatím není implementováno – viz docs/14_ROADMAPA.md"),
    }
    Ok(())
}
