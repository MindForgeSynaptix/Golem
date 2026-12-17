//! Hooky a pluginy (docs/04 kap. 5, ADR-008). Hook = příkaz (JSON stdin/stdout), WASM komponenta
//! (wasmtime, F2) nebo vestavěná funkce. Hooky jsou deterministické pojistky – „vždy spusť testy
//! po editu“ patří sem, ne do promptu.

pub mod hooks;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HookEvent {
    SessionStart,
    UserPromptSubmit,
    PreToolUse,
    PostToolUse,
    PreCompact,
    SubagentStart,
    SubagentStop,
    Stop,
    Notification,
    MemoryWrite,
    SkillLoad,
    ModelSwitch,
    GpuLease,
}

/// Odpověď hooku.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "lowercase")]
pub enum HookOutcome {
    Allow,
    Deny {
        reason: String,
    },
    /// Upravené argumenty nástroje / zprávy.
    Modify {
        value: serde_json::Value,
    },
    /// Doplňkový kontext pro model (např. výsledek testů).
    Context {
        text: String,
    },
}

#[async_trait]
pub trait Hook: Send + Sync {
    fn event(&self) -> HookEvent;
    async fn run(&self, payload: &serde_json::Value) -> HookOutcome;
}
