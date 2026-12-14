//! Inferenční backendy a jejich schopnosti (docs/03 kap. 2a, docs/13 kap. 4a, ADR-015).
//! Router posílá požadavek jen tam, kde backend umí, co požadavek potřebuje.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackendKind {
    /// llama.cpp `llama-server` – ověřeno F0, gramatika, LoRA, embeddings, rerank.
    #[serde(rename = "llama.cpp")]
    LlamaCpp,
    /// Strata (`strata launch`) – adaptivní expert cache, elastická VRAM, MTP; bez LoRA a gramatiky.
    Strata,
    /// Libovolné OpenAI-kompatibilní API (cloud, jiný lokální server).
    OpenAiCompat,
}

/// Co backend umí. Hodnoty pro Stratu ověřeny čtením kódu serveru 0.2.31 (14. 12. 2026).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendCaps {
    pub grammar_json_schema: bool,
    pub lora_per_request: bool,
    pub slot_save_restore: bool,
    pub vram_elastic: bool,
    pub embeddings: bool,
    pub rerank: bool,
    pub tokenize: bool,
    pub anthropic_messages: bool,
}

impl BackendKind {
    pub fn caps(self) -> BackendCaps {
        match self {
            Self::LlamaCpp => BackendCaps {
                grammar_json_schema: true,
                lora_per_request: true,
                slot_save_restore: true,
                vram_elastic: false,
                embeddings: true,
                rerank: true,
                tokenize: true,
                anthropic_messages: true,
            },
            Self::Strata => BackendCaps {
                grammar_json_schema: false, // jen prompt + validace
                lora_per_request: false,
                slot_save_restore: true,
                vram_elastic: true, // POST /v1/vram (opt-in vram_elastic, NVIDIA)
                embeddings: false,
                rerank: false,
                tokenize: false,
                anthropic_messages: true,
            },
            Self::OpenAiCompat => BackendCaps {
                grammar_json_schema: false,
                lora_per_request: false,
                slot_save_restore: false,
                vram_elastic: false,
                embeddings: false,
                rerank: false,
                tokenize: false,
                anthropic_messages: false,
            },
        }
    }
}

/// Co konkrétní požadavek potřebuje.
#[derive(Debug, Clone, Copy, Default)]
pub struct Needs {
    pub grammar_json_schema: bool,
    pub lora: bool,
}

/// Vybere backend: hlavní, pokud umí vše potřebné; jinak první z náhradních, který umí.
pub fn pick_backend(
    main: BackendKind,
    fallbacks: &[BackendKind],
    needs: Needs,
) -> Option<BackendKind> {
    let fits = |b: BackendKind| {
        let c = b.caps();
        (!needs.grammar_json_schema || c.grammar_json_schema) && (!needs.lora || c.lora_per_request)
    };
    std::iter::once(main)
        .chain(fallbacks.iter().copied())
        .find(|b| fits(*b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grammar_request_goes_to_llama_cpp_when_main_is_strata() {
        let needs = Needs {
            grammar_json_schema: true,
            lora: false,
        };
        assert_eq!(
            pick_backend(BackendKind::Strata, &[BackendKind::LlamaCpp], needs),
            Some(BackendKind::LlamaCpp)
        );
        assert_eq!(
            pick_backend(
                BackendKind::Strata,
                &[BackendKind::LlamaCpp],
                Needs::default()
            ),
            Some(BackendKind::Strata)
        );
        assert_eq!(pick_backend(BackendKind::Strata, &[], needs), None);
    }

    #[test]
    fn config_name_parses() {
        let k: BackendKind = serde_json::from_str("\"llama.cpp\"").unwrap();
        assert_eq!(k, BackendKind::LlamaCpp);
        let s: BackendKind = serde_json::from_str("\"strata\"").unwrap();
        assert_eq!(s, BackendKind::Strata);
    }
}
