//! Dělení dokumentů na úseky podle struktury (docs/06 kap. 8): Markdown podle nadpisů (cesta
//! nadpisů jako kontext), kód podle bloků na nejvyšší úrovni (symbol jako kontext), text podle
//! odstavců. Úsek se vejde do `max_tokens`; malé sousední úseky se slučují.
//!
//! Kód se dělí heuristikou (prázdný řádek + řádek v prvním sloupci = nový blok), ne podle AST –
//! bez nové závislosti; pro běžné jazyky (Rust, Python, TS/JS, Go…) dává celé funkce a typy.

use crate::estimate_tokens;

/// Verze dělení: zvýšit při změně algoritmu (opětovné přidání dokument přerozdělí).
pub const CHUNKER_VERSION: u32 = 1;

/// Formát dokumentu podle přípony.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocFormat {
    Markdown,
    Text,
    Html,
    Code(String),
}

impl DocFormat {
    /// `None` = nepodporovaný soubor (binární, obrázky, archivy…).
    pub fn from_name(name: &str) -> Option<Self> {
        let ext = name
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        Some(match ext.as_str() {
            "md" | "markdown" | "mdx" => Self::Markdown,
            "txt" | "rst" | "adoc" | "org" | "log" | "csv" => Self::Text,
            "html" | "htm" => Self::Html,
            "rs" | "py" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "go" | "java" | "kt" | "c"
            | "h" | "cpp" | "hpp" | "cc" | "cs" | "rb" | "php" | "swift" | "lua" | "sh" | "ps1"
            | "sql" | "toml" | "yaml" | "yml" | "json" | "css" | "scss" | "vue" | "svelte" => {
                Self::Code(ext)
            }
            _ => return None,
        })
    }

    pub fn as_str(&self) -> String {
        match self {
            Self::Markdown => "markdown".into(),
            Self::Text => "text".into(),
            Self::Html => "html".into(),
            Self::Code(l) => format!("code:{l}"),
        }
    }
}

/// Úsek dokumentu (řádky číslované od 1).
#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    pub context: String,
    pub content: String,
    pub start_line: usize,
    pub end_line: usize,
}

/// Jednotka před slučováním: rozsah řádků se stejným kontextem a jeho text (u příliš dlouhého
/// řádku jen část – víc jednotek pak sdílí rozsah řádků).
#[derive(Debug, Clone)]
struct Unit {
    context: String,
    start: usize,
    end: usize, // exkluzivně (index řádku)
    text: String,
}

fn unit(lines: &[&str], context: &str, start: usize, end: usize) -> Unit {
    Unit {
        context: context.to_string(),
        start,
        end,
        text: lines[start..end].join("\n"),
    }
}

fn is_fence(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("```") || t.starts_with("~~~")
}

fn heading(line: &str) -> Option<(usize, String)> {
    let t = line.trim_end();
    let level = t.chars().take_while(|c| *c == '#').count();
    if !(1..=6).contains(&level) || !t[level..].starts_with(' ') {
        return None;
    }
    let title = t[level..].trim().trim_end_matches('#').trim();
    (!title.is_empty()).then(|| (level, title.to_string()))
}

/// Řádek kódu, který začíná definici (pro kontext úseku).
fn symbol(line: &str) -> Option<String> {
    const KW: &[&str] = &[
        "pub ",
        "fn ",
        "async ",
        "impl ",
        "impl<",
        "struct ",
        "enum ",
        "trait ",
        "mod ",
        "type ",
        "const ",
        "static ",
        "macro_rules!",
        "def ",
        "class ",
        "function ",
        "export ",
        "interface ",
        "func ",
        "package ",
        "public ",
        "private ",
        "protected ",
        "CREATE ",
        "[",
    ];
    let t = line.trim_end();
    if t.starts_with(char::is_whitespace) || !KW.iter().any(|k| t.starts_with(k)) {
        return None;
    }
    let s = t.trim_end_matches(['{', ':', '(']).trim();
    Some(s.chars().take(90).collect())
}

/// Rozsahy oddělené prázdnými řádky (mimo bloky kódu u Markdownu).
fn blocks(lines: &[&str], start: usize, end: usize, fences: bool) -> Vec<(usize, usize)> {
    let mut out = vec![];
    let mut cur: Option<usize> = None;
    let mut fence = false;
    for (i, line) in lines.iter().enumerate().take(end).skip(start) {
        if fences && is_fence(line) {
            fence = !fence;
        }
        if !fence && line.trim().is_empty() {
            if let Some(s) = cur.take() {
                out.push((s, i));
            }
        } else if cur.is_none() {
            cur = Some(i);
        }
    }
    if let Some(s) = cur {
        out.push((s, end));
    }
    out
}

/// Text bez prázdných řádků, který se nevejde: po větách, dlouhá věta po slovech, dlouhé
/// „slovo“ (base64, minifikovaný kód) natvrdo po znacích.
fn split_text(text: &str, max: usize) -> Vec<String> {
    let max_chars = ((max as f64) * 3.5) as usize;
    let fits = |s: &str| s.chars().count() <= max_chars;
    let mut sentences: Vec<String> = vec![];
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        cur.push(c);
        let end = matches!(c, '.' | '!' | '?' | ';' | '\n')
            && chars.peek().is_none_or(|n| n.is_whitespace());
        if end {
            sentences.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        sentences.push(cur);
    }
    let mut parts: Vec<String> = vec![];
    for s in sentences {
        if fits(&s) {
            parts.push(s);
            continue;
        }
        for w in s.split_inclusive(char::is_whitespace) {
            if fits(w) {
                parts.push(w.to_string());
            } else {
                let cs: Vec<char> = w.chars().collect();
                parts.extend(cs.chunks(max_chars.max(1)).map(|c| c.iter().collect()));
            }
        }
    }
    let mut out: Vec<String> = vec![];
    let mut piece = String::new();
    for p in parts {
        if !piece.is_empty() && !fits(&format!("{piece}{p}")) {
            out.push(std::mem::take(&mut piece).trim().to_string());
        }
        piece.push_str(&p);
    }
    if !piece.trim().is_empty() {
        out.push(piece.trim().to_string());
    }
    out.retain(|p| !p.is_empty());
    out
}

/// Rozdělí jednotku, která se nevejde: po blocích (prázdné řádky), pak po řádcích, dlouhý
/// řádek po větách.
fn fit(lines: &[&str], u: Unit, max: usize, fences: bool, out: &mut Vec<Unit>) {
    if estimate_tokens(&u.text) <= max {
        out.push(u);
        return;
    }
    let mut bl = blocks(lines, u.start, u.end, fences);
    // samotný nadpis patří k následujícímu bloku (jinak by úsek začínal textem bez nadpisu)
    let mut i = 0;
    while i + 1 < bl.len() {
        let (s, e) = bl[i];
        if fences && e - s == 1 && heading(lines[s]).is_some() {
            bl[i + 1].0 = s;
            bl.remove(i);
        } else {
            i += 1;
        }
    }
    if bl.len() > 1 {
        for (s, e) in bl {
            fit(lines, unit(lines, &u.context, s, e), max, fences, out);
        }
        return;
    }
    let (s, e) = bl.first().copied().unwrap_or((u.start, u.end));
    if e - s > 1 {
        let mut a = s;
        while a < e {
            let mut b = a + 1;
            while b < e && estimate_tokens(&lines[a..b + 1].join("\n")) <= max {
                b += 1;
            }
            fit(lines, unit(lines, &u.context, a, b), max, fences, out);
            a = b;
        }
        return;
    }
    for piece in split_text(&u.text, max) {
        out.push(Unit {
            context: u.context.clone(),
            start: s,
            end: e,
            text: piece,
        });
    }
}

/// Kontext sloučeného úseku: u kódu výčet symbolů, u textu společný předek cesty nadpisů.
fn merge_context(a: &str, b: &str, code: bool) -> String {
    if a == b || b.is_empty() {
        return a.to_string();
    }
    if a.is_empty() {
        return b.to_string();
    }
    if code {
        let mut syms: Vec<&str> = a.split("; ").collect();
        if !syms.contains(&b) && syms.len() < 3 {
            syms.push(b);
        }
        return syms.join("; ");
    }
    let common: Vec<&str> = a
        .split(" › ")
        .zip(b.split(" › "))
        .take_while(|(x, y)| x == y)
        .map(|(x, _)| x)
        .collect();
    if common.is_empty() {
        a.to_string()
    } else {
        common.join(" › ")
    }
}

/// Sloučí sousední jednotky do `max`: když je rozpracovaný úsek menší než `min`, nebo mají
/// stejný kontext.
fn merge(units: Vec<Unit>, max: usize, min: usize, code: bool) -> Vec<Chunk> {
    let mut out: Vec<Unit> = vec![];
    for u in units {
        if let Some(last) = out.last_mut() {
            let lt = estimate_tokens(&last.text);
            let joined = lt + estimate_tokens(&u.text);
            if joined <= max && (lt < min || last.context == u.context) {
                let sep = if u.start < last.end {
                    " "
                } else if u.start > last.end {
                    "\n\n"
                } else {
                    "\n"
                };
                last.text = format!("{}{sep}{}", last.text, u.text);
                last.context = merge_context(&last.context, &u.context, code);
                last.end = last.end.max(u.end);
                continue;
            }
        }
        out.push(u);
    }
    out.into_iter()
        .filter_map(|u| {
            let content = u.text.trim().to_string();
            (!content.is_empty()).then(|| Chunk {
                context: u.context,
                content,
                start_line: u.start + 1,
                end_line: u.end,
            })
        })
        .collect()
}

/// Rozdělí text dokumentu na úseky (`html` se má převést na Markdown předem).
pub fn chunk(text: &str, format: &DocFormat, max_tokens: usize) -> Vec<Chunk> {
    let max = max_tokens.max(12);
    let min = (max / 4).max(5).min(max / 2);
    let lines: Vec<&str> = text.lines().collect();
    let mut units = vec![];
    match format {
        DocFormat::Markdown | DocFormat::Html => {
            let mut path: Vec<(usize, String)> = vec![];
            let mut fence = false;
            let mut start = 0;
            let mut ctx = String::new();
            for (i, line) in lines.iter().enumerate() {
                if is_fence(line) {
                    fence = !fence;
                }
                if fence {
                    continue;
                }
                if let Some((level, title)) = heading(line) {
                    if i > start {
                        fit(&lines, unit(&lines, &ctx, start, i), max, true, &mut units);
                    }
                    path.retain(|(l, _)| *l < level);
                    path.push((level, title));
                    ctx = path
                        .iter()
                        .map(|(_, t)| t.as_str())
                        .collect::<Vec<_>>()
                        .join(" › ");
                    start = i;
                }
            }
            if lines.len() > start {
                fit(
                    &lines,
                    unit(&lines, &ctx, start, lines.len()),
                    max,
                    true,
                    &mut units,
                );
            }
            merge(units, max, min, false)
        }
        DocFormat::Code(_) => {
            // blok na nejvyšší úrovni: po prázdném řádku začíná řádek v prvním sloupci
            let mut ranges = vec![];
            let mut start = 0;
            for i in 1..lines.len() {
                let l = lines[i];
                let top = !l.is_empty()
                    && !l.starts_with(char::is_whitespace)
                    && !l.starts_with(['}', ')', ']']);
                if top && lines[i - 1].trim().is_empty() && i > start {
                    ranges.push((start, i));
                    start = i;
                }
            }
            if lines.len() > start {
                ranges.push((start, lines.len()));
            }
            for (s, e) in ranges {
                let sym = lines[s..e]
                    .iter()
                    .find_map(|l| symbol(l))
                    .unwrap_or_default();
                fit(&lines, unit(&lines, &sym, s, e), max, false, &mut units);
            }
            merge(units, max, min, true)
        }
        DocFormat::Text => {
            if !lines.is_empty() {
                fit(
                    &lines,
                    unit(&lines, "", 0, lines.len()),
                    max,
                    false,
                    &mut units,
                );
            }
            merge(units, max, min, false)
        }
    }
}

/// Název dokumentu: první nadpis Markdownu, jinak název souboru.
pub fn title_of(text: &str, format: &DocFormat, fallback: &str) -> String {
    if matches!(format, DocFormat::Markdown | DocFormat::Html) {
        let mut fence = false;
        for line in text.lines().take(200) {
            if is_fence(line) {
                fence = !fence;
            }
            if !fence && let Some((_, t)) = heading(line) {
                return t.chars().take(120).collect();
            }
        }
    }
    fallback.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_by_extension() {
        assert_eq!(DocFormat::from_name("README.MD"), Some(DocFormat::Markdown));
        assert_eq!(
            DocFormat::from_name("src/main.rs"),
            Some(DocFormat::Code("rs".into()))
        );
        assert_eq!(DocFormat::from_name("foto.png"), None);
        assert_eq!(DocFormat::from_name("Makefile"), None);
    }

    #[test]
    fn markdown_by_headings_with_path() {
        let text = "# Instalace\n\nÚvod k instalaci.\n\n## Windows\n\nStáhni zip.\n\n```\n# není nadpis\n```\n\n## Linux\n\nPoužij balíček.\n";
        let c = chunk(text, &DocFormat::Markdown, 16);
        let ctx: Vec<&str> = c.iter().map(|c| c.context.as_str()).collect();
        assert!(ctx.contains(&"Instalace › Windows"), "{ctx:?}");
        assert!(ctx.contains(&"Instalace › Linux"));
        assert!(!ctx.iter().any(|c| c.contains("není nadpis")));
        let win = c.iter().find(|c| c.context.ends_with("Windows")).unwrap();
        assert!(
            win.content.contains("# není nadpis"),
            "blok kódu zůstal celý"
        );
        assert_eq!(win.start_line, 5);
        assert_eq!(title_of(text, &DocFormat::Markdown, "x.md"), "Instalace");
        // velký limit: malé sekce se sloučí do jednoho úseku
        assert_eq!(chunk(text, &DocFormat::Markdown, 400).len(), 1);
    }

    #[test]
    fn long_section_splits_to_limit() {
        let para = "Věta o konfiguraci serveru a jeho portech. ".repeat(20);
        let text = format!("# Dlouhé\n\n{para}\n\n{para}\n\n{para}\n");
        let c = chunk(&text, &DocFormat::Markdown, 120);
        assert!(c.len() >= 3, "{}", c.len());
        assert!(c.iter().all(|c| estimate_tokens(&c.content) <= 120 + 5));
        assert!(c.iter().all(|c| c.context == "Dlouhé"));
    }

    #[test]
    fn heading_stays_with_its_content() {
        let table = "| a | b |\n|---|---|\n".to_string()
            + &"| řádek tabulky s hodnotou | 42 |\n".repeat(12);
        let text = format!("# Doc\n\nÚvod.\n\n## Čísla\n\n{table}");
        let c = chunk(&text, &DocFormat::Markdown, 60);
        let first = c.iter().find(|c| c.context == "Doc › Čísla").unwrap();
        assert!(
            first.content.starts_with("## Čísla\n| a | b |")
                || first.content.starts_with("## Čísla\n\n| a | b |"),
            "{first:?}"
        );
        assert!(
            c.iter().all(|c| !c.content.trim().ends_with("## Čísla")),
            "{c:#?}"
        );
    }

    #[test]
    fn code_by_top_level_items() {
        let code = "use std::io;\n\n/// Sečte.\npub fn add(a: i32, b: i32) -> i32 {\n    let s = a + b;\n\n    s\n}\n\nstruct Point {\n    x: i32,\n}\n\nimpl Point {\n    fn norm(&self) -> i32 {\n        self.x\n    }\n}\n";
        let c = chunk(code, &DocFormat::Code("rs".into()), 25);
        let ctx: Vec<&str> = c.iter().map(|c| c.context.as_str()).collect();
        assert!(
            ctx.iter()
                .any(|c| c.starts_with("pub fn add(a: i32, b: i32) -> i32")),
            "{ctx:?}"
        );
        assert!(ctx.iter().any(|c| c.contains("impl Point")), "{ctx:?}");
        let add = c.iter().find(|c| c.context.contains("fn add")).unwrap();
        assert!(add.content.contains("let s = a + b;") && add.content.contains("    s\n}"));
    }
}
