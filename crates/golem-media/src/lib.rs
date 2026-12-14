//! Multimodalita (docs/10): hlas, obrázky, zvukové efekty, hudba. Každá GPU úloha si nejdřív
//! vyžádá lease od `golem-gpu`. Implementace: sherpa-onnx/whisper-rs (hlas, F4), sd-server (obrázky),
//! python/media (ACE-Step, Stable Audio).

use async_trait::async_trait;

#[derive(Debug, Clone)]
pub struct ImageRequest {
    pub prompt: String,
    pub negative: Option<String>,
    pub width: u32,
    pub height: u32,
    pub steps: u32,
    pub seed: Option<u64>,
    pub model: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MusicRequest {
    pub tags: String,
    pub lyrics: Option<String>,
    pub duration_s: u32,
    pub bpm: Option<u32>,
    pub seed: Option<u64>,
}

/// Výsledek = adresa blobu (`b3:…`) + MIME.
#[derive(Debug, Clone)]
pub struct MediaOutput {
    pub blob: String,
    pub mime: String,
}

#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error("GPU lease nezískán: {0}")]
    NoLease(String),
    #[error("engine: {0}")]
    Engine(String),
}

#[async_trait]
pub trait ImageGenerator: Send + Sync {
    async fn generate(&self, req: ImageRequest) -> Result<MediaOutput, MediaError>;
}

#[async_trait]
pub trait MusicGenerator: Send + Sync {
    async fn generate(&self, req: MusicRequest) -> Result<MediaOutput, MediaError>;
}

/// Události hlasové pipeline (VAD → STT → agent → TTS, barge-in).
#[derive(Debug, Clone)]
pub enum VoiceEvent {
    SpeechStart,
    Partial(String),
    Final(String),
    SpeechEnd,
    TtsStarted,
    TtsFinished,
    BargeIn,
}

#[async_trait]
pub trait SpeechToText: Send + Sync {
    /// PCM 16 kHz mono f32 → text (streamovaná varianta ve F4).
    async fn transcribe(&self, pcm: &[f32], lang: Option<&str>) -> Result<String, MediaError>;
}

#[async_trait]
pub trait TextToSpeech: Send + Sync {
    async fn speak(&self, text: &str, voice: &str) -> Result<Vec<f32>, MediaError>;
}
