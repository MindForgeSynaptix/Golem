//! Práce s historií chatu v okně (docs/04 kap. 8 a 9): větev od vybrané zprávy, přehled souborů,
//! které chat změnil, a průběh subagentů.

use std::path::Path;

use anyhow::{Context, bail};
use golem_agent::Session;
use golem_bus::EventStore;
use golem_store::BlobStore;
use golem_tools::checkpoint::{FileSnapshot, merge_snapshots};
use golem_types::{Role, SessionId};
use serde_json::{Value, json};
use similar::{ChangeTag, TextDiff};

use crate::Hub;
use crate::hub::ui_messages;

const MAX_FILES: usize = 80;
const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_DIFF_LINES: usize = 600;
const MAX_EVENTS: usize = 20_000;

/// Zprávy relace pro UI; zadání, od kterých jde udělat větev, nesou `at` (počet zpráv před tahem).
pub(crate) fn session_messages(s: &Session) -> Value {
    let mut out = ui_messages(&s.messages);
    let shown = s
        .messages
        .iter()
        .enumerate()
        .filter(|(_, m)| m.role != Role::System);
    for (v, (i, _)) in out.iter_mut().zip(shown) {
        if s.checkpoints
            .iter()
            .any(|c| c.messages == i && c.compactions == s.compactions)
            && v["role"] == json!(Role::User)
        {
            v["at"] = json!(i);
        }
    }
    json!(out)
}

/// O kolik tahů zpátky začíná tah se zadáním na místě `at`.
fn turns_back(s: &Session, at: usize) -> Option<usize> {
    let i = s
        .checkpoints
        .iter()
        .position(|c| c.messages == at && c.compactions == s.compactions)?;
    Some(s.checkpoints.len() - i)
}

/// Rozdíl dvou verzí souboru: řádky s okolím a počty.
fn diff(before: &str, after: &str) -> Value {
    let d = TextDiff::from_lines(before, after);
    let (mut added, mut removed) = (0usize, 0usize);
    for c in d.iter_all_changes() {
        match c.tag() {
            ChangeTag::Insert => added += 1,
            ChangeTag::Delete => removed += 1,
            ChangeTag::Equal => {}
        }
    }
    let mut lines: Vec<Value> = vec![];
    let mut cut = false;
    'all: for (g, group) in d.grouped_ops(3).iter().enumerate() {
        if g > 0 {
            lines.push(json!(["…", ""]));
        }
        for op in group {
            for c in d.iter_changes(op) {
                if lines.len() >= MAX_DIFF_LINES {
                    cut = true;
                    break 'all;
                }
                let sign = match c.tag() {
                    ChangeTag::Insert => "+",
                    ChangeTag::Delete => "-",
                    ChangeTag::Equal => " ",
                };
                let text = c.value().trim_end_matches(['\n', '\r']);
                lines.push(json!([sign, text]));
            }
        }
    }
    json!({"added": added, "removed": removed, "lines": lines, "cut": cut})
}

/// Změna souboru od jeho stavu před chatem; `None` = je zase stejný.
fn change(blobs: &BlobStore, snap: &FileSnapshot, name: String) -> Option<Value> {
    let before = match &snap.blob {
        Some(b) => match blobs.get(b) {
            Ok(d) => Some(d),
            Err(_) => {
                return Some(
                    json!({"path": name, "state": "modified", "note": "původní obsah už není uložený"}),
                );
            }
        },
        None => None,
    };
    let after = std::fs::read(&snap.path).ok();
    if before == after {
        return None;
    }
    let state = match (&before, &after) {
        (None, _) => "added",
        (_, None) => "deleted",
        _ => "modified",
    };
    let (a, b) = (before.unwrap_or_default(), after.unwrap_or_default());
    let mut v = json!({"path": name, "state": state});
    if a.len().max(b.len()) > MAX_FILE_BYTES {
        v["note"] = json!("soubor je na zobrazení moc velký");
        return Some(v);
    }
    match (String::from_utf8(a), String::from_utf8(b)) {
        (Ok(a), Ok(b)) => {
            let d = diff(&a, &b);
            for k in ["added", "removed", "lines", "cut"] {
                v[k] = d[k].clone();
            }
        }
        _ => v["note"] = json!("není to text"),
    }
    Some(v)
}

impl Hub {
    /// Větev relace od zadání na místě `at` (to už v ní není). Původní relace zůstává.
    pub(crate) async fn branch_session(
        &self,
        id: &str,
        at: usize,
        files: bool,
    ) -> anyhow::Result<Value> {
        let running = self.running_session().await;
        if running.as_deref() == Some(id) {
            bail!("Golem v tomhle chatu právě pracuje, nejdřív ho zastav");
        }
        if files && running.is_some() {
            bail!("Golem právě pracuje v jiném chatu, soubory teď vrátit nejde");
        }
        let (mut record, messages) = self
            .store()
            .load_session(id)
            .await?
            .context("chat nenalezen")?;
        // KV soubor zůstane v záznamu: větev z něj při prvním běhu převezme společný začátek
        let kv = record.kv_slot_file.take();
        let project = std::path::PathBuf::from(&record.project);
        let llm = self.env().llm_client(self.llm_url(), &[])?;
        let mut opened = golem_app::session::open(
            self.env(),
            &llm,
            &project,
            Some((record, messages)),
            "ask",
            None,
        )
        .await?;
        opened.record.kv_slot_file = kv;
        let s = &mut opened.session;
        let turns = turns_back(s, at)
            .context("od téhle zprávy větev udělat nejde, historie se mezitím zkrátila")?;
        let prompt = s.turn_prompt(turns);
        if !s.messages[..at].iter().any(|m| m.role == Role::User) {
            // větev od první zprávy je nový rozhovor, název dostane podle ní
            opened.record.title = None;
        }
        let report =
            golem_app::session::branch(&self.store(), s, &mut opened.record, turns, files).await?;
        use golem_tools::checkpoint::FileRestore::*;
        let show = |p: &Path| s.tool_ctx.display(p);
        let restored: Vec<String> = report
            .files
            .iter()
            .filter(|(_, r)| matches!(r, Restored { .. } | Deleted { .. }))
            .map(|(p, _)| show(p))
            .collect();
        let failed: Vec<String> = report
            .files
            .iter()
            .filter_map(|(p, r)| match r {
                Failed(e) => Some(format!("{}: {e}", show(p))),
                _ => None,
            })
            .collect();
        Ok(json!({
            "session_id": s.id.to_string(), "project": opened.record.project,
            "prompt": prompt, "restored": restored, "failed": failed,
        }))
    }

    /// Soubory, které nástroje v chatu změnily, proti stavu před první změnou.
    pub(crate) async fn session_changes(&self, id: &str) -> anyhow::Result<Value> {
        let hs = self.opened(id).await.context("chat není otevřený")?;
        let (snaps, names) = {
            let Ok(s) = hs.session.try_lock() else {
                return Ok(json!({"busy": true, "files": []}));
            };
            let mut snaps: Vec<FileSnapshot> = vec![];
            for cp in s.checkpoints_with_pending() {
                merge_snapshots(&mut snaps, cp.files);
            }
            let names: Vec<String> = snaps.iter().map(|f| s.tool_ctx.display(&f.path)).collect();
            (snaps, names)
        };
        let root = self.env().data_dir().join("blobs");
        let files = tokio::task::spawn_blocking(move || {
            let blobs = BlobStore::new(root)?;
            let all: Vec<Value> = snaps
                .iter()
                .zip(names)
                .filter_map(|(s, n)| change(&blobs, s, n))
                .take(MAX_FILES)
                .collect();
            anyhow::Ok(all)
        })
        .await??;
        Ok(json!({"files": files}))
    }

    /// Subagenti, které chat spustil (nejnovější nahoře).
    pub(crate) async fn subagents(&self, id: &str) -> anyhow::Result<Value> {
        let store = self.store();
        let events = store
            .read_after(&SessionId(id.into()), 0, MAX_EVENTS)
            .await?;
        let mut out = vec![];
        for e in events
            .iter()
            .rev()
            .filter(|e| e.kind == "subagent.started")
            .take(50)
        {
            let Some(child) = e.payload["session"].as_str() else {
                continue;
            };
            let end = store.last_event(child, "agent.finished").await?;
            out.push(json!({
                "session": child, "agent": e.payload["agent"], "started": e.ts,
                "finished": end.as_ref().map(|e| e.ts), "stop": end.map(|e| e.payload["stop"].clone()),
            }));
        }
        Ok(json!({"items": out}))
    }

    /// Průběh jednoho subagenta: jeho zadání, texty a nástroje.
    pub(crate) async fn subagent_events(&self, child: &str) -> anyhow::Result<Value> {
        let kinds = [
            "message.user",
            "message.assistant.done",
            "tool.call.requested",
            "tool.call.finished",
            "tool.call.failed",
            "tool.call.denied",
            "agent.finished",
        ];
        let mut events = self
            .store()
            .read_after(&SessionId(child.into()), 0, MAX_EVENTS)
            .await?;
        // jen relace subagenta, ne libovolný chat
        if !events
            .iter()
            .any(|e| e.agent_id.as_ref().is_some_and(|a| a.0.starts_with("sub:")))
        {
            bail!("průběh subagenta není uložený");
        }
        events.retain(|e| kinds.contains(&e.kind.as_str()));
        Ok(json!({"events": events}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_counts_lines_and_keeps_only_surroundings() {
        let before: String = (1..=40).map(|i| format!("řádek {i}\n")).collect();
        let after = before
            .replace("řádek 5\n", "nový\n")
            .replace("řádek 30\n", "");
        let d = diff(&before, &after);
        assert_eq!(
            (d["added"].as_u64(), d["removed"].as_u64()),
            (Some(1), Some(2))
        );
        let lines = d["lines"].as_array().unwrap();
        assert!(lines.contains(&json!(["-", "řádek 5"])) && lines.contains(&json!(["+", "nový"])));
        assert!(
            lines.contains(&json!(["…", ""])),
            "mezi místy je vynechávka"
        );
        assert!(!lines.contains(&json!([" ", "řádek 15"])));
        let long: String = (0..2000).map(|i| format!("{i}\n")).collect();
        let d = diff("", &long);
        assert_eq!(d["cut"], true);
        assert_eq!(d["added"], 2000);
    }

    #[test]
    fn change_describes_new_changed_and_returned_files() {
        let dir = std::env::temp_dir().join(format!("golem-ch-{}", golem_types::JobId::new()));
        let blobs = BlobStore::new(dir.join("blobs")).unwrap();
        let path = dir.join("a.txt");
        std::fs::write(&path, "nové\n").unwrap();
        let snap = |blob| FileSnapshot {
            path: path.clone(),
            blob,
        };
        let state =
            |s: &FileSnapshot| change(&blobs, s, "a.txt".into()).map(|v| v["state"].clone());
        assert_eq!(state(&snap(None)), Some(json!("added")));
        let old = blobs.put("staré\n".as_bytes()).unwrap();
        assert_eq!(state(&snap(Some(old.clone()))), Some(json!("modified")));
        std::fs::write(&path, "staré\n").unwrap();
        assert_eq!(
            state(&snap(Some(old.clone()))),
            None,
            "vrácený soubor není změna"
        );
        std::fs::remove_file(&path).unwrap();
        assert_eq!(state(&snap(Some(old))), Some(json!("deleted")));
        let bin = blobs.put(&[0xff, 0xfe, 0x00]).unwrap();
        assert!(change(&blobs, &snap(Some(bin)), "a.txt".into()).unwrap()["note"].is_string());
        let _ = std::fs::remove_dir_all(dir);
    }
}
