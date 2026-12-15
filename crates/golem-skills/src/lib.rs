//! Skill systém (docs/08): registry podle Agent Skills standardu, progresivní odhalování,
//! Ctx2Skill (5 rolí + Cross-Time Replay) a Trace2Skill (analytici → induktivní sloučení).

pub mod fs;

pub use fs::{FsSkill, FsSkills, SkillSource, mentioned_skills};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillMeta {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub version: Option<u32>,
    #[serde(default)]
    pub agents: Vec<String>,
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(skip)]
    pub path: PathBuf,
}

/// Index do kontextu: jen `name: description` (≤ 1K tokenů celkem).
pub fn render_index(skills: &[SkillMeta]) -> String {
    skills
        .iter()
        .map(|s| format!("- {}: {}", s.name, s.description))
        .collect::<Vec<_>>()
        .join("\n")
}

#[async_trait]
pub trait SkillRegistry: Send + Sync {
    /// Načte skilly z `dirs` (priorita: projekt > golem > externí > vygenerované).
    async fn scan(&mut self) -> Result<usize, String>;
    fn list(&self) -> &[SkillMeta];
    async fn load_body(&self, name: &str) -> Result<String, String>;
}

/// Role Ctx2Skill (arXiv 2604.27660). Prompty: `prompts/ctx2skill/<role>.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Ctx2SkillRole {
    Challenger,
    Reasoner,
    Judge,
    Proposer,
    Generator,
}

impl Ctx2SkillRole {
    /// Profil vzorkování role (docs/08 kap. 2).
    pub fn profile(self) -> &'static str {
        match self {
            Self::Reasoner | Self::Proposer => "think",
            Self::Challenger | Self::Judge | Self::Generator => "precise",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ctx2SkillConfig {
    pub iterations: u32,
    pub tasks_per_iteration: u32,
    pub replay_buffer: usize,
}

/// Výsledek iterace – vybírá se nejlepší verze napříč iteracemi, ne poslední.
#[derive(Debug, Clone)]
pub struct IterationResult {
    pub iteration: u32,
    pub skill_version: u32,
    pub pass_rate_new: f32,
    pub pass_rate_replay: f32,
}

pub fn best_iteration(results: &[IterationResult]) -> Option<&IterationResult> {
    // Replay má váhu – chrání před adversariálním kolapsem (Challenger „vyhrává“ jen na nových úlohách).
    results.iter().max_by(|a, b| {
        let sa = 0.5 * a.pass_rate_new + 0.5 * a.pass_rate_replay;
        let sb = 0.5 * b.pass_rate_new + 0.5 * b.pass_rate_replay;
        sa.total_cmp(&sb)
    })
}
