//! Konsolidace NCM – „spánek“ (docs/06 kap. 7). Spouští ji démon při nečinnosti podle
//! `[memory] consolidation_cron` nebo ručně `golem memory consolidate`.
//!
//! 1. **Re-embedding**: aktivní vzpomínky bez vektoru aktuálního modelu (zápis při nedostupném
//!    embedding serveru, import, výměna modelu) dostanou vektor.
//! 2. **Shlukování** nových vzpomínek (od poslední konsolidace) v rámci scope podle podobnosti
//!    vektorů (hladově k nejbližšímu centroidu, práh `cluster_threshold`).
//! 3. **Abstrakce 2. řádu**: shluk ≥ `min_cluster` → model (`prompts/memory/consolidate.md`) →
//!    reflexe (`kind = reflection`) s hranami `derived_from` na zdroje; zdroj se konsoliduje jednou.
//! 4. **Rozpory**, které model ve shluku najde → hrany `contradicts` + seznam pro uživatele.
//! 5. **Rozklad**: stará, málo důležitá a dlouho nepoužitá vzpomínka (ACT-R aktivace pod prahem)
//!    → `archived` (z vybavování zmizí, z disku ne). Nikdy připnuté, preference ani reflexe.
//!
//! Replay do Trace2Skill a datasetů Trenažéru přijde s F4/F5 (zatím jen v reportu kandidáti).

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use golem_llm::EmbedKind;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::Row;

use crate::anyhow_like::Result;
use crate::encoder::{Encoder, clip, render};
use crate::index::to_blob;
use crate::recall::short_id;
use crate::store::{NewMemory, RememberOutcome, SqliteMemory, parse_ts};
use crate::{EdgeKind, MemoryKind, base_level_activation};

pub const DEFAULT_CONSOLIDATE: &str = include_str!("../../../prompts/memory/consolidate.md");
const MAX_REFLECTIONS: usize = 2;
/// Podobnost, nad kterou je druhá reflexe téhož shluku jen přeformulováním první. Změřeno
/// na Qwen3 (F3 blok 3): překrývající se dvojice 0,79, různé poznatky k témuž tématu 0,58.
const SAME_REFLECTION: f32 = 0.75;
const MAX_REFLECTION_CONFIDENCE: f32 = 0.8;
const EMBED_BATCH: usize = 16;

/// Parametry konsolidace (`[memory]` v `config/golem.toml`, klíče `consolidation_*`, `decay_*`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ConsolidateOptions {
    /// Vzpomínky od tohoto času (výchozí: poslední konsolidace, nejdál `lookback_days`).
    #[serde(skip)]
    pub since: Option<DateTime<Utc>>,
    /// Jen ukázat plán: bez modelu a bez zápisu.
    #[serde(skip)]
    pub dry_run: bool,
    #[serde(rename = "consolidation_lookback_days")]
    pub lookback_days: i64,
    #[serde(rename = "consolidation_cluster_threshold")]
    pub cluster_threshold: f32,
    #[serde(rename = "consolidation_min_cluster")]
    pub min_cluster: usize,
    #[serde(rename = "consolidation_max_cluster")]
    pub max_cluster: usize,
    #[serde(rename = "consolidation_max_clusters")]
    pub max_clusters: usize,
    #[serde(rename = "decay_min_age_days")]
    pub decay_min_age_days: i64,
    #[serde(rename = "decay_max_importance")]
    pub decay_max_importance: f64,
    /// ACT-R práh: −7 ≈ jediný přístup před 14 dny (d = 0,5).
    #[serde(rename = "decay_activation")]
    pub decay_activation: f64,
}

impl Default for ConsolidateOptions {
    fn default() -> Self {
        Self {
            since: None,
            dry_run: false,
            lookback_days: 7,
            cluster_threshold: 0.6,
            min_cluster: 3,
            max_cluster: 12,
            max_clusters: 10,
            decay_min_age_days: 30,
            decay_max_importance: 0.35,
            decay_activation: -7.0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Cluster {
    pub scope: String,
    pub ids: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Contradiction {
    pub ids: Vec<String>,
    pub description: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ConsolidationReport {
    pub since: Option<DateTime<Utc>>,
    pub dry_run: bool,
    /// Vzpomínky bez vektoru aktuálního modelu (při dry-run) / doplněné vektory.
    pub missing_vectors: usize,
    pub reembedded: usize,
    pub clusters: Vec<Cluster>,
    pub reflections: Vec<String>,
    pub reinforced: Vec<String>,
    /// Zahozené reflexe (slabé, z jedné vzpomínky, na sporném zdroji, duplicitní).
    pub skipped: usize,
    pub contradictions: Vec<Contradiction>,
    pub archived: Vec<String>,
    pub llm_calls: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Reflection {
    content: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    importance: f32,
    #[serde(default)]
    confidence: f32,
    #[serde(default)]
    derived_from: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Reflections {
    #[serde(default)]
    reflections: Vec<Reflection>,
    #[serde(default)]
    contradictions: Vec<Contradiction>,
}

fn reflections_schema() -> Value {
    json!({
        "type": "object",
        "required": ["reflections", "contradictions"],
        "additionalProperties": false,
        "properties": {
            "reflections": {"type": "array", "maxItems": MAX_REFLECTIONS, "items": {
                "type": "object",
                "required": ["content", "kind", "importance", "confidence", "derived_from"],
                "additionalProperties": false,
                "properties": {
                    "content": {"type": "string"},
                    "kind": {"enum": ["semantic", "procedural", "preference"]},
                    "importance": {"type": "number"},
                    "confidence": {"type": "number"},
                    "derived_from": {"type": "array", "items": {"type": "string"}}
                }
            }},
            "contradictions": {"type": "array", "maxItems": 5, "items": {
                "type": "object",
                "required": ["ids", "description"],
                "additionalProperties": false,
                "properties": {
                    "ids": {"type": "array", "items": {"type": "string"}},
                    "description": {"type": "string"}
                }
            }}
        }
    })
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn normalized(v: &[f32]) -> Vec<f32> {
    let n = dot(v, v).sqrt();
    if n > 0.0 {
        v.iter().map(|x| x / n).collect()
    } else {
        v.to_vec()
    }
}

/// Hladové shlukování k nejbližšímu centroidu (vektory normalizované, pořadí = čas vzniku).
pub fn cluster_vectors(items: &[(String, Vec<f32>)], threshold: f32) -> Vec<Vec<String>> {
    let mut clusters: Vec<(Vec<f32>, Vec<String>)> = vec![];
    for (id, v) in items {
        let best = clusters
            .iter()
            .enumerate()
            .map(|(i, (sum, _))| (i, dot(&normalized(sum), v)))
            .filter(|(_, s)| *s >= threshold)
            .max_by(|a, b| a.1.total_cmp(&b.1));
        match best {
            Some((i, _)) => {
                let (sum, ids) = &mut clusters[i];
                for (s, x) in sum.iter_mut().zip(v) {
                    *s += x;
                }
                ids.push(id.clone());
            }
            None => clusters.push((v.clone(), vec![id.clone()])),
        }
    }
    clusters.into_iter().map(|(_, ids)| ids).collect()
}

/// Mapování krátkých id z odpovědi modelu (`A1B2C3`, `m:A1B2C3`, `[m:…]`, celé ULID) na id shluku.
fn resolve_ids(raw: &[String], cluster: &[String]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for r in raw {
        let r = r.trim().trim_start_matches('[').trim_end_matches(']');
        let r = r.strip_prefix("m:").unwrap_or(r).to_ascii_uppercase();
        if let Some(id) = cluster
            .iter()
            .find(|id| id.eq_ignore_ascii_case(&r) || short_id(id).eq_ignore_ascii_case(&r))
            && !out.contains(id)
        {
            out.push(id.clone());
        }
    }
    out
}

impl SqliteMemory {
    /// Kolik aktivních vzpomínek nemá vektor aktuálního modelu.
    pub async fn missing_vectors(&self) -> Result<usize> {
        let Some(e) = &self.embedder else {
            return Ok(0);
        };
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM memory_nodes n WHERE n.status = 'active' AND NOT EXISTS
               (SELECT 1 FROM memory_vectors v WHERE v.node_id = n.id AND v.model = ?)",
        )
        .bind(e.model_id())
        .fetch_one(&self.pool)
        .await?;
        Ok(n as usize)
    }

    /// Doplní vektory aktivním vzpomínkám bez vektoru aktuálního modelu (nejvýš `max`).
    pub async fn reembed_missing(&self, max: usize) -> Result<usize> {
        let Some(e) = self.embedder.clone() else {
            return Ok(0);
        };
        let model = e.model_id();
        let rows = sqlx::query(
            "SELECT n.id, n.content, n.summary FROM memory_nodes n WHERE n.status = 'active' AND NOT EXISTS
               (SELECT 1 FROM memory_vectors v WHERE v.node_id = n.id AND v.model = ?)
             ORDER BY n.rid LIMIT ?",
        )
        .bind(&model)
        .bind(max as i64)
        .fetch_all(&self.pool)
        .await?;
        let rows: Vec<(String, String)> = rows
            .iter()
            .map(|r| {
                let summary: Option<String> = r.get(2);
                (
                    r.get(0),
                    crate::store::embed_text(&r.get::<String, _>(1), summary.as_deref()),
                )
            })
            .collect();
        let mut done = 0;
        for chunk in rows.chunks(EMBED_BATCH) {
            let texts: Vec<String> = chunk.iter().map(|(_, c)| c.clone()).collect();
            let vecs = e.embed(&texts, EmbedKind::Document).await?;
            for ((id, _), v) in chunk.iter().zip(vecs) {
                sqlx::query(
                    "INSERT OR REPLACE INTO memory_vectors (node_id, model, dim, vec) VALUES (?, ?, ?, ?)",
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

    /// Nové vzpomínky ke shlukování: aktivní epizody/fakta/postupy od `since`, které ještě
    /// nejsou zdrojem žádné reflexe a mají vektor; seskupené podle scope.
    async fn consolidation_candidates(
        &self,
        since: DateTime<Utc>,
    ) -> Result<BTreeMap<String, Vec<(String, Vec<f32>)>>> {
        let rows = sqlx::query(
            "SELECT n.id, n.scope FROM memory_nodes n
             WHERE n.status = 'active' AND n.kind IN ('episodic', 'semantic', 'procedural')
               AND n.created_at >= ?
               AND NOT EXISTS (SELECT 1 FROM memory_edges e WHERE e.dst = n.id AND e.kind = 'derived_from')
             ORDER BY n.created_at, n.rid",
        )
        .bind(since.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .fetch_all(&self.pool)
        .await?;
        let ix = self.index.read().map_err(|_| "index paměti je poškozený")?;
        let mut out: BTreeMap<String, Vec<(String, Vec<f32>)>> = BTreeMap::new();
        for r in rows {
            let id: String = r.get(0);
            let scope: String = r.get(1);
            if let Some(v) = ix.get(&id) {
                out.entry(scope).or_default().push((id, v.to_vec()));
            }
        }
        Ok(out)
    }

    /// Kandidáti na rozklad: aktivní, nepřipnuté, ne preference/reflexe, staré, málo důležité
    /// a s ACT-R aktivací (bez přístupů `retrieved`) pod prahem.
    pub async fn decay_candidates(
        &self,
        opts: &ConsolidateOptions,
        now: DateTime<Utc>,
    ) -> Result<Vec<String>> {
        let cutoff = now - Duration::days(opts.decay_min_age_days);
        let rows = sqlx::query(
            "SELECT n.id, a.at FROM memory_nodes n
             LEFT JOIN memory_access a ON a.node_id = n.id AND a.kind != 'retrieved'
             WHERE n.status = 'active' AND n.pinned = 0
               AND n.kind NOT IN ('preference', 'reflection')
               AND n.created_at < ? AND n.importance < ?",
        )
        .bind(cutoff.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .bind(opts.decay_max_importance)
        .fetch_all(&self.pool)
        .await?;
        let mut acc: BTreeMap<String, Vec<DateTime<Utc>>> = BTreeMap::new();
        for r in rows {
            let id: String = r.get(0);
            let at: Option<String> = r.get(1);
            let e = acc.entry(id).or_default();
            if let Some(at) = at {
                e.push(parse_ts(&at));
            }
        }
        let d = self.cfg.actr_decay_d;
        Ok(acc
            .into_iter()
            .filter(|(_, a)| base_level_activation(a, now, d) < opts.decay_activation)
            .map(|(id, _)| id)
            .collect())
    }
}

/// Spánek: re-embedding → shluky → reflexe a rozpory → rozklad. `encoder` = `None` vynechá
/// kroky s modelem (shluky jen v reportu).
pub async fn consolidate(
    mem: &SqliteMemory,
    encoder: Option<&Encoder>,
    prompt: &str,
    opts: &ConsolidateOptions,
) -> ConsolidationReport {
    let now = Utc::now();
    let since = opts
        .since
        .unwrap_or(now - Duration::days(opts.lookback_days))
        .max(now - Duration::days(opts.lookback_days.max(1) * 4));
    let mut rep = ConsolidationReport {
        since: Some(since),
        dry_run: opts.dry_run,
        ..Default::default()
    };
    // 1. re-embedding
    match mem.missing_vectors().await {
        Ok(n) => rep.missing_vectors = n,
        Err(e) => rep.errors.push(format!("vektory: {e}")),
    }
    if !opts.dry_run && rep.missing_vectors > 0 {
        match mem.reembed_missing(5000).await {
            Ok(n) => rep.reembedded = n,
            Err(e) => rep.errors.push(format!("re-embedding: {e}")),
        }
    }
    // 2. shluky
    let groups = match mem.consolidation_candidates(since).await {
        Ok(g) => g,
        Err(e) => {
            rep.errors.push(format!("kandidáti: {e}"));
            BTreeMap::new()
        }
    };
    let mut clusters: Vec<Cluster> = vec![];
    for (scope, items) in &groups {
        for ids in cluster_vectors(items, opts.cluster_threshold) {
            if ids.len() >= opts.min_cluster {
                clusters.push(Cluster {
                    scope: scope.clone(),
                    ids,
                });
            }
        }
    }
    clusters.sort_by_key(|c| std::cmp::Reverse(c.ids.len()));
    clusters.truncate(opts.max_clusters);
    rep.clusters = clusters.clone();
    // 3.–4. reflexe a rozpory
    if let (Some(enc), false) = (encoder, opts.dry_run) {
        for c in &clusters {
            if let Err(e) = reflect_cluster(mem, enc, prompt, c, opts, &mut rep).await {
                rep.errors.push(format!("shluk {}: {e}", c.scope));
            }
        }
    }
    // 5. rozklad
    match mem.decay_candidates(opts, now).await {
        Ok(ids) if opts.dry_run => rep.archived = ids,
        Ok(ids) => {
            for id in ids {
                match mem.archive(&id).await {
                    Ok(true) => rep.archived.push(id),
                    Ok(false) => {}
                    Err(e) => rep.errors.push(format!("archivace {id}: {e}")),
                }
            }
        }
        Err(e) => rep.errors.push(format!("rozklad: {e}")),
    }
    rep
}

async fn reflect_cluster(
    mem: &SqliteMemory,
    enc: &Encoder,
    prompt: &str,
    c: &Cluster,
    opts: &ConsolidateOptions,
    rep: &mut ConsolidationReport,
) -> Result<()> {
    let mut rows = mem.load_nodes(&c.ids, false).await?;
    rows.sort_by(|a, b| b.importance.total_cmp(&a.importance));
    rows.truncate(opts.max_cluster);
    rows.sort_by_key(|r| r.created_at);
    let ids: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
    let text: String = rows
        .iter()
        .map(|r| {
            format!(
                "[{}] ({}, {}) {}\n",
                short_id(&r.id),
                r.kind,
                r.created_at.format("%-d. %-m. %Y"),
                clip(&r.content.replace('\n', " "), 600)
            )
        })
        .collect();
    let v = enc
        .ask_json(
            render(prompt, &[("memories", text.trim_end())]),
            reflections_schema(),
        )
        .await?;
    rep.llm_calls += 1;
    let out: Reflections = serde_json::from_value(v)?;
    // rozpory napřed: reflexe postavená na sporné vzpomínce by spor „vyřešila“ hádáním
    let mut contested: Vec<String> = vec![];
    for k in out.contradictions {
        let found = resolve_ids(&k.ids, &ids);
        if found.len() < 2 {
            continue;
        }
        for other in &found[1..] {
            mem.add_edge(&found[0], other, EdgeKind::Contradicts, 1.0)
                .await?;
        }
        contested.extend(found.iter().cloned());
        rep.contradictions.push(Contradiction {
            ids: found,
            description: clip(k.description.trim(), 300),
        });
    }
    let mut accepted: Vec<Vec<f32>> = vec![];
    for r in out.reflections.into_iter().take(MAX_REFLECTIONS) {
        let sources = resolve_ids(&r.derived_from, &ids);
        // reflexe musí zobecnit aspoň dvě vzpomínky shluku a nestát na sporné
        if r.confidence < 0.5
            || r.content.trim().chars().count() < 12
            || sources.len() < 2
            || sources.iter().any(|s| contested.contains(s))
        {
            rep.skipped += 1;
            continue;
        }
        let vec = mem.embed_document(r.content.trim()).await;
        // skoro stejná jako jiná reflexe téhož shluku → jen by zabírala místo ve vybavení
        if let Some(v) = &vec
            && accepted.iter().any(|a| dot(a, v) >= SAME_REFLECTION)
        {
            rep.skipped += 1;
            continue;
        }
        let mut m = NewMemory::new(MemoryKind::Reflection, c.scope.clone(), r.content.trim());
        m.tags = vec![r.kind.clone()];
        m.importance = r.importance.clamp(0.0, 1.0);
        // odvozená vzpomínka má nižší strop jistoty než přímé pozorování
        m.confidence = r.confidence.clamp(0.0, MAX_REFLECTION_CONFIDENCE);
        m.provenance = json!({"author": "consolidation", "derived_from": sources});
        let target = match mem.remember_with_vector(m, vec.clone()).await? {
            RememberOutcome::Created(id) => {
                rep.reflections.push(id.clone());
                id
            }
            RememberOutcome::Reinforced(id, _) => {
                rep.reinforced.push(id.clone());
                id
            }
        };
        if let Some(v) = vec {
            accepted.push(v);
        }
        for s in sources.iter().filter(|s| **s != target) {
            mem.add_edge(&target, s, EdgeKind::DerivedFrom, 0.8).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clusters_by_centroid() {
        let v = |a: f32, b: f32| normalized(&[a, b, 0.0]);
        let items = vec![
            ("A".to_string(), v(1.0, 0.0)),
            ("B".to_string(), v(0.95, 0.1)),
            ("C".to_string(), v(0.0, 1.0)),
            ("D".to_string(), v(0.9, 0.15)),
            ("E".to_string(), v(0.1, 0.98)),
        ];
        let c = cluster_vectors(&items, 0.9);
        assert_eq!(c, vec![vec!["A", "B", "D"], vec!["C", "E"]]);
    }

    #[test]
    fn model_ids_resolve_to_cluster() {
        let cluster = vec![
            "01JXAAAAAAAAAAAAAAAAABC123".to_string(),
            "01JXBBBBBBBBBBBBBBBBBDEF45".to_string(),
        ];
        let got = resolve_ids(
            &[
                "m:abc123".into(),
                "[DEF45]".into(),
                "BDEF45".into(),
                "ZZZZZZ".into(),
                "ABC123".into(),
            ],
            &cluster,
        );
        assert_eq!(got, cluster);
    }

    #[test]
    fn options_parse_from_config() {
        let o: ConsolidateOptions = toml::from_str(
            "consolidation_min_cluster = 4\ndecay_activation = -8.5\nenabled = true",
        )
        .unwrap();
        assert_eq!(
            (o.min_cluster, o.decay_activation, o.max_clusters),
            (4, -8.5, 10)
        );
    }
}
