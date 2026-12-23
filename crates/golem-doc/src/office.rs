//! DOCX, PPTX (zip s XML) a tabulky (calamine) → Markdown.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use anyhow::Context;
use calamine::{Data, Reader as _};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use zip::ZipArchive;

/// Rozbalená část dokumentu nejvýš 200 MB (obrana proti „zip bombě“).
const MAX_PART: u64 = 200 << 20;

type Zip = ZipArchive<BufReader<File>>;

fn open(file: &Path) -> anyhow::Result<Zip> {
    let f = File::open(file).with_context(|| file.display().to_string())?;
    ZipArchive::new(BufReader::new(f)).context("soubor není platný dokument Office")
}

fn part(zip: &mut Zip, name: &str) -> anyhow::Result<String> {
    let mut xml = String::new();
    zip.by_name(name)
        .with_context(|| format!("v dokumentu chybí {name}"))?
        .take(MAX_PART)
        .read_to_string(&mut xml)?;
    Ok(xml)
}

fn attr(e: &BytesStart, name: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.as_ref() == name)
        .map(|a| a.value.into_owned())
}

/// Tabulka jako Markdown; první řádek je hlavička.
fn table(rows: &[Vec<String>]) -> String {
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut out = String::new();
    for (i, row) in rows.iter().enumerate() {
        out.push('|');
        for c in 0..width {
            let cell = row.get(c).map(String::as_str).unwrap_or("");
            out.push_str(&format!(
                " {} |",
                cell.trim().replace('|', "\\|").replace('\n', " ")
            ));
        }
        out.push('\n');
        if i == 0 {
            out.push_str(&format!("|{}\n", " --- |".repeat(width)));
        }
    }
    out
}

/// Společné pro Word a PowerPoint: odstavce (`p`), text (`t`), tabulky (`tbl`/`tr`/`tc`).
fn paragraphs(xml: &str) -> anyhow::Result<String> {
    let mut reader = Reader::from_str(xml);
    let mut out = String::new();
    let (mut line, mut prefix) = (String::new(), String::new());
    let mut in_text = false;
    // vnořené tabulky se čtou zevnitř ven: (řádky, buňka)
    let mut tables: Vec<(Vec<Vec<String>>, String)> = vec![];
    loop {
        let event = reader.read_event().context("poškozené XML dokumentu")?;
        match &event {
            Event::Start(e) | Event::Empty(e) => {
                let open = matches!(event, Event::Start(_));
                match e.local_name().as_ref() {
                    "t" => in_text = open,
                    "tab" => line.push(' '),
                    "br" | "cr" => line.push('\n'),
                    "pStyle" => {
                        let style = attr(e, "w:val").unwrap_or_default().to_lowercase();
                        let level = style
                            .trim_start_matches(|c: char| !c.is_ascii_digit())
                            .parse::<usize>()
                            .ok();
                        if style.starts_with("heading") || style.starts_with("nadpis") {
                            prefix = format!("{} ", "#".repeat(level.unwrap_or(1).clamp(1, 6)));
                        } else if style == "title" || style == "nzev" {
                            prefix = "# ".into();
                        }
                    }
                    "numPr" if prefix.is_empty() => prefix = "- ".into(),
                    "tbl" if open => tables.push((vec![], String::new())),
                    "tr" if open => {
                        if let Some((rows, _)) = tables.last_mut() {
                            rows.push(vec![]);
                        }
                    }
                    _ => {}
                }
            }
            Event::Text(t) if in_text => line.push_str(t),
            Event::GeneralRef(r) if in_text => {
                let name: &str = r;
                match r.resolve_char_ref()? {
                    Some(c) => line.push(c),
                    None => line
                        .push_str(quick_xml::escape::resolve_predefined_entity(name).unwrap_or("")),
                }
            }
            Event::End(e) => match e.local_name().as_ref() {
                "t" => in_text = false,
                "p" => {
                    let text = std::mem::take(&mut line);
                    let mark = std::mem::take(&mut prefix);
                    if let Some((_, cell)) = tables.last_mut() {
                        cell.push_str(&text);
                        cell.push(' ');
                    } else if !text.trim().is_empty() {
                        out.push_str(&format!(
                            "{mark}{}\n{}",
                            text.trim_end(),
                            if mark == "- " { "" } else { "\n" }
                        ));
                    }
                }
                "tc" => {
                    if let Some((rows, cell)) = tables.last_mut() {
                        let cell = std::mem::take(cell);
                        if let Some(row) = rows.last_mut() {
                            row.push(cell);
                        }
                    }
                }
                "tbl" => {
                    if let Some((rows, _)) = tables.pop() {
                        let md = table(&rows);
                        match tables.last_mut() {
                            Some((_, cell)) => cell.push_str(&rows.concat().join(" ")),
                            None => out.push_str(&format!("{md}\n")),
                        }
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(out)
}

pub fn docx(file: &Path) -> anyhow::Result<String> {
    paragraphs(&part(&mut open(file)?, "word/document.xml")?)
}

pub fn pptx(file: &Path) -> anyhow::Result<String> {
    let mut zip = open(file)?;
    let mut slides: Vec<(u32, String)> = zip
        .file_names()
        .filter_map(|n| {
            let n = n.ok()?;
            Some((
                n.strip_prefix("ppt/slides/slide")?
                    .strip_suffix(".xml")?
                    .parse()
                    .ok()?,
                n.to_string(),
            ))
        })
        .collect();
    slides.sort();
    let mut out = String::new();
    for (n, name) in slides {
        out.push_str(&format!(
            "## Snímek {n}\n\n{}",
            paragraphs(&part(&mut zip, &name)?)?
        ));
    }
    Ok(out)
}

fn cell(d: &Data) -> String {
    match d {
        Data::Empty => String::new(),
        // data a časy čitelně, ne jako pořadové číslo dne
        Data::DateTime(t) if t.is_datetime() => {
            let (y, m, d, h, min, s, _) = t.to_ymd_hms_milli();
            match (h, min, s) {
                (0, 0, 0) => format!("{y}-{m:02}-{d:02}"),
                _ => format!("{y}-{m:02}-{d:02} {h:02}:{min:02}"),
            }
        }
        d => d.to_string(),
    }
}

pub fn sheets(file: &Path) -> anyhow::Result<String> {
    let mut book = calamine::open_workbook_auto(file).context("tabulka se nepodařila otevřít")?;
    let mut out = String::new();
    for name in book.sheet_names() {
        let range = match book.worksheet_range(&name) {
            Ok(r) => r,
            Err(e) => {
                out.push_str(&format!("## List {name}\n\n(nejde přečíst: {e})\n\n"));
                continue;
            }
        };
        let rows: Vec<Vec<String>> = range.rows().map(|r| r.iter().map(cell).collect()).collect();
        let (h, w) = range.get_size();
        out.push_str(&format!(
            "## List {name} ({h} řádků, {w} sloupců)\n\n{}\n",
            table(&rows)
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_paragraphs_lists_and_tables() {
        let xml = r#"<w:document xmlns:w="w"><w:body>
<w:p><w:pPr><w:pStyle w:val="Nadpis1"/></w:pPr><w:r><w:t>Úvod</w:t></w:r></w:p>
<w:p><w:r><w:t xml:space="preserve">Ryba &amp; </w:t></w:r><w:r><w:t>rak &#225;</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr/></w:pPr><w:r><w:t>bod</w:t></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>A|B</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr>
<w:tr><w:tc><w:p><w:r><w:t>1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
</w:body></w:document>"#;
        let md = paragraphs(xml).unwrap();
        assert_eq!(
            md,
            "# Úvod\n\nRyba & rak á\n\n- bod\n| A\\|B |  |\n| --- | --- |\n| 1 | 2 |\n\n"
        );
    }
}
