//! Mezery ve znalostech (docs/06 kap. 8): co agent hledal v dokumentech marně, na co opakovaně
//! chodil na web a které dovednosti chyběly. Podklad pro to, co se má naučit příště.

use golem_bus::StoreError;
use serde::Serialize;
use serde_json::Value;

use crate::SqliteStore;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Gap {
    /// Dotaz nebo jméno, jak ho agent napsal.
    pub topic: String,
    /// `kb` nic nenašla, `web` opakované hledání, `skill` neexistuje.
    pub kind: &'static str,
    pub count: usize,
    pub last: String,
}

fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || "-_.".contains(c)))
        .filter(|w| w.chars().count() > 3)
        .map(String::from)
        .collect()
}

/// Dva dotazy na totéž: aspoň polovina slov kratšího je i v delším.
fn same_topic(a: &str, b: &str) -> bool {
    let (a, b) = (words(a), words(b));
    let common = a.iter().filter(|w| b.contains(w)).count();
    common > 0 && common * 2 >= a.len().min(b.len())
}

/// `rows`: (druh eventu, payload, čas, relace) v pořadí, jak nastaly.
pub fn find_gaps(rows: &[(String, Value, String, String)]) -> Vec<Gap> {
    let mut asked: std::collections::HashMap<&str, (&str, String)> = Default::default();
    let mut hits: Vec<(&'static str, String, &str, &str)> = vec![];
    for (kind, p, ts, session) in rows {
        let id = p["id"].as_str().unwrap_or("");
        let tool = p["tool"].as_str().unwrap_or("");
        if kind == "tool.call.requested" {
            let a = &p["args"];
            let op = a["op"]
                .as_str()
                .or(a["action"].as_str())
                .unwrap_or("search");
            let topic = match tool {
                "kb" | "web" if op == "search" => a["query"].as_str(),
                "skill" => a["name"].as_str(),
                _ => None,
            };
            if let Some(t) = topic.map(str::trim).filter(|t| t.chars().count() > 2) {
                if tool == "web" {
                    hits.push(("web", t.to_string(), ts, session));
                } else {
                    asked.insert(id, (tool, t.to_string()));
                }
            }
        } else if let Some((tool, topic)) = asked.remove(id) {
            let nothing = kind == "tool.call.failed"
                || p["ok"] == Value::Bool(false)
                || p["preview"].as_str().unwrap_or("").contains("nic nenašel");
            if nothing {
                hits.push((
                    if tool == "skill" { "skill" } else { "kb" },
                    topic,
                    ts,
                    session,
                ));
            }
        }
    }
    let mut out: Vec<(Gap, std::collections::BTreeSet<&str>)> = vec![];
    for (kind, topic, ts, session) in hits {
        match out
            .iter_mut()
            .find(|(g, _)| g.kind == kind && same_topic(&g.topic, &topic))
        {
            Some((g, sessions)) => {
                g.count += 1;
                g.last = ts.to_string();
                sessions.insert(session);
            }
            None => out.push((
                Gap {
                    topic,
                    kind,
                    count: 1,
                    last: ts.to_string(),
                },
                [session].into(),
            )),
        }
    }
    // jedno hledání na webu mezera není; vracet se k tématu v dalších relacích ano
    let mut out: Vec<Gap> = out
        .into_iter()
        .filter(|(g, s)| g.kind != "web" || s.len() >= 2 || g.count >= 4)
        .map(|(g, _)| g)
        .collect();
    out.sort_by(|a, b| b.count.cmp(&a.count).then(b.last.cmp(&a.last)));
    out
}

impl SqliteStore {
    /// Mezery za posledních `days` dní, nejčastější první.
    pub async fn knowledge_gaps(&self, days: i64) -> Result<Vec<Gap>, StoreError> {
        let since = (chrono::Utc::now() - chrono::Duration::days(days)).to_rfc3339();
        let rows: Vec<(String, String, String, Option<String>)> = sqlx::query_as(
            "SELECT kind, payload, ts, session_id FROM events WHERE kind IN ('tool.call.requested', 'tool.call.finished', 'tool.call.failed') \
             AND json_extract(payload, '$.tool') IN ('kb', 'web', 'skill') AND ts >= ? ORDER BY seq",
        )
        .bind(since)
        .fetch_all(self.pool())
        .await
        .map_err(|e| StoreError::Backend(e.to_string()))?;
        let rows: Vec<_> = rows
            .into_iter()
            .filter_map(|(k, p, t, s)| {
                Some((k, serde_json::from_str(&p).ok()?, t, s.unwrap_or_default()))
            })
            .collect();
        Ok(find_gaps(&rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn repeated_misses_become_gaps() {
        let mut rows = vec![];
        let mut n = 0;
        let mut call = |tool: &str, args: Value, preview: &str, session: &str| {
            n += 1;
            let ts = format!("2026-12-23T00:00:{n:02}Z");
            rows.push((
                "tool.call.requested".to_string(),
                json!({"id": n.to_string(), "tool": tool, "args": args}),
                ts.clone(),
                session.to_string(),
            ));
            rows.push(("tool.call.finished".to_string(), json!({"id": n.to_string(), "tool": tool, "ok": tool != "skill", "preview": preview}), ts, session.to_string()));
        };
        call(
            "kb",
            json!({"op": "search", "query": "nastavení tiskárny Brother"}),
            "V dokumentech jsem k dotazu nic nenašel.",
            "a",
        );
        call(
            "kb",
            json!({"op": "search", "query": "tiskárny Brother wifi"}),
            "V dokumentech jsem k dotazu nic nenašel.",
            "b",
        );
        call(
            "kb",
            json!({"op": "search", "query": "smlouva s dodavatelem"}),
            "[k:1] nalezeno",
            "a",
        );
        call(
            "web",
            json!({"action": "search", "query": "tauri permissions example"}),
            "ok",
            "a",
        );
        call(
            "web",
            json!({"action": "search", "query": "počasí Brno zítra"}),
            "ok",
            "a",
        );
        call(
            "web",
            json!({"action": "search", "query": "tauri permissions window"}),
            "ok",
            "b",
        );
        call(
            "web",
            json!({"action": "fetch", "url": "https://x.cz"}),
            "ok",
            "b",
        );
        call("skill", json!({"name": "ableton"}), "skill neexistuje", "a");
        let g = find_gaps(&rows);
        let short: Vec<(&str, usize)> = g.iter().map(|g| (g.kind, g.count)).collect();
        assert_eq!(short.len(), 3, "{g:?}");
        assert!(
            short.contains(&("kb", 2))
                && short.contains(&("web", 2))
                && short.contains(&("skill", 1))
        );
    }
}
