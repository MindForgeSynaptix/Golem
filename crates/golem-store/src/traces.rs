//! Záznamy práce agenta z eventů, zkrácené pro učení dovedností (docs/08 kap. 3).

use golem_bus::StoreError;
use serde_json::Value;

use crate::SqliteStore;

/// Jedna relace: zadání, kroky a závěr.
#[derive(Debug, Clone)]
pub struct SessionTrace {
    pub session_id: String,
    pub family: String,
    pub ok: bool,
    pub text: String,
}

/// Nejdelší zkrácený záznam ve znacích.
const MAX_CHARS: usize = 6000;

fn clip(s: &str, n: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= n {
        s
    } else {
        s.chars().take(n).collect::<String>() + "…"
    }
}

/// Zadání bez toho, co k němu přidal harness.
fn plain_task(text: &str) -> String {
    let mut t = text.to_string();
    for tag in ["prostředí", "vzpomínky", "skill"] {
        while let (Some(a), Some(b)) = (t.find(&format!("<{tag}")), t.find(&format!("</{tag}>"))) {
            if b < a {
                break;
            }
            t.replace_range(a..b + tag.len() + 3, "");
        }
    }
    t.trim().to_string()
}

/// Složí eventy relace do krátkého čtivého záznamu.
pub fn condense(events: &[(String, Value)]) -> String {
    let mut out = vec![];
    for (kind, p) in events {
        let s = |k: &str| p[k].as_str().unwrap_or("");
        match kind.as_str() {
            "message.user" => out.push(format!("ZADÁNÍ: {}", clip(&plain_task(s("text")), 1200))),
            "tool.call.requested" => out.push(format!(
                "KROK {}: {}",
                s("tool"),
                clip(&p["args"].to_string(), 260)
            )),
            "tool.call.finished" if p["ok"] == Value::Bool(false) => {
                out.push(format!("  chyba: {}", clip(s("preview"), 300)))
            }
            "tool.call.finished" => out.push(format!("  ok: {}", clip(s("preview"), 110))),
            "tool.call.failed" => out.push(format!("  chyba: {}", clip(s("error"), 300))),
            "tool.call.denied" => out.push("  zamítnuto".into()),
            "agent.stuck" | "agent.loop.warning" => {
                out.push("  (agent se zasekl a opakoval totéž)".into())
            }
            "message.assistant.done" if !s("text").trim().is_empty() => {
                out.push(format!("ODPOVĚĎ: {}", clip(s("text"), 500)))
            }
            _ => {}
        }
    }
    // dlouhý záznam: začátek a konec jsou důležitější než prostředek
    let total: usize = out.iter().map(|l| l.chars().count() + 1).sum();
    if total > MAX_CHARS {
        let (mut head, mut tail, mut i, mut j, mut used) = (vec![], vec![], 0, out.len(), 0);
        while i < j {
            let from_head = head.len() <= tail.len();
            let line = if from_head { &out[i] } else { &out[j - 1] };
            used += line.chars().count() + 1;
            if used > MAX_CHARS {
                break;
            }
            if from_head {
                head.push(line.clone());
                i += 1;
            } else {
                tail.push(line.clone());
                j -= 1;
            }
        }
        head.push(format!("… ({} řádků vynecháno)", j - i));
        head.extend(tail.into_iter().rev());
        out = head;
    }
    out.join("\n")
}

fn backend(e: impl std::fmt::Display) -> StoreError {
    StoreError::Backend(e.to_string())
}

impl SqliteStore {
    async fn trace_of(&self, session: &str) -> Result<String, StoreError> {
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT kind, payload FROM events WHERE session_id = ? ORDER BY seq")
                .bind(session)
                .fetch_all(self.pool())
                .await
                .map_err(backend)?;
        Ok(condense(
            &rows
                .into_iter()
                .filter_map(|(k, p)| Some((k, serde_json::from_str(&p).ok()?)))
                .collect::<Vec<_>>(),
        ))
    }

    /// Běhy golem-benche: neúspěšné všechny (nejnovější první), úspěšné nejvýš dva od úlohy.
    /// `only`/`exclude` jsou části názvu úlohy.
    pub async fn eval_traces(
        &self,
        only: &[String],
        exclude: &[String],
        limit: usize,
    ) -> Result<Vec<SessionTrace>, StoreError> {
        let rows: Vec<(String, String, String, String)> = sqlx::query_as(
            "SELECT r.task_id, r.status, r.session_id, COALESCE(r.detail, '') FROM eval_results r JOIN eval_runs u USING (run_id) \
             WHERE r.status IN ('pass', 'fail') AND r.session_id IS NOT NULL ORDER BY u.started_at DESC, r.attempt",
        )
        .fetch_all(self.pool())
        .await
        .map_err(backend)?;
        let mut out: Vec<SessionTrace> = vec![];
        for (task, status, session, detail) in rows {
            let hit = |l: &[String]| l.iter().any(|x| task.contains(x.as_str()));
            if (!only.is_empty() && !hit(only)) || hit(exclude) {
                continue;
            }
            let ok = status == "pass";
            let same = out
                .iter()
                .filter(|t| t.family == task && t.ok == ok)
                .count();
            if same >= if ok { 2 } else { 4 } || out.len() >= limit {
                continue;
            }
            let mut text = self.trace_of(&session).await?;
            if text.is_empty() {
                continue;
            }
            text.push_str(if ok {
                "\nVÝSLEDEK: splněno"
            } else {
                "\nVÝSLEDEK: NESPLNĚNO"
            });
            if !ok {
                let d: Value = serde_json::from_str(&detail).unwrap_or_default();
                let why = if d["verifier"].is_null() {
                    d.to_string()
                } else {
                    d["verifier"].to_string()
                };
                text.push_str(&format!("\nkontrola: {}", clip(&why, 700)));
            }
            out.push(SessionTrace {
                session_id: session,
                family: task,
                ok,
                text,
            });
        }
        Ok(out)
    }

    /// Neúspěšné pokusy jedné varianty, nejvýš dva od úlohy.
    pub async fn variant_failures(
        &self,
        variant: &str,
        limit: usize,
    ) -> Result<Vec<SessionTrace>, StoreError> {
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT r.task_id, r.session_id, COALESCE(r.detail, '') FROM eval_results r JOIN eval_runs u USING (run_id) \
             WHERE r.status = 'fail' AND u.variant_id = ? AND r.session_id IS NOT NULL ORDER BY r.attempt, u.started_at DESC",
        )
        .bind(variant)
        .fetch_all(self.pool())
        .await
        .map_err(backend)?;
        let mut out: Vec<SessionTrace> = vec![];
        // po jednom od každé úlohy, teprve pak druhé: příčina má být společná víc úlohám
        for same in 0..2 {
            for (task, session, detail) in &rows {
                if out.len() >= limit
                    || out.iter().any(|t| t.session_id == *session)
                    || out.iter().filter(|t| t.family == *task).count() != same
                {
                    continue;
                }
                let mut text = self.trace_of(session).await?;
                let d: Value = serde_json::from_str(detail).unwrap_or_default();
                let why = if d["verifier"].is_null() {
                    d.to_string()
                } else {
                    d["verifier"].to_string()
                };
                text.push_str(&format!("\nkontrola: {}", clip(&why, 700)));
                out.push(SessionTrace {
                    session_id: session.clone(),
                    family: task.clone(),
                    ok: false,
                    text,
                });
            }
        }
        Ok(out)
    }

    /// Skutečné relace: neúspěch = zaseknutí, předčasný konec nebo aspoň tři chyby nástrojů.
    /// `project` je část cesty projektu.
    pub async fn session_traces(
        &self,
        project: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SessionTrace>, StoreError> {
        let rows: Vec<(String, String)> = sqlx::query_as("SELECT session_id, payload FROM events WHERE kind = 'agent.finished' AND session_id IS NOT NULL ORDER BY seq DESC LIMIT 2000").fetch_all(self.pool()).await.map_err(backend)?;
        let mut out: Vec<SessionTrace> = vec![];
        for (session, payload) in rows {
            if out.len() >= limit {
                break;
            }
            let p: Value = serde_json::from_str(&payload).unwrap_or_default();
            // relace bez práce s nástroji nic neučí
            if out.iter().any(|t| t.session_id == session)
                || p["tool_calls"].as_u64().unwrap_or(0) < 2
            {
                continue;
            }
            let ok = p["stop"] == "Completed" && p["tool_errors"].as_u64().unwrap_or(0) < 3;
            let place: Option<String> =
                sqlx::query_scalar("SELECT project FROM sessions WHERE id = ?")
                    .bind(&session)
                    .fetch_optional(self.pool())
                    .await
                    .map_err(backend)?;
            let place = place.unwrap_or_default();
            if project.is_some_and(|x| !place.to_lowercase().contains(&x.to_lowercase())) {
                continue;
            }
            let text = self.trace_of(&session).await?;
            out.push(SessionTrace {
                session_id: session,
                family: place,
                ok,
                text: text
                    + if ok {
                        "\nVÝSLEDEK: dokončeno"
                    } else {
                        "\nVÝSLEDEK: neúspěch nebo hodně chyb"
                    },
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn condensed_trace_keeps_errors_and_both_ends() {
        let ev = |k: &str, p: Value| (k.to_string(), p);
        let mut e = vec![ev(
            "message.user",
            json!({"text": "<prostředí>\ntajná cesta\n</prostředí>\n\nOprav test"}),
        )];
        for i in 0..200 {
            e.push(ev(
                "tool.call.requested",
                json!({"tool": "shell", "args": {"command": format!("příkaz {i}")}}),
            ));
            e.push(ev("tool.call.failed", json!({"error": "nejde to"})));
        }
        e.push(ev("message.assistant.done", json!({"text": "Hotovo."})));
        let t = condense(&e);
        assert!(
            t.starts_with("ZADÁNÍ: Oprav test") && !t.contains("tajná"),
            "{}",
            &t[..80]
        );
        assert!(
            t.ends_with("ODPOVĚĎ: Hotovo.")
                && t.contains("chyba: nejde to")
                && t.contains("vynecháno")
        );
        assert!(t.chars().count() <= MAX_CHARS + 60);
    }
}
