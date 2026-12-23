//! Reranker (cross-encoder) pro knowledge base: llama-server `--rerank` na samostatném portu
//! (`[llm.rerank]`, výchozí 7703), endpoint `/v1/rerank`.
//!
//! Na rozdíl od embeddingu čte dotaz i pasáž dohromady, takže řadí přesněji, ale každou dvojici
//! počítá znovu. Používá se jen na pár nejlepších kandidátů hledání, nikdy v každém tahu agenta.

use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::LlmError;

#[async_trait]
pub trait Reranker: Send + Sync {
    /// Skóre pasáží v pořadí `docs` (vyšší = lépe odpovídá na dotaz). Absolutní hodnota závisí
    /// na modelu, porovnávat jde jen v rámci jednoho volání.
    async fn rerank(&self, query: &str, docs: &[String]) -> Result<Vec<f32>, LlmError>;
}

/// Klient `llama-server --rerank`.
#[derive(Debug, Clone)]
pub struct HttpReranker {
    http: reqwest::Client,
    base_url: String,
    model: String,
}

impl HttpReranker {
    /// `timeout` platí pro celé volání včetně probuzení uspaného modelu.
    pub fn new(
        base_url: impl Into<String>,
        model: impl Into<String>,
        timeout: Duration,
    ) -> Result<Self, LlmError> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(1))
            .timeout(timeout)
            .build()
            .map_err(|e| LlmError::Connection(e.to_string()))?;
        Ok(Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            model: model.into(),
        })
    }
}

/// `{"results": [{"index", "relevance_score"}]}` → skóre v pořadí vstupu.
fn parse_scores(v: &Value, n: usize) -> Result<Vec<f32>, LlmError> {
    let results = v["results"]
        .as_array()
        .ok_or_else(|| LlmError::Protocol("odpověď bez `results`".into()))?;
    let mut out: Vec<Option<f32>> = vec![None; n];
    for r in results {
        if let (Some(i), Some(s)) = (r["index"].as_u64(), r["relevance_score"].as_f64())
            && s.is_finite()
            && let Some(slot) = out.get_mut(i as usize)
        {
            *slot = Some(s as f32);
        }
    }
    out.into_iter()
        .collect::<Option<Vec<f32>>>()
        .ok_or_else(|| LlmError::Protocol(format!("čekal jsem {n} skóre, některé chybí")))
}

#[async_trait]
impl Reranker for HttpReranker {
    async fn rerank(&self, query: &str, docs: &[String]) -> Result<Vec<f32>, LlmError> {
        if docs.is_empty() {
            return Ok(vec![]);
        }
        let resp = self
            .http
            .post(format!("{}/v1/rerank", self.base_url))
            .json(&json!({
                "model": self.model, "query": query, "documents": docs, "top_n": docs.len(),
            }))
            .send()
            .await
            .map_err(|e| LlmError::Connection(e.to_string()))?;
        let status = resp.status().as_u16();
        if status != 200 {
            let body = resp.text().await.unwrap_or_default();
            return Err(LlmError::Http { status, body });
        }
        let v: Value = resp
            .json()
            .await
            .map_err(|e| LlmError::Protocol(e.to_string()))?;
        parse_scores(&v, docs.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scores_return_to_input_order() {
        let v = json!({"results": [
            {"index": 2, "relevance_score": 5.5},
            {"index": 0, "relevance_score": -1.0},
            {"index": 1, "relevance_score": 0.25},
        ]});
        assert_eq!(parse_scores(&v, 3).unwrap(), [-1.0, 0.25, 5.5]);
        assert!(parse_scores(&v, 4).is_err(), "chybějící skóre");
        assert!(parse_scores(&json!({}), 1).is_err());
    }
}
