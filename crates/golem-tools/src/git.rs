//! Git: nástroje jen pro čtení `git_status`, `git_diff`, `git_log` (docs/04 kap. 3) a pomocné
//! funkce pro worktree izolaci subagentů (`crate::worktree`). Volá `git` CLI (docs/02: gix až
//! bude potřeba výkon). Bez barev, bez dotazů na přihlášení, s časovým limitem.

use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use golem_types::Risk;
use serde::Deserialize;
use serde_json::json;

use crate::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec, parse_args, truncate_middle};

const GIT_TIMEOUT_S: u64 = 60;
const MAX_OUTPUT_CHARS: usize = 12_000;

/// Výstup příkazu git.
#[derive(Debug, Clone)]
pub struct GitOut {
    pub ok: bool,
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl GitOut {
    /// stdout při úspěchu, jinak chyba se stderr.
    pub fn into_result(self, what: &str) -> Result<String, String> {
        if self.ok {
            Ok(self.stdout)
        } else {
            Err(format!("git {what}: {}", self.stderr.trim()))
        }
    }
}

/// Spustí `git <args>` ve složce `dir` (`env` = další proměnné prostředí).
pub async fn git_env(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<GitOut, String> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.args([
        "-c",
        "core.quotepath=false",
        "-c",
        "color.ui=never",
        "-c",
        "core.pager=cat",
    ])
    .args(args)
    .current_dir(dir)
    .env("GIT_TERMINAL_PROMPT", "0")
    .env("GIT_OPTIONAL_LOCKS", "0")
    .env("LC_ALL", "C.UTF-8")
    .stdin(std::process::Stdio::null())
    .kill_on_drop(true);
    for (k, v) in env {
        cmd.env(k, v);
    }
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let out = tokio::time::timeout(Duration::from_secs(GIT_TIMEOUT_S), cmd.output())
        .await
        .map_err(|_| format!("git {} – časový limit {GIT_TIMEOUT_S} s", args.join(" ")))?
        .map_err(|e| format!("git nejde spustit: {e}"))?;
    Ok(GitOut {
        ok: out.status.success(),
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

pub async fn git(dir: &Path, args: &[&str]) -> Result<GitOut, String> {
    git_env(dir, args, &[]).await
}

/// Kořen repozitáře, ve kterém leží `dir` (None = není v gitu nebo git chybí).
pub async fn repo_root(dir: &Path) -> Option<PathBuf> {
    let out = git(dir, &["rev-parse", "--show-toplevel"]).await.ok()?;
    out.ok
        .then(|| PathBuf::from(out.stdout.trim()))
        .map(|p| crate::normalize_path(&p))
}

fn spec(name: &str, description: &str, schema: serde_json::Value) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: description.into(),
        input_schema: schema,
        risk: Risk::Low,
        read_only: true,
        taints_context: false,
        core: true,
        timeout_s: GIT_TIMEOUT_S,
        gpu_lease: None,
    }
}

/// Revize z argumentu: nesmí vypadat jako přepínač (`--output=…` by zapisoval soubor).
fn check_rev(rev: &str) -> Result<&str, ToolError> {
    let rev = rev.trim();
    if rev.is_empty() || rev.starts_with('-') || rev.contains(char::is_whitespace) {
        return Err(ToolError::InvalidArgs(format!("neplatná revize {rev:?}")));
    }
    Ok(rev)
}

async fn run_in_repo(ctx: &ToolContext, args: &[&str]) -> Result<ToolOutput, ToolError> {
    if repo_root(&ctx.cwd).await.is_none() {
        return Ok(ToolOutput::text(
            false,
            "pracovní složka není v git repozitáři (nebo git chybí)",
        ));
    }
    let out = git(&ctx.cwd, args).await.map_err(ToolError::Failed)?;
    if !out.ok {
        return Ok(ToolOutput::text(
            false,
            format!("git skončil s chybou {}:\n{}", out.code, out.stderr.trim()),
        ));
    }
    let text = out.stdout.trim_end();
    Ok(ToolOutput::text(
        true,
        if text.is_empty() {
            "(prázdný výstup)".to_string()
        } else {
            truncate_middle(text, MAX_OUTPUT_CHARS)
        },
    ))
}

pub struct GitStatusTool(ToolSpec);

impl GitStatusTool {
    pub fn new() -> Self {
        Self(spec(
            "git_status",
            "Stav git repozitáře: větev, změněné, přidané a nesledované soubory (git status --short).",
            json!({"type": "object", "properties": {}}),
        ))
    }
}

impl Default for GitStatusTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Tool for GitStatusTool {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }

    async fn run(
        &self,
        _args: serde_json::Value,
        ctx: &mut ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        run_in_repo(ctx, &["status", "--short", "--branch"]).await
    }
}

pub struct GitDiffTool(ToolSpec);

impl GitDiffTool {
    pub fn new() -> Self {
        Self(spec(
            "git_diff",
            "Rozdíly v git repozitáři. Bez argumentů: neuložené změny pracovní kopie. \
             staged = jen připravené ke commitu; rev = porovnat s revizí (např. HEAD~1, main); \
             path = jen soubor/složka; stat = jen přehled změněných souborů.",
            json!({
                "type": "object",
                "properties": {
                    "staged": {"type": "boolean"},
                    "rev": {"type": "string", "description": "revize k porovnání"},
                    "path": {"type": "string"},
                    "stat": {"type": "boolean"}
                }
            }),
        ))
    }
}

impl Default for GitDiffTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize, Default)]
struct DiffArgs {
    #[serde(default)]
    staged: bool,
    rev: Option<String>,
    path: Option<String>,
    #[serde(default)]
    stat: bool,
}

#[async_trait]
impl Tool for GitDiffTool {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }

    async fn run(
        &self,
        args: serde_json::Value,
        ctx: &mut ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let a: DiffArgs = parse_args(args)?;
        let mut argv: Vec<String> = vec!["diff".into(), "--no-ext-diff".into()];
        if a.staged {
            argv.push("--cached".into());
        }
        if a.stat {
            argv.push("--stat".into());
        }
        if let Some(rev) = a.rev.as_deref().filter(|r| !r.trim().is_empty()) {
            argv.push(check_rev(rev)?.to_string());
        }
        argv.push("--".into());
        if let Some(p) = a.path.as_deref().filter(|p| !p.trim().is_empty()) {
            argv.push(ctx.resolve(p).to_string_lossy().into_owned());
        }
        let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
        run_in_repo(ctx, &refs).await
    }
}

pub struct GitLogTool(ToolSpec);

impl GitLogTool {
    pub fn new() -> Self {
        Self(spec(
            "git_log",
            "Historie commitů (nejnovější první): hash, datum, autor, zpráva. n = počet (výchozí 10, \
             max 50); path = jen commity měnící soubor/složku.",
            json!({
                "type": "object",
                "properties": {
                    "n": {"type": "integer", "minimum": 1, "maximum": 50},
                    "path": {"type": "string"}
                }
            }),
        ))
    }
}

impl Default for GitLogTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize, Default)]
struct LogArgs {
    n: Option<u32>,
    path: Option<String>,
}

#[async_trait]
impl Tool for GitLogTool {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }

    async fn run(
        &self,
        args: serde_json::Value,
        ctx: &mut ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let a: LogArgs = parse_args(args)?;
        let n = format!("-n{}", a.n.unwrap_or(10).clamp(1, 50));
        let mut argv: Vec<String> = vec![
            "log".into(),
            n,
            "--date=short".into(),
            "--format=%h %ad %an%d %s".into(),
            "--".into(),
        ];
        if let Some(p) = a.path.as_deref().filter(|p| !p.trim().is_empty()) {
            argv.push(ctx.resolve(p).to_string_lossy().into_owned());
        }
        let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
        run_in_repo(ctx, &refs).await
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Dočasný repozitář s jedním commitem (`a.txt`).
    pub(crate) async fn temp_repo(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("golem-git-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ident: &[(&str, &str)] = &[
            ("GIT_AUTHOR_NAME", "T"),
            ("GIT_AUTHOR_EMAIL", "t@localhost"),
            ("GIT_COMMITTER_NAME", "T"),
            ("GIT_COMMITTER_EMAIL", "t@localhost"),
        ];
        assert!(git(&dir, &["init", "-q", "-b", "main"]).await.unwrap().ok);
        std::fs::write(dir.join("a.txt"), "jedna\n").unwrap();
        assert!(git(&dir, &["add", "-A"]).await.unwrap().ok);
        assert!(
            git_env(&dir, &["commit", "-q", "-m", "první"], ident)
                .await
                .unwrap()
                .ok
        );
        dir
    }

    #[tokio::test]
    async fn status_diff_log() {
        let dir = temp_repo("tools").await;
        std::fs::write(dir.join("a.txt"), "jedna\ndvě\n").unwrap();
        std::fs::write(dir.join("nový.txt"), "x\n").unwrap();
        let mut ctx = ToolContext::new(&dir);

        let s = GitStatusTool::new()
            .run(json!({}), &mut ctx)
            .await
            .unwrap()
            .as_text();
        assert!(
            s.contains("## main") && s.contains(" M a.txt") && s.contains("?? nový.txt"),
            "{s}"
        );

        let d = GitDiffTool::new()
            .run(json!({}), &mut ctx)
            .await
            .unwrap()
            .as_text();
        assert!(d.contains("+dvě"), "{d}");
        let d = GitDiffTool::new()
            .run(json!({"stat": true, "path": "a.txt"}), &mut ctx)
            .await
            .unwrap()
            .as_text();
        assert!(d.contains("a.txt") && d.contains("1 insertion"), "{d}");
        let bad = GitDiffTool::new()
            .run(json!({"rev": "--output=x.txt"}), &mut ctx)
            .await;
        assert!(bad.is_err());
        assert!(!dir.join("x.txt").exists());

        let l = GitLogTool::new()
            .run(json!({"n": 5}), &mut ctx)
            .await
            .unwrap()
            .as_text();
        assert!(l.contains("první"), "{l}");

        let outside = std::env::temp_dir().join(format!("golem-git-none-{}", std::process::id()));
        std::fs::create_dir_all(&outside).unwrap();
        let mut ctx2 = ToolContext::new(&outside);
        let o = GitStatusTool::new()
            .run(json!({}), &mut ctx2)
            .await
            .unwrap();
        assert!(!o.ok);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&outside);
    }
}
