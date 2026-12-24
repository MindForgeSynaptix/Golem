//! PDF přes pdfium (stejná knihovna jako v Chromu).

use std::path::Path;

use anyhow::{Context, bail};
use pdfium_render::prelude::*;

/// Delší strana obrázku strany v pixelech (dost na čtení textu, málo na zaplnění kontextu).
const PAGE_SIDE: i32 = 1500;

fn engine(dll: Option<&Path>) -> anyhow::Result<Pdfium> {
    let dll = dll.context("chybí knihovna pdfium (stáhneš ji v Nastavení, Lokální modely: Čtení PDF)")?;
    let bindings = Pdfium::bind_to_library(dll)
        .with_context(|| format!("knihovna pdfium {} nejde načíst", dll.display()))?;
    Ok(Pdfium::new(bindings))
}

fn open<'a>(pdfium: &'a Pdfium, file: &Path) -> anyhow::Result<PdfDocument<'a>> {
    pdfium.load_pdf_from_file(file, None).map_err(|e| match e {
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError) => {
            anyhow::anyhow!("PDF je chráněné heslem")
        }
        e => anyhow::anyhow!("PDF se nepodařilo otevřít: {e}"),
    })
}

pub fn text(file: &Path, dll: Option<&Path>) -> anyhow::Result<String> {
    let pdfium = engine(dll)?;
    let doc = open(&pdfium, file)?;
    let total = doc.pages().len();
    let mut out = format!("PDF, počet stran: {total}\n");
    for (i, page) in doc.pages().iter().enumerate() {
        out.push_str(&format!("\n## Strana {}\n\n", i + 1));
        let text = page.text().map(|t| t.all()).unwrap_or_default();
        let text = tidy(&text);
        if text.is_empty() {
            out.push_str("(bez textu – nejspíš sken nebo obrázek)\n");
        } else {
            out.push_str(&text);
            out.push('\n');
        }
    }
    Ok(out)
}

/// Řádky bez mezer na koncích, slova rozdělená na konci řádku zpátky dohromady, nejvýš jeden
/// prázdný řádek po sobě.
fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank = true;
    // pdfium značí měkké dělení slova znakem U+0002 nebo U+FFFE
    let joined = text
        .replace("\r\n", "\n")
        .replace(['\u{2}', '\u{fffe}'], "\u{ad}")
        .replace("\u{ad}\n", "")
        .replace('\u{ad}', "");
    for line in joined.lines() {
        let line = line.trim_end();
        if line.trim().is_empty() {
            if !blank {
                out.push('\n');
            }
            blank = true;
        } else {
            out.push_str(line);
            out.push('\n');
            blank = false;
        }
    }
    out.trim_end().to_string()
}

pub fn render(file: &Path, dll: Option<&Path>, number: u32, out: &Path) -> anyhow::Result<String> {
    let pdfium = engine(dll)?;
    let doc = open(&pdfium, file)?;
    let total = doc.pages().len() as u32;
    if number == 0 || number > total {
        bail!("PDF má strany 1 až {total}");
    }
    let page = doc.pages().get((number - 1) as _)?;
    let landscape = page.width() > page.height();
    let cfg = PdfRenderConfig::new();
    let cfg = if landscape {
        cfg.set_target_width(PAGE_SIDE)
    } else {
        cfg.set_target_height(PAGE_SIDE)
    };
    let bitmap = page.render_with_config(&cfg)?;
    let (w, h) = (bitmap.width() as u32, bitmap.height() as u32);
    let rgba = bitmap.as_rgba_bytes();
    let rgb: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(out)?), w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(&rgb)?;
    Ok(format!("strana {number} z {total}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn tidy_joins_hyphenation_and_blank_lines() {
        assert_eq!(
            super::tidy("neoby\u{2}\r\nčejný  \r\n\r\n\r\nkonec\r\n"),
            "neobyčejný\n\nkonec"
        );
    }
}
