//! Prohlížení a ruční správa paměti pro UI (docs/12 – panel Paměť, docs/06 kap. 9): výpis
//! s filtry a stránkováním, detail s hranami a přístupy, časová osa, metriky využití, obnovení
//! z archivu a oprava obsahu (nová verze nahradí starou, nic se nemaže).

use chrono::{DateTime, Duration, Local, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Row;

use crate::anyhow_like::Result;
use crate::index::from_blob;
use crate::recall::short_id;
use crate::store::{NewMemory, SqliteMemory, parse_ts};
use crate::{MemoryKind, Valence};

/// Filtr výpisu. `status`: active (výchozí) | archived | superseded | all.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct BrowseFilter {
    pub scope: Option<String>,
    pub kind: Option<String>,
    pub status: Option<String>,
    pub pinned: Option<bool>,
    /// Fulltext: všechna slova (bez ohledu na diakritiku, slova jako prefix).
    pub text: Option<String>,
    /// Stránkování: vrátit starší než tento `rid` (z `next` předchozí stránky).
    pub before: Option<i64>,
    pub limit: Option<usize>,
}

/// Dotaz FTS5 pro filtr: každé slovo musí být (prefix), bez speciálních znaků FTS.
pub fn filter_query(text: &str) -> Option<String> {
    let terms: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| w.chars().count() >= 2)
        .map(|w| format!("\"{}\"*", w.to_lowercase()))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" AND "))
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>().trim_end())
    }
}

fn valence(s: &str) -> Valence {
    match s {
        "success" => Valence::Success,
        "failure" => Valence::Failure,
        "failure_fixed" => Valence::FailureFixed,
        _ => Valence::Neutral,
    }
}

/// Sloupce výpisu (pořadí odpovídá `item_json`).
macro_rules! item_cols {
    () => {
        "n.rid, n.id, n.kind, n.scope, n.content, n.importance, n.confidence, n.strength, n.valence,
         n.pinned, n.status, n.created_at, n.tags,
         (SELECT COUNT(*) FROM memory_access a WHERE a.node_id = n.id AND a.kind IN ('used', 'reinforced')),
         (SELECT MAX(at) FROM memory_access a WHERE a.node_id = n.id AND a.kind != 'written')"
    };
}

fn item_json(r: &sqlx::sqlite::SqliteRow) -> Value {
    let id: String = r.get(1);
    json!({
        "rid": r.get::<i64, _>(0),
        "short": short_id(&id),
        "id": id,
        "kind": r.get::<String, _>(2),
        "scope": r.get::<String, _>(3),
        "content": r.get::<String, _>(4),
        "importance": r.get::<f64, _>(5),
        "confidence": r.get::<f64, _>(6),
        "strength": r.get::<f64, _>(7),
        "valence": r.get::<String, _>(8),
        "pinned": r.get::<i64, _>(9) != 0,
        "status": r.get::<String, _>(10),
        "created_at": r.get::<String, _>(11),
        "tags": serde_json::from_str::<Value>(&r.get::<String, _>(12)).unwrap_or(json!([])),
        "uses": r.get::<i64, _>(13),
        "last_access": r.get::<Option<String>, _>(14),
    })
}

impl SqliteMemory {
    /// Výpis pro UI (nejnovější první): `{items, next}`; `next` = `before` další stránky.
    pub async fn browse(&self, f: &BrowseFilter) -> Result<Value> {
        let limit = f.limit.unwrap_or(50).clamp(1, 200) as i64;
        let status = match f.status.as_deref() {
            None | Some("") => Some("active"),
            Some("all") => None,
            Some(s) => Some(s),
        };
        let pinned = f.pinned.map(|p| p as i64);
        let text = f.text.as_deref().and_then(filter_query);
        let rows = match &text {
            Some(q) => sqlx::query(concat!(
                "SELECT ",
                item_cols!(),
                " FROM memory_nodes n
                     WHERE n.rid IN (SELECT rowid FROM memory_fts WHERE memory_fts MATCH ?)
                       AND (? IS NULL OR n.status = ?) AND (? IS NULL OR n.scope = ?)
                       AND (? IS NULL OR n.kind = ?) AND (? IS NULL OR n.pinned = ?)
                       AND (? IS NULL OR n.rid < ?)
                     ORDER BY n.rid DESC LIMIT ?"
            ))
            .bind(q),
            None => sqlx::query(concat!(
                "SELECT ",
                item_cols!(),
                " FROM memory_nodes n
                 WHERE (? IS NULL OR n.status = ?) AND (? IS NULL OR n.scope = ?)
                   AND (? IS NULL OR n.kind = ?) AND (? IS NULL OR n.pinned = ?)
                   AND (? IS NULL OR n.rid < ?)
                 ORDER BY n.rid DESC LIMIT ?"
            )),
        }
        .bind(status)
        .bind(status)
        .bind(&f.scope)
        .bind(&f.scope)
        .bind(&f.kind)
        .bind(&f.kind)
        .bind(pinned)
        .bind(pinned)
        .bind(f.before)
        .bind(f.before)
        .bind(limit + 1)
        .fetch_all(&self.pool)
        .await?;
        let more = rows.len() as i64 > limit;
        let items: Vec<Value> = rows.iter().take(limit as usize).map(item_json).collect();
        let next = if more {
            items.last().and_then(|i| i["rid"].as_i64())
        } else {
            None
        };
        Ok(json!({"items": items, "next": next}))
    }

    /// Detail uzlu pro UI: všechna pole, entity, hrany se shrnutím souseda, přístupy.
    pub async fn detail(&self, id: &str) -> Result<Option<Value>> {
        let Some(r) = sqlx::query(concat!(
            "SELECT ",
            item_cols!(),
            ", n.summary, n.updated_at, n.valid_from, n.valid_to, n.session_id, n.provenance
             FROM memory_nodes n WHERE n.id = ?"
        ))
        .bind(id)
        .fetch_optional(&self.pool)
        .await?
        else {
            return Ok(None);
        };
        let mut node = item_json(&r);
        node["summary"] = json!(r.get::<Option<String>, _>(15));
        node["updated_at"] = json!(r.get::<String, _>(16));
        node["valid_from"] = json!(r.get::<Option<String>, _>(17));
        node["valid_to"] = json!(r.get::<Option<String>, _>(18));
        node["session_id"] = json!(r.get::<Option<String>, _>(19));
        node["provenance"] =
            serde_json::from_str::<Value>(&r.get::<String, _>(20)).unwrap_or(json!({}));
        let entities: Vec<String> = sqlx::query_scalar(
            "SELECT entity FROM memory_entities WHERE node_id = ? ORDER BY entity",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        node["entities"] = json!(entities);
        node["episodes"] = json!(self.episodes_of(id).await?);
        node["has_vector"] = json!(
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM memory_vectors WHERE node_id = ?")
                .bind(id)
                .fetch_one(&self.pool)
                .await?
                > 0
        );
        let edges = sqlx::query(
            "SELECT e.src, e.dst, e.kind, e.weight, o.kind, o.status, o.content, o.scope
             FROM memory_edges e
             JOIN memory_nodes o ON o.id = CASE WHEN e.src = ? THEN e.dst ELSE e.src END
             WHERE e.src = ? OR e.dst = ?
             ORDER BY e.weight DESC LIMIT 60",
        )
        .bind(id)
        .bind(id)
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        node["edges"] = edges
            .iter()
            .map(|e| {
                let (src, dst): (String, String) = (e.get(0), e.get(1));
                let out = src == id;
                let other = if out { dst } else { src };
                json!({
                    "kind": e.get::<String, _>(2),
                    "weight": e.get::<f64, _>(3),
                    "direction": if out { "out" } else { "in" },
                    "other": {
                        "short": short_id(&other),
                        "id": other,
                        "kind": e.get::<String, _>(4),
                        "status": e.get::<String, _>(5),
                        "content": clip(&e.get::<String, _>(6), 160),
                        "scope": e.get::<String, _>(7),
                    }
                })
            })
            .collect();
        let counts =
            sqlx::query("SELECT kind, COUNT(*) FROM memory_access WHERE node_id = ? GROUP BY kind")
                .bind(id)
                .fetch_all(&self.pool)
                .await?;
        let mut acc = serde_json::Map::new();
        for c in counts {
            acc.insert(c.get::<String, _>(0), json!(c.get::<i64, _>(1)));
        }
        let recent = sqlx::query(
            "SELECT at, kind FROM memory_access WHERE node_id = ? ORDER BY at DESC LIMIT 12",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        node["access"] = json!({
            "counts": acc,
            "recent": recent.iter().map(|a| json!({"at": a.get::<String, _>(0), "kind": a.get::<String, _>(1)})).collect::<Vec<_>>(),
        });
        Ok(Some(node))
    }

    /// Časová osa: nové vzpomínky po dnech (místní čas) a druzích za posledních `days` dní.
    pub async fn timeline(&self, scope: Option<&str>, days: i64) -> Result<Value> {
        let days = days.clamp(1, 365);
        let since = Utc::now() - Duration::days(days);
        let rows = sqlx::query(
            "SELECT created_at, kind FROM memory_nodes
             WHERE created_at >= ? AND (? IS NULL OR scope = ?) ORDER BY created_at LIMIT 20000",
        )
        .bind(since.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .bind(scope)
        .bind(scope)
        .fetch_all(&self.pool)
        .await?;
        let mut by_day: std::collections::BTreeMap<String, serde_json::Map<String, Value>> =
            Default::default();
        let today = Local::now().date_naive();
        for d in 0..days {
            by_day.insert((today - Duration::days(d)).to_string(), Default::default());
        }
        for r in rows {
            let day = parse_ts(&r.get::<String, _>(0))
                .with_timezone(&Local)
                .date_naive()
                .to_string();
            let kind: String = r.get(1);
            if let Some(m) = by_day.get_mut(&day) {
                let n = m.get(&kind).and_then(Value::as_i64).unwrap_or(0);
                m.insert(kind, json!(n + 1));
            }
        }
        Ok(json!(
            by_day
                .into_iter()
                .map(|(day, kinds)| json!({"day": day, "kinds": kinds}))
                .collect::<Vec<_>>()
        ))
    }

    /// Metriky využití za posledních `days` dní: přístupy podle druhu (zapsáno, vybaveno,
    /// použito = citováno, posíleno) a podíl použitých z vybavených.
    pub async fn usage(&self, days: i64) -> Result<Value> {
        let since: DateTime<Utc> = Utc::now() - Duration::days(days.max(1));
        let rows = sqlx::query(
            "SELECT kind, COUNT(*), COUNT(DISTINCT node_id) FROM memory_access WHERE at >= ? GROUP BY kind",
        )
        .bind(since.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .fetch_all(&self.pool)
        .await?;
        let mut m = serde_json::Map::new();
        let (mut retrieved, mut used) = (0i64, 0i64);
        for r in rows {
            let (kind, n, distinct): (String, i64, i64) = (r.get(0), r.get(1), r.get(2));
            match kind.as_str() {
                "retrieved" => retrieved = n,
                "used" => used = n,
                _ => {}
            }
            m.insert(kind, json!({"count": n, "memories": distinct}));
        }
        Ok(json!({
            "days": days,
            "access": m,
            "cite_rate": (retrieved > 0).then_some(used as f64 / retrieved as f64),
        }))
    }

    /// Obnovení z archivu (vrátí se i do vektorového indexu). Nahrazené se neobnovují –
    /// platí jejich novější verze.
    pub async fn restore(&self, id: &str) -> Result<bool> {
        let n = sqlx::query(
            "UPDATE memory_nodes SET status = 'active', updated_at = ? WHERE id = ? AND status = 'archived'",
        )
        .bind(Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .bind(id)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if n == 0 {
            return Ok(false);
        }
        let blob: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT vec FROM memory_vectors WHERE node_id = ?")
                .bind(id)
                .fetch_optional(&self.pool)
                .await?;
        if let Some(b) = blob
            && let Ok(mut ix) = self.index.write()
        {
            ix.upsert(id, &from_blob(&b));
        }
        Ok(true)
    }

    /// Ruční oprava obsahu: nová verze (autor uživatel, jistota aspoň 0,9) převezme vlastnosti
    /// i hrany staré a starou nahradí (`supersedes`). Vrátí id nové verze.
    pub async fn revise(&self, id: &str, content: &str) -> Result<String> {
        let content = golem_types::redact::redact(content.trim());
        if content.is_empty() {
            return Err("prázdná vzpomínka".into());
        }
        let r = sqlx::query(
            "SELECT kind, scope, summary, tags, importance, confidence, valence, pinned, session_id
             FROM memory_nodes WHERE id = ? AND status = 'active'",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or("vzpomínka neexistuje nebo už není aktivní")?;
        let kind = MemoryKind::parse(&r.get::<String, _>(0)).unwrap_or(MemoryKind::Semantic);
        let mut m = NewMemory::new(kind, r.get::<String, _>(1), content.clone());
        m.summary = r.get(2);
        m.tags = serde_json::from_str(&r.get::<String, _>(3)).unwrap_or_default();
        m.importance = r.get::<f64, _>(4) as f32;
        m.confidence = (r.get::<f64, _>(5) as f32).max(0.9);
        m.valence = valence(&r.get::<String, _>(6));
        m.pinned = r.get::<i64, _>(7) != 0;
        m.session_id = r.get(8);
        m.entities = sqlx::query_scalar("SELECT entity FROM memory_entities WHERE node_id = ?")
            .bind(id)
            .fetch_all(&self.pool)
            .await?;
        m.provenance = json!({"author": "user", "revised_from": id});
        let vec = self
            .embed_document(&crate::store::embed_text(&content, m.summary.as_deref()))
            .await;
        let new = self.insert_node(m, vec).await?;
        // hrany staré verze (kromě nahrazení) převezme nová
        let ts = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        sqlx::query(
            "INSERT OR IGNORE INTO memory_edges (src, dst, kind, weight, created_at)
             SELECT CASE WHEN src = ?1 THEN ?2 ELSE src END, CASE WHEN dst = ?1 THEN ?2 ELSE dst END,
                    kind, weight, ?3
             FROM memory_edges WHERE (src = ?1 OR dst = ?1) AND kind != 'supersedes'",
        )
        .bind(id)
        .bind(&new)
        .bind(&ts)
        .execute(&self.pool)
        .await?;
        sqlx::query(
            "INSERT OR IGNORE INTO memory_sources (node_id, episode_id)
             SELECT ?, episode_id FROM memory_sources WHERE node_id = ?",
        )
        .bind(&new)
        .bind(id)
        .execute(&self.pool)
        .await?;
        self.supersede(id, &new).await?;
        Ok(new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_query_requires_all_words() {
        assert_eq!(
            filter_query("LNK1104 golem.exe").as_deref(),
            Some("\"lnk1104\"* AND \"golem\"* AND \"exe\"*")
        );
        assert_eq!(filter_query("a \" * ("), None);
        assert!(!filter_query("x OR NEAR(y) zz").unwrap().contains("NEAR("));
    }
}
