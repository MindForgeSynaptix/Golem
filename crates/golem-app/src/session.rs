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
        // i jednoznačný začátek id (výpis `golem sessions`)
        store
            .resolve_session_id(which)
            .await?
            .unwrap_or_else(|| which.to_string())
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

/// Persona relace: uložená relace má svou (starší relace bez persony = žádná), nová
/// požadovanou, jinak `[agent] default_persona`.
pub fn resolve_persona(
    env: &GolemEnv,
    resumed: Option<&SessionRecord>,
    requested: Option<&str>,
) -> anyhow::Result<Option<crate::persona::Persona>> {
    match resumed {
        Some(rec) => match rec.state.get("persona").and_then(|v| v.as_str()) {
            Some(id) => Ok(Some(env.find_persona(Some(id))?)),
            None => Ok(None),
        },
        None => Ok(Some(env.find_persona(requested)?)),
    }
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
            let mut s = Session::new(String::new(), tool_ctx(env, project));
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
            let mut s = Session::new(
                env.system_prompt(project, mode_name)?,
                tool_ctx(env, project),
            );
            s.persona = env.persona.as_ref().map(|p| p.id.clone());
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

/// Kontext nástrojů relace se sledováním checkpointů (snímky souborů do `data/blobs`).
pub fn tool_ctx(env: &GolemEnv, project: &Path) -> ToolContext {
    let mut ctx = ToolContext::new(project);
    ctx.checkpoints = Some(golem_tools::checkpoint::FileCheckpoints::new(
        env.data_dir().join("blobs"),
    ));
    ctx.docs = env.docs();
    ctx.vision = env.vision().then(|| env.data_dir().join("blobs"));
    ctx
}

/// Výpis tahů s checkpointem (1 = poslední).
pub fn checkpoint_list(s: &Session) -> String {
    let cps = s.checkpoints_with_pending();
    if cps.is_empty() {
        return "Relace zatím nemá žádný tah s checkpointem.".into();
    }
    let mut out = String::from("Tahy (číslo = o kolik tahů vrátit):");
    let n = cps.len();
    for (i, cp) in cps.iter().enumerate().rev().take(20) {
        let when = chrono::DateTime::from_timestamp(cp.at as i64, 0)
            .map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string())
            .unwrap_or_default();
        let files = match cp.files.len() {
            0 => "bez změn souborů".to_string(),
            k => format!(
                "{k} soub.: {}",
                cp.files
                    .iter()
                    .take(3)
                    .map(|f| f
                        .path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        };
        out.push_str(&format!(
            "\n {:>2}. {when} „{}“ – {files}",
            n - i,
            cp.prompt
        ));
    }
    out
}

/// Lidský popis výsledku rewindu.
pub fn rewind_summary(r: &golem_agent::RewindReport, project: &Path) -> String {
    use golem_tools::checkpoint::FileRestore;
    let rel = |p: &Path| {
        p.strip_prefix(project)
            .map(|x| x.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| p.display().to_string())
    };
    let mut out = format!("↶ vráceno o {} tah(ů)", r.turns);
    if let Some(n) = r.messages_removed {
        out.push_str(&format!(" · konverzace −{n} zpráv"));
    }
    if let Some(note) = &r.chat_note {
        out.push_str(&format!(" · {note}"));
    }
    if r.files.is_empty() {
        out.push_str(" · žádné soubory");
    }
    for (p, res) in &r.files {
        let what = match res {
            FileRestore::Restored { .. } => "obnoven".to_string(),
            FileRestore::Deleted { .. } => "smazán (předtím neexistoval)".to_string(),
            FileRestore::Unchanged => "beze změny".to_string(),
            FileRestore::Failed(e) => format!("CHYBA: {e}"),
        };
        out.push_str(&format!("\n  {} – {what}", rel(p)));
    }
    if r.files.iter().any(|(_, x)| {
        matches!(
            x,
            FileRestore::Restored { .. } | FileRestore::Deleted { .. }
        )
    }) {
        out.push_str("\n  (stav před vrácením je v blob store, viz událost session.rewound; změny přes shell se nevracejí)");
    }
    out
}

/// Větev relace: `s` dostane nové id a vrátí se o `turns` tahů (soubory jen s `files`);
/// rodič zůstane uložený beze změny. Uloží větev (bez KV – převezme KV soubor rodiče, jehož
/// společný začátek llama-server použije) a zapíše `session.branched` do auditu.
pub async fn branch(
    store: &SqliteStore,
    s: &mut Session,
    record: &mut SessionRecord,
    turns: usize,
    files: bool,
) -> anyhow::Result<golem_agent::RewindReport> {
    let (parent, report) = s.branch(turns, files).map_err(anyhow::Error::msg)?;
    let mut rec = SessionRecord {
        id: s.id.to_string(),
        project: record.project.clone(),
        title: record.title.clone(),
        kv_slot_file: record.kv_slot_file.clone(),
        parent_id: Some(parent.to_string()),
        branch_turn: Some(s.checkpoints.len() as u32),
        ..Default::default()
    };
    rec.compactions = s.compactions;
    rec.state = next_state(&record.state, s);
    store.save_session(&rec, &s.messages).await?;
    audit_rewind(store, s, &report).await;
    let ev = golem_types::Event::draft(
        "session.branched",
        serde_json::json!({"parent": parent.to_string(), "turns": turns, "branch_turn": rec.branch_turn, "files": files}),
    )
    .in_session(s.id.clone());
    let _ = golem_bus::EventStore::append(store, ev).await;
    *record = rec;
    Ok(report)
}

/// Strom relací projektu: větve odsazené pod rodičem, `current` označená šipkou.
pub async fn sessions_tree(
    store: &SqliteStore,
    project: &Path,
    current: Option<&str>,
) -> anyhow::Result<String> {
    let list = store.list_sessions(&project.to_string_lossy(), 50).await?;
    if list.is_empty() {
        return Ok(format!(
            "Projekt {} nemá uložené relace.",
            project.display()
        ));
    }
    let ids: std::collections::HashSet<&str> = list.iter().map(|s| s.id.as_str()).collect();
    let mut out = String::from(
        "Relace projektu (nejnovější nahoře; přepnutí: /switch <id> nebo --resume <id>):",
    );
    fn walk(
        out: &mut String,
        list: &[golem_store::SessionSummary],
        node: &golem_store::SessionSummary,
        depth: usize,
        current: Option<&str>,
    ) {
        let when = chrono::DateTime::parse_from_rfc3339(&node.updated_at)
            .map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("%d.%m. %H:%M")
                    .to_string()
            })
            .unwrap_or_default();
        let branch = node
            .branch_turn
            .map(|t| format!(" · větev po tahu {t}"))
            .unwrap_or_default();
        out.push_str(&format!(
            "\n{}{}{} {when} · {} tahů{branch} · {}",
            if current == Some(node.id.as_str()) {
                "→ "
            } else {
                "  "
            },
            "   ".repeat(depth) + if depth > 0 { "↳ " } else { "" },
            node.id,
            node.user_messages,
            node.title.as_deref().unwrap_or("(bez názvu)")
        ));
        for child in list
            .iter()
            .rev()
            .filter(|c| c.parent_id.as_deref() == Some(&node.id))
        {
            walk(out, list, child, depth + 1, current);
        }
    }
    for root in list
        .iter()
        .filter(|s| s.parent_id.as_deref().is_none_or(|p| !ids.contains(p)))
    {
        walk(&mut out, &list, root, 0, current);
    }
    Ok(out)
}

/// Audit rewindu (bloby se stavem před vrácením – rewind jde ručně vrátit).
pub async fn audit_rewind(store: &SqliteStore, s: &Session, r: &golem_agent::RewindReport) {
    use golem_tools::checkpoint::FileRestore;
    let files: Vec<serde_json::Value> = r
        .files
        .iter()
        .map(|(p, res)| {
            let (action, backup) = match res {
                FileRestore::Restored { backup } => ("restored", backup.clone()),
                FileRestore::Deleted { backup } => ("deleted", backup.clone()),
                FileRestore::Unchanged => ("unchanged", None),
                FileRestore::Failed(_) => ("failed", None),
            };
            serde_json::json!({"path": p.to_string_lossy(), "action": action, "backup": backup})
        })
        .collect();
    let ev = golem_types::Event::draft(
        "session.rewound",
        serde_json::json!({"turns": r.turns, "messages_removed": r.messages_removed, "files": files}),
    )
    .in_session(s.id.clone());
    let _ = golem_bus::EventStore::append(store, ev).await;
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
    record.state = next_state(&record.state, session);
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
            title_from(t.rsplit("\n\n").next().unwrap_or(&t))
        })
}

/// Název relace ze zprávy: první neprázdný řádek, nejvýš 60 znaků, nedělí slovo.
pub fn title_from(text: &str) -> String {
    const MAX: usize = 60;
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if line.chars().count() <= MAX {
        return line.to_string();
    }
    let cut: String = line.chars().take(MAX).collect();
    let cut = match cut.rfind(char::is_whitespace) {
        Some(i) if i >= cut.len() / 2 => &cut[..i],
        _ => &cut,
    };
    format!(
        "{}…",
        cut.trim_end_matches([' ', ',', '.', ':', ';', '–', '-', '('])
    )
}

/// Nový stav relace; zkoušenou variantu sebezlepšování relace nezná, drží ji jen záznam.
fn next_state(old: &serde_json::Value, s: &Session) -> serde_json::Value {
    let mut state = session_state(s);
    for k in ["variant", "mode", "model"] {
        if let Some(v) = old.get(k) {
            state[k] = v.clone();
        }
    }
    state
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
    serde_json::json!({
        "seen_file_hashes": seen,
        "tainted": s.tainted,
        "todos": s.tool_ctx.todos,
        "checkpoints": s.checkpoints_with_pending(),
        "persona": s.persona,
    })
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
    if let Some(cps) = state
        .get("checkpoints")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
    {
        s.checkpoints = cps;
    }
    s.persona = state
        .get("persona")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    s.tainted = state
        .get("tainted")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    // neví se, odkud obsah přišel; uvolní to až nová zpráva uživatele
    s.fresh.web = s.tainted;
}

#[cfg(test)]
mod tests {
    use super::title_from;

    #[test]
    fn title_is_first_line_cut_at_word() {
        assert_eq!(title_from("\n  Oprav testy \ndruhý řádek"), "Oprav testy");
        let t = title_from(
            "Spusť testy (python -m pytest -q), najdi chybu a oprav ji. Postup si napiš do todo.",
        );
        assert_eq!(
            t,
            "Spusť testy (python -m pytest -q), najdi chybu a oprav ji…"
        );
        assert_eq!(title_from(&"ž".repeat(100)).chars().count(), 61);
        assert_eq!(title_from(""), "");
    }
}
