//! `golem music` a `golem sfx`: hudba a zvukové efekty z příkazové řádky (docs/10 kap. 4 a 5).

use std::path::PathBuf;

use anyhow::Context;
use golem_app::GolemEnv;
use golem_app::sounds::{Sounds, song_seconds};
use golem_media::{AudioKind, AudioRequest};

#[derive(clap::Args)]
pub struct SfxArgs {
    /// Co má znít (anglicky)
    pub prompt: String,
    /// Délka v sekundách
    #[arg(long, default_value_t = 5)]
    pub seconds: u32,
    #[arg(long)]
    pub seed: Option<u32>,
    /// Uložit kopii sem (.wav)
    #[arg(long)]
    pub out: Option<PathBuf>,
}

#[derive(clap::Args)]
pub struct MusicArgs {
    /// Žánr, nálada, nástroje, typ hlasu (anglicky)
    pub style: String,
    /// Soubor s textem písně ([verse], [chorus]); bez něj vznikne instrumentální skladba
    #[arg(long, value_name = "SOUBOR")]
    pub lyrics: Option<PathBuf>,
    /// Jazyk textu
    #[arg(long, default_value = "cs")]
    pub language: String,
    /// Délka v sekundách (výchozí podle textu, instrumentální 60)
    #[arg(long)]
    pub seconds: Option<u32>,
    #[arg(long)]
    pub bpm: Option<u32>,
    #[arg(long)]
    pub seed: Option<u32>,
    /// Uložit kopii sem (.wav)
    #[arg(long)]
    pub out: Option<PathBuf>,
}

pub async fn sfx(a: &SfxArgs) -> anyhow::Result<()> {
    let req = AudioRequest {
        kind: AudioKind::Sfx,
        prompt: a.prompt.clone(),
        lyrics: None,
        language: None,
        seconds: a.seconds,
        bpm: None,
        seed: a.seed,
    };
    make(&sounds()?, req, "golem sfx", a.out.as_ref()).await
}

pub async fn music(a: &MusicArgs) -> anyhow::Result<()> {
    let read = |p: &PathBuf| std::fs::read_to_string(p).with_context(|| p.display().to_string());
    let lyrics = a.lyrics.as_ref().map(read).transpose()?;
    let sounds = sounds()?;
    let max = sounds
        .engine
        .model(AudioKind::Music)
        .map_or(60, |m| m.max_s);
    let seconds = song_seconds(lyrics.as_deref(), a.seconds, max).map_err(anyhow::Error::msg)?;
    let req = AudioRequest {
        kind: AudioKind::Music,
        prompt: a.style.clone(),
        lyrics,
        language: Some(a.language.clone()),
        seconds,
        bpm: a.bpm,
        seed: a.seed,
    };
    make(&sounds, req, "golem music", a.out.as_ref()).await
}

fn sounds() -> anyhow::Result<Sounds> {
    Sounds::from_env(&GolemEnv::load()?)
        .context("hudba a zvuky jsou vypnuté nebo nenastavené (Nastavení, Hudba a zvukové efekty)")
}

async fn make(
    sounds: &Sounds,
    req: AudioRequest,
    owner: &str,
    out: Option<&PathBuf>,
) -> anyhow::Result<()> {
    eprintln!("Čekám na GPU a načítám model…");
    let m = sounds.generate(req, owner).await?;
    // složení po částech sjednotí lomítka
    let file: PathBuf = sounds.engine.out_dir.join(&m.file).components().collect();
    if let Some(out) = out {
        std::fs::copy(&file, out).with_context(|| out.display().to_string())?;
    }
    println!(
        "{}\n{:.1} s, model {}, seed {}, vznikla za {:.1} s",
        out.unwrap_or(&file).display(),
        m.seconds,
        m.model,
        m.seed,
        m.elapsed_s
    );
    Ok(())
}
