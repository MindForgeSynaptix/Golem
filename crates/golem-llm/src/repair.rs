//! Tolerantní oprava JSON argumentů volání nástrojů.
//! Pořadí: přímý parse → odstranění ```bloků → výřez {…} → čárky na konci → Python literály.
//! Když nic nepomůže, vrací `None` a smyčka agenta zkusí opravné kolo / gramatiku.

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
    if let (Some(a), Some(b)) = (s.find('{'), s.rfind('}'))
        && a < b
    {
        s = s[a..=b].to_string();
    }
    let candidates = [
        s.clone(),
        strip_trailing_commas(&s),
        python_literals(&strip_trailing_commas(&s)),
    ];
    candidates
        .iter()
        .find_map(|c| serde_json::from_str::<Value>(c).ok())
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
    fn hopeless_returns_none() {
        assert!(repair_json("tohle není json").is_none());
    }
}
