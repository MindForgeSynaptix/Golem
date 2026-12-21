//! Embeddingy pro NCM a knowledge base (docs/06, docs/02): llama-server `--embedding` na
//! samostatném portu (`[llm.embed]`, výchozí 7702), endpoint `/v1/embeddings`.
//!
//! Qwen3-Embedding je asymetrický: dotaz dostane instrukci (`Instruct: …\nQuery: …`), dokument
//! jde bez ní. Vektor jde zkrátit na prvních `dims` složek (Matryoshka) – menší RAM index při
//! malé ztrátě kvality. Výstup je vždy normalizovaný na délku 1 (kosinus = skalární součin).

use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::LlmError;

/// Co se vkládá: dotaz (vybavování) nebo dokument (zápis vzpomínky, chunk).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedKind {
    Query,
    Document,
}

#[async_trait]
pub trait Embedder: Send + Sync {
    /// Identifikace modelu a rozměru – ukládá se k vektoru (re-embedding při změně).
    fn model_id(&self) -> String;
    async fn embed(&self, texts: &[String], kind: EmbedKind) -> Result<Vec<Vec<f32>>, LlmError>;
}

/// Delší text se pro vektor uřízne (server má malý kontext, aby se vešel do VRAM); u dlouhé
/// zprávy nese téma začátek.
const MAX_CHARS: usize = 5000;

fn clip(text: &str, max: usize) -> &str {
    text.char_indices()
        .nth(max)
        .map_or(text, |(i, _)| &text[..i])
}

/// Klient `llama-server --embedding`.
#[derive(Debug, Clone)]
pub struct HttpEmbedder {
    http: reqwest::Client,
    base_url: String,
    /// Název modelu (soubor bez přípony) – součást `model_id`.
    model: String,
    /// Instrukce pro dotaz; `None` = symetrický model bez instrukce.
    query_instruction: Option<String>,
    /// Zkrácení vektoru (Matryoshka); `None` = plný rozměr.
    dims: Option<usize>,
    /// Kolik textů v jednom požadavku.
    batch: usize,
}

impl HttpEmbedder {
    pub fn new(base_url: impl Into<String>, model: impl Into<String>) -> Result<Self, LlmError> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| LlmError::Connection(e.to_string()))?;
        Ok(Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            model: model.into(),
            query_instruction: None,
            dims: None,
            batch: 32,
        })
    }

    pub fn with_query_instruction(mut self, instruction: Option<String>) -> Self {
        self.query_instruction = instruction.filter(|s| !s.trim().is_empty());
        self
    }

    pub fn with_dims(mut self, dims: Option<usize>) -> Self {
        self.dims = dims.filter(|d| *d > 0);
        self
    }

    pub fn with_batch(mut self, batch: usize) -> Self {
        self.batch = batch.max(1);
        self
    }

    /// Text tak, jak jde do modelu.
    pub fn prepare(&self, text: &str, kind: EmbedKind) -> String {
        let text = clip(text, MAX_CHARS);
        match (&self.query_instruction, kind) {
            (Some(i), EmbedKind::Query) => format!("Instruct: {i}\nQuery: {text}"),
            _ => text.to_string(),
        }
    }

    async fn post(&self, texts: &[String], kind: EmbedKind) -> Result<reqwest::Response, LlmError> {
        let input: Vec<String> = texts.iter().map(|t| self.prepare(t, kind)).collect();
        self.http
            .post(format!("{}/v1/embeddings", self.base_url))
            .json(&json!({"input": input, "model": self.model, "encoding_format": "float"}))
            .send()
            .await
            .map_err(|e| LlmError::Connection(e.to_string()))
    }

    pub async fn health(&self) -> bool {
        self.http
            .get(format!("{}/health", self.base_url))
            .timeout(Duration::from_secs(3))
            .send()
            .await
            .map(|r| r.status().is_success())
            .unwrap_or(false)
    }
}

/// Zkrácení a normalizace na délku 1 (nulový vektor zůstane nulový).
pub fn finish_vector(mut v: Vec<f32>, dims: Option<usize>) -> Vec<f32> {
    if let Some(d) = dims
        && d < v.len()
    {
        v.truncate(d);
    }
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        v.iter_mut().for_each(|x| *x /= norm);
    }
    v
}

#[async_trait]
impl Embedder for HttpEmbedder {
    fn model_id(&self) -> String {
        match self.dims {
            Some(d) => format!("{}@{d}", self.model),
            None => self.model.clone(),
        }
    }

    async fn embed(&self, texts: &[String], kind: EmbedKind) -> Result<Vec<Vec<f32>>, LlmError> {
        let mut out = Vec::with_capacity(texts.len());
        for chunk in texts.chunks(self.batch) {
            let mut resp = self.post(chunk, kind).await?;
            // text s hodně tokeny na znak (čísla, base64) se do kontextu nevejde ani po uříznutí
            if resp.status().as_u16() == 400 {
                let short: Vec<String> = chunk
                    .iter()
                    .map(|t| clip(t, MAX_CHARS / 4).to_string())
                    .collect();
                resp = self.post(&short, kind).await?;
            }
            let status = resp.status().as_u16();
            if status != 200 {
                let body = resp.text().await.unwrap_or_default();
                return Err(LlmError::Http { status, body });
            }
            let v: Value = resp
                .json()
                .await
                .map_err(|e| LlmError::Protocol(e.to_string()))?;
            let mut data: Vec<(usize, Vec<f32>)> = v["data"]
                .as_array()
                .ok_or_else(|| LlmError::Protocol("odpověď bez `data`".into()))?
                .iter()
                .map(|d| {
                    let idx = d["index"].as_u64().unwrap_or(0) as usize;
                    let vec = d["embedding"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_f64())
                                .map(|x| x as f32)
                                .collect()
                        })
                        .unwrap_or_default();
                    (idx, vec)
                })
                .collect();
            data.sort_by_key(|(i, _)| *i);
            if data.len() != chunk.len() || data.iter().any(|(_, v)| v.is_empty()) {
                return Err(LlmError::Protocol(format!(
                    "čekal jsem {} vektorů, přišlo {}",
                    chunk.len(),
                    data.len()
                )));
            }
            out.extend(data.into_iter().map(|(_, v)| finish_vector(v, self.dims)));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_clipped_on_char_boundary() {
        let e = HttpEmbedder::new("http://x", "m").unwrap();
        let long = "č".repeat(MAX_CHARS + 10);
        assert_eq!(
            e.prepare(&long, EmbedKind::Document).chars().count(),
            MAX_CHARS
        );
        assert_eq!(e.prepare("krátké", EmbedKind::Document), "krátké");
    }

    #[test]
    fn query_gets_instruction_and_vectors_are_unit_length() {
        let e = HttpEmbedder::new("http://x", "m")
            .unwrap()
            .with_query_instruction(Some("Najdi vzpomínky".into()))
            .with_dims(Some(2));
        assert_eq!(
            e.prepare("ahoj", EmbedKind::Query),
            "Instruct: Najdi vzpomínky\nQuery: ahoj"
        );
        assert_eq!(e.prepare("ahoj", EmbedKind::Document), "ahoj");
        assert_eq!(e.model_id(), "m@2");
        let v = finish_vector(vec![3.0, 4.0, 12.0], Some(2));
        assert_eq!(v.len(), 2);
        assert!((v[0] - 0.6).abs() < 1e-6 && (v[1] - 0.8).abs() < 1e-6);
        assert_eq!(finish_vector(vec![0.0, 0.0], None), vec![0.0, 0.0]);
    }
}
