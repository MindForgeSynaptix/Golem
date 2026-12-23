//! Multimodalita (docs/10): hlas, obrázky, hudba a zvukové efekty. Každá GPU úloha si nejdřív
//! vyžádá lease od `golem-gpu`. Práci dělají samostatné programy: `golem-voice` (sherpa-onnx, CPU),
//! `sd-cli` (obrázky), `audiocpp_cli` (hudba a zvuky) a `ffmpeg` (video).

pub mod audio;
pub mod image;
mod run;
pub mod spoken;
pub mod video;
pub mod voice;

pub use audio::{AudioEngine, AudioKind, AudioMeta, AudioModel, AudioRequest};
pub use image::{ImageEngine, ImageMeta, ImageModel, ImageRequest};
pub use video::{Scene, VideoEngine, VideoMeta, VideoRequest};
pub use voice::{Say, Speech, Voice, VoiceConfig, VoiceEngine};

#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error("{0}")]
    Invalid(String),
    #[error("engine: {0}")]
    Engine(String),
}
