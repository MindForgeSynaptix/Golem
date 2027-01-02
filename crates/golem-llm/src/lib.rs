//! Klient modelů a router (docs/03 kap. 4, 7, 8).
//!
//! - `SamplingProfile`: profil z `[llm.profiles.*]` – posílá se v každém požadavku.
//!   POZOR (ověřeno F0): u Qwen4 vždy posílat `enable_thinking` I `reasoning_effort` konzistentně,
//!   jinak llama-server (`--reasoning auto`) vrátí chybu šablony.
//! - `LlmBackend`: OpenAI-kompatibilní backend (llama-server, cloud) se streamingem.
//! - `repair_json`: oprava argumentů tool calls z malého kvantu (krok 2 ze 6 v docs/03 kap. 8).
//! - `backend`: llama.cpp / Strata / OpenAI-compat a jejich schopnosti (`BackendCaps`, ADR-015).
//! - `openai`: streamovací klient OpenAI-kompatibilního API (`OpenAiClient`, `SseDecoder`).

pub mod backend;
pub mod cloud;
pub mod embed;
pub mod rerank;
pub mod openai;
pub mod repair;
pub mod schema;
pub mod scripts;

use async_trait::async_trait;
use futures::stream::BoxStream;
use golem_types::{Message, ProfileName, ToolCall};
use serde::{Deserialize, Serialize};

pub use backend::{BackendCaps, BackendKind, Needs, pick_backend};
pub use embed::{EmbedKind, Embedder, HttpEmbedder};
pub use rerank::{HttpReranker, Reranker};
pub use openai::{OpenAiClient, SseDecoder, profiles_from_toml};
pub use repair::repair_json;
pub use schema::check_schema;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SamplingProfile {
    pub temperature: f32,
    pub top_p: f32,
    pub top_k: u32,
    #[serde(default)]
    pub min_p: f32,
    #[serde(default)]
    pub presence_penalty: f32,
    #[serde(default)]
    pub max_tokens: Option<u32>,
    /// Stop sekvence (např. `<tool_call>` u shrnutí – model nemá začít volat nástroj).
    #[serde(default)]
    pub stop: Vec<String>,
    /// Např. `{ enable_thinking = false, reasoning_effort = "off" }`.
    #[serde(default)]
    pub chat_template_kwargs: serde_json::Map<String, serde_json::Value>,
    /// Nejvýš tolik tokenů přemýšlení; 0 = odpovědět hned. Na rozdíl od `reasoning_effort` nemění
    /// začátek promptu, takže se nemusí celý číst znovu.
    #[serde(default)]
    pub thinking_budget: Option<u32>,
    /// Nepsat cizím písmem (čínsky, azbukou, arabsky…), pokud nejde o cizí jazyk (`scripts`).
    /// Zapíná se pro všechny profily najednou: `[llm] block_foreign_script`.
    #[serde(skip)]
    pub block_foreign_script: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChatRequest {
    pub messages: Vec<Message>,
    pub tools: Vec<serde_json::Value>,
    pub profile: ProfileName,
    /// Slot llama-serveru přidělený relaci (KV cache relace).
    pub slot: Option<u32>,
    /// JSON Schema pro vynucený strukturovaný výstup (gramatika).
    pub json_schema: Option<serde_json::Value>,
}

/// Inkrementální výstup streamu.
#[derive(Debug, Clone)]
pub enum Delta {
    Reasoning(String),
    Text(String),
    ToolCall(ToolCall),
    Usage(Usage),
    /// `finish_reason` serveru: `stop`, `tool_calls`, `length` (= useknuto → záchranný `append`).
    Finish(String),
    Done,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Usage {
    pub prompt_tokens: u32,
    pub cached_tokens: u32,
    pub completion_tokens: u32,
    pub prefill_tok_s: f32,
    pub gen_tok_s: f32,
}

#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error("HTTP {status}: {body}")]
    Http { status: u16, body: String },
    #[error("spojení: {0}")]
    Connection(String),
    #[error("nevalidní tool call: {0}")]
    InvalidToolCall(String),
    #[error("protokol: {0}")]
    Protocol(String),
    #[error("konfigurace: {0}")]
    Config(String),
    /// Model je odložený (GPU má jiná úloha) a nevrátil se včas; opakovat hned nemá smysl.
    #[error("{0}")]
    Busy(String),
    #[error("zrušeno")]
    Cancelled,
}

impl LlmError {
    /// Přechodná chyba, po které má smysl stejný požadavek zopakovat: spadlé nebo přerušené
    /// spojení (i stream useknutý uprostřed odpovědi) a stavy HTTP, kterými server hlásí
    /// dočasnou nedostupnost (načítání modelu, přetížení, proxy). Chyby požadavku (400, 500 –
    /// např. nepodporovaný obrázek, přetečení kontextu) se opakováním nezmění.
    pub fn is_transient(&self) -> bool {
        match self {
            LlmError::Connection(_) => true,
            LlmError::Http { status, .. } => matches!(status, 408 | 429 | 502 | 503 | 504),
            _ => false,
        }
    }
}

/// Výsledek čekání [`Gate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateWait {
    /// Model je zpátky, požadavek zopakovat.
    Ready,
    /// Model odložený není – chyba má jinou příčinu.
    NotPaused,
    /// Nevrátil se včas.
    GaveUp(String),
}

/// Koho se zeptat, když model neodpovídá: mohl ho odložit GPU arbiter (docs/03 kap. 9).
#[async_trait]
pub trait Gate: Send + Sync {
    async fn wait(&self) -> GateWait;
}

#[async_trait]
pub trait LlmBackend: Send + Sync {
    fn name(&self) -> &str;
    async fn chat_stream(
        &self,
        req: ChatRequest,
    ) -> Result<BoxStream<'static, Result<Delta, LlmError>>, LlmError>;
    /// Uložení / obnova KV slotu (llama-server `POST /slots/{id}?action=save|restore`).
    async fn slot_save(&self, slot: u32, file: &str) -> Result<(), LlmError>;
    async fn slot_restore(&self, slot: u32, file: &str) -> Result<(), LlmError>;
    async fn tokenize_count(&self, text: &str) -> Result<usize, LlmError>;
    /// Běží model na tomhle počítači? (Cloud nepotřebuje sloty ani poradce.)
    fn is_local(&self) -> bool {
        true
    }
}

/// Typ úlohy pro router (docs/03 kap. 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskKind {
    Coding,
    Planning,
    Chat,
    Summary,
    Memory,
    Structured,
    Judge,
    Voice,
}

/// Výchozí mapování typ úlohy → profil (RSI R1 ho smí ladit).
pub fn default_profile(kind: TaskKind) -> &'static str {
    match kind {
        TaskKind::Coding | TaskKind::Planning => "think",
        TaskKind::Chat | TaskKind::Summary | TaskKind::Memory => "fast",
        TaskKind::Structured | TaskKind::Judge => "precise",
        TaskKind::Voice => "voice",
    }
}

#[cfg(test)]
mod error_tests {
    use super::LlmError;

    #[test]
    fn transient_errors() {
        let http = |status| LlmError::Http {
            status,
            body: String::new(),
        };
        assert!(LlmError::Connection("error decoding response body".into()).is_transient());
        assert!(http(503).is_transient() && http(502).is_transient() && http(429).is_transient());
        assert!(!http(400).is_transient() && !http(500).is_transient());
        assert!(!LlmError::Cancelled.is_transient());
        assert!(!LlmError::Protocol("x".into()).is_transient());
    }
}
