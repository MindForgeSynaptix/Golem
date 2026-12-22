//! Export a import NCM jako JSONL (`schemas/memory.schema.json`: jeden objekt na řádek s polem
//! `record` = `node` | `episode` | `edge`). Vektory se neexportují (závisí na modelu) – po importu je doplní
//! re-embedding (`reembed_missing`, konsolidace). Import zachová id: opakovaný import téhož
//! souboru nic nezdvojí.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::Row;

use crate::MemoryKind;
use crate::anyhow_like::Result;
use crate::records::{Origin, RecordMeta};
use crate::store::SqliteMemory;

const VALENCES: [&str; 4] = ["success", "failure", "failure_fixed", "neutral"];
const EDGE_KINDS: [&str; 11] = [
    "temporal_next",
    "causal",
    "semantic",
    "coactivation",
    "derived_from",
    "contradicts",
    "supersedes",
    "part_of",
    "about",
    "solved_by",
    "caused_error",
];

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct ImportReport {
    pub nodes: usize,
    pub edges: usize,
    /// Původní epizody ke vzpomínkám.
    pub episodes: usize,
    /// Už existovaly (stejné id) – beze změny.
    pub existing: usize,
    /// Neplatné řádky (číslo řádku od 1 + důvod).
    pub invalid: Vec<(usize, String)>,
}

#[derive(Debug, Deserialize)]
struct NodeRecord {
    id: String,
    kind: String,
    scope: String,
    content: String,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    entities: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default = "half")]
    importance: f64,
    #[serde(default = "conf")]
    confidence: f64,
    #[serde(default = "one")]
    strength: f64,
    #[serde(default)]
    valence: Option<String>,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    status: Option<String>,
    created_at: String,
    #[serde(default)]
    valid_from: Option<String>,
    #[serde(default)]
    valid_to: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    provenance: Value,
}

fn half() -> f64 {
    0.5
}
fn conf() -> f64 {
    0.8
}
fn one() -> f64 {
    1.0
}

#[derive(Debug, Deserialize)]
struct EpisodeRecord {
    id: String,
    text: String,
    created_at: String,
    #[serde(default)]
    session_id: Option<String>,
    /// Vzpomínky, které z epizody vycházejí.
    #[serde(default)]
    nodes: Vec<String>,
    /// Jen u záznamu bez vzpomínky: kam patří, původ odpovědi (`tools` | `claim`) a podklad.
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    origin: Option<String>,
    #[serde(default)]
    source: Option<String>,
}

#[derive(Debug, Deserialize)]
struct EdgeRecord {
    src: String,
    dst: String,
    kind: String,
    weight: f64,
    #[serde(default)]
    created_at: Option<String>,
}

fn valid_scope(s: &str) -> bool {
    matches!(s, "global" | "user")
        || ["project:", "persona:", "agent:"]
            .iter()
            .any(|p| s.strip_prefix(p).is_some_and(|r| !r.is_empty()))
}

fn ts_ok(s: &str) -> bool {
    chrono::DateTime::parse_from_rfc3339(s).is_ok()
}

impl SqliteMemory {
    /// Export: uzly (`all` = i nahrazené a archivované) a hrany mezi exportovanými uzly,
    /// volitelně jen jeden scope. Vrací řádky JSONL.
    pub async fn export_jsonl(&self, scope: Option<&str>, all: bool) -> Result<Vec<String>> {
        let rows = sqlx::query(
            "SELECT id, kind, scope, content, summary, tags, importance, confidence, strength,
                    valence, pinned, status, created_at, valid_from, valid_to, session_id, provenance
             FROM memory_nodes WHERE (? IS NULL OR scope = ?) AND (? OR status = 'active')
             ORDER BY rid",
        )
        .bind(scope)
        .bind(scope)
        .bind(all)
        .fetch_all(&self.pool)
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        let mut ids: Vec<String> = Vec::with_capacity(rows.len());
        for r in &rows {
            let id: String = r.get("id");
            let entities: Vec<String> = sqlx::query_scalar(
                "SELECT entity FROM memory_entities WHERE node_id = ? ORDER BY entity",
            )
            .bind(&id)
            .fetch_all(&self.pool)
            .await?;
            let tags: Value =
                serde_json::from_str(&r.get::<String, _>("tags")).unwrap_or(json!([]));
            let provenance: Value =
                serde_json::from_str(&r.get::<String, _>("provenance")).unwrap_or(json!({}));
            let mut node = json!({
                "record": "node",
                "id": id,
                "kind": r.get::<String, _>("kind"),
                "scope": r.get::<String, _>("scope"),
                "content": r.get::<String, _>("content"),
                "entities": entities,
                "tags": tags,
                "importance": r.get::<f64, _>("importance"),
                "confidence": r.get::<f64, _>("confidence"),
                "strength": r.get::<f64, _>("strength"),
                "valence": r.get::<String, _>("valence"),
                "pinned": r.get::<i64, _>("pinned") != 0,
                "status": r.get::<String, _>("status"),
                "created_at": r.get::<String, _>("created_at"),
                "valid_from": r.get::<Option<String>, _>("valid_from"),
                "valid_to": r.get::<Option<String>, _>("valid_to"),
                "provenance": provenance,
            });
            if let Some(s) = r.get::<Option<String>, _>("summary") {
                node["summary"] = json!(s);
            }
            if let Some(s) = r.get::<Option<String>, _>("session_id") {
                node["session_id"] = json!(s);
            }
            out.push(node.to_string());
            ids.push(id);
        }
        let episodes = sqlx::query(
            "SELECT e.id, e.session_id, e.text, e.created_at, json_group_array(s.node_id)
             FROM memory_episodes e JOIN memory_sources s ON s.episode_id = e.id
             WHERE s.node_id IN (SELECT value FROM json_each(?))
             GROUP BY e.rid ORDER BY e.rid",
        )
        .bind(serde_json::to_string(&ids)?)
        .fetch_all(&self.pool)
        .await?;
        for e in episodes {
            let mut o = json!({
                "record": "episode",
                "id": e.get::<String, _>(0),
                "text": e.get::<String, _>(2),
                "created_at": e.get::<String, _>(3),
                "nodes": serde_json::from_str::<Value>(&e.get::<String, _>(4)).unwrap_or(json!([])),
            });
            if let Some(s) = e.get::<Option<String>, _>(1) {
                o["session_id"] = json!(s);
            }
            out.push(o.to_string());
        }
        let records = sqlx::query(
            "SELECT id, session_id, text, created_at, scope, origin, source FROM memory_episodes
             WHERE origin IS NOT NULL AND (?1 IS NULL OR scope = ?1) ORDER BY rid",
        )
        .bind(scope)
        .fetch_all(&self.pool)
        .await?;
        for r in records {
            let mut o = json!({
                "record": "episode",
                "id": r.get::<String, _>(0),
                "text": r.get::<String, _>(2),
                "created_at": r.get::<String, _>(3),
                "nodes": [],
                "scope": r.get::<Option<String>, _>(4),
                "origin": r.get::<String, _>(5),
            });
            for (key, col) in [("session_id", 1), ("source", 6)] {
                if let Some(v) = r.get::<Option<String>, _>(col) {
                    o[key] = json!(v);
                }
            }
            out.push(o.to_string());
        }
        let edges = sqlx::query(
            "SELECT src, dst, kind, weight, created_at FROM memory_edges
             WHERE src IN (SELECT value FROM json_each(?)) AND dst IN (SELECT value FROM json_each(?))
             ORDER BY created_at, src, dst",
        )
        .bind(serde_json::to_string(&ids)?)
        .bind(serde_json::to_string(&ids)?)
        .fetch_all(&self.pool)
        .await?;
        for e in edges {
            out.push(
                json!({
                    "record": "edge",
                    "src": e.get::<String, _>(0),
                    "dst": e.get::<String, _>(1),
                    "kind": e.get::<String, _>(2),
                    "weight": e.get::<f64, _>(3),
                    "created_at": e.get::<String, _>(4),
                })
                .to_string(),
            );
        }
        Ok(out)
    }

    /// Import JSONL. Obsah projde redakcí tajemství; existující id se přeskočí; hrany jen mezi
    /// existujícími uzly. Vektory doplní `reembed_missing`.
    pub async fn import_jsonl(&self, text: &str) -> Result<ImportReport> {
        let mut rep = ImportReport::default();
        let mut edges: Vec<(usize, EdgeRecord)> = vec![];
        let mut episodes: Vec<(usize, EpisodeRecord)> = vec![];
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        for (i, line) in text.lines().enumerate() {
            let n = i + 1;
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let v: Value = match serde_json::from_str(line) {
                Ok(v) => v,
                Err(e) => {
                    rep.invalid.push((n, format!("JSON: {e}")));
                    continue;
                }
            };
            match v["record"].as_str() {
                Some("node") => {
                    let r: NodeRecord = match serde_json::from_value(v) {
                        Ok(r) => r,
                        Err(e) => {
                            rep.invalid.push((n, e.to_string()));
                            continue;
                        }
                    };
                    let status = r.status.as_deref().unwrap_or("active");
                    let valence = r.valence.as_deref().unwrap_or("neutral");
                    let problem = if MemoryKind::parse(&r.kind).is_none() {
                        Some(format!("neznámý kind {}", r.kind))
                    } else if !valid_scope(&r.scope) {
                        Some(format!("neplatný scope {}", r.scope))
                    } else if !matches!(status, "active" | "superseded" | "archived") {
                        Some(format!("neplatný status {status}"))
                    } else if !VALENCES.contains(&valence) {
                        Some(format!("neplatná valence {valence}"))
                    } else if r.id.trim().is_empty() || r.content.trim().is_empty() {
                        Some("prázdné id nebo content".into())
                    } else if !ts_ok(&r.created_at) {
                        Some(format!("neplatný created_at {}", r.created_at))
                    } else {
                        None
                    };
                    if let Some(p) = problem {
                        rep.invalid.push((n, p));
                        continue;
                    }
                    let mut prov = if r.provenance.is_object() {
                        r.provenance.clone()
                    } else {
                        json!({})
                    };
                    prov["imported_at"] = json!(now);
                    let content = golem_types::redact::redact(r.content.trim());
                    let summary = r.summary.map(|s| golem_types::redact::redact(s.trim()));
                    let res = sqlx::query(
                        "INSERT OR IGNORE INTO memory_nodes (id, kind, scope, content, summary, tags,
                             importance, confidence, strength, valence, pinned, status, created_at,
                             updated_at, valid_from, valid_to, session_id, provenance)
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    )
                    .bind(r.id.trim())
                    .bind(&r.kind)
                    .bind(&r.scope)
                    .bind(&content)
                    .bind(&summary)
                    .bind(serde_json::to_string(&r.tags)?)
                    .bind(r.importance.clamp(0.0, 1.0))
                    .bind(r.confidence.clamp(0.0, 1.0))
                    .bind(r.strength.max(0.0))
                    .bind(valence)
                    .bind(r.pinned as i64)
                    .bind(status)
                    .bind(&r.created_at)
                    .bind(&now)
                    .bind(r.valid_from.as_deref().filter(|t| ts_ok(t)))
                    .bind(r.valid_to.as_deref().filter(|t| ts_ok(t)))
                    .bind(&r.session_id)
                    .bind(prov.to_string())
                    .execute(&self.pool)
                    .await?;
                    if res.rows_affected() == 0 {
                        rep.existing += 1;
                        continue;
                    }
                    rep.nodes += 1;
                    for e in r
                        .entities
                        .iter()
                        .map(|e| crate::store::normalize_entity(e))
                        .filter(|e| !e.is_empty())
                    {
                        sqlx::query(
                            "INSERT OR IGNORE INTO memory_entities (node_id, entity) VALUES (?, ?)",
                        )
                        .bind(r.id.trim())
                        .bind(e)
                        .execute(&self.pool)
                        .await?;
                    }
                    // přístup z doby vzniku: importovaná vzpomínka nezačíná jako „čerstvá“
                    sqlx::query(
                        "INSERT INTO memory_access (node_id, at, kind) VALUES (?, ?, 'written')",
                    )
                    .bind(r.id.trim())
                    .bind(&r.created_at)
                    .execute(&self.pool)
                    .await?;
                }
                Some("episode") => match serde_json::from_value::<EpisodeRecord>(v) {
                    Ok(e) => episodes.push((n, e)),
                    Err(e) => rep.invalid.push((n, e.to_string())),
                },
                Some("edge") => match serde_json::from_value::<EdgeRecord>(v) {
                    Ok(e) => edges.push((n, e)),
                    Err(e) => rep.invalid.push((n, e.to_string())),
                },
                other => rep
                    .invalid
                    .push((n, format!("neznámý record {}", other.unwrap_or("–")))),
            }
        }
        for (n, e) in episodes {
            let text = golem_types::redact::redact(e.text.trim());
            if e.id.trim().is_empty() || text.is_empty() || !ts_ok(&e.created_at) {
                rep.invalid.push((
                    n,
                    "epizoda: prázdné id/text nebo neplatný created_at".into(),
                ));
                continue;
            }
            let record = match (&e.origin, &e.scope) {
                (None, _) => None,
                (Some(o), Some(s)) if valid_scope(s) && Origin::parse(o).is_some() => {
                    Origin::parse(o).map(|origin| RecordMeta {
                        scope: s.clone(),
                        origin,
                        source: e.source.as_deref().map(golem_types::redact::redact),
                    })
                }
                _ => {
                    rep.invalid
                        .push((n, "záznam: neplatný origin nebo scope".into()));
                    continue;
                }
            };
            let id = e.id.trim();
            if self
                .insert_episode(
                    id,
                    e.session_id.as_deref(),
                    &text,
                    &e.created_at,
                    record.as_ref(),
                )
                .await?
            {
                rep.episodes += 1;
            } else {
                rep.existing += 1;
            }
            for node in &e.nodes {
                sqlx::query(
                    "INSERT OR IGNORE INTO memory_sources (node_id, episode_id)
                     SELECT ?, ? WHERE EXISTS (SELECT 1 FROM memory_nodes WHERE id = ?)",
                )
                .bind(node)
                .bind(id)
                .bind(node)
                .execute(&self.pool)
                .await?;
            }
        }
        for (n, e) in edges {
            if !EDGE_KINDS.contains(&e.kind.as_str()) {
                rep.invalid
                    .push((n, format!("neznámý druh hrany {}", e.kind)));
                continue;
            }
            let res = sqlx::query(
                "INSERT OR IGNORE INTO memory_edges (src, dst, kind, weight, created_at)
                 SELECT ?, ?, ?, ?, ? WHERE EXISTS (SELECT 1 FROM memory_nodes WHERE id = ?)
                   AND EXISTS (SELECT 1 FROM memory_nodes WHERE id = ?)",
            )
            .bind(&e.src)
            .bind(&e.dst)
            .bind(&e.kind)
            .bind(e.weight.clamp(0.0, 1.0))
            .bind(e.created_at.as_deref().filter(|t| ts_ok(t)).unwrap_or(&now))
            .bind(&e.src)
            .bind(&e.dst)
            .execute(&self.pool)
            .await?;
            if res.rows_affected() > 0 {
                rep.edges += 1;
            } else {
                rep.existing += 1;
            }
        }
        Ok(rep)
    }

    /// Souhrn pro `golem memory stats` a UI: počty podle stavu, druhu a scope.
    pub async fn stats(&self) -> Result<Value> {
        let by = |col: &'static str| async move {
            let sql = match col {
                "status" => "SELECT status, COUNT(*) FROM memory_nodes GROUP BY 1 ORDER BY 2 DESC",
                "kind" => {
                    "SELECT kind, COUNT(*) FROM memory_nodes WHERE status = 'active' GROUP BY 1 ORDER BY 2 DESC"
                }
                _ => {
                    "SELECT scope, COUNT(*) FROM memory_nodes WHERE status = 'active' GROUP BY 1 ORDER BY 2 DESC"
                }
            };
            let rows = sqlx::query(sql).fetch_all(&self.pool).await?;
            let mut m = serde_json::Map::new();
            for r in rows {
                m.insert(r.get::<String, _>(0), json!(r.get::<i64, _>(1)));
            }
            Ok::<_, crate::anyhow_like::Error>(Value::Object(m))
        };
        let edges: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memory_edges")
            .fetch_one(&self.pool)
            .await?;
        let pinned: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM memory_nodes WHERE pinned = 1 AND status = 'active'",
        )
        .fetch_one(&self.pool)
        .await?;
        let records: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM memory_episodes WHERE origin IS NOT NULL")
                .fetch_one(&self.pool)
                .await?;
        Ok(json!({
            "records": records,
            "status": by("status").await?,
            "kind": by("kind").await?,
            "scope": by("scope").await?,
            "edges": edges,
            "pinned": pinned,
            "indexed": self.indexed(),
            "missing_vectors": self.missing_vectors().await?,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_validate() {
        for ok in [
            "global",
            "user",
            "project:c:/x",
            "persona:bot",
            "agent:coder",
        ] {
            assert!(valid_scope(ok), "{ok}");
        }
        for bad in ["", "project:", "team:x", "Global"] {
            assert!(!valid_scope(bad), "{bad}");
        }
    }
}
