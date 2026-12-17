//! Sdílené typy GOLEMu. Nezávisí na žádném jiném crate workspace.
//! Kontrakty odpovídají `schemas/*.schema.json` (od F1 se schémata generují přes `schemars`).

pub mod redact;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Typovaný identifikátor (ULID jako text), aby se nepletly ID relací, agentů atd.
macro_rules! id_type {
    ($name:ident) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            pub fn new() -> Self {
                Self(ulid::Ulid::new().to_string())
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

id_type!(EventId);
id_type!(SessionId);
id_type!(ProjectId);
id_type!(AgentId);
id_type!(MemoryId);
id_type!(JobId);
id_type!(VariantId);

/// Obálka eventu v append-only logu (viz `schemas/event.schema.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub seq: u64,
    pub id: EventId,
    pub ts: DateTime<Utc>,
    pub session_id: Option<SessionId>,
    pub agent_id: Option<AgentId>,
    /// Např. `tool.call.finished` – rodina před první tečkou.
    pub kind: String,
    pub payload: serde_json::Value,
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub prev_hash: Option<String>,
    pub hash: String,
}

fn default_schema_version() -> u32 {
    1
}

impl Event {
    /// Návrh eventu k zápisu: `seq`, `prev_hash` a `hash` doplní event store při `append`.
    pub fn draft(kind: impl Into<String>, payload: serde_json::Value) -> Self {
        Self {
            seq: 0,
            id: EventId::new(),
            ts: Utc::now(),
            session_id: None,
            agent_id: None,
            kind: kind.into(),
            payload,
            schema_version: default_schema_version(),
            prev_hash: None,
            hash: String::new(),
        }
    }

    pub fn in_session(mut self, session: SessionId) -> Self {
        self.session_id = Some(session);
        self
    }

    pub fn by_agent(mut self, agent: AgentId) -> Self {
        self.agent_id = Some(agent);
        self
    }

    /// Rodina eventu (`tool.call.finished` → `tool`).
    pub fn family(&self) -> &str {
        self.kind.split('.').next().unwrap_or(&self.kind)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

/// Část obsahu zprávy (text, obrázek, odkaz na blob).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentPart {
    Text { text: String },
    Image { blob: String, mime: String },
    BlobRef { blob: String, preview: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: Vec<ContentPart>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// Argumenty jako JSON objekt (po validaci/opravě).
    pub arguments: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolResult {
    pub call_id: String,
    pub ok: bool,
    pub content: Vec<ContentPart>,
    /// Výstup je nedůvěryhodný (web, e-mail, MCP) → relace se označí jako "tainted".
    #[serde(default)]
    pub tainted: bool,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    None,
    Low,
    Medium,
    High,
    Critical,
}

/// Výsledek policy enginu pro jedno volání nástroje.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "lowercase")]
pub enum Decision {
    Allow,
    Ask { reason: String, risk: Risk },
    Deny { reason: String },
}

/// Režim oprávnění relace (docs/04 kap. 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PermissionMode {
    Ask,
    AcceptEdits,
    Plan,
    Auto,
    SandboxYolo,
}

/// Jméno profilu vzorkování/uvažování z `config/golem.toml` → `[llm.profiles.*]`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProfileName(pub String);

#[derive(Debug, thiserror::Error)]
pub enum GolemError {
    #[error("konfigurace: {0}")]
    Config(String),
    #[error("model: {0}")]
    Model(String),
    #[error("nástroj {tool}: {message}")]
    Tool { tool: String, message: String },
    #[error("zamítnuto policy: {0}")]
    Denied(String),
    #[error("zrušeno uživatelem")]
    Cancelled,
    #[error("vstup/výstup: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, GolemError>;
