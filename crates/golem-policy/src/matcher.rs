//! Matcher pravidel policy (`config/policy/default.toml`) pro `PolicyEngine` – součást
//! nezměnitelného jádra (přesunuto z golem-agent na pokyn uživatele 14. 12. 2026).
//!
//! Sémantika (všechny uvedené podmínky pravidla musí platit současně):
//! - `tool`: alternace jmen `a|b|lsp_*` (`*` = libovolné znaky).
//! - `path`: alternace globů s proměnnými `${project}`, `${golem}`, `${home}`; `!vzor` = cesta
//!   vzoru NEODPOVÍDÁ. Cesta volání = argument `path` (bez něj pracovní složka). U `shell`
//!   (nemá `path`) se hledá zmínka chráněné cesty v textu příkazu.
//! - `command_regex`: regex na argument `command`.
//! - `arg_regex`: regex na celé argumenty jako JSON.

use std::path::{Path, PathBuf};

use crate::{CallContext, PolicyEngine, PolicyFile, Rule, RuleMatcher};

pub struct PolicyMatcher {
    project: String,
    golem: String,
    home: String,
    /// Pracovní složka pro relativní cesty v argumentech.
    cwd: PathBuf,
}

/// Cesta jako text pro glob: lomítka `/`, bez `\\?\` prefixu.
fn path_text(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    s.strip_prefix("//?/")
        .unwrap_or(&s)
        .trim_end_matches('/')
        .to_string()
}

/// Escapování speciálních znaků globu v hodnotě proměnné (cesta může obsahovat `[`, `{` …).
fn glob_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '*' | '?' | '[' | ']' | '{' | '}' => {
                out.push('[');
                out.push(ch);
                out.push(']');
            }
            _ => out.push(ch),
        }
    }
    out
}

impl PolicyMatcher {
    pub fn new(project: &Path, golem: &Path, home: &Path) -> Self {
        Self {
            project: path_text(project),
            golem: path_text(golem),
            home: path_text(home),
            cwd: project.to_path_buf(),
        }
    }

    fn substitute(&self, pattern: &str, escape: bool) -> String {
        let val = |v: &str| {
            if escape {
                glob_escape(v)
            } else {
                v.to_string()
            }
        };
        pattern
            .replace("${project}", &val(&self.project))
            .replace("${golem}", &val(&self.golem))
            .replace("${home}", &val(&self.home))
    }

    fn glob_match(&self, raw_pattern: &str, path: &str) -> bool {
        // `X/**` platí i pro samotnou složku X (grep/glob nad kořenem projektu).
        if let Some(base) = raw_pattern.strip_suffix("/**") {
            let base = self.substitute(base, false);
            if !base.contains(['*', '?']) && eq_path(&base, path) {
                return true;
            }
        }
        let pattern = self.substitute(raw_pattern, true);
        globset::GlobBuilder::new(&pattern)
            .case_insensitive(cfg!(windows))
            .literal_separator(true)
            .build()
            .map(|g| g.compile_matcher().is_match(path))
            .unwrap_or(false)
    }

    fn call_path(&self, call: &CallContext<'_>) -> String {
        let raw = call
            .args
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or(".");
        let p = Path::new(raw.trim());
        let abs = if p.is_absolute() {
            p.to_path_buf()
        } else {
            self.cwd.join(p)
        };
        path_text(&normalize_path(&abs))
    }

    fn path_matches(&self, spec: &str, call: &CallContext<'_>) -> bool {
        if let Some(command) = call.args.get("command").and_then(|v| v.as_str())
            && call.args.get("path").is_none()
        {
            return self.command_mentions(spec, command);
        }
        let path = self.call_path(call);
        spec.split('|').any(|alt| match alt.strip_prefix('!') {
            Some(neg) => !self.glob_match(neg, &path),
            None => self.glob_match(alt, &path),
        })
    }

    /// Shell: zmiňuje příkaz chráněnou cestu? Bere se doslovný začátek vzoru (před `*`),
    /// absolutně i relativně ke kořeni GOLEMu/projektu. Negace se u shellu neuplatní.
    fn command_mentions(&self, spec: &str, command: &str) -> bool {
        let cmd = command.replace('\\', "/").to_lowercase();
        spec.split('|').filter(|a| !a.starts_with('!')).any(|alt| {
            // Doslovný začátek vzoru; `{` v `${…}` není glob, proto proměnné dočasně zakódujeme.
            let coded = alt
                .replace("${project}", "\u{1}P")
                .replace("${golem}", "\u{1}G")
                .replace("${home}", "\u{1}H");
            let literal = coded
                .split(['*', '?', '[', '{'])
                .next()
                .unwrap_or("")
                .replace("\u{1}P", "${project}")
                .replace("\u{1}G", "${golem}")
                .replace("\u{1}H", "${home}");
            let literal = literal.as_str();
            let abs = self.substitute(literal, false).to_lowercase();
            let rel = literal
                .trim_start_matches("${golem}/")
                .trim_start_matches("${project}/")
                .trim_start_matches("${home}/")
                .to_lowercase();
            let meaningful = |s: &str| s.trim_matches('/').len() >= 4 && !s.contains("${");
            (meaningful(&abs) && cmd.contains(abs.trim_end_matches('/')))
                || (meaningful(&rel) && rel != abs && cmd.contains(rel.trim_end_matches('/')))
        })
    }
}

/// Lexikální normalizace (`.` a `..`) bez přístupu na disk.
pub fn normalize_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn eq_path(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
    } else {
        a == b
    }
}

fn tool_matches(spec: &str, tool: &str) -> bool {
    spec.split('|').any(|alt| {
        let alt = alt.trim();
        match alt.strip_suffix('*') {
            Some(prefix) => tool.starts_with(prefix),
            None => alt == tool,
        }
    })
}

fn regex_matches(pattern: &str, text: &str) -> bool {
    // Nevalidní regex v policy = pravidlo platí (bezpečnější než ho tiše ignorovat).
    regex::Regex::new(pattern)
        .map(|r| r.is_match(text))
        .unwrap_or(true)
}

impl RuleMatcher for PolicyMatcher {
    fn matches(&self, rule: &Rule, call: &CallContext<'_>) -> bool {
        if let Some(t) = &rule.tool
            && !tool_matches(t, call.tool)
        {
            return false;
        }
        if let Some(p) = &rule.path
            && !self.path_matches(p, call)
        {
            return false;
        }
        if let Some(re) = &rule.command_regex {
            let Some(command) = call.args.get("command").and_then(|v| v.as_str()) else {
                return false;
            };
            if !regex_matches(re, command) {
                return false;
            }
        }
        if let Some(re) = &rule.arg_regex
            && !regex_matches(re, &call.args.to_string())
        {
            return false;
        }
        true
    }
}

/// Načte `config/policy/default.toml` z kořene GOLEMu.
pub fn load_policy(
    golem_root: &Path,
    project_root: &Path,
) -> Result<PolicyEngine<PolicyMatcher>, String> {
    let path = golem_root.join("config/policy/default.toml");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let policy: PolicyFile =
        toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default();
    Ok(PolicyEngine {
        policy,
        matcher: PolicyMatcher::new(project_root, golem_root, &home),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use golem_types::{Decision, PermissionMode};
    use serde_json::json;

    fn engine() -> PolicyEngine<PolicyMatcher> {
        let golem = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
        let golem = normalize_path(golem);
        let project = std::env::temp_dir().join("golem projekt [1]");
        let mut e = load_policy(&golem, &project).unwrap();
        e.matcher.home = "C:/Users/tester".into();
        e
    }

    fn decide(
        e: &PolicyEngine<PolicyMatcher>,
        tool: &str,
        args: serde_json::Value,
        mode: PermissionMode,
    ) -> Decision {
        e.evaluate(&CallContext {
            tool,
            args: &args,
            mode,
            tainted: false,
        })
    }

    fn kind(d: &Decision) -> &'static str {
        match d {
            Decision::Allow => "allow",
            Decision::Ask { .. } => "ask",
            Decision::Deny { .. } => "deny",
        }
    }

    #[test]
    fn read_in_project_allowed_secrets_denied() {
        let e = engine();
        use PermissionMode::*;
        assert_eq!(
            kind(&decide(&e, "read", json!({"path": "src/main.rs"}), Ask)),
            "allow"
        );
        assert_eq!(
            kind(&decide(&e, "grep", json!({"pattern": "x"}), Ask)),
            "allow"
        );
        assert_eq!(
            kind(&decide(&e, "read", json!({"path": ".env"}), Auto)),
            "deny"
        );
        assert_eq!(
            kind(&decide(
                &e,
                "read",
                json!({"path": "C:/Users/tester/.ssh/id_rsa"}),
                Auto
            )),
            "deny"
        );
        // mimo projekt bez pravidla → výchozí ask
        assert_eq!(
            kind(&decide(
                &e,
                "read",
                json!({"path": "C:/Windows/win.ini"}),
                Ask
            )),
            "ask"
        );
    }

    #[test]
    fn secret_search_patterns_denied() {
        let e = engine();
        use PermissionMode::*;
        for pattern in [
            "**/.env*",
            ".env",
            "**/*.pem",
            "**/*.{pem,crt}",
            "**/id_rsa*",
            "config/credentials*",
            "**/.ssh/*",
            "**/*.KEY",
        ] {
            assert_eq!(
                kind(&decide(&e, "glob", json!({"pattern": pattern}), SandboxYolo)),
                "deny",
                "glob {pattern}"
            );
        }
        for filter in ["*.pem", ".env*", "**/credentials.json"] {
            assert_eq!(
                kind(&decide(
                    &e,
                    "grep",
                    json!({"pattern": "x", "glob": filter}),
                    SandboxYolo
                )),
                "deny",
                "grep glob {filter}"
            );
        }
        // běžné vzory a regex obsahu zůstávají povolené
        for pattern in ["**/*.rs", "src/**/*.py", "**/keyboard.ts", "docs/*.md"] {
            assert_eq!(
                kind(&decide(&e, "glob", json!({"pattern": pattern}), Ask)),
                "allow",
                "glob {pattern}"
            );
        }
        assert_eq!(
            kind(&decide(
                &e,
                "grep",
                json!({"pattern": "process\\.env\\.API_KEY", "glob": "*.ts"}),
                Ask
            )),
            "allow"
        );
    }

    /// `web-fetch-tainted`: v nedůvěryhodné relaci schvaluje člověk jen fetch adresy, kterou
    /// model sestavil sám (`url_origin: new`); hledání a známé odkazy projdou.
    #[test]
    fn web_fetch_of_new_url_asks_when_tainted() {
        let e = engine();
        use PermissionMode::*;
        let fetch = |origin: &str| {
            json!({"action": "fetch", "url": "https://x.example/", "_golem": {"url_origin": origin}})
        };
        let search = json!({"action": "search", "query": "rust"});
        for mode in [Ask, AcceptEdits, Auto, SandboxYolo] {
            let tainted = |args: &serde_json::Value| {
                kind(&e.evaluate(&CallContext {
                    tool: "web",
                    args,
                    mode,
                    tainted: true,
                }))
            };
            assert_eq!(tainted(&fetch("new")), "ask", "{mode:?}");
            assert_eq!(tainted(&fetch("seen")), "allow", "{mode:?}");
            assert_eq!(tainted(&search), "allow", "{mode:?}");
            assert_eq!(kind(&decide(&e, "web", fetch("new"), mode)), "allow", "{mode:?}");
        }
    }

    /// Pravidla prohlížeče (schválena 15. 12. 2026): čtení a odkazy projdou, psaní se ptá,
    /// localhost se ptá (kromě auto/sandbox-yolo); s taintem se ptá adresa sestavená modelem
    /// a klik na tlačítko/formulář; hesla zamítnutá.
    #[test]
    fn browser_rules() {
        let e = engine();
        use PermissionMode::*;
        let open = |local: bool, origin: &str| {
            json!({"url": "https://x.example/", "_golem": {"local": local, "url_origin": origin}})
        };
        let click = |target: &str| json!({"ref": 3, "_golem": {"target": target}});
        let ev = |tool: &str, args: &serde_json::Value, mode, tainted| {
            kind(&e.evaluate(&CallContext {
                tool,
                args,
                mode,
                tainted,
            }))
        };
        for mode in [Ask, AcceptEdits, Auto, SandboxYolo] {
            // bez taintu
            assert_eq!(ev("browser_open", &open(false, "new"), mode, false), "allow", "{mode:?}");
            assert_eq!(ev("browser_snapshot", &json!({}), mode, false), "allow");
            assert_eq!(ev("browser_click", &click("control"), mode, false), "allow");
            assert_eq!(ev("browser_close", &json!({}), mode, false), "allow");
            let typing = json!({"ref": 2, "text": "golem rust"});
            assert_eq!(ev("browser_type", &typing, mode, false), "ask", "{mode:?}");
            let pw = json!({"ref": 2, "text": "moje heslo je x"});
            assert_eq!(ev("browser_type", &pw, mode, false), "deny");
            let local = if matches!(mode, Auto | SandboxYolo) { "allow" } else { "ask" };
            assert_eq!(ev("browser_open", &open(true, "new"), mode, false), local, "{mode:?}");
            // s taintem
            assert_eq!(ev("browser_snapshot", &json!({}), mode, true), "allow");
            assert_eq!(ev("browser_close", &json!({}), mode, true), "allow");
            assert_eq!(ev("browser_open", &open(false, "seen"), mode, true), "allow");
            assert_eq!(ev("browser_open", &open(false, "new"), mode, true), "ask", "{mode:?}");
            assert_eq!(ev("browser_click", &click("link"), mode, true), "allow");
            assert_eq!(ev("browser_click", &click("control"), mode, true), "ask", "{mode:?}");
            assert_eq!(ev("browser_type", &typing, mode, true), "ask");
        }
    }

    #[test]
    fn writes_depend_on_mode_and_location() {
        let e = engine();
        use PermissionMode::*;
        let inside = json!({"path": "a.txt", "content": "x"});
        assert_eq!(kind(&decide(&e, "write", inside.clone(), Ask)), "ask");
        assert_eq!(
            kind(&decide(&e, "write", inside.clone(), AcceptEdits)),
            "allow"
        );
        let outside = json!({"path": "C:/Windows/x.txt", "content": "x"});
        assert!(matches!(
            decide(&e, "write", outside, AcceptEdits),
            Decision::Ask {
                risk: golem_types::Risk::High,
                ..
            }
        ));
        let core = format!("{}/config/policy/default.toml", e.matcher.golem);
        assert_eq!(
            kind(&decide(&e, "edit", json!({"path": core}), SandboxYolo)),
            "deny"
        );
    }

    #[test]
    fn shell_rules() {
        let e = engine();
        use PermissionMode::*;
        let sh = |c: &str, m| kind(&decide(&e, "shell", json!({"command": c}), m));
        assert_eq!(sh("python -m pytest -q", AcceptEdits), "allow");
        // Režim ask se u shellu ptá i na „čtecí“ příkazy (testy spouštějí cizí kód).
        assert_eq!(sh("cargo test --workspace", Ask), "ask");
        assert_eq!(sh("cargo test --workspace", Auto), "allow");
        assert_eq!(sh("Remove-Item -Recurse build", AcceptEdits), "ask");
        assert_eq!(sh("python app.py", AcceptEdits), "ask");
        assert_eq!(
            sh("Set-Content config/policy/default.toml 'x'", SandboxYolo),
            "deny"
        );
        assert_eq!(sh("wevtutil cl Security", Auto), "deny");
    }

    /// `shell-readonly` platí jen pro samotný příkaz: řetězení, roury, přesměrování,
    /// podvýrazy a víc řádků už nejsou „jen čtení“ (dřív `git log; <cokoli>` prošlo).
    #[test]
    fn shell_readonly_rejects_chaining() {
        let e = engine();
        use PermissionMode::*;
        let sh = |c: &str| kind(&decide(&e, "shell", json!({"command": c}), AcceptEdits));
        for ok in [
            "git log --oneline -n 5",
            "git diff HEAD~1 -- src/main.rs",
            "cargo test -p golem-agent -- --nocapture",
            "rg -n foo src",
            "Get-Content README.md",
            "git log --pretty=oneline -n 3 \"src/main.rs\"",
        ] {
            assert_eq!(sh(ok), "allow", "{ok}");
        }
        for bad in [
            "git log; Invoke-WebRequest http://example.invalid",
            "git status && curl http://example.invalid",
            "git status || python x.py",
            "cat a.txt | python -c 1",
            "ls > out.txt",
            "Get-Content a.txt < b",
            "ls $(iwr http://example.invalid)",
            "ls (iwr http://example.invalid)",
            "git log `n iwr http://example.invalid",
            "git log\npython x.py",
            "git log & calc",
            "Get-Content $env:USERPROFILE/x",
        ] {
            assert_eq!(sh(bad), "ask", "{bad}");
        }
        assert_eq!(sh("git log; Remove-Item x"), "ask");
    }

    #[test]
    fn tainted_session_escalates_writes() {
        let e = engine();
        let args = json!({"path": "a.txt", "content": "x"});
        let d = e.evaluate(&CallContext {
            tool: "write",
            args: &args,
            mode: PermissionMode::AcceptEdits,
            tainted: true,
        });
        assert_eq!(kind(&d), "ask");
    }
}
