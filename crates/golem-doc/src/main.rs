//! `golem-doc <soubor> [--pdfium pdfium.dll] [--page N --out strana.png]`
//!
//! Čtečka dokumentů běží jako samostatný krátký proces: parsuje cizí soubory, takže pád nebo
//! zacyklení nesmí vzít s sebou démona (volající má časový limit). Na stdout vypíše Markdown,
//! chybu na stderr. S `--page` uloží stranu PDF jako PNG, aby ji mohl přečíst model (skeny).

mod office;
mod pdf;

use std::io::Write;
use std::path::PathBuf;

use anyhow::{Context, bail};

fn run() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let (mut file, mut pdfium, mut page, mut out) = (None, None, None, None);
    while let Some(a) = args.next() {
        let mut value = || args.next().context("chybí hodnota přepínače");
        match a.to_str() {
            Some("--pdfium") => pdfium = Some(PathBuf::from(value()?)),
            Some("--out") => out = Some(PathBuf::from(value()?)),
            Some("--page") => {
                page = Some(
                    value()?
                        .to_string_lossy()
                        .parse::<u32>()
                        .context("--page chce číslo")?,
                )
            }
            _ => file = Some(PathBuf::from(a)),
        }
    }
    let file = file.context("použití: golem-doc <soubor> [--pdfium dll] [--page N --out png]")?;
    let ext = file
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let text = match (ext.as_str(), page) {
        ("pdf", Some(n)) => pdf::render(&file, pdfium.as_deref(), n, &out.context("chybí --out")?)?,
        ("pdf", None) => pdf::text(&file, pdfium.as_deref())?,
        (_, Some(_)) => bail!("po stranách jde ukázat jen PDF"),
        ("docx" | "docm", _) => office::docx(&file)?,
        ("pptx" | "pptm", _) => office::pptx(&file)?,
        ("xlsx" | "xlsm" | "xlsb" | "xls" | "ods", _) => office::sheets(&file)?,
        _ => bail!("neznámý typ dokumentu .{ext}"),
    };
    std::io::stdout().write_all(text.as_bytes())?;
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("{e:#}");
        std::process::exit(1);
    }
}
