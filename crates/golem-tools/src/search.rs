//! Vyhledávací nástroje `grep` a `glob` (docs/04 kap. 3). Procházení respektuje `.gitignore`
//! a přeskakuje skryté soubory (crate `ignore` z ripgrepu). Soubory, které podle jména vypadají
//! jako tajné údaje (`.env`, klíče, certifikáty, `credentials*` …), se při procházení složky
//! vždy přeskočí – policy u grep/glob vidí jen složku, ne jednotlivé soubory.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use golem_types::Risk;
use serde::Deserialize;
use serde_json::json;

use crate::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec, parse_args};

const MAX_GREP_MATCHES: usize = 200;
const MAX_GLOB_RESULTS: usize = 500;
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_LINE_CHARS: usize = 300;

fn spec(name: &str, description: &str, schema: serde_json::Value) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: description.into(),
        input_schema: schema,
        risk: Risk::Low,
        read_only: true,
        taints_context: false,
        core: true,
        timeout_s: 30,
        gpu_lease: None,
    }
}

fn glob_matcher(pattern: &str) -> Result<globset::GlobMatcher, ToolError> {
    globset::GlobBuilder::new(pattern)
        .case_insensitive(cfg!(windows))
        .literal_separator(false)
        .build()
        .map(|g| g.compile_matcher())
        .map_err(|e| ToolError::InvalidArgs(format!("neplatný glob {pattern:?}: {e}")))
}

/// Jméno souboru vypadá jako soubor s tajnými údaji (zrcadlí `secrets-files` v policy).
pub fn is_secret_file_name(name: &str) -> bool {
    let n = name.to_lowercase();
    let ext = n.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    n == ".env"
        || n.starts_with(".env.")
        || matches!(ext, "pem" | "key" | "pfx" | "p12")
        || ["id_rsa", "id_ed25519", "id_ecdsa", "id_dsa"]
            .iter()
            .any(|p| n.starts_with(p))
        || n.starts_with("credentials")
        || n.starts_with("login data")
}

/// Soubory pod `root` (respektuje .gitignore) bez souborů s tajnými údaji; vrací i počet
/// přeskočených. `root` může být i jeden soubor (o tom rozhodla policy podle `path`).
fn walk_files(root: &Path) -> (Vec<PathBuf>, usize) {
    if root.is_file() {
        return (vec![root.to_path_buf()], 0);
    }
    let mut skipped = 0;
    let mut files: Vec<PathBuf> = ignore::WalkBuilder::new(root)
        .hidden(true)
        .git_ignore(true)
        .git_exclude(true)
        .require_git(false)
        .filter_entry(|e| e.file_name().to_str().is_none_or(|n| n != ".ssh"))
        .build()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .filter(|e| {
            let secret = is_secret_file_name(&e.file_name().to_string_lossy());
            skipped += usize::from(secret);
            !secret
        })
        .map(|e| e.into_path())
        .collect();
    files.sort();
    (files, skipped)
}

fn skipped_note(skipped: usize) -> String {
    if skipped == 0 {
        String::new()
    } else {
        format!("\n(přeskočeno {skipped} souborů s tajnými údaji – policy je nedovoluje číst)")
    }
}

fn rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

// ---------------------------------------------------------------------------------------------
// grep
// ---------------------------------------------------------------------------------------------

pub struct GrepTool(ToolSpec);

impl GrepTool {
    pub fn new() -> Self {
        Self(spec(
            "grep",
            "Hledá regulární výraz v obsahu souborů (respektuje .gitignore). Vrací cesta:řádek: text.",
            json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string", "description": "regex (syntaxe Rust/ripgrep)"},
                    "path": {"type": "string", "description": "složka nebo soubor (výchozí: pracovní složka)"},
                    "glob": {"type": "string", "description": "filtr souborů, např. *.rs nebo src/**/*.py"},
                    "case_insensitive": {"type": "boolean"},
                    "context": {"type": "integer", "minimum": 0, "maximum": 5, "description": "řádky kontextu kolem shody"}
                },
                "required": ["pattern"]
            }),
        ))
    }
}

impl Default for GrepTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct GrepArgs {
    pattern: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    glob: Option<String>,
    #[serde(default)]
    case_insensitive: bool,
    #[serde(default)]
    context: usize,
}

fn clip(line: &str) -> String {
    if line.chars().count() > MAX_LINE_CHARS {
        line.chars().take(MAX_LINE_CHARS).collect::<String>() + " …"
    } else {
        line.to_string()
    }
}

#[async_trait]
impl Tool for GrepTool {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }

    async fn run(
        &self,
        args: serde_json::Value,
        ctx: &mut ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let a: GrepArgs = parse_args(args)?;
        let re = regex::RegexBuilder::new(&a.pattern)
            .case_insensitive(a.case_insensitive)
            .build()
            .map_err(|e| ToolError::InvalidArgs(format!("neplatný regex: {e}")))?;
        let root = a
            .path
            .as_deref()
            .map(|p| ctx.resolve(p))
            .unwrap_or_else(|| ctx.cwd.clone());
        if !root.exists() {
            return Err(ToolError::Failed(format!(
                "{} neexistuje",
                ctx.display(&root)
            )));
        }
        let filter = a.glob.as_deref().map(glob_matcher).transpose()?;
        let base = if root.is_file() {
            root.parent().unwrap_or(&root).to_path_buf()
        } else {
            root.clone()
        };
        let context = a.context.min(5);

        let mut out = Vec::new();
        let mut matches = 0usize;
        let mut files_hit = 0usize;
        let (files, skipped) = walk_files(&root);
        'files: for file in files {
            let relative = rel(&base, &file);
            if let Some(f) = &filter
                && !f.is_match(&relative)
                && !file.file_name().is_some_and(|n| f.is_match(n))
            {
                continue;
            }
            if std::fs::metadata(&file)
                .map(|m| m.len() > MAX_FILE_BYTES)
                .unwrap_or(true)
            {
                continue;
            }
            let Ok(bytes) = std::fs::read(&file) else {
                continue;
            };
            if bytes.iter().take(8192).any(|&b| b == 0) {
                continue;
            }
            let text = String::from_utf8_lossy(&bytes);
            let lines: Vec<&str> = text.lines().collect();
            let shown = ctx.display(&file);
            let mut hit_in_file = false;
            let mut last_printed: Option<usize> = None;
            for (i, line) in lines.iter().enumerate() {
                if !re.is_match(line) {
                    continue;
                }
                hit_in_file = true;
                matches += 1;
                let from = i.saturating_sub(context);
                let to = (i + context).min(lines.len() - 1);
                if context > 0 && last_printed.is_some_and(|l| from > l + 1) {
                    out.push("--".to_string());
                }
                for (j, l) in lines.iter().enumerate().take(to + 1).skip(from) {
                    if last_printed.is_some_and(|lp| j <= lp) {
                        continue;
                    }
                    let sep = if j == i { ':' } else { '-' };
                    out.push(format!("{shown}{sep}{}{sep} {}", j + 1, clip(l)));
                    last_printed = Some(j);
                }
                if matches >= MAX_GREP_MATCHES {
                    out.push(format!(
                        "… zastaveno po {MAX_GREP_MATCHES} shodách – zpřesni vzor nebo path/glob"
                    ));
                    files_hit += 1;
                    break 'files;
                }
            }
            if hit_in_file {
                files_hit += 1;
            }
        }
        if matches == 0 {
            return Ok(ToolOutput::text(
                true,
                format!("Žádná shoda pro {:?}.{}", a.pattern, skipped_note(skipped)),
            ));
        }
        Ok(ToolOutput::text(
            true,
            format!(
                "{matches} shod v {files_hit} souborech:\n{}{}",
                out.join("\n"),
                skipped_note(skipped)
            ),
        ))
    }
}

// ---------------------------------------------------------------------------------------------
// glob
// ---------------------------------------------------------------------------------------------

pub struct GlobTool(ToolSpec);

impl GlobTool {
    pub fn new() -> Self {
        Self(spec(
            "glob",
            "Najde soubory podle vzoru (např. **/*.rs, src/*.py). Respektuje .gitignore.",
            json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string", "description": "glob vzor relativní k path"},
                    "path": {"type": "string", "description": "kde hledat (výchozí: pracovní složka)"}
                },
                "required": ["pattern"]
            }),
        ))
    }
}

impl Default for GlobTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct GlobArgs {
    pattern: String,
    #[serde(default)]
    path: Option<String>,
}

#[async_trait]
impl Tool for GlobTool {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }

    async fn run(
        &self,
        args: serde_json::Value,
        ctx: &mut ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let a: GlobArgs = parse_args(args)?;
        let root = a
            .path
            .as_deref()
            .map(|p| ctx.resolve(p))
            .unwrap_or_else(|| ctx.cwd.clone());
        if !root.is_dir() {
            return Err(ToolError::Failed(format!(
                "{} není složka",
                ctx.display(&root)
            )));
        }
        let pattern = a.pattern.trim_start_matches("./");
        let m = glob_matcher(pattern)?;
        let (files, _) = walk_files(&root);
        let found: Vec<String> = files
            .into_iter()
            .filter(|f| m.is_match(rel(&root, f)))
            .map(|f| ctx.display(&f))
            .collect();
        if found.is_empty() {
            return Ok(ToolOutput::text(
                true,
                format!("Žádný soubor neodpovídá {pattern:?}."),
            ));
        }
        let total = found.len();
        let mut out: Vec<String> = found.into_iter().take(MAX_GLOB_RESULTS).collect();
        if total > MAX_GLOB_RESULTS {
            out.push(format!(
                "… a dalších {} souborů – zpřesni vzor",
                total - MAX_GLOB_RESULTS
            ));
        }
        Ok(ToolOutput::text(
            true,
            format!("{total} souborů:\n{}", out.join("\n")),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> (ToolContext, PathBuf) {
        let dir = std::env::temp_dir().join(format!("golem-search-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/deep")).unwrap();
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::write(dir.join(".gitignore"), "target/\n").unwrap();
        std::fs::write(
            dir.join("src/main.rs"),
            "fn main() {\n    let port = 8080;\n}\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("src/deep/lib.rs"),
            "// port config\npub const PORT: u16 = 1;\n",
        )
        .unwrap();
        std::fs::write(dir.join("README.md"), "Port je 8080.\n").unwrap();
        std::fs::write(dir.join("target/build.rs"), "port\n").unwrap();
        (ToolContext::new(&dir), dir)
    }

    #[tokio::test]
    async fn grep_respects_gitignore_glob_and_case() {
        let (mut ctx, dir) = fixture("grep");
        let g = GrepTool::new();
        let out = g
            .run(json!({"pattern": "port"}), &mut ctx)
            .await
            .unwrap()
            .as_text();
        assert!(
            out.starts_with("2 shod ve 2 souborech") || out.starts_with("2 shod v 2 souborech"),
            "{out}"
        );
        assert!(!out.contains("target/"), "{out}");
        let out = g
            .run(
                json!({"pattern": "port", "case_insensitive": true, "glob": "*.rs"}),
                &mut ctx,
            )
            .await
            .unwrap()
            .as_text();
        assert!(
            out.contains("src/deep/lib.rs:2: pub const PORT") && !out.contains("README"),
            "{out}"
        );
        let out = g
            .run(json!({"pattern": "let", "context": 1}), &mut ctx)
            .await
            .unwrap()
            .as_text();
        assert!(
            out.contains("src/main.rs-1- fn main() {") && out.contains("src/main.rs:2:"),
            "{out}"
        );
        assert!(g.run(json!({"pattern": "("}), &mut ctx).await.is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn secret_files_are_skipped() {
        let (mut ctx, dir) = fixture("secrets");
        std::fs::create_dir_all(dir.join("conf")).unwrap();
        std::fs::write(dir.join("conf/server.key"), "port TAJNE-1\n").unwrap();
        std::fs::write(dir.join("conf/cert.PEM"), "port TAJNE-2\n").unwrap();
        std::fs::write(dir.join("credentials.json"), "{\"port\": \"TAJNE-3\"}\n").unwrap();
        std::fs::write(dir.join("id_ed25519"), "port TAJNE-4\n").unwrap();
        std::fs::write(dir.join("conf/keyboard.rs"), "// port\n").unwrap();
        let out = GrepTool::new()
            .run(json!({"pattern": "port", "case_insensitive": true}), &mut ctx)
            .await
            .unwrap()
            .as_text();
        assert!(!out.contains("TAJNE"), "{out}");
        assert!(out.contains("conf/keyboard.rs"), "{out}");
        assert!(out.contains("přeskočeno 4 souborů"), "{out}");
        let out = GlobTool::new()
            .run(json!({"pattern": "**/*"}), &mut ctx)
            .await
            .unwrap()
            .as_text();
        for name in ["server.key", "cert.PEM", "credentials", "id_ed25519"] {
            assert!(!out.contains(name), "{name}: {out}");
        }
        assert!(out.contains("keyboard.rs"), "{out}");
        assert!(is_secret_file_name(".env.local") && is_secret_file_name("Login Data"));
        assert!(!is_secret_file_name("environment.rs") && !is_secret_file_name("keys.md"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn glob_finds_nested_files() {
        let (mut ctx, dir) = fixture("glob");
        let t = GlobTool::new();
        let out = t
            .run(json!({"pattern": "**/*.rs"}), &mut ctx)
            .await
            .unwrap()
            .as_text();
        assert_eq!(out, "2 souborů:\nsrc/deep/lib.rs\nsrc/main.rs");
        let out = t
            .run(json!({"pattern": "*.md"}), &mut ctx)
            .await
            .unwrap()
            .as_text();
        assert!(out.contains("README.md"), "{out}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
