//! Úložiště NCM v SQLite (`golem.db`, migrace `0006_memory.sql`) + vektory v RAM.
//!
//! Zápis (docs/06 kap. 4, část bez LLM): redakce tajemství → embedding → deduplikace
//! (podobnost ≥ `dedup_threshold` ve stejném scope = posílit existující) → uzel, entity, vektor,
//! přístup `written` → hrana `temporal_next` k předchozí vzpomínce téže relace.

use std::sync::{Arc, RwLock};

use chrono::{DateTime, Utc};
use golem_llm::{EmbedKind, Embedder};
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};

use crate::anyhow_like::Result;
use crate::index::{VectorIndex, from_blob, to_blob};
use crate::{EdgeKind, MemoryConfig, MemoryKind, Valence};

/// Nová vzpomínka (z enkodéru, nástroje `memory` nebo importu).
#[derive(Debug, Clone)]
pub struct NewMemory {
    pub kind: MemoryKind,
    pub scope: String,
    pub content: String,
    pub summary: Option<String>,
    pub entities: Vec<String>,
    pub tags: Vec<String>,
    pub importance: f32,
    pub confidence: f32,
    pub valence: Valence,
    pub pinned: bool,
    pub session_id: Option<String>,
    /// JSON: source_event_ids, tool, url, model, author.
    pub provenance: Value,
}

impl NewMemory {
    pub fn new(kind: MemoryKind, scope: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            kind,
            scope: scope.into(),
            content: content.into(),
            summary: None,
            entities: vec![],
            tags: vec![],
            importance: 0.5,
            confidence: 0.8,
            valence: Valence::Neutral,
            pinned: false,
            session_id: None,
            provenance: json!({}),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum RememberOutcome {
    Created(String),
    /// Už existovala velmi podobná vzpomínka – posílila se (id existující, podobnost).
    Reinforced(String, f32),
}

impl RememberOutcome {
    pub fn id(&self) -> &str {
        match self {
            Self::Created(id) | Self::Reinforced(id, _) => id,
        }
    }
}

/// Řádek uzlu, jak ho potřebuje vybavování.
#[derive(Debug, Clone)]
pub struct NodeRow {
    pub id: String,
    pub kind: String,
    pub scope: String,
    pub content: String,
    pub summary: Option<String>,
    pub importance: f64,
    pub confidence: f64,
    pub strength: f64,
    pub valence: String,
    pub pinned: bool,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub session_id: Option<String>,
}

pub struct SqliteMemory {
    pub(crate) pool: SqlitePool,
    pub(crate) embedder: Option<Arc<dyn Embedder>>,
    pub(crate) index: RwLock<VectorIndex>,
    /// Vektory nahrazených vzpomínek (jen pro přesměrování na aktuální verzi při vybavení).
    pub(crate) history: RwLock<VectorIndex>,
    /// Vektory úseků původních epizod, klíč `<id epizody>#<pořadí>`.
    pub(crate) chunks: RwLock<VectorIndex>,
    /// Totéž pro záznamy bez vzpomínky (`records.rs`): hledají se zvlášť.
    pub(crate) records: RwLock<VectorIndex>,
    pub(crate) cfg: MemoryConfig,
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub(crate) fn parse_ts(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

/// Entity se porovnávají bez ohledu na velikost písmen.
/// Text pro vektor vzpomínky: situace (`summary`, zpráva uživatele, ze které vzpomínka vznikla)
/// a obsah. Dotaz pak najde vzpomínku i slovy, kterými uživatel problém popsal („contextual
/// retrieval“, eval/reports/F3-blok6). Duplicity se dál porovnávají jen podle obsahu.
pub fn embed_text(content: &str, summary: Option<&str>) -> String {
    match summary.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => format!("{s}\n{content}"),
        None => content.to_string(),
    }
}

pub fn normalize_entity(e: &str) -> String {
    e.trim().to_lowercase()
}

impl SqliteMemory {
    /// `pool` = pool `golem.db` (migrace spouští `golem-store`). Vektory modelu embedderu se
    /// načtou do RAM; vektory jiného modelu zůstanou na disku (čekají na re-embedding).
    pub async fn open(
        pool: SqlitePool,
        embedder: Option<Arc<dyn Embedder>>,
        cfg: MemoryConfig,
    ) -> Result<Self> {
        let mut index = VectorIndex::new(0);
        let mut history = VectorIndex::new(0);
        let mut chunks = VectorIndex::new(0);
        let mut records = VectorIndex::new(0);
        if let Some(e) = &embedder {
            let model = e.model_id();
            let rows = sqlx::query(
                "SELECT v.node_id, v.vec, n.status FROM memory_vectors v
                 JOIN memory_nodes n ON n.id = v.node_id
                 WHERE v.model = ? AND n.status IN ('active', 'superseded')",
            )
            .bind(&model)
            .fetch_all(&pool)
            .await?;
            for r in rows {
                let id: String = r.get(0);
                let blob: Vec<u8> = r.get(1);
                let status: String = r.get(2);
                if status == "active" {
                    index.upsert(&id, &from_blob(&blob));
                } else {
                    history.upsert(&id, &from_blob(&blob));
                }
            }
            let rows = sqlx::query(
                "SELECT c.episode_id, c.n, c.vec, e.origin FROM memory_episode_chunks c
                 JOIN memory_episodes e ON e.id = c.episode_id WHERE c.model = ?",
            )
            .bind(&model)
            .fetch_all(&pool)
            .await?;
            for r in rows {
                let key = crate::episodes::chunk_key(&r.get::<String, _>(0), r.get(1));
                let ix = match r.get::<Option<String>, _>(3) {
                    Some(_) => &mut records,
                    None => &mut chunks,
                };
                ix.upsert(&key, &from_blob(&r.get::<Vec<u8>, _>(2)));
            }
        }
        Ok(Self {
            pool,
            embedder,
            index: RwLock::new(index),
            history: RwLock::new(history),
            chunks: RwLock::new(chunks),
            records: RwLock::new(records),
            cfg,
        })
    }

    pub fn config(&self) -> &MemoryConfig {
        &self.cfg
    }

    pub fn indexed(&self) -> usize {
        self.index.read().map(|i| i.len()).unwrap_or(0)
    }

    pub async fn count(&self) -> Result<u64> {
        let n: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM memory_nodes WHERE status = 'active'")
                .fetch_one(&self.pool)
                .await?;
        Ok(n as u64)
    }

    /// Zapamatuje si vzpomínku (nebo posílí téměř stejnou, co už existuje).
    /// Nedostupný embedding server zápis nezastaví: vzpomínka se uloží bez vektoru (najde ji
    /// fulltext) a vektor doplní re-embedding při konsolidaci.
    pub async fn remember(&self, m: NewMemory) -> Result<RememberOutcome> {
        let vec = self
            .embed_document(&embed_text(&m.content, m.summary.as_deref()))
            .await;
        self.remember_with_vector(m, vec).await
    }

    /// Jako [`remember`](Self::remember), ale s hotovým vektorem (dávkový import, testy).
    pub async fn remember_with_vector(
        &self,
        mut m: NewMemory,
        vec: Option<Vec<f32>>,
    ) -> Result<RememberOutcome> {
        m.content = golem_types::redact::redact(m.content.trim());
        m.summary = m.summary.map(|s| golem_types::redact::redact(s.trim()));
        if m.content.is_empty() {
            return Err("prázdná vzpomínka".into());
        }
        // deduplikace: nejpodobnější aktivní vzpomínka ve stejném scope
        if let Some(v) = &vec {
            let near = self
                .index
                .read()
                .map(|i| i.search(v, 5))
                .unwrap_or_default();
            for (id, sim) in near {
                if sim < self.cfg.dedup_threshold {
                    break;
                }
                let scope: Option<String> = sqlx::query_scalar(
                    "SELECT scope FROM memory_nodes WHERE id = ? AND status = 'active'",
                )
                .bind(&id)
                .fetch_optional(&self.pool)
                .await?;
                if scope.as_deref() == Some(m.scope.as_str()) {
                    self.reinforce(&id, m.importance).await?;
                    return Ok(RememberOutcome::Reinforced(id, sim));
                }
            }
        }
        self.insert_node(m, vec).await.map(RememberOutcome::Created)
    }

    /// Zápis bez deduplikace (enkodér ji dělá sám podle obsahu); s redakcí.
    pub(crate) async fn insert_redacted(
        &self,
        mut m: NewMemory,
        vec: Option<Vec<f32>>,
    ) -> Result<String> {
        m.content = golem_types::redact::redact(m.content.trim());
        m.summary = m.summary.map(|s| golem_types::redact::redact(s.trim()));
        if m.content.is_empty() {
            return Err("prázdná vzpomínka".into());
        }
        self.insert_node(m, vec).await
    }

    /// Aktivní vzpomínky podobné obsahem `content_vec`, od nejpodobnější, s podobností ≥ `lo`.
    /// Kandidáti z indexu (vektor obsahu i vektor se situací), podobnost se pak počítá znovu
    /// jen z obsahu – uložené vektory situaci obsahují a parafrázi by od změny nerozlišily.
    pub async fn similar_by_content(
        &self,
        content_vec: &[f32],
        stored_vec: &[f32],
        lo: f32,
    ) -> Result<Vec<(NodeRow, f32)>> {
        let Some(e) = &self.embedder else {
            return Ok(vec![]);
        };
        let mut ids: Vec<(String, f32)> = vec![];
        if let Ok(ix) = self.index.read() {
            for (id, s) in ix
                .search(content_vec, 20)
                .into_iter()
                .chain(ix.search(stored_vec, 20))
            {
                match ids.iter_mut().find(|(i, _)| *i == id) {
                    Some(x) => x.1 = x.1.max(s),
                    None => ids.push((id, s)),
                }
            }
        }
        ids.retain(|(_, s)| *s >= lo - 0.1);
        ids.sort_by(|a, b| b.1.total_cmp(&a.1));
        ids.truncate(12);
        let mut rows = vec![];
        for (id, _) in &ids {
            if let Some(r) = self.get(id).await?
                && r.status == "active"
            {
                rows.push(r);
            }
        }
        if rows.is_empty() {
            return Ok(vec![]);
        }
        let texts: Vec<String> = rows.iter().map(|r| r.content.clone()).collect();
        let vecs = e.embed(&texts, EmbedKind::Document).await?;
        let mut out: Vec<(NodeRow, f32)> = rows
            .into_iter()
            .zip(vecs)
            .map(|(r, v)| {
                let s = v.iter().zip(content_vec).map(|(a, b)| a * b).sum::<f32>();
                (r, s)
            })
            .filter(|(_, s)| *s >= lo)
            .collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1));
        Ok(out)
    }

    /// Zápis nového uzlu bez deduplikace (obsah už prošel redakcí).
    pub(crate) async fn insert_node(&self, m: NewMemory, vec: Option<Vec<f32>>) -> Result<String> {
        let id = golem_types::MemoryId::new().0;
        let ts = now();
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO memory_nodes (id, kind, scope, content, summary, tags, importance, confidence,
                 valence, pinned, created_at, updated_at, valid_from, session_id, provenance)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(m.kind.as_str())
        .bind(&m.scope)
        .bind(&m.content)
        .bind(&m.summary)
        .bind(serde_json::to_string(&m.tags)?)
        .bind(m.importance.clamp(0.0, 1.0) as f64)
        .bind(m.confidence.clamp(0.0, 1.0) as f64)
        .bind(m.valence.as_str())
        .bind(m.pinned as i64)
        .bind(&ts)
        .bind(&ts)
        .bind(&ts)
        .bind(&m.session_id)
        .bind(m.provenance.to_string())
        .execute(&mut *tx)
        .await?;
        for e in m
            .entities
            .iter()
            .map(|e| normalize_entity(e))
            .filter(|e| !e.is_empty())
        {
            sqlx::query("INSERT OR IGNORE INTO memory_entities (node_id, entity) VALUES (?, ?)")
                .bind(&id)
                .bind(e)
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("INSERT INTO memory_access (node_id, at, kind) VALUES (?, ?, 'written')")
            .bind(&id)
            .bind(&ts)
            .execute(&mut *tx)
            .await?;
        if let (Some(v), Some(e)) = (&vec, &self.embedder) {
            sqlx::query(
                "INSERT INTO memory_vectors (node_id, model, dim, vec) VALUES (?, ?, ?, ?)",
            )
            .bind(&id)
            .bind(e.model_id())
            .bind(v.len() as i64)
            .bind(to_blob(v))
            .execute(&mut *tx)
            .await?;
        }
        // epizody téže relace jdou za sebou (temporal_next)
        if let Some(sid) = &m.session_id {
            let prev: Option<String> = sqlx::query_scalar(
                "SELECT id FROM memory_nodes WHERE session_id = ? AND id != ?
                 ORDER BY created_at DESC, rid DESC LIMIT 1",
            )
            .bind(sid)
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(prev) = prev {
                sqlx::query(
                    "INSERT OR IGNORE INTO memory_edges (src, dst, kind, weight, created_at)
                     VALUES (?, ?, 'temporal_next', 0.5, ?)",
                )
                .bind(&prev)
                .bind(&id)
                .bind(&ts)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        if let Some(v) = &vec
            && let Ok(mut ix) = self.index.write()
        {
            ix.upsert(&id, v);
        }
        Ok(id)
    }

    /// Posílení: přístup `reinforced`, síla +1, důležitost aspoň `importance`.
    pub async fn reinforce(&self, id: &str, importance: f32) -> Result<()> {
        let ts = now();
        sqlx::query(
            "UPDATE memory_nodes SET strength = strength + 1, importance = MAX(importance, ?),
                 updated_at = ? WHERE id = ?",
        )
        .bind(importance.clamp(0.0, 1.0) as f64)
        .bind(&ts)
        .bind(id)
        .execute(&self.pool)
        .await?;
        sqlx::query("INSERT INTO memory_access (node_id, at, kind) VALUES (?, ?, 'reinforced')")
            .bind(id)
            .bind(&ts)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Hrana grafu; stejná (src, dst, kind) se posílí na vyšší váhu.
    pub async fn add_edge(&self, src: &str, dst: &str, kind: EdgeKind, weight: f32) -> Result<()> {
        let ts = now();
        sqlx::query(
            "INSERT INTO memory_edges (src, dst, kind, weight, created_at) VALUES (?, ?, ?, ?, ?)
             ON CONFLICT (src, dst, kind) DO UPDATE SET weight = MAX(weight, excluded.weight),
                 last_reinforced = excluded.created_at",
        )
        .bind(src)
        .bind(dst)
        .bind(kind.as_str())
        .bind(weight.clamp(0.0, 1.0) as f64)
        .bind(&ts)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Přístup (`retrieved` při vložení do kontextu, `used` při citaci `[m:id]`).
    pub async fn record_access(&self, ids: &[String], kind: &str) -> Result<()> {
        let ts = now();
        sqlx::query(
            "INSERT INTO memory_access (node_id, at, kind)
             SELECT value, ?, ? FROM json_each(?) WHERE value IN (SELECT id FROM memory_nodes)",
        )
        .bind(&ts)
        .bind(kind)
        .bind(serde_json::to_string(ids)?)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Nahrazení novější vzpomínkou: starší dostane `superseded` a `valid_to`, vypadne z indexu.
    pub async fn supersede(&self, old: &str, new: &str) -> Result<()> {
        let ts = now();
        sqlx::query(
            "UPDATE memory_nodes SET status = 'superseded', valid_to = ?, updated_at = ? WHERE id = ?",
        )
        .bind(&ts)
        .bind(&ts)
        .bind(old)
        .execute(&self.pool)
        .await?;
        self.add_edge(new, old, EdgeKind::Supersedes, 1.0).await?;
        let vec = self.index.write().ok().and_then(|mut ix| {
            let v = ix.get(old).map(<[f32]>::to_vec);
            ix.remove(old);
            v
        });
        if let Some(v) = vec
            && let Ok(mut h) = self.history.write()
        {
            h.upsert(old, &v);
        }
        Ok(())
    }

    /// Archivace (z vybavování zmizí, z disku ne; trvalé mazání jen na pokyn uživatele).
    /// Platí i pro nahrazenou verzi: pak se přestane ukazovat jako „dříve platilo“.
    pub async fn archive(&self, id: &str) -> Result<bool> {
        let ts = now();
        if let Ok(mut h) = self.history.write() {
            h.remove(id);
        }
        let n = sqlx::query(
            "UPDATE memory_nodes SET status = 'archived', updated_at = ?
             WHERE id = ? AND status IN ('active', 'superseded')",
        )
        .bind(&ts)
        .bind(id)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if let Ok(mut ix) = self.index.write() {
            ix.remove(id);
        }
        Ok(n > 0)
    }

    pub async fn set_pinned(&self, id: &str, pinned: bool) -> Result<bool> {
        let n = sqlx::query("UPDATE memory_nodes SET pinned = ?, updated_at = ? WHERE id = ?")
            .bind(pinned as i64)
            .bind(now())
            .bind(id)
            .execute(&self.pool)
            .await?
            .rows_affected();
        Ok(n > 0)
    }

    /// Hebbovské posílení: každá dvojice společně použitých vzpomínek dostane `coactivation`
    /// (nová hrana 0,3, existující +0,1 až do 1).
    pub async fn coactivate(&self, ids: &[String]) -> Result<()> {
        let ts = now();
        for (i, a) in ids.iter().enumerate() {
            for b in &ids[i + 1..] {
                let (src, dst) = if a < b { (a, b) } else { (b, a) };
                sqlx::query(
                    "INSERT INTO memory_edges (src, dst, kind, weight, created_at)
                     VALUES (?, ?, 'coactivation', 0.3, ?)
                     ON CONFLICT (src, dst, kind) DO UPDATE SET weight = MIN(1.0, weight + 0.1),
                         last_reinforced = excluded.created_at",
                )
                .bind(src)
                .bind(dst)
                .bind(&ts)
                .execute(&self.pool)
                .await?;
            }
        }
        Ok(())
    }

    /// Embedding dokumentu (pro enkodér: vektor jednou, pak dedup i zápis).
    pub async fn embed_document(&self, text: &str) -> Option<Vec<f32>> {
        let e = self.embedder.as_ref()?;
        e.embed(&[golem_types::redact::redact(text)], EmbedKind::Document)
            .await
            .ok()
            .and_then(|mut v| v.pop())
    }

    /// Výpis pro UI a nástroj `memory list` (nejnovější první).
    pub async fn list(&self, scope: Option<&str>, limit: usize) -> Result<Vec<NodeRow>> {
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM memory_nodes WHERE status = 'active' AND (? IS NULL OR scope = ?)
             ORDER BY rid DESC LIMIT ?",
        )
        .bind(scope)
        .bind(scope)
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await?;
        let mut rows = self.load_nodes(&ids, false).await?;
        rows.sort_by_key(|r| std::cmp::Reverse(r.created_at));
        Ok(rows)
    }

    /// Uzly podle krátkého id `[m:xxxxxx]` (posledních 6 znaků ULID, bez ohledu na velikost).
    pub async fn find_short(&self, short: &str, any_status: bool) -> Result<Vec<NodeRow>> {
        let ids: Vec<String> =
            sqlx::query_scalar("SELECT id FROM memory_nodes WHERE substr(id, -6) = ?")
                .bind(short.trim().to_ascii_uppercase())
                .fetch_all(&self.pool)
                .await?;
        self.load_nodes(&ids, any_status).await
    }

    /// Plné id, krátké id nebo `[m:xxxxxx]` → uzel (krátké jen když je jednoznačné).
    pub async fn resolve(&self, raw: &str, any_status: bool) -> Result<Option<NodeRow>> {
        let id = raw.trim().trim_start_matches('[').trim_end_matches(']');
        let id = id.strip_prefix("m:").unwrap_or(id).to_ascii_uppercase();
        if id.len() > 6 {
            let mut rows = self.load_nodes(&[id], any_status).await?;
            return Ok(rows.pop());
        }
        let mut rows = self.find_short(&id, any_status).await?;
        Ok(if rows.len() == 1 { rows.pop() } else { None })
    }

    /// Hrany uzlu oběma směry: (src, dst, kind, weight).
    pub async fn edges_of(&self, id: &str) -> Result<Vec<(String, String, String, f64)>> {
        let rows = sqlx::query(
            "SELECT src, dst, kind, weight FROM memory_edges WHERE src = ? OR dst = ?
             ORDER BY kind, weight DESC",
        )
        .bind(id)
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3)))
            .collect())
    }

    pub async fn get(&self, id: &str) -> Result<Option<NodeRow>> {
        let rows = self.load_nodes(&[id.to_string()], true).await?;
        Ok(rows.into_iter().next())
    }

    /// Uzly podle id (`any_status` = i nahrazené / archivované).
    pub(crate) async fn load_nodes(
        &self,
        ids: &[String],
        any_status: bool,
    ) -> Result<Vec<NodeRow>> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let rows = sqlx::query(
            "SELECT id, kind, scope, content, summary, importance, confidence, strength, valence,
                    pinned, status, created_at, session_id
             FROM memory_nodes WHERE id IN (SELECT value FROM json_each(?))
               AND (? OR status = 'active')",
        )
        .bind(serde_json::to_string(ids)?)
        .bind(any_status)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| NodeRow {
                id: r.get(0),
                kind: r.get(1),
                scope: r.get(2),
                content: r.get(3),
                summary: r.get(4),
                importance: r.get(5),
                confidence: r.get(6),
                strength: r.get(7),
                valence: r.get(8),
                pinned: r.get::<i64, _>(9) != 0,
                status: r.get(10),
                created_at: parse_ts(&r.get::<String, _>(11)),
                session_id: r.get(12),
            })
            .collect())
    }
}
