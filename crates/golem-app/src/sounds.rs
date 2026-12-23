//! Hudba a zvukové efekty v aplikaci (docs/10 kap. 4 a 5): nastavení `[media.audio]`, půjčení GPU
//! a nástroje agenta `music_generate` a `sfx_generate`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use golem_gpu::LeaseKind;
use golem_media::{AudioEngine, AudioKind, AudioMeta, AudioModel, AudioRequest};
use golem_tools::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec, parse_args};
use golem_types::Risk;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::GolemEnv;
use crate::gpulease::GpuClient;
use crate::media::{MEDIA_SCHEME, alt, media_dir};

#[derive(Deserialize)]
struct Section {
    #[serde(default = "yes")]
    enabled: bool,
    exe: PathBuf,
    #[serde(default = "ten_minutes")]
    timeout_s: u64,
    music: Option<AudioModel>,
    sfx: Option<AudioModel>,
}

fn yes() -> bool {
    true
}

fn ten_minutes() -> u64 {
    600
}

/// Generátor hudby a zvuků + půjčování GPU.
#[derive(Clone)]
pub struct Sounds {
    pub engine: AudioEngine,
    gpu: GpuClient,
}

impl Sounds {
    /// `None` = vypnuté nebo nenastavené; chyba v konfiguraci se jen ohlásí.
    pub fn from_env(env: &GolemEnv) -> Option<Self> {
        let s: Section = match env.get(&["media", "audio"])?.clone().try_into() {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("[media.audio]: {e}");
                return None;
            }
        };
        if !s.enabled {
            return None;
        }
        let place = |m: Option<AudioModel>| {
            m.map(|m| AudioModel {
                file: env.root.join(&m.file),
                ..m
            })
        };
        Some(Self {
            engine: AudioEngine {
                exe: env.root.join(s.exe),
                music: place(s.music),
                sfx: place(s.sfx),
                out_dir: media_dir(env),
                timeout: Duration::from_secs(s.timeout_s.max(10)),
            },
            gpu: GpuClient::from_env(env).ok()?,
        })
    }

    /// Půjčí GPU, vytvoří nahrávku a GPU vrátí.
    pub async fn generate(&self, req: AudioRequest, owner: &str) -> anyhow::Result<AudioMeta> {
        let vram = self.engine.ready(req.kind)?.vram_mib;
        let kind = match req.kind {
            AudioKind::Music => LeaseKind::Music,
            AudioKind::Sfx => LeaseKind::Sfx,
        };
        let lease = self.gpu.acquire_or_free(kind, vram, owner).await?;
        let result = self.engine.generate(req).await;
        if let Err(e) = lease.release().await {
            tracing::warn!("GPU se nepodařilo vrátit: {e}");
        }
        Ok(result?)
    }

    /// Nástroje, jejichž model je stažený.
    pub fn tools(self) -> Vec<Arc<dyn Tool>> {
        let sounds = Arc::new(self);
        [AudioKind::Music, AudioKind::Sfx]
            .into_iter()
            .filter(|k| sounds.engine.available(*k))
            .map(|k| Arc::new(SoundTool::new(sounds.clone(), k)) as Arc<dyn Tool>)
            .collect()
    }
}

/// Nástroj agenta. Bez pravidla v policy se ptá (výchozí `ask`).
struct SoundTool {
    spec: ToolSpec,
    kind: AudioKind,
    sounds: Arc<Sounds>,
}

/// Výchozí délka, když ji nikdo neřekne.
fn default_seconds(kind: AudioKind) -> u32 {
    match kind {
        AudioKind::Music => 60,
        AudioKind::Sfx => 5,
    }
}

/// Slova, která se mají zazpívat (bez značek `[verse]`).
fn sung_words(lyrics: &str) -> u32 {
    lyrics
        .lines()
        .filter(|l| !l.trim_start().starts_with('['))
        .flat_map(str::split_whitespace)
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .count() as u32
}

/// Délka písně. Model zazpívá zhruba 0,75 slova za sekundu, při dvojnásobku polovinu textu vynechá
/// (přepis zkušebních písní v eval/reports/F4-zvuk.md).
pub fn song_seconds(lyrics: Option<&str>, asked: Option<u32>, max: u32) -> Result<u32, String> {
    let words = lyrics.map_or(0, sung_words);
    let needed = (words * 4).div_ceil(3);
    if needed > max {
        return Err(format!(
            "text má {words} slov, do nejdelší nahrávky ({max} s) se jich vejde {}",
            max * 3 / 4
        ));
    }
    match asked {
        None if words == 0 => Ok(default_seconds(AudioKind::Music).min(max)),
        None => Ok(needed.max(20).min(max)),
        Some(s) if f64::from(words) > f64::from(s) * 0.9 => Err(format!(
            "text má {words} slov a za {s} s se nezazpívá: zkrať ho nejvýš na {} slov, nebo nastav seconds {needed}",
            s * 3 / 4
        )),
        Some(s) => Ok(s),
    }
}

impl SoundTool {
    fn new(sounds: Arc<Sounds>, kind: AudioKind) -> Self {
        let max = sounds.engine.model(kind).map_or(30, |m| m.max_s);
        let seconds = json!({"type": "integer", "minimum": 1, "maximum": max,
        "description": match kind {
            AudioKind::Music => "délka v sekundách; bez ní se určí podle textu (instrumentální 60)",
            AudioKind::Sfx => "délka v sekundách, výchozí 5",
        }});
        let seed =
            json!({"type": "integer", "description": "stejný seed a zadání = stejný výsledek"});
        let save_as =
            json!({"type": "string", "description": "uložit kopii do projektu (cesta .wav)"});
        let (name, description, input_schema, lease) = match kind {
            AudioKind::Music => (
                "music_generate",
                "Složí hudbu nebo píseň. Trvá desítky sekund. Nahrávku pak uživateli ukaž řádkem \
                 ![popis](golem-media:…) z výsledku. Neslyšíš ji, netvrď, jak zní.",
                json!({"type": "object", "properties": {
                    "style": {"type": "string", "description": "anglicky: žánr, nálada, nástroje, tempo, typ hlasu"},
                    "lyrics": {"type": "string", "description": "text písně v jazyce, ve kterém se má zpívat; části uveď značkami [verse], [chorus], [bridge] na vlastním řádku. Za sekundu se zazpívá jen asi 0,75 slova, na minutu tedy 45 slov (8 krátkých veršů). Bez textu = instrumentální"},
                    "language": {"type": "string", "description": "kód jazyka textu, výchozí cs"},
                    "bpm": {"type": "integer"},
                    "seconds": seconds, "seed": seed, "save_as": save_as
                }, "required": ["style"]}),
                "music",
            ),
            AudioKind::Sfx => (
                "sfx_generate",
                "Vytvoří zvukový efekt nebo ruch (kroky, déšť, výbuch, tlačítko do hry). Nahrávku \
                 pak uživateli ukaž řádkem ![popis](golem-media:…) z výsledku. Neslyšíš ji, \
                 netvrď, jak zní.",
                json!({"type": "object", "properties": {
                    "prompt": {"type": "string", "description": "anglicky a konkrétně: co zní, z čeho to je, jak blízko, v jakém prostoru"},
                    "seconds": seconds, "seed": seed, "save_as": save_as
                }, "required": ["prompt"]}),
                "sfx",
            ),
        };
        Self {
            spec: ToolSpec {
                name: name.into(),
                description: description.into(),
                input_schema,
                risk: Risk::Low,
                read_only: false,
                taints_context: false,
                core: false,
                timeout_s: 1800,
                gpu_lease: Some(lease.into()),
            },
            kind,
            sounds,
        }
    }
}

#[derive(Deserialize)]
struct SoundArgs {
    #[serde(alias = "style")]
    prompt: String,
    #[serde(default)]
    lyrics: Option<String>,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    bpm: Option<u32>,
    #[serde(default)]
    seconds: Option<u32>,
    #[serde(default)]
    seed: Option<u32>,
    #[serde(default)]
    save_as: Option<String>,
}

impl SoundTool {
    fn seconds(&self, a: &SoundArgs) -> Result<u32, String> {
        match self.kind {
            AudioKind::Music => {
                let max = self.sounds.engine.model(self.kind).map_or(60, |m| m.max_s);
                song_seconds(a.lyrics.as_deref(), a.seconds, max)
            }
            AudioKind::Sfx => Ok(a.seconds.unwrap_or_else(|| default_seconds(self.kind))),
        }
    }
}

#[async_trait]
impl Tool for SoundTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    /// Text, který se do délky nevejde, se vrátí modelu dřív, než se kdo na cokoli zeptá.
    fn check(&self, args: &Value) -> Option<String> {
        let a: SoundArgs = serde_json::from_value(args.clone()).ok()?;
        self.seconds(&a).err()
    }

    async fn run(&self, args: Value, ctx: &mut ToolContext) -> Result<ToolOutput, ToolError> {
        let a: SoundArgs = parse_args(args)?;
        let seconds = self.seconds(&a).map_err(ToolError::InvalidArgs)?;
        if a.prompt.chars().filter(|c| c.is_alphabetic()).count() < 3 {
            return Err(ToolError::InvalidArgs("popiš, co má znít".into()));
        }
        // cíl v projektu ověřit dřív, než se začne počítat
        let copy_to = a.save_as.as_ref().map(|s| ctx.resolve(s));
        if let Some(p) = &copy_to
            && !(p.starts_with(&ctx.project_root)
                && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav")))
        {
            return Err(ToolError::InvalidArgs(
                "save_as musí být cesta .wav v projektu".into(),
            ));
        }
        let req = AudioRequest {
            kind: self.kind,
            prompt: a.prompt,
            lyrics: a.lyrics,
            language: Some(a.language.unwrap_or_else(|| "cs".into())),
            seconds,
            bpm: a.bpm,
            seed: a.seed,
        };
        let failed = |e: String| ToolError::Failed(e);
        let m = self
            .sounds
            .generate(req, "agent")
            .await
            .map_err(|e| failed(format!("{e:#}")))?;
        let mut text = format!(
            "Nahrávka je hotová: ![{}]({MEDIA_SCHEME}{})\n{:.0} s, model {}, seed {}, vznikla za {:.0} s",
            alt(&m.prompt),
            m.file,
            m.seconds,
            m.model,
            m.seed,
            m.elapsed_s
        );
        if let Some(p) = copy_to {
            ctx.before_modify(&p)?;
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d).map_err(|e| failed(e.to_string()))?;
            }
            std::fs::copy(self.sounds.engine.out_dir.join(&m.file), &p)
                .map_err(|e| failed(e.to_string()))?;
            text.push_str(&format!("\nKopie v projektu: {}", ctx.display(&p)));
        }
        Ok(ToolOutput::text(true, text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Config v repu se dá načíst a modely jsou v manifestu stahování.
    #[test]
    fn repo_config_matches_downloads() {
        let env = GolemEnv::load().unwrap();
        let s = Sounds::from_env(&env).expect("[media.audio]");
        let manifest = std::fs::read_to_string(env.root.join("config/downloads.toml")).unwrap();
        for k in [AudioKind::Music, AudioKind::Sfx] {
            let file = &s.engine.model(k).expect("model").file;
            let rel = file.strip_prefix(&env.root).unwrap().to_string_lossy();
            assert!(manifest.contains(&rel.replace('\\', "/")), "{rel}");
        }
        assert!(
            Sounds::from_env(&env.without_memory()).is_none(),
            "eval nesmí odkládat měřený model"
        );
    }

    #[test]
    fn lyrics_have_to_fit() {
        let text = format!(
            "[verse]\n{}\n[chorus]\n{}",
            "la ".repeat(30),
            "Goleme, vstávej – ".repeat(8)
        );
        assert_eq!(sung_words(&text), 46);
        assert_eq!(song_seconds(Some(&text), None, 240), Ok(62));
        assert_eq!(song_seconds(Some(&text), Some(60), 240), Ok(60));
        assert!(
            song_seconds(Some(&text), Some(40), 240)
                .unwrap_err()
                .contains("30 slov")
        );
        assert!(song_seconds(Some(&text), None, 40).is_err());
        assert_eq!(song_seconds(None, None, 240), Ok(60));
        assert_eq!(song_seconds(None, Some(15), 240), Ok(15));
    }

    #[tokio::test]
    async fn bad_arguments_stop_before_gpu() {
        let env = GolemEnv::load().unwrap();
        let sounds = Arc::new(Sounds::from_env(&env).unwrap());
        let mut ctx = ToolContext::new(std::env::temp_dir().join("projekt"));
        let t = SoundTool::new(sounds, AudioKind::Sfx);
        for bad in [
            json!({"prompt": "."}),
            json!({"prompt": "rain", "save_as": "../x.wav"}),
            json!({"prompt": "rain", "save_as": "x.exe"}),
        ] {
            let r = t.run(bad.clone(), &mut ctx).await;
            assert!(matches!(r, Err(ToolError::InvalidArgs(_))), "{bad}");
        }
    }
}
