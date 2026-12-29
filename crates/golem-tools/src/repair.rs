//! Oprava volání nástrojů od malého modelu (eval/reports/F2-hermes-pruzkum.md, bod D):
//!
//! - [`tool_name`]: překlep, CamelCase, `functions.read`, cizí jména (`read_file`, `bash`) →
//!   existující nástroj; jinak nejbližší jméno (podobnost ≥ 0,7, jen jednoznačně).
//! - [`coerce_args`]: argumenty podle JSON schématu nástroje – přejmenování známých aliasů
//!   (`file_path` → `path`, `old_string` → `old_text`), `"42"` → 42, `"true"` → true, pole
//!   poslané jako řetězec s JSON → pole, hodnota enumu bez ohledu na velikost písmen.
//!
//! - [`drop_cd`]: zbytečné `cd <projekt>;` před příkazem. Příkaz v projektu běží sám od sebe a s předponou
//!   by ho pravidla nepoznala (`cd …; cargo test` by se ptalo, `cargo test` ne).
//!
//! Oprava nikdy nemění význam: když si není jistá, nechá argumenty být a chybu ohlásí nástroj.

use serde_json::{Map, Value};

/// Jméno nástroje → `snake_case` bez prefixu (`functions.ReadFile` → `read_file`).
fn normalize_name(name: &str) -> String {
    let base = name.trim().rsplit(['.', ':', '/']).next().unwrap_or(name);
    let mut out = String::new();
    let mut prev_lower = false;
    for c in base.chars() {
        if c.is_uppercase() {
            if prev_lower {
                out.push('_');
            }
            out.extend(c.to_lowercase());
            prev_lower = false;
        } else if c == '-' || c == ' ' {
            out.push('_');
            prev_lower = false;
        } else {
            out.push(c);
            prev_lower = c.is_lowercase() || c.is_ascii_digit();
        }
    }
    out
}

/// Jména nástrojů z jiných harnessů → nástroj GOLEMu.
const NAME_ALIASES: &[(&str, &str)] = &[
    ("read_file", "read"),
    ("view", "read"),
    ("cat", "read"),
    ("open_file", "read"),
    ("write_file", "write"),
    ("create_file", "write"),
    ("edit_file", "edit"),
    ("str_replace", "edit"),
    ("str_replace_editor", "edit"),
    ("replace_in_file", "edit"),
    ("apply_edit", "edit"),
    ("bash", "shell"),
    ("terminal", "shell"),
    ("run_command", "shell"),
    ("execute_command", "shell"),
    ("powershell", "shell"),
    ("run_shell_command", "shell"),
    ("grep_search", "grep"),
    ("search_files", "grep"),
    ("ripgrep", "grep"),
    ("find_files", "glob"),
    ("list_files", "glob"),
    ("file_search", "glob"),
    ("todo_write", "todo"),
    ("todowrite", "todo"),
    ("update_todos", "todo"),
    ("web_fetch", "fetch"),
];

/// Neexistující jméno nástroje → existující, když je oprava jednoznačná.
pub fn tool_name(name: &str, available: &[String]) -> Option<String> {
    if available.iter().any(|a| a == name) {
        return None;
    }
    let norm = normalize_name(name);
    if let Some(a) = available
        .iter()
        .find(|a| **a == norm || a.eq_ignore_ascii_case(name))
    {
        return Some(a.clone());
    }
    if let Some((_, to)) = NAME_ALIASES.iter().find(|(from, _)| *from == norm)
        && available.iter().any(|a| a == to)
    {
        return Some((*to).to_string());
    }
    let mut scored: Vec<(f32, &String)> = available
        .iter()
        .map(|a| {
            (
                similar::TextDiff::from_chars(norm.as_str(), a.as_str()).ratio(),
                a,
            )
        })
        .filter(|(r, _)| *r >= 0.7)
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    match scored.as_slice() {
        [(_, best)] => Some((*best).clone()),
        [(r1, best), (r2, _), ..] if r1 - r2 >= 0.1 => Some((*best).clone()),
        _ => None,
    }
}

/// Známé aliasy argumentů (cizí jméno → jméno ve schématu GOLEMu).
const ARG_ALIASES: &[(&str, &str)] = &[
    ("file_path", "path"),
    ("filepath", "path"),
    ("file", "path"),
    ("filename", "path"),
    ("file_name", "path"),
    ("old_string", "old_text"),
    ("old_str", "old_text"),
    ("new_string", "new_text"),
    ("new_str", "new_text"),
    ("cmd", "command"),
    ("file_text", "content"),
    ("contents", "content"),
    ("regex", "pattern"),
    ("todos", "items"),
];

/// Argumenty podle schématu; vrací opravené argumenty a popis změn (prázdný = beze změny).
/// Příkaz bez úvodního přechodu do složky, ve které stejně poběží; `None` = nechat, jak je.
pub fn drop_cd(command: &str, cwd: &std::path::Path) -> Option<String> {
    static CD: std::sync::LazyLock<Option<regex::Regex>> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r#"(?is)^\s*(?:cd|chdir|sl|Set-Location)\s+(?:-(?:Literal)?Path\s+)?(?:"([^"$`\r\n]+)"|'([^'\r\n]+)'|([^\s;&|<>$`"'()]+))\s*(?:;|&&)\s*(\S.*)$"#,
        )
        .ok()
    });
    let c = CD.as_ref()?.captures(command)?;
    let to = std::path::Path::new(c.get(1).or(c.get(2)).or(c.get(3))?.as_str());
    let same = |a: &std::path::Path, b: &std::path::Path| {
        let parts = |p: &std::path::Path| p.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect::<Vec<_>>();
        if cfg!(windows) { parts(a) == parts(b) } else { a == b }
    };
    (to.is_absolute() && same(to, cwd)).then(|| c[4].to_string())
}

pub fn coerce_args(schema: &Value, args: Value) -> (Value, Vec<String>) {
    let mut changes = Vec::new();
    let out = coerce(schema, args, "", &mut changes);
    (out, changes)
}

fn coerce(schema: &Value, value: Value, at: &str, changes: &mut Vec<String>) -> Value {
    let ty = schema["type"].as_str().unwrap_or("");
    match (ty, value) {
        ("object", Value::Object(map)) => Value::Object(coerce_object(schema, map, at, changes)),
        ("object", Value::String(s)) => match serde_json::from_str::<Value>(&s) {
            Ok(v @ Value::Object(_)) => {
                changes.push(format!("{at}: řetězec s JSON → objekt"));
                coerce(schema, v, at, changes)
            }
            _ => Value::String(s),
        },
        ("array", Value::String(s)) => match serde_json::from_str::<Value>(&s) {
            Ok(v @ Value::Array(_)) => {
                changes.push(format!("{at}: řetězec s JSON → pole"));
                coerce(schema, v, at, changes)
            }
            _ => Value::String(s),
        },
        ("array", Value::Array(items)) => Value::Array(
            items
                .into_iter()
                .enumerate()
                .map(|(i, v)| coerce(&schema["items"], v, &format!("{at}[{i}]"), changes))
                .collect(),
        ),
        ("integer", Value::String(s)) => match s.trim().parse::<i64>() {
            Ok(n) => {
                changes.push(format!("{at}: \"{s}\" → {n}"));
                Value::from(n)
            }
            Err(_) => Value::String(s),
        },
        ("integer", Value::Number(n)) if n.as_i64().is_none() => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 9e15 => {
                changes.push(format!("{at}: {f} → {}", f as i64));
                Value::from(f as i64)
            }
            _ => Value::Number(n),
        },
        ("number", Value::String(s)) => match s.trim().parse::<f64>() {
            Ok(f) if f.is_finite() => {
                changes.push(format!("{at}: \"{s}\" → číslo"));
                serde_json::Number::from_f64(f).map_or(Value::String(s), Value::Number)
            }
            _ => Value::String(s),
        },
        ("boolean", Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "1" | "ano" => {
                changes.push(format!("{at}: \"{s}\" → true"));
                Value::Bool(true)
            }
            "false" | "no" | "0" | "ne" => {
                changes.push(format!("{at}: \"{s}\" → false"));
                Value::Bool(false)
            }
            _ => Value::String(s),
        },
        ("boolean", Value::Number(n)) if n.as_i64().is_some_and(|i| i == 0 || i == 1) => {
            changes.push(format!("{at}: {n} → bool"));
            Value::Bool(n.as_i64() == Some(1))
        }
        ("string", v @ (Value::Number(_) | Value::Bool(_))) => {
            changes.push(format!("{at}: {v} → řetězec"));
            Value::String(v.to_string())
        }
        // obsah JSON souboru poslaný jako objekt
        ("string", v @ (Value::Object(_) | Value::Array(_))) => {
            changes.push(format!("{at}: JSON → řetězec"));
            Value::String(serde_json::to_string_pretty(&v).unwrap_or_default() + "\n")
        }
        ("string", Value::String(s)) => match schema["enum"].as_array() {
            Some(allowed) if !allowed.iter().any(|a| a.as_str() == Some(s.as_str())) => {
                let norm = s.trim().to_lowercase().replace([' ', '-'], "_");
                match allowed
                    .iter()
                    .filter_map(Value::as_str)
                    .find(|a| *a == norm)
                {
                    Some(a) => {
                        changes.push(format!("{at}: \"{s}\" → \"{a}\""));
                        Value::String(a.to_string())
                    }
                    None => Value::String(s),
                }
            }
            _ => Value::String(s),
        },
        (_, v) => v,
    }
}

fn coerce_object(
    schema: &Value,
    mut map: Map<String, Value>,
    at: &str,
    changes: &mut Vec<String>,
) -> Map<String, Value> {
    let Some(props) = schema["properties"].as_object() else {
        return map;
    };
    // aliasy a camelCase → jméno ve schématu (jen když cílový klíč chybí)
    let unknown: Vec<String> = map
        .keys()
        .filter(|k| !props.contains_key(*k))
        .cloned()
        .collect();
    for key in unknown {
        let norm = normalize_name(&key);
        let target = if props.contains_key(&norm) {
            Some(norm)
        } else {
            ARG_ALIASES
                .iter()
                .find(|(from, to)| *from == norm && props.contains_key(*to))
                .map(|(_, to)| (*to).to_string())
        };
        if let Some(t) = target
            && !map.contains_key(&t)
            && let Some(v) = map.remove(&key)
        {
            changes.push(format!(
                "{at}{}{key} → {t}",
                if at.is_empty() { "" } else { "." }
            ));
            map.insert(t, v);
        }
    }
    let keys: Vec<String> = map.keys().cloned().collect();
    for k in keys {
        if let Some(prop) = props.get(&k)
            && let Some(v) = map.remove(&k)
        {
            let path = if at.is_empty() {
                k.clone()
            } else {
                format!("{at}.{k}")
            };
            map.insert(k, coerce(prop, v, &path, changes));
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn names() -> Vec<String> {
        [
            "read",
            "write",
            "edit",
            "shell",
            "grep",
            "glob",
            "todo",
            "git_status",
            "git_diff",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    #[test]
    fn needless_cd_is_dropped() {
        let here = std::path::Path::new(if cfg!(windows) { "C:/Práce/Můj projekt" } else { "/prace/projekt" });
        let at = here.to_string_lossy();
        for (command, want) in [
            (format!("cd '{at}'; cargo test"), Some("cargo test")),
            (format!("cd \"{at}/\" && python -m pytest -q\nls"), Some("python -m pytest -q\nls")),
            (format!("Set-Location -Path '{at}' ; dir"), Some("dir")),
            (format!("cd '{at}/web'; npm test"), None),
            (format!("cd '{at}/..'; ls"), None),
            ("cd web; npm test".into(), None),
            (format!("cd '{at}'"), None),
            (format!("echo 1; cd '{at}'; ls"), None),
        ] {
            assert_eq!(drop_cd(&command, here).as_deref(), want, "{command}");
        }
        #[cfg(windows)]
        assert_eq!(drop_cd("cd c:\\práce\\projekt; ls", std::path::Path::new("C:/Práce/projekt")).as_deref(), Some("ls"));
    }

    #[test]
    fn tool_names_are_repaired_when_unambiguous() {
        let n = names();
        assert_eq!(tool_name("read", &n), None);
        assert_eq!(tool_name("Read", &n).as_deref(), Some("read"));
        assert_eq!(tool_name("functions.edit", &n).as_deref(), Some("edit"));
        assert_eq!(tool_name("GitStatus", &n).as_deref(), Some("git_status"));
        assert_eq!(tool_name("git-diff", &n).as_deref(), Some("git_diff"));
        assert_eq!(tool_name("read_file", &n).as_deref(), Some("read"));
        assert_eq!(tool_name("bash", &n).as_deref(), Some("shell"));
        assert_eq!(tool_name("shel", &n).as_deref(), Some("shell"));
        assert_eq!(tool_name("teleport", &n), None);
        // git_stat je stejně blízko k git_status i … – tady jednoznačné
        assert_eq!(tool_name("git_stats", &n).as_deref(), Some("git_status"));
    }

    #[test]
    fn args_follow_schema() {
        let schema = json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "old_text": {"type": "string"},
                "offset": {"type": "integer"},
                "replace_all": {"type": "boolean"},
                "content": {"type": "string"},
                "items": {"type": "array", "items": {"type": "object", "properties": {
                    "text": {"type": "string"},
                    "status": {"type": "string", "enum": ["pending", "in_progress", "done"]}
                }}}
            }
        });
        let (v, ch) = coerce_args(
            &schema,
            json!({
                "file_path": "a.py", "oldString": "x", "offset": "12", "replace_all": "true",
                "content": {"a": 1},
                "items": "[{\"text\": \"krok\", \"status\": \"In Progress\"}]"
            }),
        );
        assert_eq!(v["path"], "a.py");
        assert_eq!(v["old_text"], "x");
        assert_eq!(v["offset"], 12);
        assert_eq!(v["replace_all"], true);
        assert_eq!(v["content"], "{\n  \"a\": 1\n}\n");
        assert_eq!(v["items"][0]["status"], "in_progress");
        assert!(ch.len() >= 7, "{ch:?}");

        // správné argumenty zůstanou, neznámý klíč bez aliasu taky (ohlásí ho nástroj)
        let ok = json!({"path": "a.py", "offset": 3, "foo": 1});
        let (v, ch) = coerce_args(&schema, ok.clone());
        assert_eq!(v, ok);
        assert!(ch.is_empty());
        // alias se nepoužije, když cílový klíč už existuje
        let (v, _) = coerce_args(&schema, json!({"path": "a", "file_path": "b"}));
        assert_eq!(v["path"], "a");
    }
}
