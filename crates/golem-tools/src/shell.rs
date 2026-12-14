//! Nástroj `shell` (docs/04 kap. 3): PowerShell na Windows, bash jinde.
//! F1: neinteraktivní běh s časovým limitem, stdout+stderr, výstup v UTF-8.
//! Později (F2): PTY (`portable-pty`), běh na pozadí, Job Objects pro sandbox.

use std::process::Stdio;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use golem_types::Risk;
use serde::Deserialize;
use serde_json::json;
use tokio::process::Command;

use crate::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec, parse_args, truncate_middle};

const DEFAULT_TIMEOUT_S: u64 = 120;
const MAX_TIMEOUT_S: u64 = 600;
const MAX_OUTPUT_CHARS: usize = 12_000;

pub struct ShellTool(ToolSpec);

impl ShellTool {
    pub fn new() -> Self {
        let (shell, hint) = if cfg!(windows) {
            (
                "PowerShell",
                "Příkazy piš v syntaxi PowerShellu (např. Get-ChildItem, `;` místo `&&`).",
            )
        } else {
            ("bash", "Příkazy piš v syntaxi bash.")
        };
        Self(ToolSpec {
            name: "shell".into(),
            description: format!(
                "Spustí příkaz v {shell} v pracovní složce a vrátí exit code, stdout a stderr. \
                 Neinteraktivní (žádné dotazy na vstup). {hint}"
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string", "description": "příkaz ke spuštění"},
                    "timeout_s": {"type": "integer", "minimum": 1, "maximum": MAX_TIMEOUT_S,
                                  "description": "časový limit v sekundách (výchozí 120)"},
                    "cwd": {"type": "string", "description": "pracovní složka (výchozí: projekt)"}
                },
                "required": ["command"]
            }),
            risk: Risk::High,
            read_only: false,
            taints_context: false,
            core: true,
            timeout_s: DEFAULT_TIMEOUT_S,
            gpu_lease: None,
        })
    }
}

impl Default for ShellTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct ShellArgs {
    command: String,
    #[serde(default)]
    timeout_s: Option<u64>,
    #[serde(default)]
    cwd: Option<String>,
}

fn build_command(command: &str) -> Command {
    if cfg!(windows) {
        let mut c = Command::new("powershell.exe");
        // UTF-8 výstup, jinak se čeština z konzole (cp852/cp1250) rozpadne.
        let script = format!(
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; $OutputEncoding = [System.Text.Encoding]::UTF8; \
             $ProgressPreference = 'SilentlyContinue'; {command}"
        );
        c.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ]);
        c
    } else {
        let mut c = Command::new("bash");
        c.args(["-c", command]);
        c
    }
}

#[async_trait]
impl Tool for ShellTool {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }

    async fn run(
        &self,
        args: serde_json::Value,
        ctx: &mut ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let a: ShellArgs = parse_args(args)?;
        if a.command.trim().is_empty() {
            return Err(ToolError::InvalidArgs("prázdný příkaz".into()));
        }
        let timeout = a
            .timeout_s
            .unwrap_or(DEFAULT_TIMEOUT_S)
            .clamp(1, MAX_TIMEOUT_S);
        let cwd = a
            .cwd
            .as_deref()
            .map(|p| ctx.resolve(p))
            .unwrap_or_else(|| ctx.cwd.clone());
        if !cwd.is_dir() {
            return Err(ToolError::Failed(format!(
                "pracovní složka {} neexistuje",
                ctx.display(&cwd)
            )));
        }

        let mut cmd = build_command(&a.command);
        cmd.current_dir(&cwd)
            .env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONUTF8", "1")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let started = Instant::now();
        let child = cmd
            .spawn()
            .map_err(|e| ToolError::Failed(format!("nelze spustit shell: {e}")))?;
        let output = match tokio::time::timeout(
            Duration::from_secs(timeout),
            child.wait_with_output(),
        )
        .await
        {
            Ok(Ok(o)) => o,
            Ok(Err(e)) => return Err(ToolError::Failed(format!("běh příkazu selhal: {e}"))),
            // Zahozením future se proces zabije (kill_on_drop).
            Err(_) => return Err(ToolError::Timeout(timeout)),
        };
        let code = output.status.code().unwrap_or(-1);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let mut text = format!(
            "exit code: {code} ({:.1} s)\n",
            started.elapsed().as_secs_f32()
        );
        if !stdout.trim().is_empty() {
            text.push_str(&format!(
                "--- stdout ---\n{}\n",
                truncate_middle(stdout.trim_end(), MAX_OUTPUT_CHARS)
            ));
        }
        if !stderr.trim().is_empty() {
            text.push_str(&format!(
                "--- stderr ---\n{}\n",
                truncate_middle(stderr.trim_end(), MAX_OUTPUT_CHARS / 2)
            ));
        }
        if stdout.trim().is_empty() && stderr.trim().is_empty() {
            text.push_str("(bez výstupu)\n");
        }
        Ok(ToolOutput::text(code == 0, text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn runs_command_with_utf8_and_exit_code() {
        let mut ctx = ToolContext::new(std::env::temp_dir());
        let t = ShellTool::new();
        let out = t
            .run(json!({"command": "echo žluťoučký"}), &mut ctx)
            .await
            .unwrap();
        assert!(out.ok);
        assert!(out.as_text().contains("žluťoučký"), "{}", out.as_text());
        let out = t.run(json!({"command": "exit 3"}), &mut ctx).await.unwrap();
        assert!(
            !out.ok && out.as_text().starts_with("exit code: 3"),
            "{}",
            out.as_text()
        );
    }

    #[tokio::test]
    async fn timeout_kills_command() {
        let mut ctx = ToolContext::new(std::env::temp_dir());
        let cmd = if cfg!(windows) {
            "Start-Sleep -Seconds 30"
        } else {
            "sleep 30"
        };
        let started = Instant::now();
        let err = ShellTool::new()
            .run(json!({"command": cmd, "timeout_s": 2}), &mut ctx)
            .await
            .unwrap_err();
        assert!(matches!(err, ToolError::Timeout(2)));
        assert!(started.elapsed() < Duration::from_secs(15));
    }
}
