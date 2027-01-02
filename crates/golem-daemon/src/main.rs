//! `golem-daemon` – skládá moduly, supervisor inferenčních procesů, scheduler (docs/01 kap. 3).
//! F1: načte `config/golem.toml`, otevře event store (`data/golem.db`), ověří hash řetěz
//! auditu, spustí supervisor hlavního LLM (`[supervisor]`, `[llm.main]`) a bránu s `/health`
//! a `/status`. Ctrl+C: zastaví LLM i bránu.

mod gpu;
mod llama;
mod scheduler;
mod supervisor;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use golem_app::strata;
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

/// `missing` = proč hlavní model nejde spustit (nejsou stažené soubory).
fn missing_json(reason: &str) -> serde_json::Value {
    let mut s = status_json(&ProcState::Stopped, true);
    s["llm"] = serde_json::json!({"state": "missing", "reason": reason});
    s
}

/// Příkaz Straty, když na ní má zvolený model běžet. `Err` = proč to nejde.
fn strata_launch(cfg: &Value, root: &Path, data: &Path, c: &llama::LlamaCommand, ov: &llama::Overrides) -> Option<anyhow::Result<strata::Launch>> {
    let main = cfg.get("llm")?.get("main")?;
    if main.get("engine")?.as_str()? != strata::STRATA {
        return None;
    }
    let id = main.get("preset")?.as_str()?;
    let model = golem_app::catalog::model(root, id)?;
    let int = |k: &str| main.get(k).and_then(Value::as_integer);
    let vision = main.get("mmproj").and_then(Value::as_str).filter(|p| !p.is_empty() && !ov.no_mmproj);
    let serve = strata::Serve {
        host: &c.host,
        port: c.port,
        context: ov.ctx_size.or(int("ctx_size").map(|n| n as u32)).unwrap_or(131_072),
        vision: vision.map(|p| llama::resolve(root, p)),
        data,
        slots: llama::resolve(root, main.get("slot_save_path").and_then(Value::as_str).unwrap_or("data/kv-slots")),
        reasoning_budget: int("reasoning_budget"),
    };
    Some(strata::launch(root, id, &model, &serve))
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

/// Hlavní vlákno má ve Windows jen 1 MB zásobníku a stav asynchronního těla se do něj nevejde.
fn main() -> anyhow::Result<()> {
    let body = || tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(run());
    match std::thread::Builder::new().name("main".into()).stack_size(16 << 20).spawn(body)?.join() {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

/// Proměnná, podle které nový démon pozná, že má počkat na konec předchozího.
const RESTARTED: &str = "GOLEM_RESTARTED";
/// Strata naběhne do minuty; déle se na ni nečeká a nastoupí llama.cpp.
const STRATA_START: Duration = Duration::from_secs(240);

async fn run() -> anyhow::Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    tracing_subscriber::fmt().with_env_filter(filter).init();
    let args = Args::parse();
    let root = golem_root()?;
    let cfg_path = root.join("config/golem.toml");
    let (_, cfg) = golem_app::setup::read_config(&root, &cfg_path)?;

    // příkaz llama-serveru; i pro model na Stratě, je to náhrada, když nenaběhne
    let llm_enabled = !args.no_llm
        && sup_get(&cfg, "start_llm")
            .and_then(Value::as_bool)
            .unwrap_or(true);
    // před startem modelů: kolik je volno na kartě, rozhoduje o cache expertů (jen s jednou kartou)
    let hardware = match golem_gpu::telemetry::gpus().await.as_slice() {
        [g] => golem_gpu::telemetry::ram_total_mib().zip(golem_gpu::telemetry::ram_free_mib()).map(|(ram_total_mib, ram_free_mib)| {
            llama::Hardware { vram_free_mib: g.vram_total_mib.saturating_sub(g.vram_used_mib), ram_total_mib, ram_free_mib }
        }),
        _ => None,
    };
    let overrides = llama::Overrides {
        hardware,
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
    let preset = cfg.get("llm").and_then(|l| l.get("main")).and_then(|m| m.get("model")).and_then(Value::as_str);
    let dir = cfg.get("paths").and_then(|p| p.get("llamacpp_dir")).and_then(Value::as_str);
    let missing: Vec<&str> = [preset, dir].into_iter().flatten().filter(|p| !root.join(p).exists()).collect();
    // bez staženého modelu Golem naběhne také: jde ho stáhnout v Nastavení nebo použít cloudový
    let missing = (llm_enabled && !args.dry_run && !missing.is_empty()).then(|| missing.join(", "));
    if let Some(m) = &missing {
        tracing::warn!("lokální model není stažený, chybí {m}");
    }
    let llm_enabled = llm_enabled && missing.is_none();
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
                "llama-server nenalezen: {} (stáhneš ho v Nastavení, Lokální modely, nebo `golem models install llama`)",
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
        for n in &c.notes {
            tracing::info!("{n}");
        }
        Some(c)
    } else {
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

    // centrum notifikací ([notifications]): UI, systémová notifikace Windows, Telegram
    let notifier = match golem_app::GolemEnv::load() {
        Ok(env) => golem_app::notify::Notifier::from_env(&env),
        Err(_) => golem_app::notify::Notifier::new(Default::default()),
    };
    // doběhlé úlohy na pozadí (příkazy shellu, subagenti)
    {
        let notifier = notifier.clone();
        let mut rx = golem_app::notify::background_events();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok((parent, f)) => {
                        if let Some(n) = golem_app::notify::from_background(&parent, &f) {
                            notifier.notify(n);
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
        });
    }

    // port hned na začátku: druhý démon by jinak vedle prvního spustil druhý hlavní model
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
    // po restartu z UI ještě chvíli dobíhá předchozí démon
    let deadline = std::time::Instant::now() + Duration::from_secs(if std::env::var_os(RESTARTED).is_some() { 60 } else { 0 });
    let listener = loop {
        match tokio::net::TcpListener::bind(&addr).await {
            Err(_) if std::time::Instant::now() < deadline => tokio::time::sleep(Duration::from_millis(200)).await,
            r => break r,
        }
    };
    let listener = listener
        .map_err(|e| anyhow::anyhow!("{addr} nejde otevřít, nejspíš už GOLEM démon běží ({e})"))?;

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (status_tx, status_rx) = watch::channel(match &missing {
        Some(m) => missing_json(m),
        None => status_json(&ProcState::Stopped, llm_enabled),
    });

    // embedding server NCM ([llm.embed], docs/06): vlastní supervisor, bez notifikací. Startuje
    // před hlavním modelem – ten si přes `--fit` bere volnou VRAM a musí už vidět, co je obsazené.
    //
    // Půjčená GPU z minulého běhu: úloha (trénink, `golem gpu run`) může běžet dál, modely odložené
    // kvůli ní proto počkají, až ji vrátí.
    let lease_file = data_dir.join("gpu-lease.json");
    let held = golem_app::gpu::SavedLease::load(&lease_file);
    let hold = |control: &supervisor::ProcControl, name: &str| {
        if let Some(l) = held.as_ref().filter(|l| l.evicted.iter().any(|n| n == name)) {
            tracing::info!("{name} zatím nestartuje: {}", l.reason());
            control.pause(&l.reason());
        }
    };
    let start_aux = |section: &str, vram_mib: u32, without: &str| {
        if args.no_llm {
            return None;
        }
        match llama::build_aux(&cfg, &root, section, hardware) {
            Ok(Some(c)) => {
                let date = chrono::Local::now().format("%Y-%m-%d");
                tracing::info!("{section} server: {}", c.display());
                let spec = ProcSpec {
                    name: format!("llama-{section}"),
                    health_url: c.health_url(),
                    program: c.program.clone(),
                    args: c.args.clone(),
                    env: c.env.clone(),
                    cwd: root.clone(),
                    log_path: data_dir.join("logs").join(format!("llama-{section}-{date}.log")),
                };
                let policy = RestartPolicy {
                    startup_timeout: Duration::from_secs(120),
                    ..Default::default()
                };
                let event_store: Arc<dyn EventStore> = store.clone();
                let (sup, state) = Supervisor::new(spec, policy, Some(event_store));
                hold(&sup.control(), &format!("llama-{section}"));
                let resident: Arc<dyn golem_app::gpu::Resident> = Arc::new(gpu::ProcResident::new(
                    &format!("llama-{section}"),
                    vram_mib,
                    c.health_url().trim_end_matches("/health").to_string(),
                    sup.control(),
                    None,
                    Duration::from_secs(120),
                ));
                Some((tokio::spawn(sup.run(shutdown_rx.clone())), (state, resident)))
            }
            Ok(None) => None,
            Err(e) => {
                tracing::warn!("{section} server se nespustí: {e} ({without})");
                None
            }
        }
    };
    // residenti GPU arbitra v pořadí, ve kterém se vracejí: hlavní model poslední (`--fit`)
    let mut residents: Vec<Arc<dyn golem_app::gpu::Resident>> = vec![];
    let (embed_task, embed_state) =
        start_aux("embed", 950, "paměť pojede jen přes fulltext").unzip();
    let embed_state = embed_state.map(|(state, resident)| {
        // na procesoru kartu nebere, odkládat ho nemá smysl
        if llama::embed_on_card(&cfg, hardware) {
            residents.push(resident);
        }
        state
    });
    // reranker knowledge base ([llm.rerank]): uspává se, startuje po embeddingu
    let rerank_task = start_aux("rerank", 320, "knowledge base řadí bez něj").map(|(t, (_, resident))| {
        residents.push(resident);
        t
    });

    let gpu_cfg = |k: &str| cfg.get("gpu").and_then(|g| g.get(k));
    let gpu_wait = Duration::from_secs(
        gpu_cfg("lease_timeout_s").and_then(Value::as_integer).unwrap_or(900).max(1) as u64,
    );
    // supervisor hlavního LLM
    let sup_task = if let (true, Some(c)) = (llm_enabled, command) {
        let date = chrono::Local::now().format("%Y-%m-%d");
        let spec = ProcSpec {
            name: "llama-main".into(),
            health_url: c.health_url(),
            program: c.program.clone(),
            args: c.args.clone(),
            env: c.env.clone(),
            cwd: root.clone(),
            log_path: data_dir.join("logs").join(format!("llama-main-{date}.log")),
        };
        // {"name", "fallback": proč neběží zvolená Strata}
        let engine = Arc::new(std::sync::Mutex::new(serde_json::json!({"name": strata::LLAMA})));
        let fell_back = {
            let (engine, notifier) = (engine.clone(), notifier.clone());
            move |reason: &str| {
                tracing::warn!("Strata neběží ({reason}), model jede na llama.cpp");
                *engine.lock().unwrap_or_else(|e| e.into_inner()) = serde_json::json!({"name": strata::LLAMA, "fallback": reason});
                notifier.notify(golem_app::notify::Notification::new(
                    "llm.failed",
                    "warn",
                    "Strata se nespustila, model běží na llama.cpp",
                    golem_app::notify::clip(reason, 200),
                ));
            }
        };
        let (spec, fallback) = match strata_launch(&cfg, &root, &data_dir, &c, &overrides) {
            Some(Ok(l)) => {
                *engine.lock().unwrap_or_else(|e| e.into_inner()) = serde_json::json!({"name": strata::STRATA});
                let first = ProcSpec {
                    name: "strata-main".into(),
                    program: l.program,
                    args: l.args,
                    env: l.env,
                    cwd: l.cwd,
                    log_path: data_dir.join("logs").join(format!("strata-main-{date}.log")),
                    health_url: spec.health_url.clone(),
                };
                (first, Some(spec))
            }
            Some(Err(e)) => {
                fell_back(&format!("{e:#}"));
                (spec, None)
            }
            None => (spec, None),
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
        let start_timeout = policy.startup_timeout;
        let (mut sup, mut state_rx) = Supervisor::new(spec, policy, Some(event_store));
        if let Some(spec) = fallback {
            sup.policy.startup_timeout = start_timeout.min(STRATA_START);
            sup.fallback = Some(supervisor::Fallback { spec, startup_timeout: start_timeout, tell: Box::new(fell_back) });
        }
        let kv = gpu::KvKeeper {
            dir: root.join(
                cfg.get("llm")
                    .and_then(|l| l.get("main"))
                    .and_then(|m| m.get("slot_save_path"))
                    .and_then(Value::as_str)
                    .unwrap_or("data/kv-slots"),
            ),
            save: gpu_cfg("release_order")
                .and_then(Value::as_array)
                .is_none_or(|a| a.iter().any(|s| s.as_str() == Some("kv_save_sleep"))),
            idle_wait: gpu_wait,
        };
        hold(&sup.control(), "llama-main");
        let main_mib = c.vram_mib.unwrap_or(golem_app::gpu::LeaseKind::LlmMain.vram_mib());
        residents.push(Arc::new(gpu::ProcResident::new(
            "llama-main", main_mib, format!("http://{}:{}", c.host, c.port), sup.control(), Some(kv), start_timeout,
        )));
        // stav supervisoru → /status
        let sup_notifier = notifier.clone();
        tokio::spawn(async move {
            let mut was_ready = false;
            loop {
                let s = state_rx.borrow().clone();
                match &s {
                    ProcState::Ready { .. } => was_ready = true,
                    ProcState::Restarting { reason, .. } if was_ready => {
                        was_ready = false;
                        sup_notifier.notify(golem_app::notify::Notification::new(
                            "llm.failed",
                            "warn",
                            "Model spadl – restartuji",
                            golem_app::notify::clip(reason, 200),
                        ));
                    }
                    ProcState::Failed { reason } => {
                        sup_notifier.notify(golem_app::notify::Notification::new(
                            "llm.failed",
                            "error",
                            "Model se nepodařilo spustit",
                            golem_app::notify::clip(reason, 200),
                        ));
                    }
                    _ => {}
                }
                let mut status = status_json(&s, true);
                status["engine"] = engine.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let _ = status_tx.send(status);
                if state_rx.changed().await.is_err() {
                    break;
                }
            }
        });
        let shutdown = shutdown_rx.clone();
        Some(tokio::spawn(async move {
            if let Some(mut st) = embed_state {
                let settled = st.wait_for(|s| {
                    !matches!(s, ProcState::Stopped | ProcState::Starting { .. })
                });
                let _ = tokio::time::timeout(Duration::from_secs(30), settled).await;
            }
            sup.run(shutdown).await
        }))
    } else {
        None
    };

    // plánovač úloh (`golem cron`); výsledky běhů jdou i konektorům (Telegram)
    let (task_tx, _) = tokio::sync::broadcast::channel::<serde_json::Value>(16);
    let sched = cfg.get("scheduler");
    let sched_task = if sched
        .and_then(|s| s.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(true)
    {
        let exe_dir = std::env::current_exe()?
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let golem_exe = exe_dir.join(if cfg!(windows) { "golem.exe" } else { "golem" });
        if golem_exe.is_file() {
            let int = |k: &str, d: i64| sched.and_then(|s| s.get(k)).and_then(Value::as_integer).unwrap_or(d).max(1) as u64;
            let s = scheduler::Scheduler {
                store: store.clone(),
                executor: golem_store::Executor {
                    golem_exe,
                    golem_home: root.clone(),
                    data_dir: data_dir.clone(),
                    timeout: Duration::from_secs(int("run_timeout_min", 60) * 60),
                },
                tick: Duration::from_secs(int("tick_s", 30)),
                status: llm_enabled.then(|| status_rx.clone()),
                notify: Some(task_tx.clone()),
            };
            Some(tokio::spawn(s.run(shutdown_rx.clone())))
        } else {
            tracing::warn!("plánovač vypnut: {} nenalezen (cargo build -p golem-cli)", golem_exe.display());
            None
        }
    } else {
        None
    };

    // hub relací pro desktop/web UI (`/ws`, token v data/auth.token)
    let token_file = root.join(
        server
            .and_then(|s| s.get("auth_token_file"))
            .and_then(Value::as_str)
            .unwrap_or("data/auth.token"),
    );
    let hub = match (golem_app::GolemEnv::load(), golem_server::ensure_token(&token_file)) {
        (Ok(env), Ok(token)) => {
            tracing::info!("API pro UI: ws://{addr}/ws (token {})", token_file.display());
            Some((golem_server::Hub::new_with_notifier(env, store.clone(), notifier.clone()), token))
        }
        (Err(e), _) => {
            tracing::warn!("API pro UI vypnuto: {e}");
            None
        }
        (_, Err(e)) => {
            tracing::warn!("API pro UI vypnuto – token {}: {e}", token_file.display());
            None
        }
    };

    // GPU arbiter: média a trénink si GPU půjčují, modely se na tu dobu odloží
    if let Some((h, _)) = &hub {
        // jeden zapisovač, ať žádost, přidělení a vrácení jdou do auditu v pořadí
        let (gpu_tx, mut gpu_rx) = tokio::sync::mpsc::unbounded_channel::<Event>();
        let events = store.clone();
        tokio::spawn(async move {
            while let Some(draft) = gpu_rx.recv().await {
                if let Err(e) = events.append(draft).await {
                    tracing::warn!("event gpu se nezapsal: {e}");
                }
            }
        });
        h.set_status(status_rx.clone());
        h.set_gpu(golem_app::gpu::GpuArbiter::persistent(
            residents,
            Arc::new(golem_app::gpu::NvidiaSmi),
            gpu_cfg("reserve_mib").and_then(Value::as_integer).unwrap_or(512).max(0) as u32,
            Some(Arc::new(move |kind: &str, payload| {
                let _ = gpu_tx.send(Event::draft(kind, payload));
            })),
            lease_file.clone(),
        ));
    }

    // Telegram a Discord ([connectors.*]; tokeny ve Windows Credential Manageru)
    if let Some((h, _)) = &hub {
        h.link_tasks(task_tx.clone());
        for app in golem_server::link::ChatApp::ALL {
            h.link_start(app).await;
        }
        // aplikace v telefonu ([phone], ADR-022); čekání na port nesmí zdržet start
        let h = h.clone();
        tokio::spawn(async move { h.phone_start().await });
    }

    // zálohy data/ ([backup]): kontrola 2 min po startu a pak každých 10 min; zmeškaný termín
    // (počítač byl vypnutý) se dožene
    let backup_task = match golem_app::GolemEnv::load() {
        Ok(env) => {
            let cfg = golem_app::backup::BackupConfig::from_env(&env);
            let store = store.clone();
            let notifier = notifier.clone();
            let mut stop = shutdown_rx.clone();
            tracing::info!("zálohy: „{}“ do {}", cfg.cron, cfg.dir.display());
            Some(tokio::spawn(async move {
                let mut wait = Duration::from_secs(120);
                // trvalá chyba se hlásí jednou (znovu až jiná chyba nebo po úspěchu)
                let mut last_error: Option<String> = None;
                loop {
                    tokio::select! {
                        _ = tokio::time::sleep(wait) => {}
                        _ = stop.wait_for(|s| *s) => break,
                    }
                    wait = Duration::from_secs(600);
                    // složka i vypínač jdou změnit za běhu
                    let cfg = golem_app::backup::BackupConfig::from_env(&env);
                    if !cfg.enabled {
                        continue;
                    }
                    let newest = golem_app::backup::list(&cfg.dir).first().map(|b| b.created_at);
                    if !golem_app::backup::due(&cfg, newest, chrono::Utc::now()) {
                        continue;
                    }
                    match golem_app::backup::create_recorded(&cfg, &store, "schedule").await {
                        Ok(r) => {
                            last_error = None;
                            tracing::info!(
                                "záloha {}: {} souborů, {} B za {:.1} s",
                                r.info.id, r.info.files, r.info.bytes, r.elapsed_s
                            )
                        }
                        Err(e) => {
                            let err = e.to_string();
                            tracing::warn!("záloha selhala: {err}");
                            if last_error.as_deref() != Some(err.as_str()) {
                                notifier.notify(golem_app::notify::Notification::new(
                                    "backup.failed",
                                    "error",
                                    "Záloha selhala",
                                    golem_app::notify::clip(&format!("{} – {err}", cfg.dir.display()), 300),
                                ));
                                last_error = Some(err);
                            }
                        }
                    }
                }
            }))
        }
        _ => None,
    };

    // výsledky cron úloh → notifikace
    {
        let notifier = notifier.clone();
        let mut rx = task_tx.subscribe();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(v) => {
                        notifier.notify(golem_app::notify::from_task(&v));
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
        });
    }

    // kontrola aktualizací ([update]): 10 min po startu, pak každou hodinu, jestli uplynul
    // interval; o novinkách jednou event a notifikace (nic se nestahuje)
    let update_task = match golem_app::GolemEnv::load() {
        Ok(env) if golem_app::update::UpdateConfig::from_env(&env).check => {
            let cfg = golem_app::update::UpdateConfig::from_env(&env);
            let store = store.clone();
            let notifier = notifier.clone();
            let mut stop = shutdown_rx.clone();
            Some(tokio::spawn(async move {
                let mut wait = Duration::from_secs(600);
                loop {
                    tokio::select! {
                        _ = tokio::time::sleep(wait) => {}
                        _ = stop.wait_for(|s| *s) => break,
                    }
                    wait = Duration::from_secs(3600);
                    if !golem_app::update::due(&cfg, chrono::Utc::now()) {
                        continue;
                    }
                    let (st, news) = golem_app::update::check_and_record(&cfg).await;
                    for e in &st.errors {
                        tracing::warn!("kontrola aktualizací: {e}");
                    }
                    if let Some(text) = news {
                        tracing::info!("aktualizace: {text}");
                        let _ = store
                            .append(Event::draft("system.update.available", serde_json::to_value(&st).unwrap_or_default()))
                            .await;
                        notifier.notify(golem_app::notify::Notification::new(
                            "update.available",
                            "info",
                            "Jsou k dispozici aktualizace",
                            format!("{text}. Aktualizuješ v Nastavení, Obecné."),
                        ));
                    }
                }
            }))
        }
        _ => None,
    };

    // úklid KV slotů relací ([kv_slots]): 5 min po startu a pak každou hodinu
    let kv_task = match golem_app::GolemEnv::load() {
        Ok(env) if golem_app::kvslots::KvSlotsConfig::from_env(&env).gc => {
            let cfg = golem_app::kvslots::KvSlotsConfig::from_env(&env);
            let store = store.clone();
            let mut stop = shutdown_rx.clone();
            Some(tokio::spawn(async move {
                let mut wait = Duration::from_secs(300);
                loop {
                    tokio::select! {
                        _ = tokio::time::sleep(wait) => {}
                        _ = stop.wait_for(|s| *s) => break,
                    }
                    wait = Duration::from_secs(3600);
                    let r = golem_app::kvslots::gc_recorded(&cfg, &store).await;
                    if r.deleted > 0 {
                        tracing::info!(
                            "KV sloty: smazáno {}, uvolněno {} MB, zůstává {} MB",
                            r.deleted, r.freed >> 20, r.remaining >> 20
                        );
                    }
                    for e in &r.errors {
                        tracing::warn!("KV sloty: {e}");
                    }
                }
            }))
        }
        _ => None,
    };

    // konsolidace paměti („spánek“, [memory] consolidation_cron): kontrola každých 10 min,
    // spustí se po termínu cronu, až agent `consolidation_idle_min` minut nepracuje
    let sleep_task = match golem_app::GolemEnv::load() {
        Ok(env) if golem_app::memory::MemorySettings::from_env(&env).is_some()
            && golem_app::memory::ConsolidationSchedule::from_env(&env).cron.is_some() => {
            let sched = golem_app::memory::ConsolidationSchedule::from_env(&env);
            let store = store.clone();
            let mut stop = shutdown_rx.clone();
            Some(tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(600)) => {}
                        _ = stop.wait_for(|s| *s) => break,
                    }
                    if !golem_app::memory::consolidation_due(&sched, &store, chrono::Utc::now()).await {
                        continue;
                    }
                    match golem_app::memory::run_consolidation(&env, false, Some(&store)).await {
                        Ok(r) => tracing::info!(
                            "paměť: konsolidace – {} reflexí, {} rozporů, {} archivováno, {} vektorů doplněno",
                            r.reflections.len(), r.contradictions.len(), r.archived.len(), r.reembedded
                        ),
                        Err(e) => tracing::warn!("paměť: konsolidace selhala: {e}"),
                    }
                }
            }))
        }
        _ => None,
    };

    tracing::info!("GOLEM démon na http://{addr} (kořen {})", root.display());
    // noční sebezlepšování ([evolve] enabled), jen když agent nepracuje
    let evolve_task = hub
        .as_ref()
        .map(|(h, _)| tokio::spawn(h.clone().evolve_nightly(shutdown_rx.clone())));
    let quit = hub.as_ref().map(|(h, _)| h.clone());
    let restart = quit.clone();
    let srv = tokio::spawn({
        let rx = shutdown_rx.clone();
        async move { golem_server::serve_with_status(listener, status_rx, hub, rx).await }
    });

    let why = tokio::select! {
        w = shutdown_signal() => w,
        _ = async {
            match &quit {
                Some(h) => h.shutdown_requested().await,
                None => std::future::pending().await,
            }
        } => "golem stop",
    };
    tracing::info!("ukončuji ({why})…");
    let _ = shutdown_tx.send(true);
    if let Some(t) = evolve_task {
        let _ = t.await;
    }
    if let Some(t) = sched_task {
        let _ = t.await;
    }
    if let Some(t) = sup_task {
        let _ = t.await;
    }
    for t in [embed_task, rerank_task].into_iter().flatten() {
        let _ = t.await;
    }
    if let Some(h) = &restart {
        for app in golem_server::link::ChatApp::ALL {
            h.link_stop(app).await;
        }
        h.phone_stop().await;
    }
    // rozběhnutou zálohu přerušit (zámek se uvolní, rozdělaná se smaže při příští)
    if let Some(t) = backup_task {
        t.abort();
    }
    if let Some(t) = kv_task {
        t.abort();
    }
    if let Some(t) = update_task {
        t.abort();
    }
    if let Some(t) = sleep_task {
        t.abort();
    }
    let _ = srv.await;
    store
        .append(Event::draft(
            "system.process.stopped",
            serde_json::json!({"process": "golem-daemon", "pid": std::process::id()}),
        ))
        .await?;
    if restart.is_some_and(|h| h.restart_requested()) {
        std::process::Command::new(std::env::current_exe()?)
            .args(std::env::args_os().skip(1))
            .env(RESTARTED, "1")
            .spawn()?;
        tracing::info!("spouštím se znovu");
    }
    Ok(())
}
