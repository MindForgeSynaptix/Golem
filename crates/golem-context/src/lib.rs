//! Context engine (docs/04 kap. 6, docs/03 kap. 5).
//!
//! Hlavní pravidlo rychlosti: sekce jsou seřazené od nejstabilnější. Cokoli, co se mění každý tah,
//! patří do „ocasu“ – jinak se invaliduje KV cache prefixu a platí se re-prefill (43K tokenů ≈ 4 min).
//! U hybridního Qwen4 se navíc prefix obnovuje po blocích ~ubatch (F0: 1 028 z 4 830 tokenů).

pub mod compact;
pub mod prompt;

use golem_types::Message;
use serde::{Deserialize, Serialize};

pub use compact::{
    PRUNED_MARK, apply_compaction, compaction_range, prune_tool_outputs, summary_message,
    transcript_text,
};
pub use prompt::{
    SystemVars, environment_block, language_note, project_instructions, render_system_prompt, render_template,
};

/// Sekce kontextu v pořadí stability (nižší = stabilnější = dřív v promptu).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Section {
    SystemPrompt = 0,
    ToolSchemas = 1,
    SkillsIndex = 2,
    Instructions = 3,
    RollingSummary = 4,
    History = 5,
    // --- dynamický ocas (mění se každý tah) ---
    Memories = 6,
    WorkingMemory = 7,
    Environment = 8,
    UserTurn = 9,
}

impl Section {
    /// Sekce, jejichž změna invaliduje KV cache prefixu.
    pub fn is_stable_prefix(self) -> bool {
        self <= Section::Instructions
    }
}

/// Rozpočty z `[context]` v `config/golem.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Budgets {
    pub system_prompt_max_tokens: usize,
    pub tool_schemas_max_tokens: usize,
    pub skills_index_max_tokens: usize,
    pub instructions_max_tokens: usize,
    pub memories_max_tokens: usize,
    pub tool_result_inline_max_tokens: usize,
    pub compact_at_ratio: f32,
    pub compact_target_tokens: usize,
}

#[derive(Debug, Clone)]
pub struct Block {
    pub section: Section,
    pub messages: Vec<Message>,
    pub tokens: usize,
}

/// Výsledek sestavení: bloky v pořadí + hash stabilního prefixu (změna hashe = nová KV cache).
#[derive(Debug, Clone)]
pub struct BuiltContext {
    pub blocks: Vec<Block>,
    pub prefix_hash: String,
    pub total_tokens: usize,
    pub needs_compaction: bool,
}

/// Rozhodnutí o kompresi: při překročení poměru okna se historie nahradí souhrnem.
pub fn needs_compaction(total_tokens: usize, ctx_size: usize, budgets: &Budgets) -> bool {
    ctx_size > 0 && (total_tokens as f32) >= budgets.compact_at_ratio * ctx_size as f32
}

/// Seřadí bloky podle stability – jediné povolené pořadí pro sestavení promptu.
pub fn order_blocks(mut blocks: Vec<Block>) -> Vec<Block> {
    blocks.sort_by_key(|b| b.section);
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_prefix_sections() {
        assert!(Section::ToolSchemas.is_stable_prefix());
        assert!(!Section::Memories.is_stable_prefix());
    }

    #[test]
    fn compaction_threshold() {
        let b = Budgets {
            system_prompt_max_tokens: 2200,
            tool_schemas_max_tokens: 3000,
            skills_index_max_tokens: 1000,
            instructions_max_tokens: 2000,
            memories_max_tokens: 1500,
            tool_result_inline_max_tokens: 2000,
            compact_at_ratio: 0.75,
            compact_target_tokens: 2000,
        };
        assert!(!needs_compaction(90_000, 131_072, &b));
        assert!(needs_compaction(100_000, 131_072, &b));
    }
}
