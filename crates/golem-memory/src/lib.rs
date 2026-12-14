//! NCM – neuromorfní kognitivní paměť (docs/06).
//! Typy uzlů a hran, skórování aktivace (ACT-R + šíření + podobnost), rozhraní úložiště a retrieveru.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use golem_types::MemoryId;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    Working,
    Episodic,
    Semantic,
    Procedural,
    Preference,
    Entity,
    /// Vzpomínka 2. řádu odvozená konsolidací z více primárních.
    Reflection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKind {
    TemporalNext,
    Causal,
    Semantic,
    Coactivation,
    DerivedFrom,
    Contradicts,
    Supersedes,
    PartOf,
    About,
    SolvedBy,
    CausedError,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryNode {
    pub id: MemoryId,
    pub kind: MemoryKind,
    pub scope: String,
    pub content: String,
    pub entities: Vec<String>,
    pub importance: f32,
    pub confidence: f32,
    pub pinned: bool,
    pub created_at: DateTime<Utc>,
    /// Časy přístupů (pro base-level aktivaci); v DB tabulka `memory_access`.
    pub accesses: Vec<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryEdge {
    pub src: MemoryId,
    pub dst: MemoryId,
    pub kind: EdgeKind,
    pub weight: f32,
}

/// ACT-R base-level aktivace: B = ln(Σ t_j^(−d)), t v sekundách od přístupu (min 1 s).
pub fn base_level_activation(accesses: &[DateTime<Utc>], now: DateTime<Utc>, d: f64) -> f64 {
    let sum: f64 = accesses
        .iter()
        .map(|t| {
            ((now - *t).num_milliseconds() as f64 / 1000.0)
                .max(1.0)
                .powf(-d)
        })
        .sum();
    if sum > 0.0 {
        sum.ln()
    } else {
        f64::NEG_INFINITY
    }
}

/// Váhy skóre (z `[memory]` v configu; ladí RSI R1).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScoreWeights {
    pub similarity: f64,
    pub importance: f64,
    pub scope: f64,
    pub valence: f64,
}

/// Výsledné skóre kandidáta (docs/06 kap. 5, krok 3).
pub fn score(
    base: f64,
    spread: f64,
    similarity: f64,
    importance: f64,
    scope_match: bool,
    valence_bonus: f64,
    w: &ScoreWeights,
) -> f64 {
    base + spread
        + w.similarity * similarity
        + w.importance * importance
        + if scope_match { w.scope } else { 0.0 }
        + w.valence * valence_bonus
}

/// Dotaz na vybavení.
#[derive(Debug, Clone)]
pub struct Cue {
    pub text: String,
    pub entities: Vec<String>,
    pub scopes: Vec<String>,
    pub k_max: usize,
    pub token_budget: usize,
}

#[derive(Debug, Clone)]
pub struct Recalled {
    pub node: MemoryNode,
    pub score: f64,
}

#[async_trait]
pub trait MemoryStore: Send + Sync {
    async fn upsert_node(&self, node: MemoryNode) -> anyhow_like::Result<()>;
    async fn add_edge(&self, edge: MemoryEdge) -> anyhow_like::Result<()>;
    async fn record_access(&self, id: &MemoryId, at: DateTime<Utc>) -> anyhow_like::Result<()>;
}

#[async_trait]
pub trait Retriever: Send + Sync {
    /// Hybrid ANN + BM25 + entity → šíření aktivace → skóre → rerank → MMR do rozpočtu.
    async fn recall(&self, cue: &Cue) -> anyhow_like::Result<Vec<Recalled>>;
    /// Zpětná vazba: použité vzpomínky posílit, společně použité propojit (Hebb).
    async fn feedback(&self, used: &[MemoryId], injected: &[MemoryId]) -> anyhow_like::Result<()>;
}

/// Lehký alias chyb, aby crate nezávisel na `anyhow`.
pub mod anyhow_like {
    pub type Error = Box<dyn std::error::Error + Send + Sync>;
    pub type Result<T> = std::result::Result<T, Error>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[test]
    fn recent_and_frequent_is_more_active() {
        let now = Utc::now();
        let recent = vec![now - Duration::minutes(5)];
        let old = vec![now - Duration::days(30)];
        let frequent = vec![
            now - Duration::days(30),
            now - Duration::days(7),
            now - Duration::days(1),
        ];
        let d = 0.5;
        assert!(base_level_activation(&recent, now, d) > base_level_activation(&old, now, d));
        assert!(base_level_activation(&frequent, now, d) > base_level_activation(&old, now, d));
    }
}
