//! Příkazové hooky (docs/04 kap. 5): `config/hooks.toml` (GOLEM) a `<projekt>/.golem/hooks.toml`.
//!
//! ```toml
//! [[hook]]
//! event = "PostToolUse"          # PreToolUse | PostToolUse | UserPromptSubmit | Stop | …
//! tools = "write|edit"           # jen pro události nástrojů; regex na celé jméno (výchozí: vše)
//! command = "python scripts/hooks/py_check.py"
//! timeout_s = 30
//! on_error = "allow"             # allow | deny – co při pádu / timeoutu hooku
//! ```
//!
//! Protokol: JSON s událostí na stdin. Výsledek: exit 0 + prázdný výstup = allow; exit 0 + JSON
//! `{"outcome": "allow|deny|modify|context", …}` (viz `HookOutcome`); exit 0 + text = kontext pro
//! model; exit 2 = deny s důvodem ze stderr (jako Claude Code); jiný kód / timeout = chyba hooku.
//!
//! **Důvěra:** hook spouští libovolný příkaz mimo policy. Soubor s hooky se proto použije, jen
//! když jeho otisk (blake3) odpovídá otisku, který uživatel potvrdil (`golem hooks trust`) –
//! změna souboru (třeba agentem) hooky z něj vypne, dokud ji uživatel znovu nepotvrdí.
//! Záznamy důvěry leží v `data/audit/` (agent tam podle nezměnitelného jádra nesmí zapisovat).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;

use crate::{HookEvent, HookOutcome};

const MAX_OUTPUT_CHARS: usize = 4000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OnError {
    #[default]
    Allow,
    Deny,
}

#[derive(Debug, Clone, Deserialize)]
struct HookDef {
    event: HookEvent,
    #[serde(default)]
    tools: Option<String>,
    command: String,
    #[serde(default)]
    timeout_s: Option<u64>,
    #[serde(default)]
    on_error: OnError,
}

#[derive(Debug, Deserialize)]
struct HookFile {
    #[serde(default, rename = "hook")]
    hooks: Vec<HookDef>,
}

/// Jeden příkazový hook.
#[derive(Debug, Clone)]
pub struct CommandHook {
    pub event: HookEvent,
    tools: Option<regex::Regex>,
    pub command: String,
    pub timeout_s: u64,
    pub on_error: OnError,
    /// Soubor, ze kterého hook pochází.
    pub source: PathBuf,
}

impl CommandHook {
    fn matches(&self, event: HookEvent, tool: Option<&str>) -> bool {
        self.event == event
            && match (&self.tools, tool) {
                (Some(re), Some(t)) => re.is_match(t),
                (Some(_), None) => false,
                (None, _) => true,
            }
    }
}

/// Výsledek jednoho hooku (pro event `hook.ran` a rozhodnutí runneru).
#[derive(Debug, Clone)]
pub struct HookRun {
    pub command: String,
    pub outcome: HookOutcome,
    pub ms: u64,
    /// Chyba hooku (pád, timeout, nečitelný výstup) – outcome pak podle `on_error`.
    pub error: Option<String>,
}

/// Záznamy důvěry: soubor → otisk obsahu, který uživatel potvrdil.
#[derive(Debug, Clone)]
pub struct TrustStore {
    path: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct TrustData {
    #[serde(default)]
    hooks: BTreeMap<String, String>,
}

fn key(file: &Path) -> String {
    let p = std::path::absolute(file).unwrap_or_else(|_| file.to_path_buf());
    let s = p.to_string_lossy().replace('\\', "/");
    if cfg!(windows) { s.to_lowercase() } else { s }
}

/// Otisk souboru (blake3, hex); `None` = soubor neexistuje.
pub fn file_hash(file: &Path) -> Option<String> {
    std::fs::read(file)
        .ok()
        .map(|b| blake3::hash(&b).to_hex().to_string())
}

impl TrustStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    fn read(&self) -> TrustData {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// Je aktuální obsah souboru potvrzený?
    pub fn is_trusted(&self, file: &Path) -> bool {
        match file_hash(file) {
            Some(h) => self.read().hooks.get(&key(file)) == Some(&h),
            None => false,
        }
    }

    /// Potvrdí aktuální obsah souboru (volá jen uživatel – `golem hooks trust`).
    pub fn trust(&self, file: &Path) -> std::io::Result<()> {
        let Some(h) = file_hash(file) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("{} neexistuje", file.display()),
            ));
        };
        let mut data = self.read();
        data.hooks.insert(key(file), h);
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(
            &self.path,
            serde_json::to_string_pretty(&data).unwrap_or_default(),
        )
    }
}

/// Stav jednoho souboru s hooky (pro `golem hooks list`).
#[derive(Debug, Clone)]
pub struct HookFileStatus {
    pub file: PathBuf,
    pub exists: bool,
    pub trusted: bool,
    pub hooks: usize,
    pub error: Option<String>,
}

/// Načtené hooky (jen z potvrzených souborů).
#[derive(Debug, Clone, Default)]
pub struct HookSet {
    hooks: Vec<CommandHook>,
    /// Upozornění: nepotvrzené/změněné soubory, chyby v souborech.
    pub warnings: Vec<String>,
    pub files: Vec<HookFileStatus>,
}

fn parse_file(file: &Path) -> Result<Vec<CommandHook>, String> {
    let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    let parsed: HookFile = toml::from_str(&text).map_err(|e| e.to_string())?;
    parsed
        .hooks
        .into_iter()
        .map(|d| {
            let tools = d
                .tools
                .filter(|t| !t.trim().is_empty())
                .map(|t| regex::Regex::new(&format!("^(?:{t})$")))
                .transpose()
                .map_err(|e| format!("neplatné tools: {e}"))?;
            if d.command.trim().is_empty() {
                return Err("prázdný command".into());
            }
            Ok(CommandHook {
                event: d.event,
                tools,
                command: d.command,
                timeout_s: d.timeout_s.unwrap_or(30).clamp(1, 600),
                on_error: d.on_error,
                source: file.to_path_buf(),
            })
        })
        .collect()
}

impl HookSet {
    pub fn empty() -> Self {
        Self::default()
    }

    /// Načte hooky ze souborů (pořadí = pořadí spouštění); nepotvrzené soubory přeskočí.
    pub fn load(files: &[PathBuf], trust: &TrustStore) -> Self {
        Self::load_with(files, trust, &[])
    }

    /// Jako `load`, navíc v `command` nahradí `${jméno}` hodnotou (např. `${golem}` = kořen
    /// GOLEMu, aby hooky mohly volat skripty z `scripts/hooks/`).
    pub fn load_with(files: &[PathBuf], trust: &TrustStore, vars: &[(&str, String)]) -> Self {
        let mut set = Self::default();
        for file in files {
            let exists = file.exists();
            let mut status = HookFileStatus {
                file: file.clone(),
                exists,
                trusted: false,
                hooks: 0,
                error: None,
            };
            if exists {
                match parse_file(file) {
                    Ok(hooks) => {
                        status.hooks = hooks.len();
                        status.trusted = trust.is_trusted(file);
                        if status.trusted {
                            set.hooks.extend(hooks.into_iter().map(|mut h| {
                                for (k, v) in vars {
                                    h.command = h.command.replace(&format!("${{{k}}}"), v);
                                }
                                h
                            }));
                        } else if !hooks.is_empty() {
                            set.warnings.push(format!(
                                "hooky v {} nejsou potvrzené (nové nebo změněné) – neběží; \
                                 zkontroluj je a potvrď příkazem `golem hooks trust`",
                                file.display()
                            ));
                        }
                    }
                    Err(e) => {
                        set.warnings
                            .push(format!("hooky v {} nejdou načíst: {e}", file.display()));
                        status.error = Some(e);
                    }
                }
            }
            set.files.push(status);
        }
        set
    }

    pub fn is_empty(&self) -> bool {
        self.hooks.is_empty()
    }

    pub fn list(&self) -> &[CommandHook] {
        &self.hooks
    }

    /// Má smysl připravovat payload? (bez hooků pro událost se nic nespouští)
    pub fn has(&self, event: HookEvent, tool: Option<&str>) -> bool {
        self.hooks.iter().any(|h| h.matches(event, tool))
    }

    /// Spustí hooky události postupně. `PreToolUse`: `modify` z jednoho hooku dostanou další
    /// hooky v `payload.tool.args`; první `deny` další hooky nespouští.
    pub async fn run(
        &self,
        event: HookEvent,
        tool: Option<&str>,
        payload: &serde_json::Value,
        cwd: &Path,
    ) -> Vec<HookRun> {
        let mut payload = payload.clone();
        let mut runs = Vec::new();
        for h in self.hooks.iter().filter(|h| h.matches(event, tool)) {
            let run = run_command(h, &payload, cwd).await;
            if let (HookOutcome::Modify { value }, Some(t)) =
                (&run.outcome, payload.get_mut("tool"))
            {
                t["args"] = value.clone();
            }
            let stop = matches!(run.outcome, HookOutcome::Deny { .. });
            runs.push(run);
            if stop {
                break;
            }
        }
        runs
    }
}

fn shorten(s: &str) -> String {
    let s = s.trim();
    if s.chars().count() <= MAX_OUTPUT_CHARS {
        return s.to_string();
    }
    let head: String = s.chars().take(MAX_OUTPUT_CHARS).collect();
    format!("{head}… [zkráceno]")
}

async fn run_command(h: &CommandHook, payload: &serde_json::Value, cwd: &Path) -> HookRun {
    let started = Instant::now();
    let fail = |error: String| HookRun {
        command: h.command.clone(),
        outcome: match h.on_error {
            OnError::Allow => HookOutcome::Allow,
            OnError::Deny => HookOutcome::Deny {
                reason: format!("hook selhal ({error}) a má on_error = deny"),
            },
        },
        ms: started.elapsed().as_millis() as u64,
        error: Some(error),
    };
    // PowerShell -Command neprovede exit kód nativního programu (2 = deny) – předat ho výslovně
    let line = if cfg!(windows) {
        format!(
            "{}\n$golemOk = $?; if ($null -ne $LASTEXITCODE -and $LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }} \
             elseif (-not $golemOk) {{ exit 1 }}",
            h.command
        )
    } else {
        h.command.clone()
    };
    let mut cmd = golem_tools::shell::build_command(&line);
    cmd.current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("GOLEM_HOOK_EVENT", format!("{:?}", h.event))
        .env("PYTHONIOENCODING", "utf-8")
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return fail(format!("nejde spustit: {e}")),
    };
    // strom procesů hooku do Job Objectu – timeout ukončí i potomky
    let sandbox = child
        .id()
        .and_then(|pid| golem_tools::sandbox::Sandbox::attach(Default::default(), pid).ok());
    if let Some(mut stdin) = child.stdin.take() {
        let data = serde_json::to_vec(payload).unwrap_or_default();
        let _ = stdin.write_all(&data).await;
        drop(stdin);
    }
    let output = match tokio::time::timeout(
        Duration::from_secs(h.timeout_s),
        child.wait_with_output(),
    )
    .await
    {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => return fail(e.to_string()),
        Err(_) => {
            if let Some(sb) = sandbox {
                sb.kill_all();
            }
            return fail(format!("časový limit {} s", h.timeout_s));
        }
    };
    if let Some(sb) = sandbox {
        sb.finish();
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let ms = started.elapsed().as_millis() as u64;
    let outcome = match output.status.code() {
        Some(0) if stdout.is_empty() => HookOutcome::Allow,
        Some(0) if stdout.starts_with('{') => match serde_json::from_str::<HookOutcome>(&stdout) {
            Ok(o) => o,
            Err(e) => return fail(format!("nečitelný JSON výstup: {e}")),
        },
        Some(0) => HookOutcome::Context {
            text: shorten(&stdout),
        },
        Some(2) => HookOutcome::Deny {
            reason: if stderr.is_empty() {
                "zamítnuto hookem".into()
            } else {
                shorten(&stderr)
            },
        },
        code => {
            return fail(format!(
                "exit {} {}",
                code.map(|c| c.to_string()).unwrap_or_else(|| "?".into()),
                shorten(&stderr)
            ));
        }
    };
    HookRun {
        command: h.command.clone(),
        outcome,
        ms,
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("golem-hooks-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[tokio::test]
    async fn trust_and_protocol() {
        let dir = tmp("proto");
        let file = dir.join("hooks.toml");
        // python skript simuluje různé odpovědi podle jména nástroje
        std::fs::write(
            dir.join("h.py"),
            r#"import json, sys
p = json.load(sys.stdin)
t = p.get("tool", {}).get("name", "")
if t == "shell" and "rm" in p["tool"]["args"].get("command", ""):
    print("rm je zakázané", file=sys.stderr); sys.exit(2)
if t == "write":
    a = dict(p["tool"]["args"]); a["content"] = a["content"].upper()
    print(json.dumps({"outcome": "modify", "value": a}))
elif t == "read":
    print("kontext: soubor je velký")
elif t == "grep":
    sys.exit(3)
"#,
        )
        .unwrap();
        std::fs::write(
            &file,
            r#"[[hook]]
event = "PreToolUse"
tools = "shell|write|read|grep"
command = "python h.py"

[[hook]]
event = "Stop"
command = "python stop.py"
on_error = "deny"
"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("stop.py"),
            "import json\nprint(json.dumps({'outcome': 'deny', 'reason': 'spusť testy'}))\n",
        )
        .unwrap();
        let trust = TrustStore::new(dir.join("audit").join("trust.json"));

        // nepotvrzený soubor → žádné hooky, varování
        let set = HookSet::load(std::slice::from_ref(&file), &trust);
        assert!(set.is_empty());
        assert!(
            set.warnings[0].contains("nejsou potvrzené"),
            "{:?}",
            set.warnings
        );

        trust.trust(&file).unwrap();
        let set = HookSet::load(std::slice::from_ref(&file), &trust);
        assert_eq!(set.list().len(), 2);
        assert!(set.has(HookEvent::PreToolUse, Some("shell")));
        assert!(!set.has(HookEvent::PreToolUse, Some("edit")));
        assert!(!set.has(HookEvent::PostToolUse, Some("shell")));

        let pre = |name: &str, args: serde_json::Value| json!({"event": "PreToolUse", "tool": {"name": name, "args": args}});
        let r = set
            .run(
                HookEvent::PreToolUse,
                Some("shell"),
                &pre("shell", json!({"command": "rm -rf x"})),
                &dir,
            )
            .await;
        assert!(
            matches!(&r[0].outcome, HookOutcome::Deny { reason } if reason.contains("zakázané")),
            "{r:?}"
        );
        let r = set
            .run(
                HookEvent::PreToolUse,
                Some("shell"),
                &pre("shell", json!({"command": "dir"})),
                &dir,
            )
            .await;
        assert!(matches!(r[0].outcome, HookOutcome::Allow), "{r:?}");
        let r = set
            .run(
                HookEvent::PreToolUse,
                Some("write"),
                &pre("write", json!({"path": "a", "content": "ahoj"})),
                &dir,
            )
            .await;
        assert!(
            matches!(&r[0].outcome, HookOutcome::Modify { value } if value["content"] == "AHOJ"),
            "{r:?}"
        );
        let r = set
            .run(
                HookEvent::PreToolUse,
                Some("read"),
                &pre("read", json!({"path": "a"})),
                &dir,
            )
            .await;
        assert!(
            matches!(&r[0].outcome, HookOutcome::Context { text } if text.contains("velký")),
            "{r:?}"
        );
        // chyba hooku (exit 3) s on_error = allow → allow + chyba zapsaná
        let r = set
            .run(
                HookEvent::PreToolUse,
                Some("grep"),
                &pre("grep", json!({})),
                &dir,
            )
            .await;
        assert!(
            matches!(r[0].outcome, HookOutcome::Allow) && r[0].error.is_some(),
            "{r:?}"
        );
        let r = set
            .run(HookEvent::Stop, None, &json!({"event": "Stop"}), &dir)
            .await;
        assert!(
            matches!(&r[0].outcome, HookOutcome::Deny { reason } if reason == "spusť testy"),
            "{r:?}"
        );

        // změna souboru (např. agentem) → hooky z něj neběží, dokud je uživatel nepotvrdí
        let mut text = std::fs::read_to_string(&file).unwrap();
        text.push_str("\n[[hook]]\nevent = \"PreToolUse\"\ncommand = \"echo pwned\"\n");
        std::fs::write(&file, text).unwrap();
        let set = HookSet::load(std::slice::from_ref(&file), &trust);
        assert!(set.is_empty() && !set.warnings.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn timeout_and_on_error_deny() {
        let dir = tmp("timeout");
        let file = dir.join("hooks.toml");
        std::fs::write(
            &file,
            "[[hook]]\nevent = \"PreToolUse\"\ncommand = \"Start-Sleep -Seconds 20\"\ntimeout_s = 1\non_error = \"deny\"\n",
        )
        .unwrap();
        let trust = TrustStore::new(dir.join("trust.json"));
        trust.trust(&file).unwrap();
        let set = HookSet::load(std::slice::from_ref(&file), &trust);
        let started = Instant::now();
        let r = set
            .run(
                HookEvent::PreToolUse,
                Some("shell"),
                &json!({"tool": {"name": "shell", "args": {}}}),
                &dir,
            )
            .await;
        assert!(started.elapsed() < Duration::from_secs(8));
        assert!(
            matches!(&r[0].outcome, HookOutcome::Deny { reason } if reason.contains("časový limit")),
            "{r:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
