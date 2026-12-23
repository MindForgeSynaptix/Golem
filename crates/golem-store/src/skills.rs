//! Použití dovedností podle eventů (docs/08 kap. 1, metriky).

use std::collections::BTreeMap;

use golem_bus::StoreError;

use crate::SqliteStore;

/// Kolikrát a kdy naposledy se dovednost načetla.
pub type SkillUses = BTreeMap<String, (u64, String)>;

impl SqliteStore {
    /// Načtení nástrojem `skill` i zmínkou `@jméno` ve zprávě.
    pub async fn skill_uses(&self) -> Result<SkillUses, StoreError> {
        let mut out = SkillUses::new();
        let mut add = |name: &str, ts: String| {
            let u = out
                .entry(name.trim_start_matches('@').to_string())
                .or_default();
            u.0 += 1;
            u.1 = std::mem::take(&mut u.1).max(ts);
        };
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT kind, payload, ts FROM events WHERE \
             (kind = 'tool.call.requested' AND json_extract(payload, '$.tool') = 'skill') \
             OR (kind = 'message.user' AND payload LIKE '%<skill name=%')",
        )
        .fetch_all(self.pool())
        .await
        .map_err(|e| StoreError::Backend(e.to_string()))?;
        for (kind, payload, ts) in rows {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&payload) else {
                continue;
            };
            if kind == "message.user" {
                for part in v["text"]
                    .as_str()
                    .unwrap_or("")
                    .split("<skill name=\"")
                    .skip(1)
                {
                    if let Some((name, _)) = part.split_once('"') {
                        add(name, ts.clone());
                    }
                }
            } else if let Some(name) = v["args"]["name"].as_str() {
                add(name, ts);
            }
        }
        Ok(out)
    }
}
