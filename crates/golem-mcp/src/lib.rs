//! MCP (docs/02, ADR-004). F2: klient i server přes `rmcp` 3.x (spec 2026-07-28, kompatibilní
//! s 2025-11-25), transporty stdio a streamable HTTP. Python workery GOLEMu jsou MCP servery.
//! Konfigurace serverů: `config/mcp.json` (formát `mcpServers` jako Claude Code / Cursor).

use serde::Deserialize;
use std::collections::HashMap;

pub mod client;
pub mod server;

pub use client::{McpConnection, McpHub, McpTool};

#[derive(Debug, Clone, Deserialize)]
pub struct McpServerConfig {
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    pub url: Option<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
    /// Pracovní složka serveru (výchozí: projekt).
    #[serde(default)]
    pub cwd: Option<String>,
    /// Timeout jednoho volání nástroje v sekundách (výchozí 120).
    #[serde(default)]
    pub timeout_s: Option<u64>,
    /// Pro které modely jsou nástroje serveru (`local`, `cloud`, `claude`, `openai`, začátek názvu);
    /// prázdné = pro všechny. Malému modelu desítky nástrojů navíc berou kontext i přesnost.
    #[serde(default)]
    pub models: Vec<String>,
}

fn enabled_default() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct McpConfig {
    #[serde(rename = "mcpServers")]
    pub servers: HashMap<String, McpServerConfig>,
}

impl McpConfig {
    pub fn from_json(src: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(src)
    }

    /// Servery seřazené podle jména.
    pub fn sorted(&self) -> Vec<(String, McpServerConfig)> {
        let mut v: Vec<_> = self
            .servers
            .iter()
            .map(|(k, c)| (k.clone(), c.clone()))
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_mcp_json_parses() {
        let src = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../config/mcp.json"
        ))
        .unwrap();
        let cfg = McpConfig::from_json(&src).unwrap();
        assert!(cfg.servers.contains_key("filesystem-docs"));
    }
}
