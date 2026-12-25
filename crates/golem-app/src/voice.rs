//! Hlas v aplikaci (docs/10 kap. 1 a 6): nastavení `[voice]` a nástroj `tts_speak`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::bail;
use async_trait::async_trait;
use golem_media::voice::{Czech, Voice, wav};
use golem_media::{Say, Speech, VoiceConfig, VoiceEngine, spoken};
use golem_tools::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec, parse_args};
use golem_types::Risk;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::GolemEnv;
use crate::media::{MEDIA_SCHEME, media_dir};

/// Nejdelší text pro jednu nahrávku (~20 minut řeči).
const MAX_CHARS: usize = 20_000;

#[derive(Deserialize)]
struct Section {
    #[serde(default)]
    enabled: bool,
    exe: PathBuf,
    stt: PathBuf,
    vad: PathBuf,
    tts: PathBuf,
    #[serde(default = "five")]
    steps: u32,
    default_voice: String,
    #[serde(default = "three")]
    threads: u32,
    #[serde(default = "half")]
    silence_s: f32,
    #[serde(default = "ten_minutes")]
    idle_s: u64,
    #[serde(default)]
    voices: BTreeMap<String, Voice>,
    #[serde(default)]
    czech: bool,
    #[serde(default)]
    czech_exe: PathBuf,
    #[serde(default)]
    czech_model: PathBuf,
}

fn three() -> u32 {
    3
}

fn five() -> u32 {
    5
}

fn half() -> f32 {
    0.5
}

fn ten_minutes() -> u64 {
    600
}

/// Nastavení hlasu; `Ok(None)` = vypnutý.
pub fn config(env: &GolemEnv) -> anyhow::Result<Option<VoiceConfig>> {
    let Some(section) = env.get(&["voice"]) else {
        return Ok(None);
    };
    if section.get("enabled").and_then(|v| v.as_bool()) != Some(true) {
        return Ok(None);
    }
    let s: Section = section.clone().try_into()?;
    debug_assert!(s.enabled);
    if !s.voices.contains_key(&s.default_voice) {
        bail!(
            "[voice] default_voice {} není ve [voice.voices]",
            s.default_voice
        );
    }
    let program = |p: PathBuf| {
        let mut exe = env.root.join(p);
        if cfg!(windows) && exe.extension().is_none() {
            exe.set_extension("exe");
        }
        exe
    };
    let libs = env.get(&["paths", "llamacpp_dir"]).and_then(|v| v.as_str()).unwrap_or("model/bin/llamacpp");
    let czech = s.czech.then(|| Czech {
        exe: program(s.czech_exe),
        model: env.root.join(s.czech_model),
        libs: env.root.join(libs),
    });
    let language = env
        .get(&["app", "language"])
        .and_then(|v| v.as_str())
        .unwrap_or("cs");
    Ok(Some(VoiceConfig {
        exe: program(s.exe),
        stt: env.root.join(s.stt),
        vad: env.root.join(s.vad),
        tts: env.root.join(s.tts),
        steps: s.steps.clamp(2, 16),
        voices: s.voices,
        default_voice: s.default_voice,
        language: language.to_string(),
        threads: s.threads.clamp(1, 32),
        silence_s: s.silence_s.clamp(0.2, 3.0),
        idle: Duration::from_secs(s.idle_s),
        cache: env.data_dir().join("cache").join("stt"),
        czech,
    }))
}

impl GolemEnv {
    /// Hlas (jeden program na proces, společný pro UI i nástroj agenta).
    pub fn voice(&self) -> Option<VoiceEngine> {
        self.voice
            .get_or_init(|| match config(self) {
                Ok(c) => c.map(VoiceEngine::new),
                Err(e) => {
                    tracing::warn!("[voice]: {e:#}");
                    None
                }
            })
            .clone()
    }
}

/// Přečte text po větách do jednoho zvuku.
pub async fn read_aloud(engine: &VoiceEngine, text: &str, say: &Say) -> anyhow::Result<Speech> {
    let mut s = spoken::Sentences::default();
    let mut parts = s.push(text);
    parts.extend(s.finish());
    if parts.is_empty() {
        bail!("text nemá nic k přečtení");
    }
    let mut pcm: Vec<u8> = vec![];
    let (mut rate, mut ms) = (0, 0);
    for p in &parts {
        let one = engine
            .speak(Say {
                text: p.clone(),
                ..say.clone()
            })
            .await?
            .ok_or_else(|| anyhow::anyhow!("čtení někdo přerušil"))?;
        if !pcm.is_empty() {
            // nádech mezi větami
            pcm.resize(pcm.len() + one.rate as usize / 4 * 2, 0);
        }
        (rate, ms) = (one.rate, ms + one.ms);
        pcm.extend_from_slice(&one.pcm);
    }
    Ok(Speech { rate, pcm, ms })
}

/// Přečte delší text do jedné nahrávky a uloží ji do knihovny médií.
pub async fn narrate(
    env_dir: &std::path::Path,
    engine: &VoiceEngine,
    text: &str,
    say: Say,
) -> anyhow::Result<Value> {
    let r = read_aloud(engine, text, &say).await?;
    let now = chrono::Local::now();
    let id = ulid::Ulid::new().to_string();
    let month = now.format("%Y-%m").to_string();
    let file = format!("{month}/{id}.wav");
    let dir = env_dir.join(&month);
    std::fs::create_dir_all(&dir)?;
    let voice = say
        .voice
        .unwrap_or_else(|| engine.config().default_voice.clone());
    let title: String = text
        .trim()
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(80)
        .collect();
    let meta = json!({"file": file, "kind": "speech", "prompt": title, "model": voice,
                      "seconds": r.seconds(), "elapsed_s": r.ms as f32 / 1000.0,
                      "created_at": now.to_rfc3339()});
    std::fs::write(dir.join(format!("{id}.wav")), wav(&r.pcm, r.rate))?;
    std::fs::write(
        dir.join(format!("{id}.json")),
        serde_json::to_string_pretty(&meta)?,
    )?;
    Ok(meta)
}

/// `tts_speak`: text → nahrávka v knihovně (narace, audiokniha, dabing).
pub struct SpeakTool {
    spec: ToolSpec,
    engine: VoiceEngine,
    dir: PathBuf,
}

impl SpeakTool {
    pub fn new(env: &GolemEnv, engine: VoiceEngine) -> Self {
        let voices = &engine.config().voices;
        let names: Vec<_> = voices.keys().collect();
        let about: Vec<_> = voices
            .iter()
            .map(|(n, v)| format!("{n} = {}", v.about))
            .collect();
        Self {
            spec: ToolSpec {
                name: "tts_speak".into(),
                description: "Namluví text do zvukového souboru (vyprávění, dabing). Nahrávku pak \
                              uživateli ukaž řádkem ![popis](golem-media:…) z výsledku. Odpovědi \
                              v chatu nečti, to umí aplikace sama."
                    .into(),
                input_schema: json!({"type": "object", "properties": {
                    "text": {"type": "string", "description": "co přečíst; zkratky a čísla raději slovy"},
                    "voice": {"enum": names, "description": about.join("; ")},
                    "lang": {"type": "string", "description": "kód jazyka textu, výchozí cs"},
                    "speed": {"type": "number", "description": "rychlost 0.5–2, výchozí 1"}
                }, "required": ["text"]}),
                risk: Risk::Low,
                read_only: false,
                taints_context: false,
                core: false,
                timeout_s: 1200,
                gpu_lease: None,
            },
            dir: media_dir(env),
            engine,
        }
    }
}

#[derive(Deserialize)]
struct SpeakArgs {
    text: String,
    #[serde(default)]
    voice: Option<String>,
    #[serde(default)]
    lang: Option<String>,
    #[serde(default)]
    speed: Option<f32>,
}

#[async_trait]
impl Tool for SpeakTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    async fn run(&self, args: Value, _ctx: &mut ToolContext) -> Result<ToolOutput, ToolError> {
        let a: SpeakArgs = parse_args(args)?;
        if a.text.chars().count() > MAX_CHARS {
            return Err(ToolError::InvalidArgs(format!(
                "text je delší než {MAX_CHARS} znaků, rozděl ho"
            )));
        }
        let say = Say {
            voice: a.voice,
            lang: a.lang,
            speed: a.speed,
            ..Default::default()
        };
        let m = narrate(&self.dir, &self.engine, &a.text, say)
            .await
            .map_err(|e| ToolError::Failed(format!("{e:#}")))?;
        Ok(ToolOutput::text(
            true,
            format!(
                "Nahrávka je hotová: ![nahrávka]({MEDIA_SCHEME}{})\n{:.0} s řeči, hlas {}",
                m["file"].as_str().unwrap_or_default(),
                m["seconds"].as_f64().unwrap_or(0.0),
                m["model"].as_str().unwrap_or_default()
            ),
        ))
    }
}
