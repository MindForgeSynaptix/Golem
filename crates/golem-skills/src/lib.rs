//! Skill systém (docs/08): registry podle Agent Skills standardu, progresivní odhalování,
//! Ctx2Skill (5 rolí + Cross-Time Replay) a Trace2Skill (analytici → induktivní sloučení).

pub mod fs;
pub mod learn;
pub mod stats;
pub mod trace;

pub use fs::{FsSkill, FsSkills, SkillSource, mentioned_skills};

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
    /// Pro které modely je (`local`, `cloud`, `claude`, `openai`, začátek názvu); prázdné = pro všechny.
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(skip)]
    pub path: PathBuf,
}
