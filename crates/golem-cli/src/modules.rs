//! `golem module`: obchod s moduly z příkazové řádky (stejný jako Moduly v aplikaci).

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use clap::Subcommand;
use golem_app::{GolemEnv, catalog::Progress, modules};

#[derive(Clone, Subcommand)]
pub enum ModuleAction {
    /// Stáhne, nastaví a připojí modul; nainstalovaný opraví nebo aktualizuje
    Install {
        id: String,
        /// I volitelné části (třeba model pro rozpoznávání řeči)
        #[arg(long)]
        full: bool,
    },
    /// Zapne odpojený modul
    Enable { id: String },
    /// Odpojí modul, ale nechá ho nainstalovaný
    Disable { id: String },
    /// Odebere modul; výsledky jeho práce zůstanou
    Remove { id: String },
}

pub async fn run(env: &GolemEnv, action: Option<ModuleAction>) -> anyhow::Result<()> {
    match action {
        None => {
            for m in modules::list(env)? {
                let s = |k: &str| m[k].as_str().unwrap_or("");
                let state = match (m["installed"].as_str(), m["enabled"] == true, m["own"] == true) {
                    (Some(v), true, _) => format!("nainstalovaný {v}"),
                    (Some(v), false, _) => format!("vypnutý {v}"),
                    (None, _, true) => "zapojený ručně".into(),
                    _ => {
                        let b = m["download"].as_f64().unwrap_or(0.0);
                        let (n, unit) = if b < 5e7 { (b / 1e6, "MB") } else { (b / 1e9, "GB") };
                        format!("stáhne se {n:.1} {unit}").replace('.', ",")
                    }
                };
                println!("{:<14} {state:<24} {}: {}", s("id"), s("name"), s("about"));
            }
        }
        Some(ModuleAction::Install { id, full }) => {
            let all = modules::load(&env.root)?;
            let options: Vec<String> = all.get(&id).filter(|_| full).map(|m| m.option.iter().map(|o| o.id.clone()).collect()).unwrap_or_default();
            let cancel = Arc::new(AtomicBool::new(false));
            let c = cancel.clone();
            tokio::spawn(async move {
                let _ = tokio::signal::ctrl_c().await;
                c.store(true, Ordering::Relaxed);
            });
            let last = Mutex::new((Instant::now(), String::new()));
            let report = |p: &Progress| {
                let Ok(mut l) = last.lock() else { return };
                let key = format!("{}{}", p.file, p.step);
                if l.1 == key && l.0.elapsed() < Duration::from_secs(5) {
                    return;
                }
                *l = (Instant::now(), key);
                match p.step.as_str() {
                    "check" => println!("Zkouším, jestli modul běží"),
                    "" => {}
                    _ => println!("{} {}/{} MB", p.file, p.done.div_ceil(1_000_000), p.total.div_ceil(1_000_000)),
                }
            };
            modules::install(env, &id, &options, &cancel, &report).await?;
            println!("Hotovo. Běžící Golem modul uvidí po restartu.");
        }
        Some(ModuleAction::Enable { id }) => modules::set_enabled(env, &id, true).await?,
        Some(ModuleAction::Disable { id }) => modules::set_enabled(env, &id, false).await?,
        Some(ModuleAction::Remove { id }) => modules::remove(env, &id).await?,
    }
    Ok(())
}
