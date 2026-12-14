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
/// Kolik znaků obsahu se vrátí při auto-obnově (soubor neviděný / změněný).
const RECOVERY_CHARS: usize = 12_000;

pub fn content_hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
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
            "Přečte textový soubor (očíslované řádky) nebo vypíše obsah složky. \
             Dlouhé soubory čti po částech přes offset/limit.",
            json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "cesta k souboru nebo složce"},
                    "offset": {"type": "integer", "description": "první řádek (od 1)", "minimum": 1},
                    "limit": {"type": "integer", "description": "max. počet řádků (výchozí 2000)", "minimum": 1}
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
        let bytes = std::fs::read(&path)
            .map_err(|e| ToolError::Failed(format!("{}: {e}", ctx.display(&path))))?;
        if is_binary(&bytes) {
            return Err(ToolError::Failed(format!(
                "{} je binární soubor ({} bajtů) – read čte jen text",
                ctx.display(&path),
                bytes.len()
            )));
        }
        ctx.seen_file_hashes
            .insert(path.clone(), content_hash(&bytes));
        let text = String::from_utf8_lossy(&bytes);
        if text.is_empty() {
            return Ok(ToolOutput::text(
                true,
                format!("{} je prázdný soubor.", ctx.display(&path)),
            ));
        }
        let offset = a.offset.unwrap_or(1);
        let limit = a.limit.unwrap_or(MAX_READ_LINES).min(MAX_READ_LINES);
        let (listing, total) = numbered(&text, offset, limit);
        let shown_end = (offset.saturating_sub(1) + limit).min(total);
        let mut out = listing;
        if shown_end < total {
            out.push_str(&format!(
                "… soubor má {total} řádků; pokračuj read s offset={}\n",
                shown_end + 1
            ));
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
        let a: WriteArgs = parse_args(args)?;
        let path = ctx.resolve(&a.path);
        let shown = ctx.display(&path);
        if path.is_dir() {
            return Err(ToolError::Failed(format!("{shown} je složka")));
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
                a.content.into_bytes()
            }
            (WriteMode::Append, Some(old)) => {
                let mut b = old.clone();
                b.extend_from_slice(a.content.as_bytes());
                b
            }
            (_, None) => a.content.into_bytes(),
        };

        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| ToolError::Failed(format!("{shown}: {e}")))?;
        }
        std::fs::write(&path, &final_bytes)
            .map_err(|e| ToolError::Failed(format!("{shown}: {e}")))?;
        ctx.seen_file_hashes
            .insert(path.clone(), content_hash(&final_bytes));
        let lines = String::from_utf8_lossy(&final_bytes).lines().count();
        let verb = match (mode, existing.is_some()) {
            (WriteMode::Append, _) => "Připojeno do",
            (_, true) => "Přepsán",
            (_, false) => "Vytvořen",
        };
        Ok(ToolOutput::text(
            true,
            format!(
                "{verb} {shown} ({lines} řádků, {} bajtů).",
                final_bytes.len()
            ),
        ))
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
    if hits.is_empty() {
        String::new()
    } else {
        format!("\nPodobné řádky v souboru:\n{}", hits.join("\n"))
    }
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
        match freshness(ctx, &path, &bytes) {
            Freshness::Fresh => {}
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
        let (old, new) = if crlf && !content.contains(&a.old_text) && !a.old_text.contains("\r\n") {
            (
                a.old_text.replace('\n', "\r\n"),
                a.new_text.replace('\n', "\r\n"),
            )
        } else {
            (a.old_text.clone(), a.new_text.clone())
        };

        let count = content.matches(&old).count();
        if count == 0 {
            return Err(ToolError::Failed(format!(
                "old_text v {shown} nenalezen. Musí přesně odpovídat souboru včetně mezer a odsazení \
                 (bez čísel řádků z read).{}",
                near_matches(&content, &a.old_text)
            )));
        }
        if count > 1 && !a.replace_all {
            return Err(ToolError::Failed(format!(
                "old_text je v {shown} {count}× – přidej okolní řádky, aby byl jednoznačný, nebo nastav replace_all=true"
            )));
        }
        let updated = if a.replace_all {
            content.replace(&old, &new)
        } else {
            content.replacen(&old, &new, 1)
        };
        std::fs::write(&path, updated.as_bytes())
            .map_err(|e| ToolError::Failed(format!("{shown}: {e}")))?;
        ctx.seen_file_hashes
            .insert(path.clone(), content_hash(updated.as_bytes()));
        Ok(ToolOutput::text(
            true,
            format!(
                "Upraven {shown} ({} náhrad{}).\n{}",
                if a.replace_all { count } else { 1 },
                if a.replace_all && count > 1 { "y" } else { "a" },
                short_diff(&content, &updated, &shown)
            ),
        ))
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
        // někdo soubor změní zvenku → další edit dostane aktuální obsah
        std::fs::write(dir.join("b.txt"), "X\nb\n").unwrap();
        let err = call(
            &e,
            &mut ctx,
            json!({"path": "b.txt", "old_text": "b", "new_text": "c"}),
        )
        .await
        .unwrap_err();
        assert!(err.contains("změnil") && err.contains("1\tX"), "{err}");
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
}
