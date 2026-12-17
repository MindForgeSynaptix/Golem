//! Tolerantní oprava JSON argumentů volání nástrojů.
//! Pořadí: přímý parse → odstranění ```bloků → výřez {…} → čárky na konci → Python literály →
//! řídicí znaky v řetězcích → (celý zbytek od `{`) doplnění chybějících `}` / `]`. Opravuje se jen
//! syntaxe, nikdy obsah: useknutý řetězec nebo hodnota zůstane chybou (docs/03 kap. 8).
//! Když nic nepomůže, vrací `None` a smyčka agenta pošle modelu poznámku k opakování.

use serde_json::Value;

pub fn repair_json(raw: &str) -> Option<Value> {
    if let Ok(v) = serde_json::from_str::<Value>(raw) {
        return Some(v);
    }
    let mut s = raw.trim().to_string();
    if s.starts_with("```") {
        s = s
            .trim_start_matches("```json")
            .trim_start_matches("```")
            .to_string();
        if let Some(end) = s.rfind("```") {
            s.truncate(end);
        }
    }
    let fixed = |c: &str| python_literals(&strip_trailing_commas(c));
    let mut candidates = Vec::new();
    if let (Some(a), Some(b)) = (s.find('{'), s.rfind('}'))
        && a < b
    {
        let cut = &s[a..=b];
        candidates.extend([cut.to_string(), fixed(cut), escape_controls(&fixed(cut))]);
    } else {
        candidates.extend([s.clone(), fixed(&s), escape_controls(&fixed(&s))]);
    }
    // useknutý výstup: všechno od první `{` a dovřít
    if let Some(a) = s.find('{') {
        candidates.push(balance(&escape_controls(&fixed(&s[a..]))));
    }
    candidates
        .iter()
        .find_map(|c| serde_json::from_str::<Value>(c).ok())
}

/// Skutečné konce řádků, tabulátory a jiné řídicí znaky uvnitř řetězců → escape sekvence.
fn escape_controls(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let (mut in_str, mut escaped) = (false, false);
    for c in s.chars() {
        if !in_str {
            in_str = c == '"';
            out.push(c);
            continue;
        }
        if escaped {
            escaped = false;
            out.push(c);
            continue;
        }
        match c {
            '\\' => {
                escaped = true;
                out.push(c);
            }
            '"' => {
                in_str = false;
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Chybějící `}` / `]` za úplnou hodnotou (a visící čárka) – jen syntaxe. Useknutý řetězec nebo
/// hodnota se nedoplňuje: obsah by byl neúplný (např. poloviční soubor), model dostane chybu.
fn balance(s: &str) -> String {
    let mut stack = Vec::new();
    let (mut in_str, mut escaped) = (false, false);
    for c in s.chars() {
        if in_str {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' => stack.push('}'),
            '[' => stack.push(']'),
            '}' | ']' if stack.last() == Some(&c) => {
                stack.pop();
            }
            _ => {}
        }
    }
    // useknutý řetězec nebo chybějící hodnota = obsah, ne syntaxe → neopravovat (docs/03 kap. 8)
    let mut out = s.trim_end().trim_end_matches(',').trim_end().to_string();
    if in_str || out.ends_with(':') || stack.is_empty() {
        return s.to_string();
    }
    while let Some(c) = stack.pop() {
        out.push(c);
    }
    out
}

/// Odstraní čárky před `}` nebo `]` mimo řetězce.
fn strip_trailing_commas(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut in_str = false;
    let mut escaped = false;
    for (i, &c) in chars.iter().enumerate() {
        if in_str {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(c);
            continue;
        }
        if c == ',' {
            let next = chars[i + 1..].iter().find(|ch| !ch.is_whitespace());
            if matches!(next, Some('}') | Some(']')) {
                continue;
            }
        }
        out.push(c);
    }
    out
}

/// `True/False/None` → `true/false/null` mimo řetězce.
fn python_literals(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_str = false;
    let mut escaped = false;
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        match word.as_str() {
            "True" => out.push_str("true"),
            "False" => out.push_str("false"),
            "None" => out.push_str("null"),
            _ => out.push_str(word),
        }
        word.clear();
    };
    for c in s.chars() {
        if in_str {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        if c.is_ascii_alphabetic() {
            word.push(c);
            continue;
        }
        flush(&mut word, &mut out);
        if c == '"' {
            in_str = true;
        }
        out.push(c);
    }
    flush(&mut word, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_json_passes() {
        assert_eq!(repair_json(r#"{"city":"Brno"}"#).unwrap()["city"], "Brno");
    }

    #[test]
    fn fenced_and_trailing_comma() {
        let v = repair_json("```json\n{\"path\": \"a.txt\", \"lines\": [1, 2,],}\n```").unwrap();
        assert_eq!(v["lines"][1], 2);
    }

    #[test]
    fn python_literals_outside_strings() {
        let v = repair_json(r#"{"recursive": True, "note": "True story", "x": None}"#).unwrap();
        assert_eq!(v["recursive"], true);
        assert_eq!(v["note"], "True story");
        assert!(v["x"].is_null());
    }

    #[test]
    fn raw_newlines_and_truncated_object() {
        let v =
            repair_json("{\"path\": \"a.py\", \"content\": \"def f():\n\treturn 1\n\"}").unwrap();
        assert_eq!(v["content"], "def f():\n\treturn 1\n");
        // chybí jen závorky na konci → doplní se
        let v =
            repair_json(r#"{"items": [{"text": "a", "status": "done"}, {"text": "b"},"#).unwrap();
        assert_eq!(v["items"][1]["text"], "b");
        let v = repair_json("{\"path\": \"a.py\", \"content\": \"x = 1\\n\"").unwrap();
        assert_eq!(v["content"], "x = 1\n");
        // useknutý obsah ani chybějící hodnota se nedoplňují
        assert!(repair_json(r#"{"path": "a.py", "content": "x = {1: 2}\nprint(x"#).is_none());
        assert!(repair_json(r#"{"a": 1, "b":"#).is_none());
    }

    #[test]
    fn hopeless_returns_none() {
        assert!(repair_json("tohle není json").is_none());
    }
}
