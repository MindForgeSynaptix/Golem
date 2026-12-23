//! `shell` v AppContaineru (Windows). Viz `crate::appcontainer`.
//!
//! - Jeden sdílený profil `golem.sandbox` na proces; projekt dostane plný přístup, složky
//!   z `[sandbox] read_paths` čtení + spouštění (ACE se přidá jednou za běh programu).
//! - PowerShell 5.1 v kontejneru neumí pracovat s cestou od kořene `C:\` (nemá k němu
//!   přístup) → příkaz začíná `New-PSDrive` s kořenem v pracovní složce a `Set-Location`
//!   na něj; relativní i absolutní cesty v projektu pak fungují.
//! - TEMP/TMP/LOCALAPPDATA míří do složky kontejneru; z PATH se vynechají aliasy WindowsApps
//!   (alias `python` by v kontejneru spouštěl instalátor Pythonu).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::{ShellTool, format_output};
use crate::appcontainer::{Access, AppContainer};
use crate::sandbox::Sandbox;
use crate::{ToolContext, ToolError, ToolOutput};

const PROFILE: &str = "golem.sandbox";

fn container() -> Result<&'static AppContainer, String> {
    static AC: OnceLock<Result<AppContainer, String>> = OnceLock::new();
    AC.get_or_init(|| AppContainer::ensure(PROFILE, "GOLEM sandbox").map_err(|e| e.to_string()))
        .as_ref()
        .map_err(Clone::clone)
}

/// Přidá ACE jednou za běh programu (propagace na velký strom stojí čas).
fn grant_once(ac: &AppContainer, path: &Path, access: Access) -> std::io::Result<()> {
    static DONE: OnceLock<Mutex<HashSet<(PathBuf, bool)>>> = OnceLock::new();
    let key = (path.to_path_buf(), access == Access::Full);
    let done = DONE.get_or_init(|| Mutex::new(HashSet::new()));
    if done.lock().unwrap().contains(&key) {
        return Ok(());
    }
    ac.grant(path, access)?;
    done.lock().unwrap().insert(key);
    Ok(())
}

/// Uvození argumentu příkazového řádku Windows (pravidla CommandLineToArgvW, jako std).
fn quote_arg(arg: &str, out: &mut String) {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        out.push_str(arg);
        return;
    }
    out.push('"');
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
}

/// Celý příkazový řádek PowerShellu – stejné parametry jako bez izolace (`-Command`), navíc
/// PSDrive s kořenem v pracovní složce (PowerShell v kontejneru nevidí `C:\\`).
/// (`-EncodedCommand` nejde: PowerShell pak vrací chyby jako CLIXML.)
pub(super) fn powershell_command_line(command: &str) -> String {
    let script = format!(
        "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
         $OutputEncoding = [System.Text.Encoding]::UTF8; $ProgressPreference = 'SilentlyContinue'; \
         New-PSDrive -Name GOLEM -PSProvider FileSystem -Root ([Environment]::CurrentDirectory) | Out-Null; \
         Set-Location GOLEM:\\; {command}"
    );
    let mut line = String::new();
    for (i, arg) in [
        "powershell.exe",
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        &script,
    ]
    .iter()
    .enumerate()
    {
        if i > 0 {
            line.push(' ');
        }
        quote_arg(arg, &mut line);
    }
    line
}

fn container_env(ac: &AppContainer) -> Vec<(String, String)> {
    let folder = ac.folder().unwrap_or_else(|_| std::env::temp_dir());
    let temp = folder.join("Temp");
    let _ = std::fs::create_dir_all(&temp);
    let mut env: Vec<(String, String)> = std::env::vars()
        .filter(|(k, _)| {
            !matches!(
                k.to_uppercase().as_str(),
                "TEMP" | "TMP" | "LOCALAPPDATA" | "PATH"
            )
        })
        .collect();
    let path = std::env::var("PATH")
        .unwrap_or_default()
        .split(';')
        .filter(|p| !p.to_lowercase().contains("windowsapps") && !p.is_empty())
        .collect::<Vec<_>>()
        .join(";");
    let t = temp.to_string_lossy().to_string();
    env.extend([
        ("PATH".into(), path),
        ("TEMP".into(), t.clone()),
        ("TMP".into(), t),
        ("LOCALAPPDATA".into(), folder.to_string_lossy().to_string()),
        ("PYTHONIOENCODING".into(), "utf-8".into()),
        ("PYTHONUTF8".into(), "1".into()),
        ("NO_COLOR".into(), "1".into()),
    ]);
    env
}

impl ShellTool {
    pub(super) async fn run_isolated(
        &self,
        command: &str,
        cwd: &Path,
        timeout: u64,
        ctx: &ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let fail = |what: &str, e: &dyn std::fmt::Display| {
            ToolError::Failed(format!("sandbox AppContainer – {what}: {e}"))
        };
        if !cwd.starts_with(&ctx.project_root) {
            return Err(ToolError::Failed(
                "v izolaci (AppContainer) lze pracovat jen uvnitř projektu".into(),
            ));
        }
        let ac = container().map_err(|e| fail("profil", &e))?;
        grant_once(ac, &ctx.project_root, Access::Full)
            .map_err(|e| fail("přístup k projektu", &e))?;
        for p in &self.2.read_paths {
            if p.exists() {
                grant_once(ac, p, Access::ReadExecute)
                    .map_err(|e| fail(&format!("přístup k {}", p.display()), &e))?;
            }
        }
        let started = Instant::now();
        let child = ac
            .spawn(&powershell_command_line(command), cwd, &container_env(ac))
            .map_err(|e| fail("spuštění", &e))?;
        // fail closed: do jobu dřív, než proces cokoli udělá (je pozastavený)
        let sandbox = match Sandbox::attach(self.1, child.pid()) {
            Ok(sb) => sb,
            Err(e) => {
                child.kill();
                return Err(fail("Job Object", &e));
            }
        };
        child.resume().map_err(|e| fail("rozběh", &e))?;
        let wait = tokio::task::spawn_blocking(move || child.wait_with_output());
        let output = match tokio::time::timeout(Duration::from_secs(timeout), wait).await {
            Ok(Ok(Ok(o))) => o,
            Ok(Ok(Err(e))) => return Err(fail("běh", &e)),
            Ok(Err(e)) => return Err(fail("vlákno", &e)),
            Err(_) => {
                sandbox.kill_all();
                return Err(ToolError::Timeout(timeout));
            }
        };
        let stats = sandbox.finish();
        Ok(format_output(
            output.code,
            &output.stdout,
            &output.stderr,
            started,
            &stats,
            self.1,
            true,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tool;
    use golem_types::PermissionMode;
    use serde_json::json;

    #[test]
    fn quotes_like_windows_argv() {
        let q = |a: &str| {
            let mut s = String::new();
            quote_arg(a, &mut s);
            s
        };
        assert_eq!(q("abc"), "abc");
        assert_eq!(q("a b"), "\"a b\"");
        assert_eq!(q(""), "\"\"");
        assert_eq!(q(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(q(r"C:\dir\"), r"C:\dir\");
        assert_eq!(q(r"C:\my dir\"), r#""C:\my dir\\""#);
        assert_eq!(q(r#"a\"b c"#), r#""a\\\"b c""#);
    }

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("golem-shiso-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        // kořen projektu má v provozu plnou cestu, dočasná složka může být zkrácená (`RUNNER~1`)
        let full = p.canonicalize().unwrap();
        let text = full.to_string_lossy();
        text.strip_prefix(r"\\?\").unwrap_or(&text).into()
    }

    /// sandbox-yolo: příkaz běží v kontejneru – projekt ano, cizí soubor a síť ne;
    /// v accept-edits stejný příkaz cizí soubor přečte (izolace jen v sandbox-yolo).
    #[tokio::test]
    async fn sandbox_yolo_isolates_shell() {
        let project = tmp("proj");
        let outside = tmp("outside");
        std::fs::write(outside.join("secret.txt"), "TAJNE-123").unwrap();
        std::fs::write(project.join("data.txt"), "řádek 1\n").unwrap();
        let tool = ShellTool::new();
        let mut ctx = ToolContext::new(&project);
        ctx.mode = PermissionMode::SandboxYolo;
        let secret = outside.join("secret.txt").display().to_string();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let cmd = format!(
            "Get-Content data.txt -Encoding UTF8; Set-Content -Path novy.txt -Value 'zápis ok'; Get-Content novy.txt; \
             try {{ Get-Content -LiteralPath '{secret}' -ErrorAction Stop }} catch {{ 'CIZI ODEPRENO' }}; \
             $c = New-Object Net.Sockets.TcpClient; try {{ $r = $c.BeginConnect('127.0.0.1',{port},$null,$null); \
             if ($r.AsyncWaitHandle.WaitOne(3000) -and $c.Connected) {{ 'SIT ANO' }} else {{ 'SIT NE' }} }} catch {{ 'SIT NE' }}"
        );
        let out = tool
            .run(json!({"command": cmd, "timeout_s": 60}), &mut ctx)
            .await
            .unwrap()
            .as_text();
        assert!(out.contains("řádek 1") && out.contains("zápis ok"), "{out}");
        assert!(
            out.contains("CIZI ODEPRENO") && !out.contains("TAJNE-123"),
            "{out}"
        );
        assert!(out.contains("SIT NE") && !out.contains("SIT ANO"), "{out}");
        assert!(out.contains("sandbox: AppContainer"), "{out}");
        assert!(
            String::from_utf8_lossy(&std::fs::read(project.join("novy.txt")).unwrap())
                .contains("pis ok")
        );

        // chyba PowerShellu je čitelný text (ne CLIXML)
        let out = tool
            .run(json!({"command": "Get-Content neexistuje.txt"}), &mut ctx)
            .await
            .unwrap()
            .as_text();
        assert!(
            out.contains("Get-Content") && !out.contains("CLIXML"),
            "{out}"
        );

        // mimo sandbox-yolo bez izolace
        ctx.mode = PermissionMode::AcceptEdits;
        let out = tool
            .run(
                json!({"command": format!("Get-Content -LiteralPath '{secret}'")}),
                &mut ctx,
            )
            .await
            .unwrap()
            .as_text();
        assert!(
            out.contains("TAJNE-123") && !out.contains("AppContainer"),
            "{out}"
        );

        // cwd mimo projekt v izolaci odmítnuto
        ctx.mode = PermissionMode::SandboxYolo;
        let err = tool
            .run(
                json!({"command": "dir", "cwd": outside.display().to_string()}),
                &mut ctx,
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("jen uvnitř projektu"), "{err}");

        if let Ok(ac) = container() {
            let _ = ac.revoke(&project);
        }
        let _ = std::fs::remove_dir_all(&project);
        let _ = std::fs::remove_dir_all(&outside);
    }
}
