//! Nástroj `shell` (docs/04 kap. 3): PowerShell na Windows, bash jinde.
//! F1: neinteraktivní běh s časovým limitem, stdout+stderr, výstup v UTF-8, každý příkaz
//! v Job Objectu (`sandbox`): konec/timeout/přerušení zabije celý strom procesů, limit paměti.
//! V režimu `sandbox-yolo` (nebo vždy, `[sandbox] appcontainer`) běží příkaz navíc
//! v AppContaineru: bez sítě, zápis jen do projektu (`appcontainer.rs`).
//! F2: běh na pozadí (`background: true`, `shell/jobs.rs`, nástroj `shell_job`).
//! Později: PTY (`portable-pty`).

use std::process::Stdio;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use golem_types::Risk;
use serde::Deserialize;
use serde_json::json;
use tokio::process::Command;

use std::sync::Arc;

use crate::background::BackgroundTasks;
use crate::sandbox::{Isolation, JobLimits, JobStats, Sandbox};

pub mod jobs;
pub use jobs::{ShellJobTool, ShellJobs};
use crate::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec, parse_args, truncate_middle};

const DEFAULT_TIMEOUT_S: u64 = 120;
const MAX_TIMEOUT_S: u64 = 600;
const MAX_OUTPUT_CHARS: usize = 12_000;

pub struct ShellTool(ToolSpec, JobLimits, Isolation, Arc<ShellJobs>, Arc<BackgroundTasks>);

impl ShellTool {
    pub fn new() -> Self {
        Self::with_limits(JobLimits::default())
    }

    pub fn with_limits(limits: JobLimits) -> Self {
        Self::with_isolation(limits, Isolation::default())
    }

    pub fn with_isolation(limits: JobLimits, isolation: Isolation) -> Self {
        let (shell, hint) = if cfg!(windows) {
            (
                "PowerShell",
                "Příkazy piš v syntaxi PowerShellu (např. Get-ChildItem, `;` místo `&&`).",
            )
        } else {
            ("bash", "Příkazy piš v syntaxi bash.")
        };
        Self(
            ToolSpec {
                name: "shell".into(),
                description: format!(
                    "Spustí příkaz v {shell} v pracovní složce a vrátí exit code, stdout a stderr. \
                 Neinteraktivní (žádné dotazy na vstup). Procesy spuštěné příkazem skončí s ním. \
                 Dlouhé nebo neukončující se příkazy (dev server, watch, dlouhý build) spusť \
                 s background: true – vrátí hned id úlohy, výstup čti nástrojem shell_job a \
                 o doběhnutí dostaneš zprávu. {hint}"
                ),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "command": {"type": "string", "description": "příkaz ke spuštění"},
                        "timeout_s": {"type": "integer", "minimum": 1, "maximum": jobs::MAX_BG_TIMEOUT_S,
                                      "description": "časový limit v sekundách (výchozí 120, nejvýš 600; s background výchozí 3600, nejvýš 86400)"},
                        "background": {"type": "boolean", "description": "spustit na pozadí (servery, watch, dlouhé úlohy)"},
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
            },
            limits,
            isolation,
            ShellJobs::global(),
            BackgroundTasks::global(),
        )
    }

    /// Vlastní evidence úloh (testy).
    pub fn with_jobs(mut self, jobs: Arc<ShellJobs>, bg: Arc<BackgroundTasks>) -> Self {
        self.3 = jobs;
        self.4 = bg;
        self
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
    #[serde(default)]
    background: bool,
}

/// Příkaz shellu (PowerShell s UTF-8 výstupem na Windows, bash jinde) – i pro hooky.
pub fn build_command(command: &str) -> Command {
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
        let timeout = if a.background {
            a.timeout_s.unwrap_or(jobs::DEFAULT_BG_TIMEOUT_S).clamp(1, jobs::MAX_BG_TIMEOUT_S)
        } else {
            a.timeout_s.unwrap_or(DEFAULT_TIMEOUT_S).clamp(1, MAX_TIMEOUT_S)
        };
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

        if self.2.applies(ctx.mode) {
            if a.background {
                return Err(ToolError::Failed(
                    "běh na pozadí v izolaci AppContainer (režim sandbox-yolo) zatím není – spusť příkaz bez background, nebo v jiném režimu".into(),
                ));
            }
            #[cfg(windows)]
            return self.run_isolated(&a.command, &cwd, timeout, ctx).await;
        }

        if a.background {
            let mut cmd = build_command(&a.command);
            cmd.current_dir(&cwd)
                .env("PYTHONIOENCODING", "utf-8")
                .env("PYTHONUTF8", "1")
                .env("PYTHONUNBUFFERED", "1")
                .env("NO_COLOR", "1");
            let session = ctx.session_id.as_ref().map(|s| s.0.clone()).unwrap_or_default();
            return self.3.spawn(cmd, &a.command, &session, self.1, timeout, self.4.clone()).await;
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
        let mut child = cmd
            .spawn()
            .map_err(|e| ToolError::Failed(format!("nelze spustit shell: {e}")))?;
        // Sandbox (Job Object + hlídač stromu); drop i při zrušení nástroje ukončí celý strom.
        let sandbox = match child.id().map(|pid| Sandbox::attach(self.1, pid)) {
            Some(Ok(sb)) => sb,
            other => {
                // fail closed: bez sandboxu se nespouští
                let _ = child.start_kill();
                let e = match other {
                    Some(Err(e)) => e.to_string(),
                    _ => "proces nemá PID".into(),
                };
                return Err(ToolError::Failed(format!(
                    "nelze přiřadit proces do sandboxu: {e}"
                )));
            }
        };
        let output = match tokio::time::timeout(
            Duration::from_secs(timeout),
            child.wait_with_output(),
        )
        .await
        {
            Ok(Ok(o)) => o,
            Ok(Err(e)) => return Err(ToolError::Failed(format!("běh příkazu selhal: {e}"))),
            Err(_) => {
                sandbox.kill_all();
                return Err(ToolError::Timeout(timeout));
            }
        };
        // ukončí i procesy, které příkaz nechal běžet na pozadí (v jobu i uniklé)
        let stats = sandbox.finish();
        let code = output.status.code().unwrap_or(-1);
        Ok(format_output(
            code,
            &output.stdout,
            &output.stderr,
            started,
            &stats,
            self.1,
            false,
        ))
    }
}

/// Text výsledku pro model (společný pro běh s izolací i bez).
fn format_output(
    code: i32,
    stdout: &[u8],
    stderr: &[u8],
    started: Instant,
    stats: &JobStats,
    limits: JobLimits,
    isolated: bool,
) -> ToolOutput {
    let stdout = String::from_utf8_lossy(stdout);
    let stderr = String::from_utf8_lossy(stderr);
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
    if let Some(limit) = limits.memory_mb
        && stats.peak_memory_mb * 100 >= limit * 95
    {
        text.push_str(&format!(
            "⚠ sandbox: příkaz narazil na limit paměti {limit} MB (špička {} MB)\n",
            stats.peak_memory_mb
        ));
    }
    if stats.escaped_killed > 0 {
        text.push_str(&format!(
            "sandbox: ukončeno {} procesů mimo izolaci (aplikace spuštěné přes alias \
             WindowsApps, např. python ze Storu) – procesy nepřežijí příkaz\n",
            stats.escaped_killed
        ));
    }
    if stats.active_processes > 0 {
        text.push_str(&format!(
            "sandbox: ukončeno {} procesů, které příkaz nechal běžet na pozadí\n",
            stats.active_processes
        ));
    }
    if isolated {
        text.push_str(
            "sandbox: AppContainer – bez sítě (ani localhost), zápis jen v projektu; soubory \
             mimo projekt (kromě povolených nástrojů) jsou nepřístupné (\"Přístup odepřen\")\n",
        );
    }
    ToolOutput::text(code == 0, text)
}

#[cfg(windows)]
mod isolated;

#[cfg(test)]
mod tests {
    use super::*;

    /// Příkaz na pozadí: vrátí hned s prvním výstupem, shell_job čte další výstup, doběhnutí se
    /// doručí; dlouhý příkaz `kill` ukončí i s potomky a nedoručí se.
    #[cfg(windows)]
    #[tokio::test]
    async fn background_job_lifecycle() {
        // vytížený počítač spouští PowerShell i několik vteřin: na výpis se čeká, ne odhaduje
        async fn until(mut seen: String, needle: &str, id: &str, jt: &ShellJobTool, ctx: &mut ToolContext) -> String {
            for _ in 0..6 {
                if seen.contains(needle) {
                    break;
                }
                seen += &jt.run(json!({"action": "output", "id": id, "wait_s": 10}), ctx).await.unwrap().as_text();
            }
            seen
        }
        let jobs = Arc::new(ShellJobs::default());
        let bg = Arc::new(BackgroundTasks::new());
        let t = ShellTool::new().with_jobs(jobs.clone(), bg.clone());
        let jt = ShellJobTool::new(jobs.clone());
        let mut ctx = ToolContext::new(std::env::temp_dir());
        ctx.session_id = Some(golem_types::SessionId("S".into()));
        let started = Instant::now();
        let out = t
            .run(
                json!({"command": "Write-Output 'start'; Start-Sleep -Seconds 8; Write-Output 'konec'", "background": true}),
                &mut ctx,
            )
            .await
            .unwrap();
        let text = out.as_text();
        assert!(started.elapsed() < Duration::from_secs(8), "vrátí dřív, než příkaz skončí");
        assert!(text.contains("Spuštěno na pozadí jako sh-1"), "{text}");
        assert!(bg.pending("S").is_empty(), "na shell se před koncem tahu nečeká");
        let text = until(text, "start", "sh-1", &jt, &mut ctx).await;
        assert!(text.contains("start") && !text.contains("konec"), "{text}");
        let o = until(String::new(), "konec", "sh-1", &jt, &mut ctx).await;
        assert!(o.contains("konec"), "{o}");
        assert!(!o.contains("start"), "jen nový výstup: {o}");
        assert!(bg.wait("S", Duration::from_secs(10)).await);
        // doběhnutí se doručí (chvíli po konci procesu)
        let mut done = Vec::new();
        for _ in 0..50 {
            done = bg.take("S");
            if !done.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(done.len(), 1);
        assert!(done[0].output.ok && done[0].output.as_text().contains("exit code 0"), "{:?}", done[0].output);
        let l = jt.run(json!({"action": "list"}), &mut ctx).await.unwrap().as_text();
        assert!(l.contains("sh-1") && l.contains("skončil"), "{l}");

        // dlouhý příkaz s potomkem: kill ukončí strom, nic se nedoručí
        let out = t
            .run(
                json!({"command": "$p = Start-Process -PassThru -WindowStyle Hidden ping -ArgumentList '-n','120','127.0.0.1'; Write-Output \"PID=$($p.Id)\"; Start-Sleep -Seconds 120", "background": true}),
                &mut ctx,
            )
            .await
            .unwrap()
            .as_text();
        let out = until(out, "PID=", "sh-2", &jt, &mut ctx).await;
        let pid: u32 = out.split("PID=").nth(1).and_then(|s| s.split_whitespace().next()).and_then(|s| s.parse().ok()).expect(&out);
        assert!(crate::sandbox::pid_alive(pid));
        let k = jt.run(json!({"action": "kill", "id": "sh-2"}), &mut ctx).await.unwrap().as_text();
        assert!(k.contains("ukončen"), "{k}");
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!crate::sandbox::pid_alive(pid), "potomek ukončen");
        assert!(bg.take("S").is_empty(), "ukončené agentem se nedoručuje");
        // okamžitá chyba: výsledek nese už odpověď nástroje, doručení ani notifikace navíc
        let out = t.run(json!({"command": "exit 3", "background": true}), &mut ctx).await.unwrap();
        assert!(!out.ok && out.as_text().contains("skončil hned"), "{}", out.as_text());
        let mut fin = bg.subscribe();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(bg.take("S").is_empty(), "okamžitý konec se nedoručuje podruhé");
        while let Ok((_, f)) = fin.try_recv() {
            assert!(f.quiet, "{f:?}");
        }
        // cizí relace úlohu nevidí
        let mut other = ToolContext::new(std::env::temp_dir());
        other.session_id = Some(golem_types::SessionId("X".into()));
        assert!(jt.run(json!({"action": "output", "id": "sh-1"}), &mut other).await.is_err());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn background_processes_do_not_outlive_command() {
        let mut ctx = ToolContext::new(std::env::temp_dir());
        let t = ShellTool::new();
        let out = t
            .run(
                json!({"command": "$p = Start-Process -PassThru -WindowStyle Hidden ping -ArgumentList '-n','60','127.0.0.1'; Write-Output \"PID=$($p.Id)\""}),
                &mut ctx,
            )
            .await
            .unwrap();
        let text = out.as_text();
        assert!(text.contains("sandbox: ukončeno"), "{text}");
        let pid = text
            .split("PID=")
            .nth(1)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .trim()
            .to_string();
        std::thread::sleep(Duration::from_millis(300));
        let list = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .unwrap();
        assert!(
            !String::from_utf8_lossy(&list.stdout).contains(&pid),
            "ping přežil"
        );
    }

    /// Python z Microsoft Storu (alias ve WindowsApps) z Job Objectu uniká – hlídač stromu
    /// ho musí najít a ukončit. Bez takového pythonu se test přeskočí.
    #[cfg(windows)]
    #[tokio::test]
    async fn escaped_windowsapps_process_is_killed() {
        let which = std::process::Command::new("where")
            .arg("python")
            .output()
            .unwrap();
        // spustí se první nalezený; alias až na dalším místě nic nedokazuje
        let first = String::from_utf8_lossy(&which.stdout);
        if !first
            .lines()
            .next()
            .is_some_and(|l| l.contains("WindowsApps"))
        {
            eprintln!("přeskočeno: python není alias z WindowsApps");
            return;
        }
        let marker = format!("golem-sbx-{}", std::process::id());
        let mut ctx = ToolContext::new(std::env::temp_dir());
        let t = ShellTool::new();
        let cmd = format!(
            "Start-Process python -ArgumentList '-c','\"import time; time.sleep(60)  # {marker}\"' -WindowStyle Hidden; Start-Sleep 2"
        );
        let out = t.run(json!({ "command": cmd }), &mut ctx).await.unwrap();
        let text = out.as_text();
        assert!(text.contains("mimo izolaci"), "{text}");
        std::thread::sleep(Duration::from_millis(500));
        let left = std::process::Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                &format!(
                    "(Get-CimInstance Win32_Process | Where-Object {{ $_.CommandLine -like '*{marker}*' -and $_.Name -eq 'python.exe' }} | Measure-Object).Count"
                ),
            ])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&left.stdout).trim(),
            "0",
            "python přežil: {text}"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn reports_memory_limit_to_agent() {
        let mut ctx = ToolContext::new(std::env::temp_dir());
        let t = ShellTool::with_limits(JobLimits {
            memory_mb: Some(200),
            ui_restrictions: true,
        });
        let out = t
            .run(
                json!({"command": "Start-Sleep -Milliseconds 300; $a = New-Object byte[] (600MB)"}),
                &mut ctx,
            )
            .await
            .unwrap();
        assert!(
            out.as_text().contains("limit paměti 200 MB"),
            "{}",
            out.as_text()
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn timeout_kills_process_tree() {
        let mut ctx = ToolContext::new(std::env::temp_dir());
        let t = ShellTool::new();
        let started = Instant::now();
        let r = t
            .run(
                json!({"command": "ping -n 30 127.0.0.1 | Out-Null", "timeout_s": 2}),
                &mut ctx,
            )
            .await;
        assert!(matches!(r, Err(ToolError::Timeout(2))));
        assert!(started.elapsed() < Duration::from_secs(6));
    }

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
