//! Původní epizody ke vzpomínkám (docs/06 kap. 5, F3 blok 8).
//!
//! Vzpomínka je krátký výtah, který enkodér z rozhovoru napsal. Co do něj nedal (příkaz, port,
//! naměřená hodnota), bylo do bloku 7 nenávratně pryč. Epizoda drží původní znění po úsecích:
//!
//! - **hledání**: dotaz se porovná i s úseky epizod a shoda vede ke vzpomínce, která z epizody
//!   vznikla (u nahrazené k její aktuální verzi),
//! - **vybavení**: k nejlepším vzpomínkám se přidá úsek, který sedí na dotaz; hodnoty, které
//!   mezitím nahradila novější vzpomínka, jsou v něm označené `[dříve]`.
//!
//! Epizoda tady patří ke vzpomínce, která z ní vznikla nebo se posílila; běh bez vzpomínky drží
//! [`crate::records`]. Tajemství se odstraní při zápisu a běhy s nedůvěryhodným obsahem enkodér
//! nezpracovává vůbec.

use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Utc};
use golem_llm::EmbedKind;
use serde_json::{Value, json};
use sqlx::Row;

use crate::anyhow_like::Result;
use crate::index::{dot, to_blob};
use crate::records::RecordMeta;
use crate::store::{SqliteMemory, parse_ts};
use crate::text::{contained, squash, value_tokens};

/// Délka úseku ve znacích (úsek = jednotka hledání i vložení do kontextu).
const CHUNK_CHARS: usize = 600;
/// Nejvýš úseků na epizodu (vektor 1024 složek ≈ 4 KB na disku i v RAM).
pub(crate) const MAX_CHUNKS: usize = 10;
/// Kolik znaků zadání se přidá před vektor dalších úseků, aby úsek nesl i téma.
const LEAD_CHARS: usize = 160;
/// Úsek, jehož slova už skoro celá jsou ve vzpomínce, nic nepřidává.
const REDUNDANT: f64 = 0.85;

/// Úsek původní epizody u vybavené vzpomínky.
#[derive(Debug, Clone, PartialEq)]
pub struct Evidence {
    pub episode_id: String,
    pub text: String,
    pub at: DateTime<Utc>,
    /// Epizoda patří k nahrazené verzi: celá může být zastaralá.
    pub outdated: bool,
}

/// Nejlepší nalezený úsek: podobnost, pořadí v epizodě, id epizody, čas.
type BestChunk = (f32, i64, String, DateTime<Utc>);

/// Rozdělí epizodu na úseky po řádcích, dlouhé řádky po větách.
pub fn chunk(text: &str) -> Vec<String> {
    let mut parts: Vec<String> = vec![];
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line.chars().count() <= CHUNK_CHARS {
            parts.push(line.to_string());
            continue;
        }
        let mut cur = String::new();
        for w in line.split_inclusive(' ') {
            let end = cur.trim_end().ends_with(['.', '!', '?', ';']);
            let n = cur.chars().count();
            if n > 0 && ((n > CHUNK_CHARS / 2 && end) || n + w.chars().count() > CHUNK_CHARS) {
                parts.push(cur.trim().to_string());
                cur.clear();
            }
            // jedno „slovo“ delší než úsek (base64, minifikovaný kód): jen začátek
            cur.extend(w.chars().take(CHUNK_CHARS));
        }
        if !cur.trim().is_empty() {
            parts.push(cur.trim().to_string());
        }
    }
    let mut out: Vec<String> = vec![];
    for p in parts {
        match out.last_mut() {
            Some(l) if l.chars().count() + p.chars().count() < CHUNK_CHARS => {
                l.push('\n');
                l.push_str(&p);
            }
            _ => out.push(p),
        }
    }
    // dlouhá epizoda: začátek (zadání) a konec (výsledek)
    if out.len() > MAX_CHUNKS {
        let tail = out.split_off(out.len() - MAX_CHUNKS / 2);
        out.truncate(MAX_CHUNKS - tail.len());
        out.extend(tail);
    }
    out
}

fn lead(chunks: &[String]) -> String {
    chunks
        .first()
        .and_then(|c| c.lines().next())
        .unwrap_or("")
        .chars()
        .take(LEAD_CHARS)
        .collect()
}

/// Text pro vektor úseku: první úsek jak je, další se začátkem zadání.
fn chunk_embed_text(lead: &str, n: usize, text: &str) -> String {
    if n == 0 || lead.is_empty() {
        text.to_string()
    } else {
        format!("{lead}\n{text}")
    }
}

pub(crate) fn chunk_key(episode: &str, n: i64) -> String {
    format!("{episode}#{n}")
}

/// Označí v úseku hodnoty, které už neplatí (`8020` → `8020 [dříve]`).
pub(crate) fn mark_stale(text: &str, stale: &BTreeSet<String>) -> String {
    if stale.is_empty() {
        return text.to_string();
    }
    text.split(' ')
        .map(|w| {
            let hit = value_tokens(&format!("x {w}"), true)
                .iter()
                .any(|t| stale.contains(t));
            if !hit {
                return w.to_string();
            }
            let core = w.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '"', '“']);
            format!("{core} [dříve]{}", &w[core.len()..])
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Shoda dotazu s epizodami: aktivní vzpomínka → nejlepší podobnost úseku.
#[derive(Debug, Default)]
pub(crate) struct EpisodeHits {
    pub nodes: HashMap<String, f32>,
}

impl SqliteMemory {
    /// Uloží epizodu (redakce, úseky, vektory). Vrací id. Bez embedding serveru se uloží bez
    /// vektorů – najde ji fulltext a vektory doplní konsolidace.
    pub async fn store_episode(&self, session_id: Option<&str>, text: &str) -> Result<String> {
        let text = golem_types::redact::redact(text.trim());
        if text.is_empty() {
            return Err("prázdná epizoda".into());
        }
        let id = golem_types::MemoryId::new().0;
        let at = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        self.insert_episode(&id, session_id, &text, &at, None)
            .await?;
        self.embed_episodes(MAX_CHUNKS).await?;
        Ok(id)
    }

    /// Vloží epizodu a její úseky bez vektorů (i pro import); `record` = samostatný záznam bez
    /// vzpomínky. `false` = id už existuje.
    pub(crate) async fn insert_episode(
        &self,
        id: &str,
        session_id: Option<&str>,
        text: &str,
        at: &str,
        record: Option<&RecordMeta>,
    ) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let n = sqlx::query(
            "INSERT OR IGNORE INTO memory_episodes (id, session_id, text, created_at, scope, origin, source)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(session_id)
        .bind(text)
        .bind(at)
        .bind(record.map(|r| r.scope.as_str()))
        .bind(record.map(|r| r.origin.as_str()))
        .bind(record.and_then(|r| r.source.as_deref()))
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if n == 0 {
            return Ok(false);
        }
        for (i, c) in chunk(text).iter().enumerate() {
            sqlx::query("INSERT INTO memory_episode_chunks (episode_id, n, text) VALUES (?, ?, ?)")
                .bind(id)
                .bind(i as i64)
                .bind(c)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(true)
    }

    /// Vzpomínka vychází z epizody (zápis i posílení).
    pub async fn link_episode(&self, node_id: &str, episode_id: &str) -> Result<()> {
        sqlx::query("INSERT OR IGNORE INTO memory_sources (node_id, episode_id) VALUES (?, ?)")
            .bind(node_id)
            .bind(episode_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Doplní vektory úsekům, které je pro aktuální model nemají (nejvýš `max`, nejnovější první).
    pub async fn embed_episodes(&self, max: usize) -> Result<usize> {
        let Some(e) = self.embedder.clone() else {
            return Ok(0);
        };
        let model = e.model_id();
        let rows = sqlx::query(
            "SELECT c.episode_id, c.n, c.text, f.text, e.origin FROM memory_episode_chunks c
             JOIN memory_episode_chunks f ON f.episode_id = c.episode_id AND f.n = 0
             JOIN memory_episodes e ON e.id = c.episode_id
             WHERE c.model IS NULL OR c.model != ?
             ORDER BY c.rowid DESC LIMIT ?",
        )
        .bind(&model)
        .bind(max as i64)
        .fetch_all(&self.pool)
        .await?;
        let mut done = 0;
        for part in rows.chunks(16) {
            let texts: Vec<String> = part
                .iter()
                .map(|r| {
                    let first: String = r.get(3);
                    chunk_embed_text(
                        &lead(&[first]),
                        r.get::<i64, _>(1) as usize,
                        &r.get::<String, _>(2),
                    )
                })
                .collect();
            let Ok(vecs) = e.embed(&texts, EmbedKind::Document).await else {
                break; // server neběží: doplní konsolidace
            };
            for (r, v) in part.iter().zip(vecs) {
                let (id, n): (String, i64) = (r.get(0), r.get(1));
                sqlx::query(
                    "UPDATE memory_episode_chunks SET model = ?, dim = ?, vec = ?
                     WHERE episode_id = ? AND n = ?",
                )
                .bind(&model)
                .bind(v.len() as i64)
                .bind(to_blob(&v))
                .bind(&id)
                .bind(n)
                .execute(&self.pool)
                .await?;
                let index = match r.get::<Option<String>, _>(4) {
                    Some(_) => &self.records,
                    None => &self.chunks,
                };
                if let Ok(mut ix) = index.write() {
                    ix.upsert(&chunk_key(&id, n), &v);
                }
                done += 1;
            }
        }
        Ok(done)
    }

    /// Epizody jedné vzpomínky (UI, `golem memory show`), nejnovější první.
    pub async fn episodes_of(&self, node_id: &str) -> Result<Vec<Value>> {
        let rows = sqlx::query(
            "SELECT e.id, e.session_id, e.text, e.created_at FROM memory_sources s
             JOIN memory_episodes e ON e.id = s.episode_id
             WHERE s.node_id = ? ORDER BY e.created_at DESC LIMIT 5",
        )
        .bind(node_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|r| {
                json!({
                    "id": r.get::<String, _>(0),
                    "session_id": r.get::<Option<String>, _>(1),
                    "text": r.get::<String, _>(2),
                    "created_at": r.get::<String, _>(3),
                })
            })
            .collect())
    }

    /// Relace, ze kterých vzpomínky vycházejí, včetně verzí, které nahradily: id → [relace].
    pub async fn source_sessions(&self, ids: &[String]) -> Result<HashMap<String, Vec<String>>> {
        let rows = sqlx::query(
            "WITH RECURSIVE chain(root, id) AS (
               SELECT value, value FROM json_each(?)
               UNION SELECT c.root, e.dst FROM chain c
                 JOIN memory_edges e ON e.src = c.id AND e.kind = 'supersedes')
             SELECT DISTINCT c.root, e.session_id FROM chain c
             JOIN memory_sources s ON s.node_id = c.id
             JOIN memory_episodes e ON e.id = s.episode_id
             WHERE e.session_id IS NOT NULL",
        )
        .bind(serde_json::to_string(ids)?)
        .fetch_all(&self.pool)
        .await?;
        let mut out: HashMap<String, Vec<String>> = HashMap::new();
        for r in rows {
            out.entry(r.get(0)).or_default().push(r.get(1));
        }
        Ok(out)
    }

    /// Podobnost dotazu s nejlepším úsekem epizody: (n, podobnost).
    fn best_chunk(&self, episode: &str, q: &[f32]) -> Option<(i64, f32)> {
        let ix = self.chunks.read().ok()?;
        (0..MAX_CHUNKS as i64)
            .filter_map(|n| ix.get(&chunk_key(episode, n)).map(|v| (n, dot(v, q))))
            .max_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// Epizody podobné dotazu (vektory úseků + fulltext) → vzpomínky, ke kterým vedou.
    /// Epizoda s více vzpomínkami zvedne jen tu, která je dotazu nejblíž.
    pub(crate) async fn episode_candidates(
        &self,
        fts: Option<&str>,
        q: &[f32],
    ) -> Result<EpisodeHits> {
        let k = self.cfg.candidates_episode;
        let min = self.cfg.min_similarity;
        let mut eps: HashMap<String, f32> = HashMap::new();
        let hits = self
            .chunks
            .read()
            .map(|i| i.search(q, k * 2))
            .unwrap_or_default();
        for (key, s) in hits.into_iter().filter(|(_, s)| *s >= min) {
            if let Some((ep, _)) = key.split_once('#') {
                let e = eps.entry(ep.to_string()).or_default();
                *e = e.max(s);
            }
        }
        if let Some(f) = fts {
            let ids: Vec<String> = sqlx::query_scalar(
                "SELECT e.id FROM memory_episode_fts JOIN memory_episodes e ON e.rid = memory_episode_fts.rowid
                 WHERE memory_episode_fts MATCH ? AND e.origin IS NULL
                 ORDER BY memory_episode_fts.rank LIMIT ?",
            )
            .bind(f)
            .bind(k as i64)
            .fetch_all(&self.pool)
            .await
            .unwrap_or_default();
            for id in ids {
                if let Some((_, s)) = self.best_chunk(&id, q).filter(|(_, s)| *s >= min) {
                    let e = eps.entry(id).or_default();
                    *e = e.max(s);
                }
            }
        }
        let mut out = EpisodeHits::default();
        if eps.is_empty() {
            return Ok(out);
        }
        let ids: Vec<&String> = eps.keys().collect();
        let rows = sqlx::query(
            "SELECT s.episode_id, s.node_id, n.status FROM memory_sources s
             JOIN memory_nodes n ON n.id = s.node_id
             WHERE s.episode_id IN (SELECT value FROM json_each(?))
               AND n.status IN ('active', 'superseded')",
        )
        .bind(serde_json::to_string(&ids)?)
        .fetch_all(&self.pool)
        .await?;
        let mut active: HashMap<String, Vec<String>> = HashMap::new();
        let mut old: Vec<(String, String)> = vec![];
        for r in rows {
            let (ep, node, status): (String, String, String) = (r.get(0), r.get(1), r.get(2));
            if status == "active" {
                active.entry(ep).or_default().push(node);
            } else {
                old.push((ep, node));
            }
        }
        // epizoda jen s nahrazenými vzpomínkami vede k jejich aktuální verzi
        old.retain(|(ep, _)| !active.contains_key(ep));
        if !old.is_empty() {
            let olds: Vec<String> = old.iter().map(|(_, n)| n.clone()).collect();
            let now = self.successors(&olds).await?;
            for (ep, node) in old {
                if let Some(n) = now.get(&node) {
                    active.entry(ep).or_default().push(n.clone());
                }
            }
        }
        let ix = self.index.read().map_err(|_| "index paměti je poškozený")?;
        for (ep, nodes) in active {
            let best = nodes.into_iter().max_by(|a, b| {
                let s = |id: &str| ix.get(id).map(|v| dot(v, q)).unwrap_or(-1.0);
                s(a).total_cmp(&s(b))
            });
            if let Some(n) = best {
                let e = out.nodes.entry(n).or_default();
                *e = e.max(eps[&ep]);
            }
        }
        Ok(out)
    }

    /// K vybraným vzpomínkám najde úsek původní epizody: vždy ten, který je dotazu nejblíž,
    /// každou epizodu nejvýš jednou, jen když ke vzpomínce něco přidává.
    pub(crate) async fn evidence(
        &self,
        picked: &[(String, String)],
        q: &[f32],
    ) -> Result<HashMap<String, Vec<Evidence>>> {
        let mut out: HashMap<String, Vec<Evidence>> = HashMap::new();
        if picked.is_empty() || self.cfg.evidence_items == 0 {
            return Ok(out);
        }
        let ids: Vec<&String> = picked.iter().map(|(id, _)| id).collect();
        // vlastní epizody a epizody všech verzí, které vzpomínka postupně nahradila
        let rows = sqlx::query(
            "WITH RECURSIVE chain(root, id, old) AS (
               SELECT value, value, 0 FROM json_each(?)
               UNION SELECT c.root, g.dst, 1 FROM chain c
                 JOIN memory_edges g ON g.src = c.id AND g.kind = 'supersedes'
                 JOIN memory_nodes o ON o.id = g.dst AND o.status = 'superseded')
             SELECT DISTINCT c.root, s.episode_id, e.created_at, c.old FROM chain c
             JOIN memory_sources s ON s.node_id = c.id
             JOIN memory_episodes e ON e.id = s.episode_id",
        )
        .bind(serde_json::to_string(&ids)?)
        .fetch_all(&self.pool)
        .await?;
        let mut used: HashSet<String> = HashSet::new();
        for (id, content) in picked {
            if out.len() >= self.cfg.evidence_items {
                break;
            }
            let own: HashSet<String> = rows
                .iter()
                .filter(|r| r.get::<String, _>(0) == *id && r.get::<i64, _>(3) == 0)
                .map(|r| r.get(1))
                .collect();
            // nejlepší vlastní úsek; starší verze jen když na dotaz sedí líp než on
            let mut best: [Option<BestChunk>; 2] = [None, None];
            for r in rows.iter().filter(|r| r.get::<String, _>(0) == *id) {
                let ep: String = r.get(1);
                let old = !own.contains(&ep) as usize;
                if used.contains(&ep) {
                    continue;
                }
                let Some((n, s)) = self.best_chunk(&ep, q) else {
                    continue;
                };
                if s >= self.cfg.evidence_min_similarity
                    && best[old].as_ref().is_none_or(|b| s > b.0)
                {
                    best[old] = Some((s, n, ep, parse_ts(&r.get::<String, _>(2))));
                }
            }
            if let [Some(own), Some(old)] = &best
                && old.0 <= own.0
            {
                best[1] = None;
            }
            for (outdated, (_, n, ep, at)) in best
                .into_iter()
                .enumerate()
                .filter_map(|(i, b)| Some((i == 1, b?)))
            {
                let text: Option<String> = sqlx::query_scalar(
                    "SELECT text FROM memory_episode_chunks WHERE episode_id = ? AND n = ?",
                )
                .bind(&ep)
                .bind(n)
                .fetch_optional(&self.pool)
                .await?;
                let Some(text) = text else { continue };
                let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                if contained(&text, content) >= REDUNDANT {
                    continue;
                }
                let text = mark_stale(&text, &self.stale_values(&ep).await?);
                used.insert(ep.clone());
                out.entry(id.clone()).or_default().push(Evidence {
                    episode_id: ep,
                    text,
                    at,
                    outdated,
                });
            }
        }
        Ok(out)
    }

    /// Hodnoty z epizody, které mezitím nahradila novější vzpomínka: jsou v nahrazené verzi
    /// a v aktuální už ne.
    async fn stale_values(&self, episode: &str) -> Result<BTreeSet<String>> {
        let rows = sqlx::query(
            "SELECT n.id, n.content FROM memory_sources s JOIN memory_nodes n ON n.id = s.node_id
             WHERE s.episode_id = ? AND n.status = 'superseded'",
        )
        .bind(episode)
        .fetch_all(&self.pool)
        .await?;
        if rows.is_empty() {
            return Ok(BTreeSet::new());
        }
        let olds: Vec<String> = rows.iter().map(|r| r.get(0)).collect();
        let now = self.successors(&olds).await?;
        let mut stale = BTreeSet::new();
        for r in &rows {
            let (id, content): (String, String) = (r.get(0), r.get(1));
            let Some(cur) = now.get(&id) else { continue };
            let Some(cur) = self.get(cur).await? else {
                continue;
            };
            let valid = squash(&cur.content);
            stale.extend(
                value_tokens(&content, true)
                    .into_iter()
                    .filter(|t| !valid.contains(&squash(t))),
            );
        }
        // co z téže epizody drží jiná platná vzpomínka, platí dál
        let alive: Vec<String> = sqlx::query_scalar(
            "SELECT n.content FROM memory_sources s JOIN memory_nodes n ON n.id = s.node_id
             WHERE s.episode_id = ? AND n.status = 'active'",
        )
        .bind(episode)
        .fetch_all(&self.pool)
        .await?;
        let alive = squash(&alive.join(" "));
        stale.retain(|t| !alive.contains(&squash(t)));
        Ok(stale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_keep_head_and_tail() {
        assert_eq!(chunk("Uživatel: a\n\nAgent: b"), ["Uživatel: a\nAgent: b"]);
        let long = (0..40)
            .map(|i| format!("Krok {i}: {}", "slovo ".repeat(60)))
            .collect::<Vec<_>>()
            .join("\n");
        let c = chunk(&long);
        assert_eq!(c.len(), MAX_CHUNKS);
        assert!(c[0].starts_with("Krok 0:") && c[MAX_CHUNKS - 1].starts_with("Krok 39:"));
        let line = "Věta o něčem. ".repeat(100);
        assert!(
            chunk(&line)
                .iter()
                .all(|c| c.chars().count() <= CHUNK_CHARS)
        );
        assert_eq!(chunk(&"x".repeat(5000))[0].chars().count(), CHUNK_CHARS);
    }

    #[test]
    fn stale_values_are_marked() {
        let stale: BTreeSet<String> = ["8020".to_string(), "netlify".into()].into();
        assert_eq!(
            mark_stale(
                "Agent: běží na portu 8020, web na Netlify. Databáze je na 8021.",
                &stale
            ),
            "Agent: běží na portu 8020 [dříve], web na Netlify [dříve]. Databáze je na 8021."
        );
    }
}
