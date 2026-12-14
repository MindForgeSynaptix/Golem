//! `golem-daemon` – skládá moduly, supervisor inferenčních procesů, scheduler (docs/01 kap. 3).
//! F1: načte `config/golem.toml`, otevře event store (`data/golem.db`), ověří hash řetěz
//! auditu, spustí supervisor hlavního LLM (`[supervisor]`, `[llm.main]`) a bránu s `/health`
//! a `/status`. Ctrl+C: zastaví LLM i bránu.

mod llama;
mod supervisor;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use golem_bus::{EventStore, StoreError};
use golem_store::SqliteStore;
use golem_types::Event;
use supervisor::{ProcSpec, ProcState, RestartPolicy, Supervisor};
use tokio::sync::watch;
use toml::Value;

#[derive(Parser)]
#[command(
    name = "golem-daemon",
    version,
    about = "GOLEM – démon (supervisor LLM, brána)"
)]
struct Args {
    /// Nespouštět ani nehlídat hlavní LLM
    #[arg(long)]
    no_llm: bool,
    /// Okno kontextu (přepíše [supervisor] ctx_size / [llm.main] ctx_size)
    #[arg(long)]
    ctx: Option<u32>,
    /// Bez vision projektoru (mmproj)
    #[arg(long)]
    no_mmproj: bool,
    /// Jen vypsat příkaz llama-serveru a skončit
    #[arg(long)]
    dry_run: bool,
}

/// Kořen GOLEMu: `GOLEM_HOME`, nebo první nadřazená složka s `config/golem.toml`
/// (od aktuální složky, pak od umístění programu).
fn golem_root() -> anyhow::Result<PathBuf> {
    if let Ok(h) = std::env::var("GOLEM_HOME") {
        return Ok(PathBuf::from(h));
    }
    let starts = [
        std::env::current_dir().ok(),
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf)),
    ];
    for start in starts.into_iter().flatten() {
        let mut dir = Some(start.as_path());
        while let Some(d) = dir {
            if d.join("config/golem.toml").is_file() {
                return Ok(d.to_path_buf());
            }
            dir = d.parent();
        }
    }
    anyhow::bail!("nenašel jsem config/golem.toml – nastav GOLEM_HOME")
}

fn sup_get<'a>(cfg: &'a Value, key: &str) -> Option<&'a Value> {
    cfg.get("supervisor").and_then(|s| s.get(key))
}

fn secs(cfg: &Value, key: &str, default: u64) -> Duration {
    Duration::from_secs(
        sup_get(cfg, key)
            .and_then(Value::as_integer)
            .map(|v| v as u64)
            .unwrap_or(default),
    )
}

fn status_json(llm: &ProcState, llm_enabled: bool) -> serde_json::Value {
    serde_json::json!({
        "daemon": {"version": env!("CARGO_PKG_VERSION"), "pid": std::process::id()},
        "llm": if llm_enabled { serde_json::to_value(llm).unwrap_or_default() } else { serde_json::json!({"state": "disabled"}) },
    })
}

/// Čeká na Ctrl+C, Ctrl+Break nebo zavření okna konzole (Windows dá na úklid ~5 s).
async fn shutdown_signal() -> &'static str {
    #[cfg(windows)]
    {
        use tokio::signal::windows::{ctrl_break, ctrl_close};
        let mut brk = ctrl_break().ok();
        let mut close = ctrl_close().ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => "Ctrl+C",
            _ = async {
                match brk.as_mut() {
                    Some(b) => { b.recv().await; }
                    None => std::future::pending::<()>().await,
                }
            } => "Ctrl+Break",
            _ = async {
                match close.as_mut() {
                    Some(c) => { c.recv().await; }
                    None => std::future::pending::<()>().await,
                }
            } => "zavření konzole",
        }
    }
    #[cfg(not(windows))]
    {
        let _ = tokio::signal::ctrl_c().await;
        "Ctrl+C"
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("info").init();
    let args = Args::parse();
    let root = golem_root()?;
    let cfg_path = root.join("config/golem.toml");
    let cfg: Value = toml::from_str(&std::fs::read_to_string(&cfg_path)?)?;

    // příkaz llama-serveru
    let backend = cfg
        .get("inference")
        .and_then(|i| i.get("backend"))
        .and_then(Value::as_str)
        .unwrap_or("llama.cpp");
    let llm_enabled = !args.no_llm
        && sup_get(&cfg, "start_llm")
            .and_then(Value::as_bool)
            .unwrap_or(true)
        && backend == "llama.cpp";
    let overrides = llama::Overrides {
        ctx_size: args.ctx.or_else(|| {
            sup_get(&cfg, "ctx_size")
                .and_then(Value::as_integer)
                .filter(|v| *v > 0)
                .map(|v| v as u32)
        }),
        no_mmproj: args.no_mmproj
            || !sup_get(&cfg, "vision")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        ..Default::default()
    };
    let command = if llm_enabled || args.dry_run {
        let program_help = llama::build(&cfg, &root, &overrides, None)
            .map_err(anyhow::Error::msg)?
            .program;
        let help = std::process::Command::new(&program_help)
            .arg("--help")
            .output()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr)
            })
            .unwrap_or_default();
        let c = llama::build(&cfg, &root, &overrides, Some(&help)).map_err(anyhow::Error::msg)?;
        if !c.program.exists() {
            anyhow::bail!(
                "llama-server nenalezen: {} (uprav [paths] llamacpp_dir)",
                c.program.display()
            );
        }
        if !c.skipped.is_empty() {
            tracing::info!(
                "tento build nezná volby (přeskočeny): {}",
                c.skipped.join(", ")
            );
        }
        for w in &c.warnings {
            tracing::warn!("{w}");
        }
        Some(c)
    } else {
        if backend != "llama.cpp" {
            tracing::info!("backend {backend}: supervisor F1 umí jen llama.cpp – LLM spusť ručně");
        }
        None
    };
    if args.dry_run {
        if let Some(c) = &command {
            println!("{}", c.display());
        }
        return Ok(());
    }

    // event store + audit
    let data_dir = root.join(
        cfg.get("app")
            .and_then(|a| a.get("data_dir"))
            .and_then(Value::as_str)
            .unwrap_or("data"),
    );
    let db_path = data_dir.join("golem.db");
    let store = Arc::new(SqliteStore::open(&db_path).await?);
    match store.verify_chain().await {
        Ok(()) => tracing::info!(
            "event store {} OK ({} eventů)",
            db_path.display(),
            store.count().await?
        ),
        // Porušený audit nezastaví start (data se dají zachránit), ale musí být vidět.
        Err(StoreError::BrokenChain(seq)) => tracing::error!(
            "POZOR: hash řetěz auditu porušen u eventu {seq} ({})",
            db_path.display()
        ),
        Err(e) => return Err(e.into()),
    }
    store
        .append(Event::draft(
            "system.process.started",
            serde_json::json!({
                "process": "golem-daemon",
                "version": env!("CARGO_PKG_VERSION"),
                "pid": std::process::id(),
            }),
        ))
        .await?;

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (status_tx, status_rx) = watch::channel(status_json(&ProcState::Stopped, llm_enabled));

    // supervisor hlavního LLM
    let sup_task = if let (true, Some(c)) = (llm_enabled, command) {
        let date = chrono::Local::now().format("%Y-%m-%d");
        let spec = ProcSpec {
            name: "llama-main".into(),
            health_url: c.health_url(),
            program: c.program.clone(),
            args: c.args.clone(),
            cwd: root.clone(),
            log_path: data_dir.join("logs").join(format!("llama-main-{date}.log")),
        };
        tracing::info!("llama-server: {}", c.display());
        let policy = RestartPolicy {
            startup_timeout: secs(&cfg, "startup_timeout_s", 900),
            health_interval: secs(&cfg, "health_interval_s", 5),
            unhealthy_after: sup_get(&cfg, "unhealthy_after")
                .and_then(Value::as_integer)
                .unwrap_or(3) as u32,
            max_restarts: sup_get(&cfg, "max_restarts")
                .and_then(Value::as_integer)
                .unwrap_or(5) as u32,
            window: secs(&cfg, "restart_window_s", 600),
            ..Default::default()
        };
        let event_store: Arc<dyn EventStore> = store.clone();
        let (sup, mut state_rx) = Supervisor::new(spec, policy, Some(event_store));
        // stav supervisoru → /status
        tokio::spawn(async move {
            loop {
                let s = state_rx.borrow().clone();
                let _ = status_tx.send(status_json(&s, true));
                if state_rx.changed().await.is_err() {
                    break;
                }
            }
        });
        Some(tokio::spawn(sup.run(shutdown_rx.clone())))
    } else {
        None
    };

    let server = cfg.get("server");
    let addr = format!(
        "{}:{}",
        server
            .and_then(|s| s.get("host"))
            .and_then(Value::as_str)
            .unwrap_or("127.0.0.1"),
        server
            .and_then(|s| s.get("port"))
            .and_then(Value::as_integer)
            .unwrap_or(7700)
    );
    tracing::info!("GOLEM démon na http://{addr} (kořen {})", root.display());
    let srv = tokio::spawn({
        let addr = addr.clone();
        let rx = shutdown_rx.clone();
        async move { golem_server::serve_with_status(&addr, status_rx, rx).await }
    });

    let why = shutdown_signal().await;
    tracing::info!("ukončuji ({why})…");
    let _ = shutdown_tx.send(true);
    if let Some(t) = sup_task {
        let _ = t.await;
    }
    let _ = srv.await;
    store
        .append(Event::draft(
            "system.process.stopped",
            serde_json::json!({"process": "golem-daemon", "pid": std::process::id()}),
        ))
        .await?;
    Ok(())
}
