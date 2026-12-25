//! Knowledge base (docs/06 kap. 8): dokumenty uživatele – soubory projektu, poznámky, kód,
//! stažené weby. Na rozdíl od NCM se nezapisuje sama z práce agenta: dokumenty přidává uživatel
//! (`golem kb add`), agent v nich hledá nástrojem `kb` a cituje `[kb:<id>]`.
//!
//! - úseky podle struktury ([`chunk`]), ke každému kontext „Název › Nadpis“ (embedding i fulltext
//!   ho vidí – levná varianta contextual retrieval, bez volání modelu),
//! - verze: stejný zdroj s jiným obsahem nahradí úseky a zvýší `version`, stejný obsah nic nedělá,
//! - vyhledávání: vektory + BM25 sloučené přes RRF, nejvýš `per_doc` úseků z dokumentu,
//!   do rozpočtu tokenů,
//! - obsah z webu nese `trust = web`: výsledky s ním označí výstup nástroje jako nedůvěryhodný.

pub mod chunk;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use chrono::Utc;
use golem_llm::{EmbedKind, Embedder, LlmError, Reranker};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};

pub use chunk::{Chunk, DocFormat, title_of};

use crate::anyhow_like::Result;
use crate::index::{VectorIndex, from_blob, to_blob};
use crate::recall::{fts_query, short_id};

/// Malá dávka: na procesoru trvá úsek i dvě vteřiny a dotaz paměti čeká, až dávka doběhne.
const EMBED_BATCH: usize = 4;
/// RRF: skóre = Σ 1 / (K + pořadí).
const RRF_K: f64 = 60.0;
/// Kolik dotazů najednou nejvýš (každý stojí jedno čtení rerankerem).
pub const MAX_QUERIES: usize = 4;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct KbConfig {
    /// Největší úsek v tokenech.
    pub chunk_tokens: usize,
    /// Výchozí počet výsledků hledání.
    pub search_k: usize,
    /// Rozpočet tokenů výsledků (nástroj `kb`).
    pub token_budget: usize,
    /// Nejvýš tolik úseků z jednoho dokumentu ve výsledcích.
    pub per_doc: usize,
    /// Kolik nejlepších kandidátů přeřadí reranker (když běží); 0 = nikdy.
    pub rerank_candidates: usize,
}

impl Default for KbConfig {
    fn default() -> Self {
        Self {
            chunk_tokens: 350,
            search_k: 5,
            token_budget: 2500,
            per_doc: 3,
            rerank_candidates: 20,
        }
    }
}

/// Dokument k přidání (text už převedený: HTML → Markdown).
#[derive(Debug, Clone)]
pub struct NewDocument {
    pub source: String,
    /// `file` | `url`
    pub source_kind: String,
    pub scope: String,
    pub title: String,
    pub format: DocFormat,
    pub text: String,
    /// `local` | `web`
    pub trust: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum AddOutcome {
    Added {
        id: String,
        chunks: usize,
    },
    Updated {
        id: String,
        version: i64,
        chunks: usize,
    },
    Unchanged {
        id: String,
    },
}

impl AddOutcome {
    pub fn id(&self) -> &str {
        match self {
            Self::Added { id, .. } | Self::Updated { id, .. } | Self::Unchanged { id } => id,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DocRow {
    pub id: String,
    pub short: String,
    pub source: String,
    pub source_kind: String,
    pub scope: String,
    pub title: String,
    pub format: String,
    pub version: i64,
    pub bytes: i64,
    pub trust: String,
    pub chunks: i64,
    pub updated_at: String,
}

/// Nalezený úsek.
#[derive(Debug, Clone, Serialize)]
pub struct KbHit {
    pub id: String,
    pub short: String,
    pub doc_id: String,
    pub title: String,
    pub source: String,
    pub trust: String,
    pub context: String,
    pub content: String,
    pub start_line: i64,
    pub end_line: i64,
    pub score: f64,
    /// Skóre rerankeru (jen u kandidátů, které četl).
    pub rerank: Option<f32>,
    /// Odkud kandidát přišel: `vec`, `bm25`, `exact`.
    pub via: Vec<&'static str>,
}

impl KbHit {
    /// `[kb:ABC123] Název › Nadpis (zdroj:12–40)` + obsah.
    pub fn render(&self) -> String {
        let ctx = if self.context.is_empty() || self.context == self.title {
            self.title.clone()
        } else if self.context.starts_with(&self.title) {
            self.context.clone()
        } else {
            format!("{} › {}", self.title, self.context)
        };
        format!(
            "[kb:{}] {ctx} ({}:{}–{})\n{}",
            self.short, self.source, self.start_line, self.end_line, self.content
        )
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct KbSearch {
    pub hits: Vec<KbHit>,
    pub candidates: usize,
    pub embed_ms: f64,
    /// 0 = reranker neběžel (vypnutý, nedostupný nebo nestihl limit).
    pub rerank_ms: f64,
    /// Proč reranker neodpověděl.
    pub rerank_error: Option<String>,
    pub total_ms: f64,
}

impl KbSearch {
    /// Obsahuje výsledek z webu (nedůvěryhodný obsah)?
    pub fn tainted(&self) -> bool {
        self.hits.iter().any(|h| h.trust != "local")
    }
}

pub struct KnowledgeBase {
    pool: SqlitePool,
    embedder: Option<Arc<dyn Embedder>>,
    reranker: Option<Arc<dyn Reranker>>,
    index: RwLock<VectorIndex>,
    cfg: KbConfig,
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn embed_text(title: &str, c: &Chunk) -> String {
    passage_text(title, &c.context, &c.content)
}

/// Úsek s názvem a nadpisem, jak ho čte embedding i reranker.
fn passage_text(title: &str, context: &str, content: &str) -> String {
    if context.is_empty() {
        format!("{title}\n{content}")
    } else {
        format!("{title} › {context}\n{content}")
    }
}

/// Názvy a čísla z dotazu jako přesné fráze FTS5 (`verify_on_stop` → „verify on stop“ za sebou).
fn exact_query(text: &str) -> Option<String> {
    let mut out: Vec<String> = vec![];
    for w in text.split_whitespace() {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric());
        let joined = w.contains(['_', '-', '.', '/', ':']);
        let number = w.contains(|c: char| c.is_ascii_digit());
        if w.chars().count() < 3 || !(joined || number) {
            continue;
        }
        let phrase = format!("\"{}\"", w.replace('"', " "));
        if !out.contains(&phrase) {
            out.push(phrase);
        }
    }
    (!out.is_empty()).then(|| out.join(" OR "))
}

/// Seznam scope jako JSON pro `json_each` (prázdný = všechny).
fn scope_json(scopes: &[String]) -> String {
    serde_json::to_string(scopes).unwrap_or_else(|_| "[]".into())
}

impl KnowledgeBase {
    /// Otevře KB; vektory aktuálního embedding modelu se načtou do RAM.
    pub async fn open(
        pool: SqlitePool,
        embedder: Option<Arc<dyn Embedder>>,
        cfg: KbConfig,
    ) -> Result<Self> {
        let mut index = VectorIndex::new(0);
        if let Some(e) = &embedder {
            let rows = sqlx::query(
                "SELECT v.chunk_id, v.vec FROM kb_vectors v
                 JOIN kb_chunks c ON c.id = v.chunk_id JOIN kb_documents d ON d.id = c.doc_id
                 WHERE v.model = ? AND d.status = 'active'",
            )
            .bind(e.model_id())
            .fetch_all(&pool)
            .await?;
            for r in rows {
                index.upsert(&r.get::<String, _>(0), &from_blob(&r.get::<Vec<u8>, _>(1)));
            }
        }
        Ok(Self {
            pool,
            embedder,
            reranker: None,
            index: RwLock::new(index),
            cfg,
        })
    }

    /// Přesnější řazení výsledků; bez něj (nebo při jeho výpadku) platí pořadí RRF.
    pub fn with_reranker(mut self, reranker: Option<Arc<dyn Reranker>>) -> Self {
        self.reranker = reranker;
        self
    }

    pub fn config(&self) -> &KbConfig {
        &self.cfg
    }

    pub fn indexed(&self) -> usize {
        self.index.read().map(|i| i.len()).unwrap_or(0)
    }

    /// Přidá dokument, nebo ho aktualizuje (stejný zdroj a scope s jiným obsahem = nová verze).
    /// Vektory se počítají hned; nedostupný embedding server přidání nezastaví (doplní je
    /// [`reembed_missing`](Self::reembed_missing)).
    pub async fn add(&self, doc: NewDocument) -> Result<AddOutcome> {
        let (out, pairs) = self.store(doc).await?;
        // výpadek embeddingu: úseky zůstanou bez vektoru, najde je fulltext
        let _ = self.embed_and_store(&pairs, self.embedder.as_ref()).await;
        Ok(out)
    }

    /// Jako [`add`](Self::add), ale bez vektorů: při importu se dopočítají najednou.
    pub async fn add_text(&self, doc: NewDocument) -> Result<AddOutcome> {
        Ok(self.store(doc).await?.0)
    }

    /// Uloží text; vrátí i úseky, které potřebují vektor.
    async fn store(&self, doc: NewDocument) -> Result<(AddOutcome, Vec<(String, String)>)> {
        // změna dělení (algoritmus, velikost úseku) = nová verze, i když text zůstal
        let mut h = blake3::Hasher::new();
        h.update(format!("{}:{}\n", chunk::CHUNKER_VERSION, self.cfg.chunk_tokens).as_bytes());
        h.update(doc.text.as_bytes());
        let hash = h.finalize().to_hex().to_string();
        let existing = sqlx::query(
            "SELECT id, hash, version, status FROM kb_documents WHERE source = ? AND scope = ?",
        )
        .bind(&doc.source)
        .bind(&doc.scope)
        .fetch_optional(&self.pool)
        .await?;
        if let Some(r) = &existing
            && r.get::<String, _>(1) == hash
            && r.get::<String, _>(3) == "active"
        {
            return Ok((AddOutcome::Unchanged { id: r.get(0) }, vec![]));
        }
        let text = golem_types::redact::redact(&doc.text);
        let chunks = chunk::chunk(&text, &doc.format, self.cfg.chunk_tokens);
        if chunks.is_empty() {
            return Err(format!("dokument {} je prázdný", doc.source).into());
        }
        let ts = now();
        let mut tx = self.pool.begin().await?;
        let (doc_id, version, old_chunks) = match &existing {
            Some(r) => {
                let id: String = r.get(0);
                let old: Vec<String> =
                    sqlx::query_scalar("SELECT id FROM kb_chunks WHERE doc_id = ?")
                        .bind(&id)
                        .fetch_all(&mut *tx)
                        .await?;
                sqlx::query("DELETE FROM kb_chunks WHERE doc_id = ?")
                    .bind(&id)
                    .execute(&mut *tx)
                    .await?;
                let version = r.get::<i64, _>(2) + 1;
                sqlx::query(
                    "UPDATE kb_documents SET title = ?, format = ?, version = ?, hash = ?, bytes = ?,
                         trust = ?, status = 'active', updated_at = ? WHERE id = ?",
                )
                .bind(&doc.title)
                .bind(doc.format.as_str())
                .bind(version)
                .bind(&hash)
                .bind(doc.text.len() as i64)
                .bind(&doc.trust)
                .bind(&ts)
                .bind(&id)
                .execute(&mut *tx)
                .await?;
                (id, version, old)
            }
            None => {
                let id = golem_types::MemoryId::new().0;
                sqlx::query(
                    "INSERT INTO kb_documents (id, source, source_kind, scope, title, format, hash,
                         bytes, trust, created_at, updated_at)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(&id)
                .bind(&doc.source)
                .bind(&doc.source_kind)
                .bind(&doc.scope)
                .bind(&doc.title)
                .bind(doc.format.as_str())
                .bind(&hash)
                .bind(doc.text.len() as i64)
                .bind(&doc.trust)
                .bind(&ts)
                .bind(&ts)
                .execute(&mut *tx)
                .await?;
                (id, 1, vec![])
            }
        };
        let mut ids = Vec::with_capacity(chunks.len());
        for (ord, c) in chunks.iter().enumerate() {
            let id = golem_types::MemoryId::new().0;
            sqlx::query(
                "INSERT INTO kb_chunks (id, doc_id, ord, context, content, start_line, end_line, tokens)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&id)
            .bind(&doc_id)
            .bind(ord as i64)
            .bind(&c.context)
            .bind(&c.content)
            .bind(c.start_line as i64)
            .bind(c.end_line as i64)
            .bind(crate::estimate_tokens(&c.content) as i64)
            .execute(&mut *tx)
            .await?;
            ids.push(id);
        }
        tx.commit().await?;
        if let Ok(mut ix) = self.index.write() {
            for id in &old_chunks {
                ix.remove(id);
            }
        }
        let pairs: Vec<(String, String)> = ids
            .iter()
            .cloned()
            .zip(chunks.iter().map(|c| embed_text(&doc.title, c)))
            .collect();
        let out = if existing.is_some() {
            AddOutcome::Updated {
                id: doc_id,
                version,
                chunks: ids.len(),
            }
        } else {
            AddOutcome::Added {
                id: doc_id,
                chunks: ids.len(),
            }
        };
        Ok((out, pairs))
    }

    async fn embed_and_store(&self, pairs: &[(String, String)], embedder: Option<&Arc<dyn Embedder>>) -> Result<usize> {
        let Some(e) = embedder else {
            return Ok(0);
        };
        let model = e.model_id();
        let mut done = 0;
        for batch in pairs.chunks(EMBED_BATCH) {
            let texts: Vec<String> = batch.iter().map(|(_, t)| t.clone()).collect();
            let vecs = e.embed(&texts, EmbedKind::Document).await?;
            for ((id, _), v) in batch.iter().zip(vecs) {
                sqlx::query(
                    "INSERT OR REPLACE INTO kb_vectors (chunk_id, model, dim, vec) VALUES (?, ?, ?, ?)",
                )
                .bind(id)
                .bind(&model)
                .bind(v.len() as i64)
                .bind(to_blob(&v))
                .execute(&self.pool)
                .await?;
                if let Ok(mut ix) = self.index.write() {
                    ix.upsert(id, &v);
                }
                done += 1;
            }
        }
        Ok(done)
    }

    /// Úseky aktivních dokumentů bez vektoru aktuálního modelu.
    pub async fn missing_vectors(&self) -> Result<i64> {
        let model = self
            .embedder
            .as_ref()
            .map(|e| e.model_id())
            .unwrap_or_default();
        Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM kb_chunks c JOIN kb_documents d ON d.id = c.doc_id
             WHERE d.status = 'active' AND NOT EXISTS
               (SELECT 1 FROM kb_vectors v WHERE v.chunk_id = c.id AND v.model = ?)",
        )
        .bind(model)
        .fetch_one(&self.pool)
        .await?)
    }

    /// Doplní chybějící vektory (výpadek embeddingu, změna modelu).
    pub async fn reembed_missing(&self, max: usize) -> Result<usize> {
        self.reembed_with(self.embedder.as_ref(), max).await
    }

    /// Jako [`reembed_missing`](Self::reembed_missing), ale přes jiný server se stejným modelem.
    pub async fn reembed_with(&self, embedder: Option<&Arc<dyn Embedder>>, max: usize) -> Result<usize> {
        let Some(e) = embedder else {
            return Ok(0);
        };
        let rows = sqlx::query(
            "SELECT c.id, d.title, c.context, c.content FROM kb_chunks c
             JOIN kb_documents d ON d.id = c.doc_id
             WHERE d.status = 'active' AND NOT EXISTS
               (SELECT 1 FROM kb_vectors v WHERE v.chunk_id = c.id AND v.model = ?)
             ORDER BY c.rid LIMIT ?",
        )
        .bind(e.model_id())
        .bind(max as i64)
        .fetch_all(&self.pool)
        .await?;
        let pairs: Vec<(String, String)> = rows
            .iter()
            .map(|r| {
                let c = Chunk {
                    context: r.get(2),
                    content: r.get(3),
                    start_line: 0,
                    end_line: 0,
                };
                (r.get(0), embed_text(&r.get::<String, _>(1), &c))
            })
            .collect();
        self.embed_and_store(&pairs, embedder).await
    }

    /// Odebere dokument (úseky, vektory i fulltext se smažou s ním).
    pub async fn remove(&self, doc_id: &str) -> Result<bool> {
        let chunks: Vec<String> = sqlx::query_scalar("SELECT id FROM kb_chunks WHERE doc_id = ?")
            .bind(doc_id)
            .fetch_all(&self.pool)
            .await?;
        let n = sqlx::query("DELETE FROM kb_documents WHERE id = ?")
            .bind(doc_id)
            .execute(&self.pool)
            .await?
            .rows_affected();
        if let Ok(mut ix) = self.index.write() {
            for c in &chunks {
                ix.remove(c);
            }
        }
        Ok(n > 0)
    }

    /// Dokumenty (nejnověji změněné první); `scopes` prázdné = všechny.
    pub async fn list(&self, scopes: &[String]) -> Result<Vec<DocRow>> {
        let rows = sqlx::query(
            "SELECT d.id, d.source, d.source_kind, d.scope, d.title, d.format, d.version, d.bytes,
                    d.trust, (SELECT COUNT(*) FROM kb_chunks c WHERE c.doc_id = d.id), d.updated_at
             FROM kb_documents d
             WHERE d.status = 'active'
               AND (? = '[]' OR d.scope IN (SELECT value FROM json_each(?)))
             ORDER BY d.updated_at DESC",
        )
        .bind(scope_json(scopes))
        .bind(scope_json(scopes))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|r| {
                let id: String = r.get(0);
                DocRow {
                    short: short_id(&id).to_string(),
                    id,
                    source: r.get(1),
                    source_kind: r.get(2),
                    scope: r.get(3),
                    title: r.get(4),
                    format: r.get(5),
                    version: r.get(6),
                    bytes: r.get(7),
                    trust: r.get(8),
                    chunks: r.get(9),
                    updated_at: r.get(10),
                }
            })
            .collect())
    }

    /// Dokument podle plného nebo krátkého id (`kb:` předpona a závorky se ignorují), nebo
    /// podle zdroje; krátké id jen když je jednoznačné.
    pub async fn resolve_doc(&self, raw: &str) -> Result<Option<DocRow>> {
        let all = self.list(&[]).await?;
        let key = raw.trim().trim_start_matches('[').trim_end_matches(']');
        let key = key.strip_prefix("kb:").unwrap_or(key);
        let up = key.to_ascii_uppercase();
        let mut found: Vec<DocRow> = all
            .into_iter()
            .filter(|d| d.id == up || d.source == key || (up.len() == 6 && d.short == up))
            .collect();
        Ok(if found.len() == 1 { found.pop() } else { None })
    }

    async fn hits_for(&self, ids: &[String], scopes: &[String]) -> Result<Vec<KbHit>> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let rows = sqlx::query(
            "SELECT c.id, c.doc_id, d.title, d.source, d.trust, c.context, c.content, c.start_line,
                    c.end_line
             FROM kb_chunks c JOIN kb_documents d ON d.id = c.doc_id
             WHERE c.id IN (SELECT value FROM json_each(?)) AND d.status = 'active'
               AND (? = '[]' OR d.scope IN (SELECT value FROM json_each(?)))",
        )
        .bind(serde_json::to_string(ids)?)
        .bind(scope_json(scopes))
        .bind(scope_json(scopes))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|r| {
                let id: String = r.get(0);
                KbHit {
                    short: short_id(&id).to_string(),
                    id,
                    doc_id: r.get(1),
                    title: r.get(2),
                    source: r.get(3),
                    trust: r.get(4),
                    context: r.get(5),
                    content: r.get(6),
                    start_line: r.get(7),
                    end_line: r.get(8),
                    score: 0.0,
                    rerank: None,
                    via: vec![],
                }
            })
            .collect())
    }

    /// Hybridní hledání: vektory ∪ BM25 → RRF → nejvýš `per_doc` z dokumentu → `k` do rozpočtu.
    pub async fn search(&self, query: &str, scopes: &[String], k: usize) -> Result<KbSearch> {
        self.search_many(&[query.to_string()], scopes, k).await
    }

    /// Hledání s víc dotazy najednou: části otázky, jejichž odpovědi leží v různých dokumentech
    /// (multi-hop). Výsledky se berou střídavě, takže každá část dostane své nejlepší úseky; součet
    /// pořadí i společné řazení podle rerankeru vyšly v měření hůř (eval/reports/F3-blok11.md).
    pub async fn search_many(
        &self,
        queries: &[String],
        scopes: &[String],
        k: usize,
    ) -> Result<KbSearch> {
        let t0 = Instant::now();
        let mut out = KbSearch::default();
        let mut asked: Vec<String> = vec![];
        for q in queries.iter().map(|q| q.trim()).filter(|q| !q.is_empty()) {
            if asked.len() < MAX_QUERIES && !asked.iter().any(|a| a.eq_ignore_ascii_case(q)) {
                asked.push(q.to_string());
            }
        }
        let vecs = match &self.embedder {
            Some(e) if !asked.is_empty() => {
                let t = Instant::now();
                let v = e.embed(&asked, EmbedKind::Query).await.unwrap_or_default();
                out.embed_ms = t.elapsed().as_secs_f64() * 1000.0;
                v
            }
            _ => vec![],
        };
        let mut lists = vec![];
        for (i, q) in asked.iter().enumerate() {
            lists.push(self.candidates(q, vecs.get(i), scopes).await?);
        }
        for (q, list) in asked.iter().zip(&mut lists) {
            match self.rerank(q, list).await {
                Ok(ms) => out.rerank_ms += ms,
                Err(e) => {
                    out.rerank_error = Some(e.to_string());
                    break;
                }
            }
        }
        let mut hits: Vec<KbHit> = vec![];
        let mut seen = HashSet::new();
        let longest = lists.iter().map(Vec::len).max().unwrap_or(0);
        for i in 0..longest {
            for h in lists.iter().filter_map(|l| l.get(i)) {
                if seen.insert(h.id.clone()) {
                    hits.push(h.clone());
                }
            }
        }
        out.candidates = hits.len();
        let k = if k == 0 { self.cfg.search_k } else { k };
        let mut per_doc: HashMap<String, usize> = HashMap::new();
        let mut used = 0;
        for h in hits {
            let n = per_doc.entry(h.doc_id.clone()).or_default();
            if *n >= self.cfg.per_doc {
                continue;
            }
            let t = crate::estimate_tokens(&h.content) + 20;
            if used + t > self.cfg.token_budget && !out.hits.is_empty() {
                continue;
            }
            *n += 1;
            used += t;
            out.hits.push(h);
            if out.hits.len() >= k {
                break;
            }
        }
        out.total_ms = t0.elapsed().as_secs_f64() * 1000.0;
        Ok(out)
    }

    /// Kandidáti jednoho dotazu seřazení podle RRF.
    async fn candidates(
        &self,
        query: &str,
        vec: Option<&Vec<f32>>,
        scopes: &[String],
    ) -> Result<Vec<KbHit>> {
        let mut score: HashMap<String, (f64, Vec<&'static str>)> = HashMap::new();
        if let Some(q) = vec {
            let near = self
                .index
                .read()
                .map(|i| i.search(q, 60))
                .unwrap_or_default();
            for (rank, (id, sim)) in near.into_iter().enumerate() {
                if sim < 0.3 {
                    break;
                }
                let s = score.entry(id).or_insert((0.0, vec![]));
                s.0 += 1.0 / (RRF_K + rank as f64 + 1.0);
                s.1.push("vec");
            }
        }
        // fulltext; přesné názvy (`verify_on_stop`, `7702`, `--fit`) zvlášť, ve slovech dotazu
        // by z nich zbyl jen začátek
        let queries = [("bm25", fts_query(query)), ("exact", exact_query(query))];
        for (via, q) in queries {
            let Some(q) = q else { continue };
            for (rank, id) in self.fulltext(&q, scopes).await?.into_iter().enumerate() {
                let s = score.entry(id).or_insert((0.0, vec![]));
                s.0 += 1.0 / (RRF_K + rank as f64 + 1.0);
                s.1.push(via);
            }
        }
        let ids: Vec<String> = score.keys().cloned().collect();
        let mut hits = self.hits_for(&ids, scopes).await?;
        for h in &mut hits {
            if let Some((s, via)) = score.get(&h.id) {
                h.score = *s;
                h.via = via.clone();
            }
        }
        // stejné skóre řadit pevně, ať hledání vrací pokaždé totéž
        hits.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.id.cmp(&b.id)));
        Ok(hits)
    }

    /// Id úseků podle BM25 (nejvýš 60).
    async fn fulltext(&self, q: &str, scopes: &[String]) -> Result<Vec<String>> {
        Ok(sqlx::query_scalar(
            "SELECT c.id FROM kb_fts JOIN kb_chunks c ON c.rid = kb_fts.rowid
             JOIN kb_documents d ON d.id = c.doc_id
             WHERE kb_fts MATCH ? AND d.status = 'active'
               AND (? = '[]' OR d.scope IN (SELECT value FROM json_each(?)))
             ORDER BY bm25(kb_fts, 1.0, 0.6) LIMIT 60",
        )
        .bind(q)
        .bind(scope_json(scopes))
        .bind(scope_json(scopes))
        .fetch_all(&self.pool)
        .await?)
    }

    /// Přeřadí nejlepší kandidáty podle rerankeru; ostatní zůstanou za nimi. Vrací čas (ms);
    /// 0 = reranker není nebo nemá co řadit. Při chybě se pořadí nezmění.
    async fn rerank(&self, query: &str, hits: &mut [KbHit]) -> std::result::Result<f64, LlmError> {
        let n = self.cfg.rerank_candidates.min(hits.len());
        let Some(r) = self.reranker.as_ref().filter(|_| n > 1) else {
            return Ok(0.0);
        };
        let t = Instant::now();
        let docs: Vec<String> = hits[..n]
            .iter()
            .map(|h| passage_text(&h.title, &h.context, &h.content))
            .collect();
        let scores = r.rerank(query, &docs).await?;
        if scores.len() != n {
            return Err(LlmError::Protocol(format!(
                "reranker vrátil {} skóre místo {n}",
                scores.len()
            )));
        }
        for (h, s) in hits.iter_mut().zip(scores) {
            h.rerank = Some(s);
        }
        let key = |h: &KbHit| h.rerank.unwrap_or(f32::MIN);
        hits[..n].sort_by(|a, b| key(b).total_cmp(&key(a)));
        Ok(t.elapsed().as_secs_f64() * 1000.0)
    }

    /// Úsek podle id (plného nebo krátkého) a jeho sousedé v dokumentu (± `around`); jen
    /// v `scopes` (prázdné = všechny).
    pub async fn read(
        &self,
        raw: &str,
        around: usize,
        scopes: &[String],
    ) -> Result<Option<Vec<KbHit>>> {
        let key = raw.trim().trim_start_matches('[').trim_end_matches(']');
        let key = key.strip_prefix("kb:").unwrap_or(key).to_ascii_uppercase();
        let row = sqlx::query(
            "SELECT c.doc_id, c.ord FROM kb_chunks c JOIN kb_documents d ON d.id = c.doc_id
             WHERE d.status = 'active' AND (c.id = ? OR substr(c.id, -6) = ?)",
        )
        .bind(&key)
        .bind(&key)
        .fetch_all(&self.pool)
        .await?;
        if row.len() != 1 {
            return Ok(None);
        }
        let (doc, ord): (String, i64) = (row[0].get(0), row[0].get(1));
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM kb_chunks WHERE doc_id = ? AND ord BETWEEN ? AND ? ORDER BY ord",
        )
        .bind(&doc)
        .bind(ord - around as i64)
        .bind(ord + around as i64)
        .fetch_all(&self.pool)
        .await?;
        let mut hits = self.hits_for(&ids, scopes).await?;
        if hits.is_empty() {
            return Ok(None);
        }
        hits.sort_by_key(|h| ids.iter().position(|i| *i == h.id));
        Ok(Some(hits))
    }

    /// Osnova dokumentu: (krátké id, první řádek, poslední řádek, kontext) po úsecích.
    pub async fn outline(&self, doc_id: &str) -> Result<Vec<(String, i64, i64, String)>> {
        let rows = sqlx::query(
            "SELECT id, start_line, end_line, context FROM kb_chunks WHERE doc_id = ? ORDER BY ord",
        )
        .bind(doc_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|r| {
                let id: String = r.get(0);
                (short_id(&id).to_string(), r.get(1), r.get(2), r.get(3))
            })
            .collect())
    }

    /// Souhrn: dokumenty, úseky, vektory, podle scope.
    pub async fn stats(&self) -> Result<Value> {
        let docs: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM kb_documents WHERE status = 'active'")
                .fetch_one(&self.pool)
                .await?;
        let chunks: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM kb_chunks c JOIN kb_documents d ON d.id = c.doc_id
             WHERE d.status = 'active'",
        )
        .fetch_one(&self.pool)
        .await?;
        let rows = sqlx::query(
            "SELECT scope, COUNT(*) FROM kb_documents WHERE status = 'active' GROUP BY scope",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut by = serde_json::Map::new();
        for r in rows {
            by.insert(r.get::<String, _>(0), json!(r.get::<i64, _>(1)));
        }
        Ok(json!({
            "documents": docs,
            "chunks": chunks,
            "indexed": self.indexed(),
            "missing_vectors": self.missing_vectors().await?,
            "scope": by,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_names_become_phrases() {
        assert_eq!(
            exact_query("Co dělá verify_on_stop na portu 7702?").unwrap(),
            "\"verify_on_stop\" OR \"7702\""
        );
        assert_eq!(exact_query("(--fit-target)").unwrap(), "\"fit-target\"");
        assert_eq!(exact_query("Jak zálohovat data?"), None);
        assert!(!exact_query("a\"b_c").unwrap().contains("a\"b"));
    }
}
