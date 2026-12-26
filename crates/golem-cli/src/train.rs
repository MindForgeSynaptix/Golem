//! `golem train`: trenažér malých specialistů (docs/09).

use clap::Subcommand;
use golem_app::GolemEnv;
use golem_app::train::{self, Measured, Record};

#[derive(Subcommand)]
pub enum TrainAction {
    /// Specialisté, jejich data a natrénované modely (výchozí)
    List,
    /// Vyrobí trénovací data hlavním modelem a zkontroluje je
    Data { specialist: String },
    /// Natrénuje specialistu na GPU a převede ho do GGUF
    Run {
        specialist: String,
        /// Konkrétní dataset (jinak nejnovější)
        #[arg(long)]
        data: Option<String>,
    },
    /// Naváže na zastavený nebo přerušený trénink
    Resume { id: String },
    /// Změří natrénovaný model proti původnímu na ručně psané sadě
    Eval {
        /// Jméno specialisty nebo konec id běhu
        model: String,
        /// Změří i hlavní model
        #[arg(long)]
        with_main: bool,
    },
    /// Schválí model jako aktivní (předchozí jde do archivu)
    Approve {
        model: String,
        /// I když měření přínos nepotvrdilo
        #[arg(long)]
        force: bool,
    },
    /// Vyřadí model (soubory zůstanou)
    Archive { model: String },
    /// Zastaví běžící trénink po nejbližším kroku
    Stop { id: String },
}

fn measured(m: &Measured) -> String {
    let pct = |c: usize, t: usize| 100.0 * c as f64 / t.max(1) as f64;
    let mut out = format!(
        "dotrénovaný {:.0} %, původní {:.0} % ({} úloh), rozdíl {:+.0} p. b. [{:+.0}, {:+.0}]",
        pct(m.tuned.correct, m.tuned.total),
        pct(m.base.correct, m.base.total),
        m.tuned.total,
        m.delta * 100.0,
        m.ci.0 * 100.0,
        m.ci.1 * 100.0
    );
    if let Some(x) = &m.main {
        out += &format!(
            "; hlavní model {:.0} % za {} ms, specialista {} ms",
            pct(x.correct, x.total),
            x.ms,
            m.tuned.ms
        );
    }
    out
}

fn print(r: &Record) {
    let state = match r.state.as_str() {
        "candidate" => "čeká na schválení",
        "active" => "aktivní",
        "archived" => "v archivu",
        "failed" => "selhal",
        "stopped" => "zastavený",
        _ => "běží",
    };
    println!(
        "  {} ({state}), {}, data {}, {:.0} min",
        r.id,
        r.created_at.get(..10).unwrap_or(""),
        r.dataset,
        r.elapsed_s / 60.0
    );
    if let Some(m) = &r.measured {
        println!("    {}", measured(m));
    }
    if let Some(e) = &r.error {
        println!("    {}", e.lines().next().unwrap_or(""));
    }
}

pub async fn cmd(action: Option<&TrainAction>) -> anyhow::Result<()> {
    let env = GolemEnv::load()?;
    let started = std::time::Instant::now();
    let log = |m: String| println!("{:>5.0} s  {m}", started.elapsed().as_secs_f64());
    match action.unwrap_or(&TrainAction::List) {
        TrainAction::List => {
            let records = train::records(&env);
            for name in train::specialists(&env) {
                let s = train::specialist(&env, &name)?;
                println!(
                    "{name}: základ {}, {} kategorií",
                    s.base_model,
                    s.labels.len()
                );
                for d in train::datasets(&env, &name) {
                    println!(
                        "  data {}: {} trénovacích a {} kontrolních příkladů",
                        d.id, d.train, d.val
                    );
                }
                records
                    .iter()
                    .filter(|r| r.specialist == name)
                    .for_each(print);
            }
        }
        TrainAction::Data { specialist } => {
            let d = train::build_dataset(&env, &train::specialist(&env, specialist)?, &log).await?;
            println!(
                "\ndata {}: {} trénovacích a {} kontrolních příkladů",
                d.id, d.train, d.val
            );
            println!(
                "vyrobeno {}, vyřazeno: {} útržků, {} kopií, {} podobných testovací sadě, {} sporných nebo vadných",
                d.generated, d.broken, d.duplicates, d.leaked, d.disputed
            );
            println!(
                "{}",
                d.per_label
                    .iter()
                    .map(|(l, n)| format!("{l} {n}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        TrainAction::Run { specialist, data } => {
            let r = train::run(
                &env,
                &train::specialist(&env, specialist)?,
                data.as_deref(),
                &log,
            )
            .await?;
            println!();
            print(&r);
            if r.state == "candidate" {
                println!("změř ho: golem train eval {specialist}");
            }
        }
        TrainAction::Resume { id } => {
            println!();
            print(&train::resume(&env, id, &log).await?);
        }
        TrainAction::Eval { model, with_main } => {
            let r = train::find(&env, model)?;
            let r = train::measure(
                &env,
                &train::specialist(&env, &r.specialist)?,
                &r.id,
                *with_main,
                &log,
            )
            .await?;
            println!();
            print(&r);
        }
        TrainAction::Approve { model, force } => println!(
            "{} je aktivní model pro {}",
            train::approve(&env, model, *force)?.id,
            model
        ),
        TrainAction::Archive { model } => {
            println!("{} je v archivu", train::archive(&env, model)?.id)
        }
        TrainAction::Stop { id } => {
            train::stop(&env, id)?;
            println!("trénink se zastaví po nejbližším kroku");
        }
    }
    Ok(())
}
