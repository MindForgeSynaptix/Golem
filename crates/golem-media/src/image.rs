//! Obrázky přes `sd-cli` (stable-diffusion.cpp, docs/10 kap. 3). Každá úloha je samostatný
//! proces: po skončení nezůstane na GPU nic, zrušení je zastavení procesu a pád nic nestrhne.
//! GPU si volající půjčí předem (`golem-gpu`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::MediaError;
use crate::run::{Slot, run};

/// Jeden model z `[media.image.models.<jméno>]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageModel {
    pub about: String,
    /// Volby `sd-cli` s cestou k souboru (`--diffusion-model`, `--llm`, `--vae`, `--model`).
    pub files: BTreeMap<String, PathBuf>,
    pub steps: u32,
    pub cfg_scale: f32,
    /// Kolik VRAM si úloha půjčí.
    pub vram_mib: u32,
    /// Umí upravovat předlohu (`--ref-image`).
    #[serde(default)]
    pub edit: bool,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ImageRequest {
    pub prompt: String,
    pub negative: Option<String>,
    pub width: u32,
    pub height: u32,
    pub steps: Option<u32>,
    pub seed: Option<u32>,
    pub model: Option<String>,
    /// Předlohy k úpravě.
    pub refs: Vec<PathBuf>,
}

/// Hotový obrázek; uloží se i jako `<jméno>.json` vedle souboru.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageMeta {
    pub file: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub negative: Option<String>,
    pub model: String,
    pub width: u32,
    pub height: u32,
    pub steps: u32,
    pub seed: u32,
    pub elapsed_s: f32,
    /// Kolik bylo předloh (0 = obrázek od nuly).
    #[serde(default)]
    pub refs: usize,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub struct ImageEngine {
    pub exe: PathBuf,
    pub models: BTreeMap<String, ImageModel>,
    pub default_model: String,
    pub out_dir: PathBuf,
    pub timeout: Duration,
}

pub const MIN_SIDE: u32 = 256;
pub const MAX_SIDE: u32 = 1536;
const MAX_PROMPT_CHARS: usize = 4000;
/// Modely pracují po blocích 16×16 bodů.
const STEP: u32 = 16;

/// Zaokrouhlí stranu na násobek 16 v povolených mezích.
pub fn fit_side(side: u32) -> u32 {
    (side.clamp(MIN_SIDE, MAX_SIDE) + STEP / 2) / STEP * STEP
}

impl ImageEngine {
    /// Model pro požadavek: zadaný, jinak výchozí; s předlohou takový, který umí úpravy.
    pub fn pick(&self, req: &ImageRequest) -> Result<(&str, &ImageModel), MediaError> {
        let names = || self.models.keys().cloned().collect::<Vec<_>>().join(", ");
        let edit = !req.refs.is_empty();
        let name = match &req.model {
            Some(m) => m.clone(),
            None if edit && !self.models.get(&self.default_model).is_some_and(|m| m.edit) => self
                .models
                .iter()
                .find(|(n, m)| m.edit && self.missing(n).is_empty())
                .map(|(n, _)| n.clone())
                .ok_or_else(|| MediaError::Invalid("žádný model neumí úpravy předlohy".into()))?,
            None => self.default_model.clone(),
        };
        let (name, model) = self.models.get_key_value(&name).ok_or_else(|| {
            MediaError::Invalid(format!("neznámý model {name}; dostupné: {}", names()))
        })?;
        if edit && !model.edit {
            return Err(MediaError::Invalid(format!(
                "model {name} neumí úpravy předlohy"
            )));
        }
        let missing = self.missing(name);
        if !missing.is_empty() {
            return Err(MediaError::Engine(format!(
                "chybí {}; stáhneš to v Nastavení, Lokální modely: Obrázky",
                missing.join(", ")
            )));
        }
        Ok((name, model))
    }

    /// Soubory modelu (a program), které na disku nejsou.
    pub fn missing(&self, model: &str) -> Vec<String> {
        let files = self.models.get(model).map(|m| m.files.values());
        std::iter::once(&self.exe)
            .chain(files.into_iter().flatten())
            .filter(|p| !p.is_file())
            .map(|p| p.display().to_string())
            .collect()
    }

    /// Je připravený aspoň výchozí model?
    pub fn available(&self) -> bool {
        self.models.contains_key(&self.default_model)
            && self.missing(&self.default_model).is_empty()
    }

    fn command(
        &self,
        model: &ImageModel,
        req: &ImageRequest,
        seed: u32,
        out: &Path,
    ) -> Vec<String> {
        let mut a: Vec<String> = vec![];
        let mut opt = |k: &str, v: String| {
            a.push(k.into());
            a.push(v);
        };
        for (flag, path) in &model.files {
            opt(&format!("--{flag}"), path.display().to_string());
        }
        opt("--prompt", req.prompt.clone());
        if let Some(n) = req.negative.as_ref().filter(|n| !n.trim().is_empty()) {
            opt("--negative-prompt", n.clone());
        }
        for r in &req.refs {
            opt("--ref-image", r.display().to_string());
        }
        opt("--width", req.width.to_string());
        opt("--height", req.height.to_string());
        opt("--steps", req.steps.unwrap_or(model.steps).to_string());
        opt("--cfg-scale", model.cfg_scale.to_string());
        opt("--seed", seed.to_string());
        opt("--output", out.display().to_string());
        a.extend(model.args.iter().cloned());
        a
    }

    /// Vytvoří obrázek. `progress` dostává (krok, celkem) při vzorkování.
    pub async fn generate(
        &self,
        req: ImageRequest,
        progress: impl Fn(u32, u32) + Send + 'static,
    ) -> Result<ImageMeta, MediaError> {
        let mut req = req;
        req.prompt = req.prompt.trim().to_string();
        if req.prompt.is_empty() || req.prompt.chars().count() > MAX_PROMPT_CHARS {
            return Err(MediaError::Invalid(format!(
                "popis musí mít 1 až {MAX_PROMPT_CHARS} znaků"
            )));
        }
        for r in &req.refs {
            if !r.is_file() {
                return Err(MediaError::Invalid(format!(
                    "předloha {} neexistuje",
                    r.display()
                )));
            }
        }
        req.width = fit_side(req.width);
        req.height = fit_side(req.height);
        req.steps = req.steps.map(|s| s.clamp(1, 60));
        let (name, model) = self.pick(&req)?;
        let slot = Slot::new(&self.out_dir, "png")?;
        let seed = req.seed.unwrap_or(slot.seed);
        let started = Instant::now();
        let args = self.command(model, &req, seed, &slot.path);
        run(&self.exe, args, self.timeout, &slot.path, progress).await?;
        let meta = ImageMeta {
            file: slot.rel.clone(),
            prompt: req.prompt.clone(),
            negative: req.negative.clone(),
            model: name.to_string(),
            width: req.width,
            height: req.height,
            steps: req.steps.unwrap_or(model.steps),
            seed,
            elapsed_s: started.elapsed().as_secs_f32(),
            refs: req.refs.len(),
            created_at: slot.created_at.clone(),
        };
        slot.describe(&meta)?;
        Ok(meta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(dir: &Path) -> ImageEngine {
        let file = |n: &str| {
            let p = dir.join(n);
            std::fs::write(&p, "x").unwrap();
            p
        };
        let model = |edit| ImageModel {
            about: String::new(),
            files: [("diffusion-model".to_string(), file("m.gguf"))].into(),
            steps: 4,
            cfg_scale: 1.0,
            vram_mib: 5000,
            edit,
            args: vec!["--offload-to-cpu".into()],
        };
        ImageEngine {
            exe: file("sd-cli.exe"),
            models: [
                ("rychly".to_string(), model(false)),
                ("upravy".to_string(), model(true)),
            ]
            .into(),
            default_model: "rychly".into(),
            out_dir: dir.join("out"),
            timeout: Duration::from_secs(20),
        }
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("golem-img-{name}-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn sides_fit_the_model() {
        assert_eq!(
            [10, 500, 1000, 1024, 9000].map(fit_side),
            [256, 496, 1008, 1024, 1536]
        );
    }

    #[test]
    fn picks_model_by_task() {
        let dir = temp("pick");
        let mut e = engine(&dir);
        let mut r = ImageRequest::default();
        assert_eq!(e.pick(&r).unwrap().0, "rychly");
        r.refs = vec![dir.join("m.gguf")];
        assert_eq!(e.pick(&r).unwrap().0, "upravy");
        r.model = Some("rychly".into());
        assert!(e.pick(&r).unwrap_err().to_string().contains("neumí"));
        r.model = Some("jiny".into());
        assert!(e.pick(&r).unwrap_err().to_string().contains("dostupné"));
        e.exe = dir.join("neni.exe");
        r.model = None;
        r.refs.clear();
        assert!(!e.available());
        assert!(
            e.pick(&r)
                .unwrap_err()
                .to_string()
                .contains("Lokální modely")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Prompt jde jako jeden argument, ne přes shell.
    #[test]
    fn prompt_is_a_single_argument() {
        let dir = temp("args");
        let e = engine(&dir);
        let r = ImageRequest {
            prompt: "kočka\" & del *".into(),
            width: 512,
            height: 512,
            refs: vec!["a.png".into()],
            ..Default::default()
        };
        let a = e.command(&e.models["upravy"], &r, 7, Path::new("o.png"));
        let at = a.iter().position(|x| x == "--prompt").unwrap();
        assert_eq!(a[at + 1], "kočka\" & del *");
        assert!(a.windows(2).any(|w| w == ["--ref-image", "a.png"]));
        assert!(a.windows(2).any(|w| w == ["--seed", "7"]));
        assert_eq!(a.last().unwrap(), "--offload-to-cpu");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn failed_process_reports_reason() {
        let dir = temp("fail");
        let mut e = engine(&dir);
        // program, který nespadne na startu, ale volby nezná
        e.exe = std::env::current_exe().unwrap();
        let r = ImageRequest {
            prompt: "x".into(),
            width: 512,
            height: 512,
            ..Default::default()
        };
        let err = e.generate(r, |_, _| {}).await.unwrap_err().to_string();
        assert!(err.contains("skončil s chybou"), "{err}");
        let r = ImageRequest::default();
        assert!(e.generate(r, |_, _| {}).await.is_err(), "prázdný popis");
        let _ = std::fs::remove_dir_all(dir);
    }
}
