//! `golem image "popis"`: obrázek z příkazové řádky (docs/10 kap. 3).

use std::io::Write;
use std::path::PathBuf;

use anyhow::Context;
use golem_app::GolemEnv;
use golem_app::media::{Images, dimensions};
use golem_media::ImageRequest;

#[derive(clap::Args)]
pub struct ImageArgs {
    /// Co má na obrázku být (anglicky vychází líp)
    #[arg(required_unless_present = "models")]
    pub prompt: Option<String>,
    /// square, landscape, portrait
    #[arg(long, default_value = "square")]
    pub format: String,
    /// Model z [media.image.models]
    #[arg(long)]
    pub model: Option<String>,
    #[arg(long)]
    pub seed: Option<u32>,
    #[arg(long)]
    pub steps: Option<u32>,
    /// Předloha k úpravě (i víckrát)
    #[arg(long = "ref", value_name = "SOUBOR")]
    pub refs: Vec<PathBuf>,
    /// Uložit kopii sem
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// Jen vypsat modely
    #[arg(long)]
    pub models: bool,
}

pub async fn cmd(a: &ImageArgs) -> anyhow::Result<()> {
    let env = GolemEnv::load()?;
    let images = Images::from_env(&env)
        .context("obrázky jsou vypnuté nebo nenastavené ([media.image] v config/golem.toml)")?;
    if a.models {
        for (name, m) in &images.engine.models {
            let state = match images.engine.missing(name).len() {
                0 => "připravený".to_string(),
                n => format!("chybí {n} souborů"),
            };
            let default = if *name == images.engine.default_model {
                ", výchozí"
            } else {
                ""
            };
            println!("{name:<8} {} ({state}{default})", m.about);
        }
        return Ok(());
    }
    let (width, height) =
        dimensions(Some(&a.format)).context("--format: square, landscape, portrait")?;
    // proces běží ve své složce, cesty předloh proto napevno
    let refs = a
        .refs
        .iter()
        .map(|p| std::path::absolute(p).with_context(|| p.display().to_string()))
        .collect::<anyhow::Result<Vec<_>>>()?;
    let req = ImageRequest {
        prompt: a.prompt.clone().unwrap_or_default(),
        width,
        height,
        steps: a.steps,
        seed: a.seed,
        model: a.model.clone(),
        refs,
        ..Default::default()
    };
    eprintln!("Čekám na GPU a načítám model…");
    let meta = images
        .generate(req, "golem image", |step, total| {
            eprint!("\rKrok {step}/{total} ");
            let _ = std::io::stderr().flush();
        })
        .await?;
    eprintln!();
    let file = images.engine.out_dir.join(&meta.file);
    if let Some(out) = &a.out {
        std::fs::copy(&file, out).with_context(|| out.display().to_string())?;
    }
    println!(
        "{}\n{}×{}, model {}, seed {}, {:.1} s",
        a.out.as_ref().unwrap_or(&file).display(),
        meta.width,
        meta.height,
        meta.model,
        meta.seed,
        meta.elapsed_s
    );
    Ok(())
}
