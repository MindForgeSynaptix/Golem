//! NCM – neuromorfní kognitivní paměť (docs/06).
//!
//! - [`store::SqliteMemory`] – uzly, hrany, přístupy, entity, vektory a FTS v `golem.db`
//!   (migrace `0006_memory.sql`; SQLite místo LanceDB – dodatek ADR-002),
//! - [`index::VectorIndex`] – vektory v RAM, přesné hledání skalárním součinem,
//! - [`recall`] – vybavení: hybrid (vektory ∪ BM25 ∪ entity ∪ relace) → šíření aktivace po grafu →
//!   skóre (ACT-R + podobnost + důležitost + scope + valence) → MMR do rozpočtu tokenů.

pub mod baseline;
pub mod browse;
pub mod consolidate;
pub mod encoder;
pub mod episodes;
pub mod index;
pub mod kb;
pub mod profile;
pub mod recall;
pub mod records;
pub mod store;
pub mod text;
pub mod transfer;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub use browse::BrowseFilter;
pub use consolidate::{ConsolidateOptions, ConsolidationReport, Contradiction, consolidate};
pub use encoder::{EncodeReport, Encoder, Episode, ScopePolicy};
pub use episodes::Evidence;
pub use kb::{AddOutcome, KbConfig, KbHit, KbSearch, KnowledgeBase, NewDocument};
pub use profile::{ProfileItem, render_profile};
pub use recall::{Cue, Recall, Recalled, ScoreParts, Timings, cited_short_ids, short_id};
pub use records::{Origin, RecordHit};
pub use store::{NewMemory, RememberOutcome, SqliteMemory};
pub use transfer::ImportReport;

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

impl MemoryKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Episodic => "episodic",
            Self::Semantic => "semantic",
            Self::Procedural => "procedural",
            Self::Preference => "preference",
            Self::Entity => "entity",
            Self::Reflection => "reflection",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "working" => Self::Working,
            "episodic" => Self::Episodic,
            "semantic" => Self::Semantic,
            "procedural" => Self::Procedural,
            "preference" => Self::Preference,
            "entity" => Self::Entity,
            "reflection" => Self::Reflection,
            _ => return None,
        })
    }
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

impl EdgeKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::TemporalNext => "temporal_next",
            Self::Causal => "causal",
            Self::Semantic => "semantic",
            Self::Coactivation => "coactivation",
            Self::DerivedFrom => "derived_from",
            Self::Contradicts => "contradicts",
            Self::Supersedes => "supersedes",
            Self::PartOf => "part_of",
            Self::About => "about",
            Self::SolvedBy => "solved_by",
            Self::CausedError => "caused_error",
        }
    }

    /// Po kterých hranách se šíří aktivace (rozpor a nahrazení vzpomínku nepodporují).
    pub fn spreads(s: &str) -> bool {
        !matches!(s, "contradicts" | "supersedes")
    }
}

/// Výsledek, se kterým vzpomínka souvisí (při ladění se přednostně vybavují chyby a opravy).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Valence {
    Success,
    Failure,
    FailureFixed,
    Neutral,
}

impl Valence {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::FailureFixed => "failure_fixed",
            Self::Neutral => "neutral",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryEdge {
    pub src: String,
    pub dst: String,
    pub kind: EdgeKind,
    pub weight: f32,
}

/// Nastavení paměti (`[memory]` v `config/golem.toml`; váhy ladí RSI R1). Chybějící klíče mají
/// výchozí hodnotu, cizí (`enabled`, `consolidation_cron`…) se ignorují.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryConfig {
    pub candidates_ann: usize,
    pub candidates_bm25: usize,
    /// Kandidáti ze shody entit (nejnovější).
    pub candidates_entity: usize,
    pub spread_hops: usize,
    /// Z kolika nejaktivnějších uzlů se v každém skoku šíří aktivace.
    pub spread_seeds: usize,
    /// Kolik nejslibnějších kandidátů se načte z DB a plně skóruje.
    pub score_pool: usize,
    pub spread_decay: f64,
    /// ACT-R útlum `d` v B = ln Σ t^(−d).
    pub actr_decay_d: f64,
    pub weights: ScoreWeights,
    /// Podobnost, nad kterou se nová vzpomínka považuje za duplikát (posílí existující).
    pub dedup_threshold: f32,
    /// Spodní hranice podobnosti, aby se vzpomínka bez shody slov/entit vůbec nabídla.
    pub min_similarity: f32,
    /// MMR: váha relevance proti různorodosti (1 = jen relevance).
    pub mmr_lambda: f64,
    /// Nahrazené vzpomínky zůstanou hledatelné: shoda se starou verzí (třeba s původním
    /// textem chyby) přivede k aktuální a ta ponese řádek „dříve platilo“ (blok 7).
    pub history: bool,
    /// Kolik nejbližších nahrazených vzpomínek se při vybavení prohledá.
    pub candidates_history: usize,
    /// Nejmenší podobnost dotazu se starou verzí, aby přivedla aktuální (blok 7: s prahem
    /// `min_similarity` 0,35 přiváděla historie hlavně nesouvisející vzpomínky). Fulltextová
    /// shoda se starou verzí (přesný text chyby) stačí s podobností `min_similarity`.
    pub history_min_similarity: f32,
    /// Kolik nejbližších původních epizod se při vybavení prohledá (0 = epizody vypnuté).
    pub candidates_episode: usize,
    /// Ke kolika vybraným vzpomínkám se přidá úsek původní epizody (0 = vůbec).
    pub evidence_items: usize,
    /// Nejmenší podobnost dotazu s úsekem epizody, aby se přidal.
    pub evidence_min_similarity: f32,
    /// Kolik záznamů rozhovorů bez vzpomínky smí doplnit blok (0 = neukládat ani nehledat).
    pub record_items: usize,
    /// Nejmenší relevance záznamu, jehož údaj je doložený nástrojem…
    pub record_min_relevance: f64,
    /// …a tvrzení agenta bez podkladu.
    pub record_claim_min_relevance: f64,
    /// Kolik dní od vzniku nebo poslední citace záznam zůstane (doložený / tvrzení).
    pub record_days: i64,
    pub record_claim_days: i64,
    /// Nejvýš tolik záznamů celkem; nejstarší se smažou při konsolidaci.
    pub record_max: usize,
    /// Brána vložení do kontextu: relevance = podobnost + `lexical_weight` × pokrytí slov dotazu.
    /// Pod `inject_min_relevance` se vzpomínka nevloží, i kdyby v bloku nebylo nic…
    pub inject_min_relevance: f64,
    /// …a když je o víc než tolik horší než nejlepší (počítaná nejvýš jako 0,95), taky ne.
    pub inject_max_drop: f64,
    /// Od téhle relevance je vzpomínka jistá. Slabší (jen naznačená souvislost) doplní blok
    /// nejvýš do `inject_k_min` položek.
    pub inject_strong_relevance: f64,
    pub inject_k_min: usize,
    pub lexical_weight: f64,
    /// Profil uživatele v systémovém promptu: nejvýš tolik vzpomínek ve scope `user`
    /// (0 = vypnuto) a do kolika tokenů.
    pub profile_items: usize,
    pub profile_tokens: usize,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            candidates_ann: 50,
            candidates_bm25: 50,
            candidates_entity: 30,
            spread_hops: 2,
            spread_seeds: 20,
            score_pool: 60,
            spread_decay: 0.2,
            actr_decay_d: 0.5,
            weights: ScoreWeights::default(),
            dedup_threshold: 0.92,
            min_similarity: 0.35,
            mmr_lambda: 0.7,
            history: true,
            candidates_history: 10,
            history_min_similarity: 0.5,
            candidates_episode: 20,
            evidence_items: 3,
            evidence_min_similarity: 0.45,
            record_items: 2,
            record_min_relevance: 0.8,
            record_claim_min_relevance: 0.85,
            record_days: 90,
            record_claim_days: 60,
            record_max: 2000,
            inject_min_relevance: 0.42,
            inject_max_drop: 0.25,
            inject_strong_relevance: 0.6,
            inject_k_min: 4,
            lexical_weight: 0.4,
            profile_items: 15,
            profile_tokens: 600,
        }
    }
}

/// Váhy skóre (docs/06 kap. 5, krok 3).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScoreWeights {
    pub similarity: f64,
    pub importance: f64,
    pub scope: f64,
    pub valence: f64,
    /// Váha base-level aktivace (B je v řádu jednotek, podobnost v řádu desetin).
    #[serde(default = "default_base")]
    pub base: f64,
    /// Váha shody slov (BM25, normalizované pořadí 0–1).
    #[serde(default = "default_bm25")]
    pub bm25: f64,
    /// Bonus za shodu entity z dotazu.
    #[serde(default = "default_entity")]
    pub entity: f64,
}

fn default_base() -> f64 {
    0.02
}
fn default_bm25() -> f64 {
    0.4
}
fn default_entity() -> f64 {
    0.3
}

impl Default for ScoreWeights {
    fn default() -> Self {
        Self {
            similarity: 1.0,
            importance: 0.3,
            scope: 0.1,
            valence: 0.3,
            base: default_base(),
            bm25: default_bm25(),
            entity: default_entity(),
        }
    }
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

/// Lehký alias chyb, aby crate nezávisel na `anyhow`.
pub mod anyhow_like {
    pub type Error = Box<dyn std::error::Error + Send + Sync>;
    pub type Result<T> = std::result::Result<T, Error>;
}

/// Odhad tokenů (čeština ≈ 3,5 znaku na token u Qwen tokenizéru).
pub fn estimate_tokens(text: &str) -> usize {
    (text.chars().count() as f64 / 3.5).ceil() as usize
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

    #[test]
    fn config_memory_section_parses() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../config/golem.toml");
        let cfg: toml::Value = toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let m: MemoryConfig = cfg["memory"].clone().try_into().unwrap();
        assert_eq!(m.spread_seeds, 20);
        assert_eq!(m.weights.bm25, 0.4);
        assert!((m.min_similarity - 0.35).abs() < 1e-6);
        let partial: MemoryConfig = toml::from_str("spread_hops = 1").unwrap();
        assert_eq!((partial.spread_hops, partial.score_pool), (1, 60));
    }

    #[test]
    fn kinds_round_trip() {
        for k in [
            MemoryKind::Working,
            MemoryKind::Episodic,
            MemoryKind::Semantic,
            MemoryKind::Procedural,
            MemoryKind::Preference,
            MemoryKind::Entity,
            MemoryKind::Reflection,
        ] {
            assert_eq!(MemoryKind::parse(k.as_str()), Some(k));
        }
        assert!(!EdgeKind::spreads("supersedes") && EdgeKind::spreads("solved_by"));
    }
}
