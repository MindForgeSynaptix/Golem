//! `golem workflow` (docs/04 kap. 11): uložené postupy v YAML. Soubory: `config/workflows/*.yaml`
//! (GOLEM) a `<projekt>/.golem/workflows/*.yaml` (projekt, má přednost). Běh je trvalý: po
//! každém kroku se uloží checkpoint (tabulka `tasks`, kind `workflow`) i relace, takže
//! `golem workflow resume <id>` naváže po pádu, Ctrl+C nebo selhání kroku. Spouští se ručně,
//! cronem (`golem cron add … --workflow <jméno>`) nebo hookem (příkaz `golem workflow run …`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::Subcommand;
use golem_agent::workflow::{Workflow, WorkflowState, run_step};
use golem_bus::{EventBus, EventStore};
use golem_store::SqliteStore;
use golem_types::Event;
use serde_json::json;

use crate::setup::GolemEnv;
use crate::{Cli, TerminalApprover, session, spawn_printer_opts};

#[derive(Subcommand)]
pub enum WorkflowAction {
    /// Dostupná workflow a poslední běhy (výchozí)
    List,
    /// Ověří workflow a vypíše jeho kroky
    Show { name: String },
    /// Spustí workflow nad projektem (`--project`) v režimu `--mode` (výchozí ask)
    Run {
        name: String,
        /// Vstup `klíč=hodnota` (lze opakovat)
        #[arg(long = "input", value_name = "KLÍČ=HODNOTA")]
        inputs: Vec<String>,
    },
    /// Naváže přerušený nebo selhaný běh od kroku, kde skončil
    Resume { run: String },
}

/// Nalezený soubor workflow.
pub struct WorkflowFile {
    pub name: String,
    pub path: PathBuf,
    pub source: &'static str,
}

fn scan(dir: &Path, source: &'static str, out: &mut BTreeMap<String, WorkflowFile>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("");
        if !(ext == "yaml" || ext == "yml") {
            continue;
        }
        if let Some(name) = p.file_stem().and_then(|s| s.to_str()) {
            out.insert(
                name.to_string(),
                WorkflowFile {
                    name: name.to_string(),
                    path: p.clone(),
                    source,
                },
            );
        }
    }
}

/// Workflow GOLEMu a projektu (projekt přepíše stejné jméno).
pub fn discover(env: &GolemEnv, project: &Path) -> Vec<WorkflowFile> {
    let mut out = BTreeMap::new();
    scan(&env.root.join("config").join("workflows"), "GOLEM", &mut out);
    scan(&project.join(".golem").join("workflows"), "projekt", &mut out);
    out.into_values().collect()
}

pub fn find(env: &GolemEnv, project: &Path, name: &str) -> anyhow::Result<(WorkflowFile, String, Workflow)> {
    let f = discover(env, project)
        .into_iter()
        .find(|f| f.name == name)
        .ok_or_else(|| anyhow::anyhow!("workflow {name} nenalezeno (golem workflow list)"))?;
    let text = std::fs::read_to_string(&f.path)?;
    let wf = Workflow::parse(&text).map_err(|e| anyhow::anyhow!("{}: {e}", f.path.display()))?;
    Ok((f, text, wf))
}

fn step_kind(s: &golem_agent::workflow::Step) -> String {
    match (&s.tool, &s.agent) {
        (Some(t), _) => format!("nástroj {t}"),
        _ => "agent".into(),
    }
}

pub async fn cmd(cli: &Cli, action: Option<&WorkflowAction>) -> anyhow::Result<()> {
    let env = GolemEnv::load()?;
    let store = Arc::new(SqliteStore::open(env.data_dir().join("golem.db")).await?);
    let project = session::project_dir(cli.project.as_deref())?;
    match action {
        None | Some(WorkflowAction::List) => {
            let files = discover(&env, &project);
            if files.is_empty() {
                println!("Žádná workflow (config/workflows/*.yaml nebo {}/.golem/workflows/*.yaml).", project.display());
            }
            for f in &files {
                let desc = std::fs::read_to_string(&f.path)
                    .ok()
                    .map(|t| match Workflow::parse(&t) {
                        Ok(w) => format!("{} kroků · {}", w.steps.len(), w.description.unwrap_or_default()),
                        Err(e) => format!("CHYBA: {e}"),
                    })
                    .unwrap_or_default();
                println!("• {} ({}) – {desc}", f.name, f.source);
            }
            let runs = store.list_runs("workflow", 8).await?;
            if !runs.is_empty() {
                println!("\nPoslední běhy:");
            }
            for r in runs {
                let done = r.checkpoint.as_ref().and_then(|c| c["next"].as_u64()).unwrap_or(0);
                println!(
                    "  {} {} · {} · {} kroků hotovo · {}",
                    r.id,
                    r.name.as_deref().unwrap_or("?"),
                    r.state,
                    done,
                    r.created_at
                );
            }
        }
        Some(WorkflowAction::Show { name }) => {
            let (f, _, wf) = find(&env, &project, name)?;
            println!("{} ({}) · {}", f.name, f.path.display(), wf.description.as_deref().unwrap_or(""));
            for (k, d) in &wf.inputs {
                println!(
                    "  vstup {k}{}{}",
                    d.default.as_ref().map(|v| format!(" = „{v}“")).unwrap_or_else(|| " (povinný)".into()),
                    d.description.as_ref().map(|v| format!(" – {v}")).unwrap_or_default()
                );
            }
            for (i, s) in wf.steps.iter().enumerate() {
                println!(
                    "  {}. {} · {}{}{}",
                    i + 1,
                    s.id,
                    step_kind(s),
                    s.when.as_ref().map(|w| format!(" · jen když {w}")).unwrap_or_default(),
                    if s.continue_on_error { " · chyba nezastaví" } else { "" }
                );
            }
        }
        Some(WorkflowAction::Run { name, inputs }) => {
            let (f, text, wf) = find(&env, &project, name)?;
            let mut given = BTreeMap::new();
            for kv in inputs {
                let (k, v) = kv
                    .split_once('=')
                    .ok_or_else(|| anyhow::anyhow!("vstup „{kv}“ – očekávám klíč=hodnota"))?;
                given.insert(k.trim().to_string(), v.to_string());
            }
            let state = WorkflowState {
                inputs: wf.resolve_inputs(&given).map_err(anyhow::Error::msg)?,
                ..Default::default()
            };
            let spec = json!({
                "workflow": f.name, "file": f.path.to_string_lossy(), "source_yaml": text,
                "project": project.to_string_lossy(), "mode": cli.mode.name(),
                "profile": cli.profile, "max_turns": cli.max_turns,
            });
            let run_id = store
                .create_run("workflow", &f.name, &spec, &serde_json::to_value(&state)?)
                .await?;
            let _ = store
                .append(Event::draft(
                    "workflow.run.started",
                    json!({"run_id": run_id, "workflow": f.name, "inputs": state.inputs, "mode": cli.mode.name()}),
                ))
                .await;
            execute(cli, env, store, &project, &run_id, &f.name, wf, state).await?;
        }
        Some(WorkflowAction::Resume { run }) => {
            let r = store
                .get_task(run)
                .await?
                .filter(|r| r.kind == "workflow")
                .ok_or_else(|| anyhow::anyhow!("běh {run} nenalezen"))?;
            if r.state == "completed" {
                anyhow::bail!("běh {} je už dokončený", r.id);
            }
            // stejné kroky jako při spuštění (uložené YAML), ne aktuální soubor
            let wf = Workflow::parse(r.raw_spec["source_yaml"].as_str().unwrap_or(""))
                .map_err(anyhow::Error::msg)?;
            let state: WorkflowState = serde_json::from_value(r.checkpoint.clone().unwrap_or_default())?;
            let run_project = PathBuf::from(r.raw_spec["project"].as_str().unwrap_or(""));
            if r.raw_spec["mode"].as_str() != Some(cli.mode.name()) {
                eprintln!(
                    "pozn.: běh začal v režimu {}, pokračuje v {} (--mode)",
                    r.raw_spec["mode"].as_str().unwrap_or("?"),
                    cli.mode.name()
                );
            }
            store.update_run(&r.id, "running", &serde_json::to_value(&state)?).await?;
            let name = r.name.clone().unwrap_or_default();
            execute(cli, env, store, &run_project, &r.id, &name, wf, state).await?;
        }
    }
    Ok(())
}

/// Provede kroky od `state.next`; po každém uloží checkpoint a relaci.
#[allow(clippy::too_many_arguments)]
async fn execute(
    cli: &Cli,
    mut env: GolemEnv,
    store: Arc<SqliteStore>,
    project: &Path,
    run_id: &str,
    name: &str,
    wf: Workflow,
    mut state: WorkflowState,
) -> anyhow::Result<()> {
    use std::io::IsTerminal;
    for w in env.connect_mcp(project).await {
        eprintln!("⚠ {w}");
    }
    let url = env.llm_url(cli.llm_url.as_deref());
    let llm = env.llm(&url, &[cli.profile.as_str()]).await?;
    let limits = env.context_limits(&llm).await;
    let llm = Arc::new(llm);
    let event_store: Arc<dyn EventStore> = store.clone();
    let bus = EventBus::new(4096);
    let runtime = env.runtime(
        project,
        llm.clone(),
        Arc::new(TerminalApprover {
            interactive: std::io::stdin().is_terminal(),
            prompt_lock: tokio::sync::Mutex::new(()),
        }),
        Some(event_store),
        bus.clone(),
        &limits,
    )?;
    let resumed = match &state.session_id {
        Some(id) => session::find_resumed(&store, Some(id), Some(project)).await?,
        None => None,
    };
    let opened = session::open(
        &env,
        llm.as_ref(),
        project,
        resumed,
        cli.mode.name(),
        Some(format!("workflow {name}")),
    )
    .await?;
    let session::Opened {
        mut session,
        mut record,
        ..
    } = opened;
    state.session_id = Some(session.id.to_string());
    let cfg = golem_agent::RunConfig {
        mode: cli.mode.permission(),
        max_turns: cli.max_turns,
        profile: cli.profile.clone(),
        parallel_readonly_tools: false,
        context: limits,
    };
    let now = chrono::Local::now();
    let extra = json!({
        "today": now.format("%Y-%m-%d").to_string(),
        "now": now.format("%Y-%m-%d %H:%M").to_string(),
        "project": project.to_string_lossy().replace('\\', "/"),
    });
    if !cli.json {
        eprintln!(
            "GOLEM workflow {name} · běh {run_id} · projekt {} · režim {} · {} kroků{}",
            project.display(),
            cli.mode.name(),
            wf.steps.len(),
            if state.next > 0 { format!(" · pokračuje od kroku {}", state.next + 1) } else { String::new() }
        );
    }
    let printer = spawn_printer_opts(&bus, cli.thinking, cli.json, false);
    let total = wf.steps.len();
    let mut status = "completed";
    let mut last_output = String::new();
    while state.next < total {
        let step = &wf.steps[state.next];
        if !cli.json {
            eprintln!("\n▶ [{}/{total}] {} · {}", state.next + 1, step.id, step_kind(step));
        }
        let result = tokio::select! {
            r = run_step(&runtime, step, &state, &extra, &mut session, &cfg) => r,
            _ = tokio::signal::ctrl_c() => {
                session.close_dangling_tool_calls();
                let _ = session::persist(llm.as_ref(), &store, &session, &mut record, false).await;
                let _ = store.update_run(run_id, "interrupted", &serde_json::to_value(&state)?).await;
                eprintln!("\n⏹ přerušeno · pokračování: golem workflow resume {run_id}");
                std::process::exit(130);
            }
        };
        if !cli.json {
            // řádky nástroje z výpisu (asynchronní) před výsledkem kroku
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            eprintln!(
                "{} {} · {:.0} s{}",
                if result.skipped { "↷ přeskočeno" } else if result.ok { "✓ hotovo" } else { "✗ selhalo" },
                step.id,
                result.elapsed_s,
                if !result.ok && !result.skipped {
                    format!(" · {}", result.output.lines().next().unwrap_or("").chars().take(160).collect::<String>())
                } else {
                    String::new()
                }
            );
        }
        let _ = store
            .append(
                Event::draft(
                    "workflow.step.finished",
                    json!({"run_id": run_id, "step": step.id, "ok": result.ok, "skipped": result.skipped,
                           "elapsed_s": result.elapsed_s}),
                )
                .in_session(session.id.clone()),
            )
            .await;
        let ok = result.ok;
        if !result.skipped {
            last_output = result.output.clone();
        }
        state.steps.insert(step.id.clone(), result);
        if ok || step.continue_on_error {
            state.next += 1;
        } else {
            status = "failed";
        }
        session::persist(llm.as_ref(), &store, &session, &mut record, false).await?;
        let run_state = if status == "failed" {
            "failed"
        } else if state.next < total {
            "running"
        } else {
            "completed"
        };
        store.update_run(run_id, run_state, &serde_json::to_value(&state)?).await?;
        if status == "failed" {
            break;
        }
    }
    let _ = session::persist(llm.as_ref(), &store, &session, &mut record, true).await;
    // výpis dorazí asynchronně – chvíli počkat, pak ukončit
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    printer.abort();
    let _ = store
        .append(Event::draft(
            "workflow.run.finished",
            json!({"run_id": run_id, "workflow": name, "status": status, "steps_done": state.next}),
        ))
        .await;
    if cli.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "run_id": run_id, "workflow": name, "session_id": session.id.to_string(),
                "completed": status == "completed", "stop": status,
                "final_text": last_output, "steps": state.steps,
            }))?
        );
    } else if status == "completed" {
        eprintln!("\n— workflow {name} dokončeno ({total} kroků) · relace {}", session.id);
    } else {
        eprintln!(
            "\n— workflow {name} se zastavilo na kroku {} · po opravě: golem workflow resume {run_id}",
            wf.steps[state.next].id
        );
    }
    Ok(())
}
