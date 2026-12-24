//! Pravidla projektu `<projekt>/.golem/policy.toml` (docs/11 kap. 2): smí jen ZPŘÍSNIT výchozí
//! politiku (přidáno na pokyn uživatele 24. 12. 2026).
//!
//! Soubor může přijít s cizím repozitářem, proto nesmí nic povolit. A protože má chránit, chyba
//! v něm běh zastaví: tiše vynechané pravidlo by vypadalo, že platí.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::{Action, PolicyFile, PolicyMatcher};

/// Důvody pravidel projektu tím začínají, aby je nešlo zaměnit s výchozí politikou.
pub const REASON_PREFIX: &str = "pravidlo projektu: ";

const FILE_KEYS: [&str; 3] = ["version", "default", "rule"];
const RULE_KEYS: [&str; 10] = [
    "id",
    "tool",
    "path",
    "command_regex",
    "arg_regex",
    "action",
    "modes_allow",
    "when_tainted",
    "risk",
    "reason",
];
const MODES: [&str; 5] = ["ask", "accept-edits", "plan", "auto", "sandbox-yolo"];
const RISKS: [&str; 5] = ["none", "low", "medium", "high", "critical"];

pub fn policy_path(project: &Path) -> PathBuf {
    project.join(".golem").join("policy.toml")
}

/// Text pravidel projektu; `None` = projekt žádná nemá.
pub fn read(project: &Path) -> Result<Option<String>, String> {
    let path = policy_path(project);
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Načte a zkontroluje pravidla projektu.
pub(crate) fn load(project: &Path, matcher: &PolicyMatcher) -> Result<Option<PolicyFile>, String> {
    let Some(text) = read(project)? else {
        return Ok(None);
    };
    parse(&text, matcher)
        .map(Some)
        .map_err(|e| format!("{}: {e}", policy_path(project).display()))
}

fn parse(text: &str, matcher: &PolicyMatcher) -> Result<PolicyFile, String> {
    // Poznámkový blok a PowerShell 5.1 ukládají UTF-8 s BOM
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut table: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
    known_keys(&table, &FILE_KEYS, "soubor")?;
    if let Some(rules) = table.get("rule").and_then(|r| r.as_array()) {
        for rule in rules.iter().filter_map(|r| r.as_table()) {
            let id = rule.get("id").and_then(|v| v.as_str()).unwrap_or("?");
            known_keys(rule, &RULE_KEYS, &format!("pravidlo {id}"))?;
        }
    }
    table
        .entry("default")
        .or_insert_with(|| toml::Value::String("ask".into()));
    let mut policy: PolicyFile = table.try_into().map_err(|e| e.to_string())?;
    if policy.version != 1 {
        return Err(format!("neznámá verze {} (platí version = 1)", policy.version));
    }
    if policy.default == Action::Allow {
        return Err("default = \"allow\" nejde: pravidla projektu smí jen zpřísňovat".into());
    }
    for rule in &mut policy.rules {
        let fail = |e: String| format!("pravidlo {}: {e}", rule.id);
        if rule.action == Action::Allow {
            return Err(fail(
                "action = \"allow\" nejde, pravidla projektu smí jen zpřísňovat (ask, deny)".into(),
            ));
        }
        if let Some(tool) = &rule.tool {
            check_tools(tool).map_err(fail)?;
        }
        if let Some(path) = &rule.path {
            matcher.check_path_spec(path).map_err(fail)?;
        }
        for re in [&rule.command_regex, &rule.arg_regex].into_iter().flatten() {
            regex::Regex::new(re).map_err(|e| fail(e.to_string()))?;
        }
        if let Some(m) = rule.modes_allow.iter().find(|m| !MODES.contains(&m.as_str())) {
            return Err(fail(format!("neznámý režim {m} (platí {})", MODES.join(", "))));
        }
        if let Some(r) = rule.risk.as_deref().filter(|r| !RISKS.contains(r)) {
            return Err(fail(format!("neznámé riziko {r} (platí {})", RISKS.join(", "))));
        }
        rule.reason = Some(reason(rule.reason.as_deref().unwrap_or(&rule.id)));
    }
    Ok(policy)
}

/// Překlep ve jménu podmínky by pravidlo potichu změnil, proto je neznámý klíč chyba.
fn known_keys(table: &toml::Table, known: &[&str], place: &str) -> Result<(), String> {
    match table.keys().find(|k| !known.contains(&k.as_str())) {
        Some(k) => Err(format!("{place}: neznámý klíč {k} (platí {})", known.join(", "))),
        None => Ok(()),
    }
}

/// Matcher zná jen celé jméno nebo `začátek*`; jiný vzor by nikdy neplatil.
fn check_tools(spec: &str) -> Result<(), String> {
    for alt in spec.split('|').map(str::trim) {
        if alt.is_empty() || alt.strip_suffix('*').unwrap_or(alt).contains('*') {
            return Err(format!(
                "tool \"{spec}\": piš jména oddělená |, hvězdička smí být jen na konci"
            ));
        }
    }
    Ok(())
}

/// Důvod vidí uživatel v dotazu i model: jeden řádek, omezená délka, vždy s původem.
fn reason(text: &str) -> String {
    let line = text.split(char::is_control).collect::<Vec<_>>().join(" ");
    let short: String = line.trim().chars().take(200).collect();
    format!("{REASON_PREFIX}{short}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CallContext, PolicyEngine, load_policy, load_policy_from, normalize_path};
    use golem_types::{Decision, PermissionMode, PermissionMode::*, Risk};
    use serde_json::{Value, json};

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn golem() -> PathBuf {
        normalize_path(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")))
    }

    /// Dočasný projekt s daným souborem pravidel.
    fn project(name: &str, rules: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("golem-pp-{name}-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".golem")).unwrap();
        std::fs::write(policy_path(&dir), rules).unwrap();
        Dir(dir)
    }

    type Engine = PolicyEngine<PolicyMatcher>;

    fn decide(e: &Engine, tool: &str, args: Value, mode: PermissionMode) -> Decision {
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

    const RULES: &str = r#"
version = 1
[[rule]]
id = "smlouvy"
tool = "read|write|edit|shell"
path = "${project}/smlouvy/**"
action = "deny"
reason = "smlouvy řeším sám"
[[rule]]
id = "web"
tool = "web"
action = "ask"
[[rule]]
id = "testy"
tool = "shell"
command_regex = '^cargo test'
action = "ask"
modes_allow = ["auto"]
"#;

    #[test]
    fn project_rules_tighten_and_leave_the_rest() {
        let p = project("tighten", RULES);
        let e = load_policy(&golem(), &p.0).unwrap();
        let d = decide(&e, "read", json!({"path": "smlouvy/najem.txt"}), Auto);
        assert_eq!(
            d,
            Decision::Deny {
                reason: "pravidlo projektu: smlouvy řeším sám".into()
            }
        );
        let sh = |c: &str, m| kind(&decide(&e, "shell", json!({"command": c}), m));
        assert_eq!(sh("Get-Content smlouvy/najem.txt", Auto), "deny");
        assert_eq!(kind(&decide(&e, "web", json!({"action": "search"}), Auto)), "ask");
        assert_eq!(sh("cargo test", AcceptEdits), "ask");
        assert_eq!(sh("cargo test", Auto), "allow");
        // bez shody platí výchozí politika beze změny
        assert_eq!(kind(&decide(&e, "read", json!({"path": "src/a.rs"}), Ask)), "allow");
        assert_eq!(kind(&decide(&e, "write", json!({"path": "a.rs"}), Ask)), "ask");
        assert_eq!(kind(&decide(&e, "read", json!({"path": ".env"}), Auto)), "deny");
        assert_eq!(decide(&e, "neznamy", json!({}), Ask), Decision::Ask {
            reason: "výchozí pravidlo".into(),
            risk: Risk::Medium
        });
    }

    /// Ani pravidlo, které se v daném režimu mění na „povolit“, nesmí uvolnit výchozí politiku.
    #[test]
    fn project_rules_never_loosen() {
        let p = project(
            "loosen",
            "version = 1\n[[rule]]\nid = \"vse\"\naction = \"ask\"\nrisk = \"none\"\n\
             modes_allow = [\"ask\", \"accept-edits\", \"plan\", \"auto\", \"sandbox-yolo\"]\n",
        );
        let with = load_policy(&golem(), &p.0).unwrap();
        let mut without = load_policy(&golem(), &p.0).unwrap();
        without.project = None;
        let core = format!("{}/config/policy/default.toml", golem().display());
        let calls = [
            ("neznamy", json!({})),
            ("write", json!({"path": "a.txt"})),
            ("write", json!({"path": "C:/Windows/x.txt"})),
            ("edit", json!({"path": core})),
            ("read", json!({"path": ".env"})),
            ("shell", json!({"command": "rm -r x"})),
            ("shell", json!({"command": "python x.py"})),
            ("browser_type", json!({"text": "heslo"})),
            ("screen_click", json!({})),
        ];
        for (tool, args) in calls {
            for mode in [Ask, AcceptEdits, Plan, Auto, SandboxYolo] {
                assert_eq!(
                    decide(&with, tool, args.clone(), mode),
                    decide(&without, tool, args.clone(), mode),
                    "{tool} {args} {mode:?}"
                );
            }
        }
    }

    /// Dva dotazy najednou: důvod dá projekt (trvalý souhlas z nastavení ho nesmí přebít),
    /// riziko zůstane to vyšší.
    #[test]
    fn explicit_project_question_beats_the_default_one() {
        let p = project(
            "ask",
            "version = 1\n[[rule]]\nid = \"ptej se\"\naction = \"ask\"\nrisk = \"low\"\n",
        );
        let e = load_policy(&golem(), &p.0).unwrap();
        let reason = "pravidlo projektu: ptej se".to_string();
        assert_eq!(decide(&e, "neznamy", json!({}), Ask), Decision::Ask {
            reason: reason.clone(),
            risk: Risk::Medium
        });
        assert_eq!(
            decide(&e, "write", json!({"path": "C:/Windows/x.txt"}), Ask),
            Decision::Ask { reason, risk: Risk::High }
        );
        // podoba výchozího důvodu ho nenapodobí
        let p = project(
            "fake",
            "version = 1\n[[rule]]\nid = \"x\"\naction = \"ask\"\nreason = \"výchozí pravidlo\"\n",
        );
        let e = load_policy(&golem(), &p.0).unwrap();
        assert!(matches!(decide(&e, "neznamy", json!({}), Ask),
            Decision::Ask { reason, .. } if reason == "pravidlo projektu: výchozí pravidlo"));
    }

    #[test]
    fn default_deny_closes_only_what_no_rule_covers() {
        let p = project("deny", "version = 1\ndefault = \"deny\"\n");
        let e = load_policy(&golem(), &p.0).unwrap();
        assert_eq!(kind(&decide(&e, "neznamy", json!({}), Auto)), "deny");
        assert_eq!(kind(&decide(&e, "read", json!({"path": "a.txt"}), Ask)), "allow");
        assert_eq!(kind(&decide(&e, "write", json!({"path": "a.txt"}), Ask)), "ask");
    }

    /// Agent si pravidla projektu nezmění ani nesmaže v žádném režimu; číst je smí.
    #[test]
    fn agent_cannot_change_the_rules() {
        let p = project("guard", RULES);
        let e = load_policy(&golem(), &p.0).unwrap();
        let other = std::env::temp_dir().join("jiny/.golem/policy.toml");
        for mode in [Ask, AcceptEdits, Auto, SandboxYolo] {
            for tool in ["write", "edit"] {
                for path in [".golem/policy.toml", "src/../.GOLEM/Policy.toml", other.to_str().unwrap()] {
                    assert_eq!(kind(&decide(&e, tool, json!({"path": path}), mode)), "deny", "{path}");
                }
            }
            for c in ["Set-Content .golem/policy.toml ''", "del .golem\\policy.toml"] {
                assert_eq!(kind(&decide(&e, "shell", json!({"command": c}), mode)), "deny", "{c}");
            }
        }
        assert_eq!(kind(&decide(&e, "read", json!({"path": ".golem/policy.toml"}), Ask)), "allow");
    }

    /// Jiný zápis téhož jména pravidla neobejde (tečka, mezera nebo proud na konci).
    #[cfg(windows)]
    #[test]
    fn windows_spelling_does_not_bypass_rules() {
        let p = project("names", RULES);
        let e = load_policy(&golem(), &p.0).unwrap();
        let core = format!("{}/config/policy/default.toml.", golem().display());
        for path in [
            ".golem/policy.toml.",
            ".golem./policy.toml . /../policy.toml",
            ".golem/policy.toml::$DATA",
            "smlouvy /a.txt",
            ".env.",
            ".env::$DATA",
            &core,
        ] {
            let d = decide(&e, "write", json!({"path": path}), Auto);
            assert_eq!(kind(&d), "deny", "{path}");
        }
        for path in ["a.b.txt", "a~1.txt", "b~/c.txt"] {
            assert_eq!(kind(&decide(&e, "write", json!({"path": path}), Auto)), "allow", "{path}");
        }
        // krátká jména má jen disk, na kterém je Windows vytváří
        if p.0.join("GOLEM~1/POLICY~1.TOM").exists() {
            let d = decide(&e, "write", json!({"path": "GOLEM~1/POLICY~1.TOM"}), Auto);
            assert_eq!(kind(&d), "deny");
        } else {
            eprintln!("bez krátkých jmen");
        }
    }

    /// Pracovní kopie subagenta: pravidla dává původní projekt, `${project}` je kopie.
    #[test]
    fn worktree_uses_rules_of_the_source_project() {
        let p = project("source", RULES);
        let copy = project("copy", "version = 1\n");
        let e = load_policy_from(&golem(), &copy.0, &p.0).unwrap();
        let path = copy.0.join("smlouvy/a.txt");
        assert_eq!(kind(&decide(&e, "write", json!({"path": path}), Auto)), "deny");
        assert_eq!(kind(&decide(&e, "write", json!({"path": "smlouvy/a.txt"}), Auto)), "deny");
        assert_eq!(kind(&decide(&e, "write", json!({"path": "a.txt"}), Auto)), "allow");
    }

    #[test]
    fn missing_file_is_fine_and_mistakes_stop_the_run() {
        let p = project("bad", "");
        std::fs::remove_file(policy_path(&p.0)).unwrap();
        assert!(load_policy(&golem(), &p.0).unwrap().project.is_none());
        let rule = |body: &str| format!("version = 1\n[[rule]]\nid = \"x\"\n{body}\n");
        let bad = [
            ("".to_string(), "version"),
            ("version = 2".into(), "neznámá verze"),
            ("version = 1\ndefault = \"allow\"".into(), "jen zpřísňovat"),
            ("version = 1\nrules = []".into(), "neznámý klíč rules"),
            (rule("action = \"allow\""), "jen zpřísňovat"),
            (rule("action = \"deny\"\ncomand_regex = 'x'"), "neznámý klíč comand_regex"),
            (rule("action = \"deny\"\ncommand_regex = '('"), "pravidlo x"),
            (rule("action = \"deny\"\npath = \"src/**\""), "${project}/src/**"),
            (rule("action = \"deny\"\npath = \"${projekt}/a\""), "neznámá proměnná"),
            (rule("action = \"deny\"\npath = \"${project}/a | ${project}/b\""), "mezer"),
            (rule("action = \"deny\"\npath = \"${project}/[a\""), "pravidlo x"),
            (rule("action = \"deny\"\ntool = \"*_send\""), "na konci"),
            (rule("action = \"ask\"\nmodes_allow = [\"yolo\"]"), "neznámý režim"),
            (rule("action = \"ask\"\nrisk = \"velke\""), "neznámé riziko"),
        ];
        for (text, expected) in bad {
            std::fs::write(policy_path(&p.0), &text).unwrap();
            let err = load_policy(&golem(), &p.0).err().unwrap_or_else(|| panic!("prošlo: {text}"));
            assert!(err.contains(expected) && err.contains("policy.toml"), "{text}\n→ {err}");
        }
        // BOM z Poznámkového bloku nevadí
        std::fs::write(policy_path(&p.0), format!("\u{feff}{RULES}")).unwrap();
        assert_eq!(load_policy(&golem(), &p.0).unwrap().project.unwrap().rules.len(), 3);
    }

    #[test]
    fn reason_is_one_short_line() {
        let r = reason(&format!("a\nb\r\n{}", "x".repeat(500)));
        assert!(r.starts_with("pravidlo projektu: a b") && !r.contains(char::is_control));
        assert_eq!(r.chars().count(), REASON_PREFIX.chars().count() + 200);
    }
}
