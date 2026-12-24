//! Hudba a zvukové efekty přes `audiocpp_cli` (audio.cpp, docs/10 kap. 4 a 5). Stejně jako obrázky
//! je každá úloha samostatný proces a GPU si volající půjčí předem.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::MediaError;
use crate::run::{Slot, run};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioKind {
    Music,
    Sfx,
}

/// Model z `[media.audio.music]` nebo `[media.audio.sfx]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioModel {
    pub about: String,
    /// Jméno modelu v popisu nahrávky.
    pub name: String,
    /// `--family` programu.
    pub family: String,
    pub file: PathBuf,
    /// Kolik VRAM si úloha půjčí.
    pub vram_mib: u32,
    /// Nejdelší nahrávka.
    pub max_s: u32,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct AudioRequest {
    pub kind: AudioKind,
    /// Hudba: žánr, nálada, nástroje, hlas. Zvuk: co se děje.
    pub prompt: String,
    /// Text písně se značkami `[verse]`, `[chorus]`; bez něj vznikne instrumentální skladba.
    pub lyrics: Option<String>,
    pub language: Option<String>,
    pub seconds: u32,
    pub bpm: Option<u32>,
    pub seed: Option<u32>,
}

/// Popis hotové nahrávky (`<jméno>.json` vedle souboru).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioMeta {
    pub file: String,
    pub kind: AudioKind,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lyrics: Option<String>,
    pub model: String,
    pub seconds: f32,
    pub seed: u32,
    pub elapsed_s: f32,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub struct AudioEngine {
    pub exe: PathBuf,
    pub music: Option<AudioModel>,
    pub sfx: Option<AudioModel>,
    pub out_dir: PathBuf,
    pub timeout: Duration,
}

const MAX_PROMPT_CHARS: usize = 1000;
const MAX_LYRICS_CHARS: usize = 5000;

impl AudioEngine {
    pub fn model(&self, kind: AudioKind) -> Option<&AudioModel> {
        match kind {
            AudioKind::Music => self.music.as_ref(),
            AudioKind::Sfx => self.sfx.as_ref(),
        }
    }

    /// Je program i model na disku?
    pub fn available(&self, kind: AudioKind) -> bool {
        self.exe.is_file() && self.model(kind).is_some_and(|m| m.file.is_file())
    }

    /// Model připravený k práci, jinak co udělat.
    pub fn ready(&self, kind: AudioKind) -> Result<&AudioModel, MediaError> {
        let m = self.model(kind).ok_or_else(|| {
            MediaError::Invalid("model není nastavený v [media.audio] v config/golem.toml".into())
        })?;
        match [&self.exe, &m.file].into_iter().find(|p| !p.is_file()) {
            None => Ok(m),
            Some(p) => Err(MediaError::Engine(format!(
                "chybí {}; stáhneš to v Nastavení, Lokální modely: Hudba a zvuky",
                p.display()
            ))),
        }
    }

    /// Zkontroluje a srovná zadání do mezí modelu.
    fn check(&self, req: &mut AudioRequest) -> Result<&AudioModel, MediaError> {
        let model = self.ready(req.kind)?;
        req.prompt = req.prompt.trim().to_string();
        if req.prompt.is_empty() || req.prompt.chars().count() > MAX_PROMPT_CHARS {
            return Err(MediaError::Invalid(format!(
                "popis musí mít 1 až {MAX_PROMPT_CHARS} znaků"
            )));
        }
        req.lyrics = req
            .lyrics
            .take()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty());
        if req
            .lyrics
            .as_ref()
            .is_some_and(|l| l.chars().count() > MAX_LYRICS_CHARS)
        {
            return Err(MediaError::Invalid(format!(
                "text písně je delší než {MAX_LYRICS_CHARS} znaků"
            )));
        }
        req.seconds = req.seconds.clamp(1, model.max_s);
        req.bpm = req.bpm.map(|b| b.clamp(30, 300));
        Ok(model)
    }

    fn command(model: &AudioModel, req: &AudioRequest, seed: u32, out: &Path) -> Vec<String> {
        let mut a: Vec<String> = vec![];
        let mut opt = |k: &str, v: String| {
            a.push(k.into());
            a.push(v);
        };
        opt("--task", "gen".into());
        opt("--family", model.family.clone());
        opt("--model", model.file.display().to_string());
        opt("--text", req.prompt.clone());
        opt("--duration-seconds", req.seconds.to_string());
        opt("--seed", seed.to_string());
        opt("--out", out.display().to_string());
        if req.kind == AudioKind::Music {
            let lyrics = req.lyrics.as_deref().unwrap_or("[Instrumental]");
            opt("--lyrics", lyrics.into());
            if let Some(l) = req.language.as_ref().filter(|_| req.lyrics.is_some()) {
                opt("--language", l.clone());
            }
            if let Some(b) = req.bpm {
                opt("--request-option", format!("bpm={b}"));
            }
        }
        a.extend(model.args.iter().cloned());
        a
    }

    pub async fn generate(&self, req: AudioRequest) -> Result<AudioMeta, MediaError> {
        let mut req = req;
        let model = self.check(&mut req)?;
        let slot = Slot::new(&self.out_dir, "wav")?;
        let seed = req.seed.unwrap_or(slot.seed);
        let started = Instant::now();
        let args = Self::command(model, &req, seed, &slot.path);
        run(&self.exe, args, self.timeout, &slot.path, |_, _| {}).await?;
        let seconds = wav_seconds(&slot.path).unwrap_or(req.seconds as f32);
        let meta = AudioMeta {
            file: slot.rel.clone(),
            kind: req.kind,
            prompt: req.prompt,
            lyrics: req.lyrics,
            model: model.name.clone(),
            seconds,
            seed,
            elapsed_s: started.elapsed().as_secs_f32(),
            created_at: slot.created_at.clone(),
        };
        slot.describe(&meta)?;
        Ok(meta)
    }
}

/// Délka PCM nahrávky podle hlavičky WAV.
fn wav_seconds(path: &Path) -> Option<f32> {
    use std::io::Read;
    let size = std::fs::metadata(path).ok()?.len();
    let mut head = [0u8; 44];
    std::fs::File::open(path).ok()?.read_exact(&mut head).ok()?;
    let rate = u32::from_le_bytes(head[28..32].try_into().ok()?);
    (&head[..4] == b"RIFF" && rate > 0).then(|| (size.saturating_sub(44)) as f32 / rate as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> AudioEngine {
        let exe = std::env::current_exe().unwrap();
        let model = |max_s| AudioModel {
            about: String::new(),
            name: "m".into(),
            family: "f".into(),
            file: exe.clone(),
            vram_mib: 1,
            max_s,
            args: vec!["--backend".into(), "cuda".into()],
        };
        AudioEngine {
            music: Some(model(240)),
            sfx: Some(model(30)),
            out_dir: std::env::temp_dir(),
            timeout: Duration::from_secs(5),
            exe,
        }
    }

    fn request(kind: AudioKind) -> AudioRequest {
        AudioRequest {
            kind,
            prompt: " déšť na okně ".into(),
            lyrics: Some("  ".into()),
            language: Some("cs".into()),
            seconds: 9000,
            bpm: Some(5),
            seed: None,
        }
    }

    #[test]
    fn request_fits_the_model() {
        let e = engine();
        let mut r = request(AudioKind::Sfx);
        e.check(&mut r).unwrap();
        assert_eq!(
            (r.seconds, r.bpm, r.prompt.as_str()),
            (30, Some(30), "déšť na okně")
        );
        assert!(r.lyrics.is_none());
        r.prompt = " ".into();
        assert!(e.check(&mut r).is_err());
        let mut e = engine();
        e.sfx = None;
        assert!(!e.available(AudioKind::Sfx) && e.available(AudioKind::Music));
        e.exe = "neni.exe".into();
        let err = e.check(&mut request(AudioKind::Music)).unwrap_err();
        assert!(err.to_string().contains("Hudba a zvuky"));
    }

    #[test]
    fn lyrics_only_for_music() {
        let e = engine();
        let has = |a: &[String], k: &str, v: &str| a.windows(2).any(|w| w == [k, v]);
        let mut r = request(AudioKind::Music);
        let m = e.check(&mut r).unwrap();
        let a = AudioEngine::command(m, &r, 7, Path::new("o.wav"));
        assert!(has(&a, "--lyrics", "[Instrumental]") && !a.contains(&"--language".to_string()));
        r.lyrics = Some("[verse]\nPrší \"a\" & prší".into());
        let a = AudioEngine::command(m, &r, 7, Path::new("o.wav"));
        assert!(has(&a, "--lyrics", "[verse]\nPrší \"a\" & prší") && has(&a, "--language", "cs"));
        r.kind = AudioKind::Sfx;
        let a = AudioEngine::command(m, &r, 7, Path::new("o.wav"));
        assert!(!a.contains(&"--lyrics".to_string()) && has(&a, "--seed", "7"));
    }
}
