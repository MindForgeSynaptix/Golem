//! Souborové nástroje `read`, `write`, `edit` (docs/04 kap. 3).
//!
//! Pravidlo „přečti, než přepíšeš“ s auto-obnovou: přepis/úprava existujícího souboru vyžaduje,
//! aby agent viděl jeho aktuální verzi (hash v `ToolContext::seen_file_hashes`). Když ji neviděl
//! nebo se soubor mezitím změnil, nástroj NEODMÍTNE naslepo – vrátí aktuální obsah, označí ho
//! jako viděný a další pokus projde (zkušenost z Hermesu: holé odmítnutí malý model zasekávalo).

use std::path::Path;

use async_trait::async_trait;
use golem_types::Risk;
use serde::Deserialize;
use serde_json::json;

use crate::{
    Tool, ToolContext, ToolError, ToolOutput, ToolSpec, WriteMode, parse_args, truncate_middle,
};

const MAX_READ_LINES: usize = 2000;
const MAX_LINE_CHARS: usize = 2000;
/// `read` bez `limit` u velkého souboru ukáže jen začátek (malý model jinak zaplní kontext).
const READ_CAP_LINES: usize = 300;
const READ_CAP_BYTES: usize = 16 * 1024;
/// Kolik znaků obsahu se vrátí při auto-obnově (soubor neviděný / změněný).
const RECOVERY_CHARS: usize = 12_000;

pub fn content_hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

pub const MAX_IMAGE_BYTES: usize = 10 << 20;

/// Typ obrázku podle obsahu (jen formáty, které model umí přečíst).
pub fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else {
        None
    }
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8192).any(|&b| b == 0)
}

/// Očíslované řádky jako `cat -n` (1-based); vrací text a celkový počet řádků.
fn numbered(content: &str, offset: usize, limit: usize) -> (String, usize) {
    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len();
    let start = offset.saturating_sub(1).min(total);
    let end = (start + limit).min(total);
    let width = end.max(1).to_string().len();
    let mut out = String::new();
    for (i, line) in lines[start..end].iter().enumerate() {
        let line: String = if line.chars().count() > MAX_LINE_CHARS {
            line.chars().take(MAX_LINE_CHARS).collect::<String>() + " …"
        } else {
            line.to_string()
        };
        out.push_str(&format!("{:>width$}\t{line}\n", start + i + 1));
    }
    (out, total)
}

enum Freshness {
    Fresh,
    NeverRead,
    Changed,
}

fn freshness(ctx: &ToolContext, path: &Path, bytes: &[u8]) -> Freshness {
    match ctx.seen_file_hashes.get(path) {
        None => Freshness::NeverRead,
        Some(h) if *h == content_hash(bytes) => Freshness::Fresh,
        Some(_) => Freshness::Changed,
    }
}

/// Kolikrát je text v souboru doslova (bez ohledu na konce řádků).
fn places(bytes: &[u8], text: &str) -> usize {
    let lf = |s: &str| s.replace("\r\n", "\n");
    lf(&String::from_utf8_lossy(bytes)).matches(&lf(text)).count()
}

/// Auto-obnova: vrátí aktuální obsah a zapamatuje si ho jako viděný.
fn recovery(ctx: &mut ToolContext, path: &Path, bytes: &[u8], why: &str) -> ToolError {
    ctx.seen_file_hashes
        .insert(path.to_path_buf(), content_hash(bytes));
    let text = String::from_utf8_lossy(bytes);
    let (listing, total) = numbered(&text, 1, MAX_READ_LINES);
    ToolError::StaleFile {
        path: ctx.display(path),
        diff: format!(
            "{why} Níže je jeho aktuální obsah ({total} řádků); teď je označený jako přečtený, \
             takže můžeš akci zopakovat – u existujícího souboru raději přes `edit`.\n{}",
            truncate_middle(&listing, RECOVERY_CHARS)
        ),
    }
}

fn spec(
    name: &str,
    description: &str,
    schema: serde_json::Value,
    risk: Risk,
    read_only: bool,
) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: description.into(),
        input_schema: schema,
        risk,
        read_only,
        taints_context: false,
        core: true,
        timeout_s: 30,
        gpu_lease: None,
    }
}

// ---------------------------------------------------------------------------------------------
// read
// ---------------------------------------------------------------------------------------------

pub struct ReadTool(ToolSpec);

impl ReadTool {
    pub fn new() -> Self {
        Self(spec(
            "read",
            "Přečte textový soubor nebo dokument (pdf, docx, xlsx, pptx) jako očíslované řádky, vypíše \
             obsah složky nebo ukáže obrázek (png, jpg). \
             Dlouhé soubory čti po částech přes offset/limit.",
            json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "cesta k souboru nebo složce"},
                    "offset": {"type": "integer", "description": "první řádek (od 1)", "minimum": 1},
                    "limit": {"type": "integer", "description": "max. počet řádků (bez limitu u velkého souboru prvních 300)", "minimum": 1},
                    "page": {"type": "integer", "description": "jen PDF: ukáže stranu jako obrázek (sken, graf, rozložení)", "minimum": 1}
                },
                "required": ["path"]
            }),
            Risk::Low,
            true,
        ))
    }
}

impl Default for ReadTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct ReadArgs {
    path: String,
    #[serde(default)]
    offset: Option<usize>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    page: Option<u32>,
}

#[async_trait]
impl Tool for ReadTool {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }

    async fn run(
        &self,
        args: serde_json::Value,
        ctx: &mut ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let a: ReadArgs = parse_args(args)?;
        let path = ctx.resolve(&a.path);
        if path.is_dir() {
            let mut entries: Vec<String> = std::fs::read_dir(&path)
                .map_err(|e| ToolError::Failed(format!("{}: {e}", ctx.display(&path))))?
                .filter_map(|e| e.ok())
                .map(|e| {
                    let name = e.file_name().to_string_lossy().to_string();
                    if e.path().is_dir() {
                        format!("{name}/")
                    } else {
                        name
                    }
                })
                .collect();
            entries.sort();
            return Ok(ToolOutput::text(
                true,
                format!(
                    "Složka {} ({} položek):\n{}",
                    ctx.display(&path),
                    entries.len(),
                    entries.join("\n")
                ),
            ));
        }
        let fail = |e: String| ToolError::Failed(format!("{}: {e}", ctx.display(&path)));
        if let Some(page) = a.page.filter(|_| crate::doc::is_pdf(&path)) {
            let (Some(docs), Some(root)) = (ctx.docs.clone(), ctx.vision.clone()) else {
                return Err(fail("strany PDF teď nejde ukázat jako obrázek".into()));
            };
            let file = path.clone();
            let (about, png) = tokio::task::spawn_blocking(move || docs.page(&file, page))
                .await
                .map_err(|e| fail(e.to_string()))?
                .map_err(fail)?;
            let blob = crate::checkpoint::put_blob(&root, &png).map_err(|e| fail(e.to_string()))?;
            let mut out = ToolOutput::text(true, format!("{}, {about}:", ctx.display(&path)));
            out.content.push(golem_types::ContentPart::Image { blob, mime: "image/png".into() });
            return Ok(out);
        }
        let document = path.is_file() && crate::doc::is_document(&path);
        let bytes = match ctx.docs.clone().filter(|_| document) {
            Some(docs) => {
                let file = path.clone();
                tokio::task::spawn_blocking(move || docs.text(&file))
                    .await
                    .map_err(|e| fail(e.to_string()))?
                    .map_err(fail)?
                    .into_bytes()
            }
            None => std::fs::read(&path).map_err(|e| fail(e.to_string()))?,
        };
        if let Some(mime) = image_mime(&bytes)
            && let Some(root) = &ctx.vision
        {
            if bytes.len() > MAX_IMAGE_BYTES {
                return Err(ToolError::Failed(format!("{} je moc velký obrázek (limit 10 MB)", ctx.display(&path))));
            }
            let blob = crate::checkpoint::put_blob(root, &bytes).map_err(|e| ToolError::Failed(e.to_string()))?;
            // zkrácená adresa: uživateli ho pak jde ukázat přímo v odpovědi
            let short = &blob[..blob.len().min(15)];
            let about = format!("Obrázek {} (uživateli ho ukážeš řádkem ![popis]({short})):", ctx.display(&path));
            let mut out = ToolOutput::text(true, about);
            out.content.push(golem_types::ContentPart::Image { blob, mime: mime.into() });
            return Ok(out);
        }
        if is_binary(&bytes) {
            return Err(ToolError::Failed(format!(
                "{} je binární soubor ({} bajtů) – read čte jen text",
                ctx.display(&path),
                bytes.len()
            )));
        }
        if !document {
            ctx.seen_file_hashes
                .insert(path.clone(), content_hash(&bytes));
        }
        let text = String::from_utf8_lossy(&bytes);
        if text.is_empty() {
            return Ok(ToolOutput::text(
                true,
                format!("{} je prázdný soubor.", ctx.display(&path)),
            ));
        }
        let offset = a.offset.unwrap_or(1);
        // velký soubor bez limitu: jen začátek + nápověda (grep, pak cílené čtení)
        let capped = a.limit.is_none()
            && (text.len() > READ_CAP_BYTES || text.lines().count() > READ_CAP_LINES);
        let limit = match a.limit {
            Some(l) => l.min(MAX_READ_LINES),
            None if capped => {
                let mut bytes = 0;
                text.lines()
                    .skip(offset.saturating_sub(1))
                    .take(READ_CAP_LINES)
                    .take_while(|l| {
                        bytes += l.len() + 1;
                        bytes <= READ_CAP_BYTES
                    })
                    .count()
                    .max(1)
            }
            None => MAX_READ_LINES,
        };
        let (listing, total) = numbered(&text, offset, limit);
        let shown_end = (offset.saturating_sub(1) + limit).min(total);
        let mut out = listing;
        if shown_end < total {
            if capped {
                out.push_str(&format!(
                    "… soubor má {total} řádků, zobrazeny {offset}–{shown_end}. Najdi místo přes grep \
                     a čti cíleně (offset, limit ≤ 300); další část: read s offset={}\n",
                    shown_end + 1
                ));
            } else {
                out.push_str(&format!(
                    "… soubor má {total} řádků; pokračuj read s offset={}\n",
                    shown_end + 1
                ));
            }
        }
        Ok(ToolOutput::text(true, out))
    }
}

// ---------------------------------------------------------------------------------------------
// write
// ---------------------------------------------------------------------------------------------

pub struct WriteTool(ToolSpec);

impl WriteTool {
    pub fn new() -> Self {
        Self(spec(
            "write",
            "Zapíše celý soubor jedním voláním (nový soubor, nebo přepis přečteného souboru). \
             Existující soubor raději upravuj přes edit. mode=append jen pro dopsání useknutého zápisu.",
            json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "cesta k souboru"},
                    "content": {"type": "string", "description": "kompletní obsah souboru"},
                    "mode": {"type": "string", "enum": ["create", "overwrite", "append"],
                             "description": "create = jen nový soubor, overwrite = přepis, append = připojit na konec"}
                },
                "required": ["path", "content"]
            }),
            Risk::Medium,
            false,
        ))
    }
}

impl Default for WriteTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct WriteArgs {
    path: String,
    content: String,
    #[serde(default)]
    mode: Option<WriteMode>,
}

#[async_trait]
impl Tool for WriteTool {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }

    async fn run(
        &self,
        args: serde_json::Value,
        ctx: &mut ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let mut a: WriteArgs = parse_args(args)?;
        let path = ctx.resolve(&a.path);
        let shown = ctx.display(&path);
        if path.is_dir() {
            return Err(ToolError::Failed(format!("{shown} je složka")));
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_string();
        let mut notes: Vec<&str> = Vec::new();
        if let Some(u) = crate::fuzzy::unescape_flat(&a.content, &ext) {
            a.content = u;
            notes.push("obsah přišel jako jeden řádek s doslovnými \\n – převedl jsem je na skutečné řádky");
        }
        if crate::fuzzy::looks_numbered(&a.content)
            && let Some(s) = crate::fuzzy::strip_gutter(&a.content)
        {
            a.content = s;
            notes.push("obsah měl čísla řádků z výstupu read – odstranil jsem je");
        }
        let existing = std::fs::read(&path).ok();
        let mode = a.mode.unwrap_or(if existing.is_some() {
            WriteMode::Overwrite
        } else {
            WriteMode::Create
        });

        let final_bytes: Vec<u8> = match (mode, &existing) {
            (WriteMode::Create, Some(_)) => {
                return Err(ToolError::Failed(format!(
                    "{shown} už existuje – uprav ho přes edit, nebo použij mode=overwrite"
                )));
            }
            (WriteMode::Overwrite, Some(old)) => {
                match freshness(ctx, &path, old) {
                    Freshness::Fresh => {}
                    Freshness::NeverRead => {
                        return Err(recovery(
                            ctx,
                            &path,
                            old,
                            "Soubor už existuje a v této relaci jsi ho nečetl.",
                        ));
                    }
                    Freshness::Changed => {
                        return Err(recovery(
                            ctx,
                            &path,
                            old,
                            "Soubor se od tvého čtení změnil.",
                        ));
                    }
                }
                if let Some(line) =
                    crate::fuzzy::placeholder_line(&a.content, &String::from_utf8_lossy(old))
                {
                    return Err(ToolError::Failed(format!(
                        "Nic jsem nezapsal: nový obsah {shown} obsahuje zkratku „{line}“ – přepis by \
                         smazal zbytek souboru. Pošli celý obsah, nebo změň jen potřebnou část přes edit."
                    )));
                }
                a.content.clone().into_bytes()
            }
            (WriteMode::Append, Some(old)) => {
                let mut b = old.clone();
                b.extend_from_slice(a.content.as_bytes());
                b
            }
            (_, None) => a.content.clone().into_bytes(),
        };
        let was_valid = existing.as_ref().is_none_or(|old| {
            crate::fuzzy::check_structured(&path, &String::from_utf8_lossy(old)).is_ok()
        });
        if was_valid
            && let Err(e) =
                crate::fuzzy::check_structured(&path, &String::from_utf8_lossy(&final_bytes))
        {
            return Err(ToolError::Failed(format!(
                "Nic jsem nezapsal: {shown} by byl neplatný ({e}). Oprav obsah a zapiš znovu."
            )));
        }

        ctx.before_modify(&path)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| ToolError::Failed(format!("{shown}: {e}")))?;
        }
        std::fs::write(&path, &final_bytes)
            .map_err(|e| ToolError::Failed(format!("{shown}: {e}")))?;
        ctx.seen_file_hashes
            .insert(path.clone(), content_hash(&final_bytes));
        let new_text = String::from_utf8_lossy(&final_bytes);
        let lines = new_text.lines().count();
        let verb = match (mode, existing.is_some()) {
            (WriteMode::Append, _) => "Připojeno do",
            (_, true) => "Přepsán",
            (_, false) => "Vytvořen",
        };
        let mut change = String::new();
        if let (WriteMode::Overwrite, Some(old)) = (mode, &existing) {
            let old = String::from_utf8_lossy(old);
            let diff = similar::TextDiff::from_lines(old.as_ref(), new_text.as_ref());
            let (mut plus, mut minus) = (0, 0);
            for c in diff.iter_all_changes() {
                match c.tag() {
                    similar::ChangeTag::Insert => plus += 1,
                    similar::ChangeTag::Delete => minus += 1,
                    similar::ChangeTag::Equal => {}
                }
            }
            change = format!("; +{plus} −{minus} řádků oproti předchozí verzi");
            if ctx.checkpoints.is_some() {
                change.push_str(", ta je v checkpointu");
            }
        }
        let mut text = format!(
            "{verb} {shown} ({lines} řádků, {} bajtů{change}).",
            final_bytes.len()
        );
        for n in notes {
            text.push_str(&format!("\nPozn.: {n}."));
        }
        Ok(ToolOutput::text(true, text))
    }
}

// ---------------------------------------------------------------------------------------------
// edit
// ---------------------------------------------------------------------------------------------

pub struct EditTool(ToolSpec);

impl EditTool {
    pub fn new() -> Self {
        Self(spec(
            "edit",
            "Nahradí v souboru přesný text old_text textem new_text. old_text musí být v souboru \
             právě jednou (přidej okolní řádky pro jednoznačnost), jinak použij replace_all.",
            json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "cesta k souboru"},
                    "old_text": {"type": "string", "description": "přesný text k nahrazení (bez čísel řádků)"},
                    "new_text": {"type": "string", "description": "nový text"},
                    "replace_all": {"type": "boolean", "description": "nahradit všechny výskyty"}
                },
                "required": ["path", "old_text", "new_text"]
            }),
            Risk::Medium,
            false,
        ))
    }
}

impl Default for EditTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct EditArgs {
    path: String,
    old_text: String,
    new_text: String,
    #[serde(default)]
    replace_all: bool,
}

/// Řádky souboru podobné prvnímu neprázdnému řádku `old_text` (nápověda, když text nesedí).
fn near_matches(content: &str, old: &str) -> String {
    let Some(probe) = old.lines().map(str::trim).find(|l| !l.is_empty()) else {
        return String::new();
    };
    let hits: Vec<String> = content
        .lines()
        .enumerate()
        .filter(|(_, l)| l.trim() == probe || (probe.len() >= 8 && l.contains(probe)))
        .take(5)
        .map(|(i, l)| format!("{:>5}\t{l}", i + 1))
        .collect();
    let mut out = String::new();
    if let Some((from, to, ratio)) = crate::fuzzy::closest(content, old) {
        let (listing, _) = numbered(content, from, (to + 1 - from).min(40));
        out.push_str(&format!(
            "\nNejpodobnější místo (řádky {from}–{to}, shoda {:.0} %):\n{listing}",
            ratio * 100.0
        ));
    } else if !hits.is_empty() {
        out.push_str(&format!("\nPodobné řádky v souboru:\n{}", hits.join("\n")));
    }
    out
}

fn short_diff(old: &str, new: &str, name: &str) -> String {
    let diff = similar::TextDiff::from_lines(old, new);
    let text = diff
        .unified_diff()
        .context_radius(2)
        .header(name, name)
        .to_string();
    truncate_middle(&text, 4000)
}

#[async_trait]
impl Tool for EditTool {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }

    async fn run(
        &self,
        args: serde_json::Value,
        ctx: &mut ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let a: EditArgs = parse_args(args)?;
        let path = ctx.resolve(&a.path);
        let shown = ctx.display(&path);
        if a.old_text.is_empty() {
            return Err(ToolError::InvalidArgs(
                "old_text je prázdný – nový soubor vytvoř přes write".into(),
            ));
        }
        if a.old_text == a.new_text {
            return Err(ToolError::InvalidArgs(
                "old_text a new_text jsou stejné – není co měnit".into(),
            ));
        }
        let bytes = std::fs::read(&path).map_err(|e| ToolError::Failed(format!("{shown}: {e}")))?;
        let mut changed = false;
        match freshness(ctx, &path, &bytes) {
            Freshness::Fresh => {}
            // soubor změnil třeba příkaz v shellu, ale upravované místo je pořád stejné a jediné
            Freshness::Changed if places(&bytes, &a.old_text) == 1 => changed = true,
            Freshness::NeverRead => {
                return Err(recovery(
                    ctx,
                    &path,
                    &bytes,
                    "Tento soubor jsi v této relaci ještě nečetl.",
                ));
            }
            Freshness::Changed => {
                return Err(recovery(
                    ctx,
                    &path,
                    &bytes,
                    "Soubor se od tvého čtení změnil.",
                ));
            }
        }
        let content = String::from_utf8(bytes).map_err(|_| {
            ToolError::Failed(format!("{shown} není platné UTF-8 – edit nejde použít"))
        })?;

        // Model píše \n; soubor z Windows může mít \r\n.
        let crlf = content.contains("\r\n");
        let pair = |o: &str, n: &str| {
            if crlf && !content.contains(o) && !o.contains("\r\n") {
                (o.replace('\n', "\r\n"), n.replace('\n', "\r\n"))
            } else {
                (o.to_string(), n.to_string())
            }
        };
        let (mut src_old, mut src_new) = (a.old_text.clone(), a.new_text.clone());
        let (mut old, mut new) = pair(&src_old, &src_new);
        let mut count = content.matches(&old).count();
        let mut notes: Vec<String> = Vec::new();
        // čísla řádků zkopírovaná z výstupu read
        if count == 0
            && let Some(o) = crate::fuzzy::strip_gutter(&src_old)
        {
            src_new = crate::fuzzy::strip_gutter(&src_new).unwrap_or(src_new);
            src_old = o;
            (old, new) = pair(&src_old, &src_new);
            count = content.matches(&old).count();
            notes.push("z old_text/new_text jsem odstranil čísla řádků z read".into());
        }
        let mut fuzzy_match = None;
        if count == 0 && !a.replace_all {
            match crate::fuzzy::find(&content, &src_old) {
                crate::fuzzy::Found::One(m) => {
                    notes.push(format!(
                        "old_text přesně nesouhlasil – použita tolerantní shoda ({}); zkontroluj diff",
                        m.strategy
                    ));
                    fuzzy_match = Some(m);
                }
                crate::fuzzy::Found::Ambiguous { strategy, count } => {
                    return Err(ToolError::Failed(format!(
                        "old_text v {shown} přesně není a přibližně ({strategy}) sedí na {count} \
                         místech – přidej okolní řádky, aby byl jednoznačný. Nic jsem nezměnil."
                    )));
                }
                crate::fuzzy::Found::None => {}
            }
        }
        if count == 0 && fuzzy_match.is_none() {
            // úprava už byla provedena (model ji opakuje)
            let new_lf = src_new.replace("\r\n", "\n");
            let probe = new_lf.trim();
            if probe.len() >= 3
                && !src_old.contains(probe)
                && content.replace("\r\n", "\n").contains(probe)
            {
                return Err(ToolError::Failed(format!(
                    "Nic jsem neměnil: new_text už v {shown} je, úprava byla zřejmě provedena dřív. \
                     Neopakuj ji a pokračuj dalším krokem."
                )));
            }
            let near = near_matches(&content, &src_old);
            let from = if near.is_empty() {
                "nic podobného v něm není, přečti si ho znovu nástrojem read"
            } else {
                "zkopíruj ho z aktuálního obsahu níže"
            };
            return Err(ToolError::Failed(format!(
                "old_text v {shown} nenalezen ani přibližně. Musí odpovídat souboru (bez čísel řádků \
                 z read); {from} a pošli 1–5 řádků.{near}"
            )));
        }
        if count > 1 && !a.replace_all {
            return Err(ToolError::Failed(format!(
                "old_text je v {shown} {count}× – přidej okolní řádky, aby byl jednoznačný, nebo nastav replace_all=true"
            )));
        }
        let updated = if let Some(m) = &fuzzy_match {
            let mut s = content.clone();
            s.replace_range(m.start..m.end, &crate::fuzzy::adapt_new(&src_new, m, crlf));
            s
        } else if a.replace_all {
            content.replace(&old, &new)
        } else {
            content.replacen(&old, &new, 1)
        };
        if crate::fuzzy::check_structured(&path, &content).is_ok()
            && let Err(e) = crate::fuzzy::check_structured(&path, &updated)
        {
            return Err(ToolError::Failed(format!(
                "Nic jsem nezměnil: po úpravě by {shown} byl neplatný ({e}). Oprav new_text."
            )));
        }
        ctx.before_modify(&path)?;
        std::fs::write(&path, updated.as_bytes())
            .map_err(|e| ToolError::Failed(format!("{shown}: {e}")))?;
        if changed {
            // zbytek nové verze agent neviděl, přepsat celý soubor proto dál nesmí
            notes.push("soubor se od tvého čtení změnil i jinde, upravené místo je ale stejné".into());
        } else {
            ctx.seen_file_hashes
                .insert(path.clone(), content_hash(updated.as_bytes()));
        }
        let mut text = format!(
            "Upraven {shown} ({} náhrad{}).",
            if a.replace_all { count } else { 1 },
            if a.replace_all && count > 1 { "y" } else { "a" },
        );
        for n in notes {
            text.push_str(&format!("\nPozn.: {n}."));
        }
        text.push('\n');
        text.push_str(&short_diff(&content, &updated, &shown));
        Ok(ToolOutput::text(true, text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_ctx(name: &str) -> (ToolContext, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("golem-fs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (ToolContext::new(&dir), dir)
    }

    async fn call(
        tool: &dyn Tool,
        ctx: &mut ToolContext,
        args: serde_json::Value,
    ) -> Result<String, String> {
        tool.run(args, ctx)
            .await
            .map(|o| o.as_text())
            .map_err(|e| e.to_string())
    }

    #[tokio::test]
    async fn read_shows_image_only_to_model_with_vision() {
        let (mut ctx, dir) = temp_ctx("obrazek");
        std::fs::write(dir.join("a.png"), b"\x89PNG\r\n\x1a\n\0data").unwrap();
        let args = || json!({"path": "a.png"});
        let err = call(&ReadTool::new(), &mut ctx, args()).await.unwrap_err();
        assert!(err.contains("binární"), "{err}");
        ctx.vision = Some(dir.join("blobs"));
        let out = ReadTool::new().run(args(), &mut ctx).await.unwrap();
        let golem_types::ContentPart::Image { blob, mime } = &out.content[1] else {
            panic!("{out:?}");
        };
        assert_eq!(mime, "image/png");
        assert!(crate::checkpoint::get_blob(&dir.join("blobs"), blob).unwrap().starts_with(b"\x89PNG"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn write_read_edit_cycle() {
        let (mut ctx, dir) = temp_ctx("cycle");
        let (w, r, e) = (WriteTool::new(), ReadTool::new(), EditTool::new());
        let out = call(
            &w,
            &mut ctx,
            json!({"path": "src/a.txt", "content": "port = 8080\nlevel = DEBUG\n"}),
        )
        .await
        .unwrap();
        assert!(out.starts_with("Vytvořen src/a.txt (2 řádků"), "{out}");
        let out = call(&r, &mut ctx, json!({"path": "src/a.txt"}))
            .await
            .unwrap();
        assert_eq!(out, "1\tport = 8080\n2\tlevel = DEBUG\n");
        let out = call(
            &e,
            &mut ctx,
            json!({"path": "src/a.txt", "old_text": "port = 8080", "new_text": "port = 7800"}),
        )
        .await
        .unwrap();
        assert!(
            out.contains("-port = 8080") && out.contains("+port = 7800"),
            "{out}"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("src/a.txt")).unwrap(),
            "port = 7800\nlevel = DEBUG\n"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn unread_or_changed_file_recovers_instead_of_blind_refusal() {
        let (mut ctx, dir) = temp_ctx("stale");
        std::fs::write(dir.join("b.txt"), "a\nb\n").unwrap();
        let e = EditTool::new();
        let args = json!({"path": "b.txt", "old_text": "a\n", "new_text": "A\n"});
        // 1. pokus: soubor nečtený → vrátí obsah a označí ho jako viděný
        let err = call(&e, &mut ctx, args.clone()).await.unwrap_err();
        assert!(err.contains("nečetl") && err.contains("1\ta"), "{err}");
        // 2. pokus projde
        call(&e, &mut ctx, args).await.unwrap();
        // někdo soubor změní zvenku: jednoznačné místo jde upravit dál, přepsat celý soubor ne
        std::fs::write(dir.join("b.txt"), "X\nb\n").unwrap();
        let out = call(&e, &mut ctx, json!({"path": "b.txt", "old_text": "b", "new_text": "c\nc"})).await.unwrap();
        assert!(out.contains("změnil"), "{out}");
        assert_eq!(std::fs::read_to_string(dir.join("b.txt")).unwrap(), "X\nc\nc\n");
        // nejednoznačné místo → aktuální obsah
        let err = call(&e, &mut ctx, json!({"path": "b.txt", "old_text": "c", "new_text": "d"})).await.unwrap_err();
        assert!(err.contains("změnil") && err.contains("1\tX"), "{err}");
        std::fs::write(dir.join("b.txt"), "Y\nb\n").unwrap();
        call(&e, &mut ctx, json!({"path": "b.txt", "old_text": "b", "new_text": "c"})).await.unwrap();
        let w = WriteTool::new();
        let err = call(&w, &mut ctx, json!({"path": "b.txt", "content": "celé znovu"})).await.unwrap_err();
        assert!(err.contains("změnil") && err.contains("1\tY"), "{err}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn edit_handles_crlf_ambiguity_and_missing_text() {
        let (mut ctx, dir) = temp_ctx("crlf");
        std::fs::write(dir.join("c.ini"), "[a]\r\nx = 1\r\n[b]\r\nx = 1\r\n").unwrap();
        let (r, e) = (ReadTool::new(), EditTool::new());
        call(&r, &mut ctx, json!({"path": "c.ini"})).await.unwrap();
        let err = call(
            &e,
            &mut ctx,
            json!({"path": "c.ini", "old_text": "x = 1", "new_text": "x = 2"}),
        )
        .await
        .unwrap_err();
        assert!(err.contains("2×"), "{err}");
        call(
            &e,
            &mut ctx,
            json!({"path": "c.ini", "old_text": "[b]\nx = 1", "new_text": "[b]\nx = 2"}),
        )
        .await
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("c.ini")).unwrap(),
            "[a]\r\nx = 1\r\n[b]\r\nx = 2\r\n"
        );
        let err = call(
            &e,
            &mut ctx,
            json!({"path": "c.ini", "old_text": "  x = 1  zzz", "new_text": "y"}),
        )
        .await
        .unwrap_err();
        assert!(err.contains("nenalezen"), "{err}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn write_create_refuses_existing_and_append_extends() {
        let (mut ctx, dir) = temp_ctx("append");
        let w = WriteTool::new();
        call(&w, &mut ctx, json!({"path": "d.txt", "content": "první\n"}))
            .await
            .unwrap();
        let err = call(
            &w,
            &mut ctx,
            json!({"path": "d.txt", "content": "x", "mode": "create"}),
        )
        .await
        .unwrap_err();
        assert!(err.contains("už existuje"));
        call(
            &w,
            &mut ctx,
            json!({"path": "d.txt", "content": "druhá\n", "mode": "append"}),
        )
        .await
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("d.txt")).unwrap(),
            "první\ndruhá\n"
        );
        // overwrite po vlastním zápisu je v pořádku (hash sedí)
        call(&w, &mut ctx, json!({"path": "d.txt", "content": "nové\n"}))
            .await
            .unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn read_paging_and_directory_listing() {
        let (mut ctx, dir) = temp_ctx("paging");
        let body: String = (1..=10).map(|i| format!("řádek {i}\n")).collect();
        std::fs::write(dir.join("long.txt"), body).unwrap();
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let r = ReadTool::new();
        let out = call(
            &r,
            &mut ctx,
            json!({"path": "long.txt", "offset": 4, "limit": 3}),
        )
        .await
        .unwrap();
        assert!(
            out.starts_with(" 4\třádek 4\n") || out.starts_with("4\třádek 4\n"),
            "{out}"
        );
        assert!(out.contains("offset=7"), "{out}");
        let out = call(&r, &mut ctx, json!({"path": "."})).await.unwrap();
        assert!(out.contains("long.txt") && out.contains("sub/"), "{out}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Tolerantní edit (odsazení, čísla řádků), „už provedeno“, nápověda nejbližšího místa.
    #[tokio::test]
    async fn edit_tolerates_small_model_mistakes() {
        let (mut ctx, dir) = temp_ctx("fuzzyedit");
        let src = "class A:\n    def total(self, xs):\n        return sum(xs)\n";
        std::fs::write(dir.join("a.py"), src).unwrap();
        let (r, e) = (ReadTool::new(), EditTool::new());
        call(&r, &mut ctx, json!({"path": "a.py"})).await.unwrap();
        // bez odsazení → shoda „bez odsazení“, new_text přeodsazený
        let out = call(
            &e,
            &mut ctx,
            json!({"path": "a.py",
            "old_text": "def total(self, xs):\n    return sum(xs)",
            "new_text": "def total(self, xs):\n    return sum(xs) + 1"}),
        )
        .await
        .unwrap();
        assert!(out.contains("tolerantní shoda (bez odsazení)"), "{out}");
        let now = std::fs::read_to_string(dir.join("a.py")).unwrap();
        assert_eq!(
            now,
            "class A:\n    def total(self, xs):\n        return sum(xs) + 1\n"
        );
        // stejná úprava znovu → „už provedeno“, soubor beze změny
        let err = call(
            &e,
            &mut ctx,
            json!({"path": "a.py",
            "old_text": "return sum(xs)\n", "new_text": "return sum(xs) + 1\n"}),
        )
        .await
        .unwrap_err();
        assert!(err.contains("už v a.py je"), "{err}");
        // čísla řádků z read
        let out = call(&e, &mut ctx, json!({"path": "a.py",
            "old_text": "3\t        return sum(xs) + 1", "new_text": "3\t        return sum(xs) + 2"}))
        .await
        .unwrap();
        assert!(out.contains("čísla řádků"), "{out}");
        assert!(
            std::fs::read_to_string(dir.join("a.py"))
                .unwrap()
                .contains("sum(xs) + 2")
        );
        // nic podobného → nápověda s nejbližším místem
        let err = call(
            &e,
            &mut ctx,
            json!({"path": "a.py",
            "old_text": "def total(self, items):\n    return sum(items) * 3", "new_text": "x"}),
        )
        .await
        .unwrap_err();
        assert!(err.contains("Nejpodobnější místo (řádky 2–3"), "{err}");
        // v souboru není nic podobného → neodkazovat na výpis, který nepřijde
        let args = json!({"path": "a.py", "old_text": "<svg viewBox>", "new_text": "x"});
        let err = call(&e, &mut ctx, args).await.unwrap_err();
        assert!(err.contains("nástrojem read") && !err.contains("níže"), "{err}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Zápis: neplatný JSON/TOML se odmítne, zkratka „… zbytek“ při přepisu taky, dvojí escapování
    /// a čísla řádků se opraví.
    #[tokio::test]
    async fn write_guards_against_broken_content() {
        let (mut ctx, dir) = temp_ctx("writeguard");
        let (w, r) = (WriteTool::new(), ReadTool::new());
        let err = call(
            &w,
            &mut ctx,
            json!({"path": "c.json", "content": "{\"a\": 1,}"}),
        )
        .await
        .unwrap_err();
        assert!(
            err.contains("neplatný JSON") && !dir.join("c.json").exists(),
            "{err}"
        );
        call(
            &w,
            &mut ctx,
            json!({"path": "c.toml", "content": "a = 1\n"}),
        )
        .await
        .unwrap();
        let err = call(
            &w,
            &mut ctx,
            json!({"path": "c.toml", "content": "a = [1\n"}),
        )
        .await
        .unwrap_err();
        assert!(err.contains("neplatný TOML"), "{err}");

        let body: String = (0..20)
            .map(|i| format!("def f{i}():\n    return {i}\n"))
            .collect();
        std::fs::write(dir.join("m.py"), &body).unwrap();
        call(&r, &mut ctx, json!({"path": "m.py"})).await.unwrap();
        let err = call(
            &w,
            &mut ctx,
            json!({"path": "m.py",
            "content": "def f0():\n    return 100\n# ... rest of the code unchanged\n"}),
        )
        .await
        .unwrap_err();
        assert!(
            err.contains("zkratku") && std::fs::read_to_string(dir.join("m.py")).unwrap() == body,
            "{err}"
        );
        let out = call(
            &w,
            &mut ctx,
            json!({"path": "m.py", "content": "def f0():\n    return 0\n"}),
        )
        .await
        .unwrap();
        assert!(out.contains("+0 −38 řádků"), "{out}");

        let flat =
            "import sys\\n\\ndef main():\\n    print(sys.argv)\\n    return 0\\n\\n".repeat(4);
        let out = call(&w, &mut ctx, json!({"path": "flat.py", "content": flat}))
            .await
            .unwrap();
        assert!(out.contains("doslovnými"), "{out}");
        assert!(
            std::fs::read_to_string(dir.join("flat.py"))
                .unwrap()
                .starts_with("import sys\n\ndef main():\n")
        );
        let out = call(
            &w,
            &mut ctx,
            json!({"path": "n.py",
            "content": "1\timport os\n2\t\n3\tprint(os.name)\n4\tprint(1)\n"}),
        )
        .await
        .unwrap();
        assert!(out.contains("čísla řádků"), "{out}");
        assert_eq!(
            std::fs::read_to_string(dir.join("n.py")).unwrap(),
            "import os\n\nprint(os.name)\nprint(1)\n"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Velký soubor bez limitu: jen začátek a nápověda; s limitem jako dřív.
    #[tokio::test]
    async fn read_caps_large_file_without_limit() {
        let (mut ctx, dir) = temp_ctx("readcap");
        let body: String = (1..=1000).map(|i| format!("line {i}\n")).collect();
        std::fs::write(dir.join("big.txt"), body).unwrap();
        let r = ReadTool::new();
        let out = call(&r, &mut ctx, json!({"path": "big.txt"}))
            .await
            .unwrap();
        assert!(
            out.contains("line 300\n") && !out.contains("line 301\n"),
            "{}",
            &out[out.len() - 200..]
        );
        assert!(
            out.contains("zobrazeny 1–300") && out.contains("offset=301"),
            "{}",
            &out[out.len() - 200..]
        );
        let out = call(&r, &mut ctx, json!({"path": "big.txt", "limit": 600}))
            .await
            .unwrap();
        assert!(out.contains("line 600\n") && out.contains("offset=601"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
