//! Podpora paměťového benchmarku (docs/06 kap. 10): baseline „jen vektorový RAG“ a posun času.

use chrono::{DateTime, SecondsFormat, Utc};
use golem_llm::EmbedKind;
use std::time::Instant;

use crate::anyhow_like::Result;
use crate::estimate_tokens;
use crate::recall::{Cue, Recall, Recalled, ScoreParts, scope_allowed};
use crate::store::SqliteMemory;

impl SqliteMemory {
    /// Baseline: k nejpodobnějších podle kosinu, nic víc – bez fulltextu, grafu, aktivace,
    /// důležitosti a různorodosti. Filtr scope, prahová podobnost, `k_max` a rozpočet jsou
    /// stejné jako u [`recall`](Self::recall), aby se porovnávalo jen řazení.
    pub async fn recall_vector_only(&self, cue: &Cue) -> Result<Recall> {
        let t0 = Instant::now();
        let mut out = Recall::default();
        let Some(e) = &self.embedder else {
            return Ok(out);
        };
        let q = e
            .embed(std::slice::from_ref(&cue.text), EmbedKind::Query)
            .await?
            .pop()
            .unwrap_or_default();
        out.timings.embed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let hits = self
            .index
            .read()
            .map(|i| i.search(&q, i.len()))
            .unwrap_or_default();
        let mut used = 0usize;
        for chunk in hits.chunks(100) {
            let ids: Vec<String> = chunk.iter().map(|(id, _)| id.clone()).collect();
            let nodes = self.load_nodes(&ids, false).await?;
            for (id, sim) in chunk {
                if *sim < self.cfg.min_similarity || out.items.len() >= cue.k_max {
                    out.timings.total_ms = t0.elapsed().as_secs_f64() * 1000.0;
                    return Ok(out);
                }
                let Some(n) = nodes.iter().find(|n| &n.id == id) else {
                    continue;
                };
                if !scope_allowed(n, &cue.scopes) {
                    continue;
                }
                out.candidates += 1;
                let cost = estimate_tokens(&n.content) + 12;
                if used + cost > cue.token_budget {
                    continue;
                }
                used += cost;
                out.items.push(Recalled {
                    previous: vec![],
                    evidence: vec![],
                    id: n.id.clone(),
                    kind: n.kind.clone(),
                    scope: n.scope.clone(),
                    content: n.content.clone(),
                    summary: n.summary.clone(),
                    created_at: n.created_at,
                    score: *sim as f64,
                    parts: ScoreParts {
                        similarity: *sim as f64,
                        total: *sim as f64,
                        ..Default::default()
                    },
                    via: vec!["ann"],
                });
            }
        }
        out.timings.total_ms = t0.elapsed().as_secs_f64() * 1000.0;
        Ok(out)
    }

    /// Posune vše zapsané od `since` do času `at` (benchmark přehrává minulost: ACT-R aktivace
    /// a datum u vzpomínky pak odpovídají simulovanému dni).
    pub async fn backdate_since(&self, since: DateTime<Utc>, at: DateTime<Utc>) -> Result<()> {
        let f = |t: DateTime<Utc>| t.to_rfc3339_opts(SecondsFormat::Millis, true);
        let (since, at) = (f(since), f(at));
        for sql in [
            "UPDATE memory_nodes SET valid_to = ?1 WHERE valid_to >= ?2",
            "UPDATE memory_nodes SET updated_at = ?1 WHERE updated_at >= ?2",
            "UPDATE memory_nodes SET created_at = ?1, valid_from = ?1 WHERE created_at >= ?2",
            "UPDATE memory_episodes SET created_at = ?1 WHERE created_at >= ?2",
            "UPDATE memory_access SET at = ?1 WHERE at >= ?2",
            "UPDATE memory_edges SET created_at = ?1 WHERE created_at >= ?2",
        ] {
            sqlx::query(sql)
                .bind(&at)
                .bind(&since)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }
}
