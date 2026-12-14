//! Otevření, pokračování a uložení relace – společné pro headless režim i TUI.

use std::path::{Path, PathBuf};
use std::time::Instant;

use golem_agent::Session;
use golem_llm::LlmBackend;
use golem_store::{SessionRecord, SqliteStore};
use golem_tools::ToolContext;
use golem_types::Message;

use crate::setup::{GolemEnv, clean_abs};

/// Uložená relace k pokračování: `which` = id, nebo `last` (poslední relace projektu).
pub async fn find_resumed(
    store: &SqliteStore,
    which: Option<&str>,
    project_arg: Option<&Path>,
) -> anyhow::Result<Option<(SessionRecord, Vec<Message>)>> {
    let Some(which) = which else {
        return Ok(None);
    };
    let id = if which == "last" {
        let project = project_dir(project_arg)?;
        store
            .latest_session_id(&project.to_string_lossy())
            .await?
            .ok_or_else(|| {
                anyhow::anyhow!("projekt {} nemá žádnou uloženou relaci", project.display())
            })?
    } else {
        which.to_string()
    };
    Ok(Some(store.load_session(&id).await?.ok_or_else(|| {
        anyhow::anyhow!("relace {id} neexistuje")
    })?))
}

/// Složka projektu: z `--project`, jinak aktuální složka.
pub fn project_dir(project_arg: Option<&Path>) -> anyhow::Result<PathBuf> {
    let p = match project_arg {
        Some(p) => p.to_path_buf(),
        None => std::env::current_dir()?,
    };
    clean_abs(&p)
}

/// Výsledek otevření relace.
pub struct Opened {
    pub session: Session,
    pub record: SessionRecord,
    pub resumed: bool,
    /// Obnova KV slotu: `Some(Ok(sekundy))`, `Some(Err(chyba))`, `None` = nebylo co obnovit.
    pub kv_restore: Option<Result<f32, String>>,
}

/// Nová relace, nebo pokračování uložené (včetně obnovy KV slotu – bez přepočtu historie).
pub async fn open(
    env: &GolemEnv,
    llm: &dyn LlmBackend,
    project: &Path,
    resumed: Option<(SessionRecord, Vec<Message>)>,
    mode_name: &str,
    title: Option<String>,
) -> anyhow::Result<Opened> {
    Ok(match resumed {
        Some((rec, messages)) => {
            let mut s = Session::new(String::new(), ToolContext::new(project));
            s.id = golem_types::SessionId(rec.id.clone());
            s.messages = messages;
            s.compactions = rec.compactions;
            restore_state(&mut s, &rec.state);
            let kv_restore = match &rec.kv_slot_file {
                Some(file) => {
                    let t = Instant::now();
                    Some(
                        llm.slot_restore(0, file)
                            .await
                            .map(|()| t.elapsed().as_secs_f32())
                            .map_err(|e| e.to_string()),
                    )
                }
                None => None,
            };
            Opened {
                session: s,
                record: rec,
                resumed: true,
                kv_restore,
            }
        }
        None => {
            let s = Session::new(
                env.system_prompt(project, mode_name)?,
                ToolContext::new(project),
            );
            let record = SessionRecord {
                id: s.id.to_string(),
                project: project.to_string_lossy().to_string(),
                title,
                ..Default::default()
            };
            Opened {
                session: s,
                record,
                resumed: false,
                kv_restore: None,
            }
        }
    })
}

/// Uloží relaci; s `save_kv` i KV slot (pro `--resume`). Vrací dobu uložení KV, nebo chybu KV.
pub async fn persist(
    llm: &dyn LlmBackend,
    store: &SqliteStore,
    session: &Session,
    record: &mut SessionRecord,
    save_kv: bool,
) -> anyhow::Result<Option<Result<f32, String>>> {
    let mut kv = None;
    if save_kv {
        let file = format!("{}.bin", session.id);
        let t = Instant::now();
        kv = Some(match llm.slot_save(0, &file).await {
            Ok(()) => {
                record.kv_slot_file = Some(file);
                Ok(t.elapsed().as_secs_f32())
            }
            Err(e) => Err(e.to_string()),
        });
    }
    if record.title.is_none() {
        record.title = first_user_text(&session.messages);
    }
    record.compactions = session.compactions;
    record.state = session_state(session);
    store.save_session(record, &session.messages).await?;
    Ok(kv)
}

fn first_user_text(messages: &[Message]) -> Option<String> {
    messages
        .iter()
        .find(|m| m.role == golem_types::Role::User)
        .and_then(|m| {
            m.content.iter().find_map(|p| match p {
                golem_types::ContentPart::Text { text } => Some(text.clone()),
                _ => None,
            })
        })
        .map(|t| {
            // první řádek za blokem prostředí
            let body = t.rsplit("\n\n").next().unwrap_or(&t).to_string();
            body.lines().next().unwrap_or("").chars().take(80).collect()
        })
}

/// Stav relace mimo zprávy: viděné soubory (pravidlo „přečti než přepíšeš“) a taint.
pub fn session_state(s: &Session) -> serde_json::Value {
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
    serde_json::json!({"seen_file_hashes": seen, "tainted": s.tainted, "todos": s.tool_ctx.todos})
}

pub fn restore_state(s: &mut Session, state: &serde_json::Value) {
    if let Some(seen) = state.get("seen_file_hashes").and_then(|v| v.as_object()) {
        for (p, h) in seen {
            if let Some(h) = h.as_str() {
                s.tool_ctx
                    .seen_file_hashes
                    .insert(PathBuf::from(p), h.to_string());
            }
        }
    }
    if let Some(todos) = state
        .get("todos")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
    {
        s.tool_ctx.todos = todos;
    }
    s.tainted = state
        .get("tainted")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
}
