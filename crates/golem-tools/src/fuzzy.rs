//! Tolerance souborových nástrojů vůči typickým chybám malého modelu
//! (eval/reports/F2-hermes-pruzkum.md, bod C):
//!
//! - [`find`]: když `old_text` v souboru přesně není, zkusí postupně volnější shody po řádcích –
//!   bez koncových mezer, bez odsazení, se sloučenými mezerami, s normalizovanými typografickými
//!   znaky, a nakonec „kotvu“ (první a poslední řádek sedí, prostředek je hodně podobný). Každá
//!   strategie musí najít **právě jedno** místo; víc míst = nejednoznačné, nic se nemění.
//! - [`strip_gutter`]: model zkopíroval i čísla řádků z výstupu `read`.
//! - [`unescape_flat`]: obsah přišel jako jeden řádek s doslovnými `\n` (dvojí escapování).
//! - [`placeholder_line`]: přepis souboru se zkratkou „… zbytek beze změny“.
//! - [`check_structured`]: zápis JSON/TOML, který se nedá načíst (fail-closed).

use std::sync::LazyLock;

use regex::Regex;

/// Nalezené místo v souboru (bajtové rozsahy) a jak se k němu došlo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub start: usize,
    pub end: usize,
    pub strategy: &'static str,
    /// Odsazení prvního neprázdného řádku: (v `old_text`, v souboru) – pro přeodsazení `new_text`.
    pub indent: (String, String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    One(Match),
    /// Strategie našla víc míst – nic neměnit.
    Ambiguous {
        strategy: &'static str,
        count: usize,
    },
    None,
}

#[derive(Debug, Clone, Copy)]
struct Line {
    start: usize,
    /// Konec bez `\r\n` / `\n`.
    end: usize,
    /// Konec včetně konce řádku.
    end_eol: usize,
}

fn split_lines(s: &str) -> Vec<Line> {
    let mut out = Vec::new();
    let mut start = 0;
    let bytes = s.as_bytes();
    while start < s.len() {
        let nl = s[start..].find('\n').map(|i| start + i);
        let (end, end_eol) = match nl {
            Some(i) => (
                if i > start && bytes[i - 1] == b'\r' {
                    i - 1
                } else {
                    i
                },
                i + 1,
            ),
            None => (s.len(), s.len()),
        };
        out.push(Line {
            start,
            end,
            end_eol,
        });
        start = end_eol;
    }
    out
}

fn leading_ws(s: &str) -> &str {
    &s[..s.len() - s.trim_start().len()]
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Typografické znaky, které model rád „vylepší“, na ASCII.
fn unicode_norm(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' | '\u{00AB}' | '\u{00BB}' => {
                out.push('"')
            }
            '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => out.push('\''),
            '\u{2013}' | '\u{2014}' | '\u{2212}' => out.push('-'),
            '\u{2026}' => out.push_str("..."),
            '\u{00A0}' | '\u{2007}' | '\u{202F}' | '\u{2009}' => out.push(' '),
            '\u{200B}' | '\u{FEFF}' => {}
            _ => out.push(c),
        }
    }
    out
}

type Norm = fn(&str) -> String;

const STRATEGIES: &[(&str, Norm)] = &[
    ("bez koncových mezer", |l| l.trim_end().to_string()),
    ("bez odsazení", |l| l.trim().to_string()),
    ("se sloučenými mezerami", collapse_ws),
    ("s normalizovanými znaky", |l| {
        collapse_ws(&unicode_norm(l))
    }),
];

/// Najde `old` v `content` tolerantně po řádcích. Přesnou shodu řeší volající.
pub fn find(content: &str, old: &str) -> Found {
    let old = old.replace("\r\n", "\n");
    let ends_nl = old.ends_with('\n');
    let old_lines: Vec<&str> = old.trim_end_matches('\n').split('\n').collect();
    if old_lines.iter().all(|l| l.trim().is_empty()) {
        return Found::None;
    }
    let lines = split_lines(content);
    let text = |l: &Line| &content[l.start..l.end];
    let k = old_lines.len();
    let old_indent = old_lines
        .iter()
        .find(|l| !l.trim().is_empty())
        .map(|l| leading_ws(l).to_string())
        .unwrap_or_default();
    let make = |i: usize, j: usize, strategy: &'static str| {
        let file_indent = lines[i..=j]
            .iter()
            .map(text)
            .find(|l| !l.trim().is_empty())
            .map(|l| leading_ws(l).to_string())
            .unwrap_or_default();
        Match {
            start: lines[i].start,
            end: if ends_nl {
                lines[j].end_eol
            } else {
                lines[j].end
            },
            strategy,
            indent: (old_indent.clone(), file_indent),
        }
    };

    if k <= lines.len() {
        for (name, norm) in STRATEGIES {
            let want: Vec<String> = old_lines.iter().map(|l| norm(l)).collect();
            let have: Vec<String> = lines.iter().map(|l| norm(text(l))).collect();
            let hits: Vec<usize> = (0..=lines.len() - k)
                .filter(|&i| have[i..i + k] == want[..])
                .collect();
            match hits.len() {
                0 => continue,
                1 => return Found::One(make(hits[0], hits[0] + k - 1, name)),
                n => {
                    return Found::Ambiguous {
                        strategy: name,
                        count: n,
                    };
                }
            }
        }
    }

    // kotva: první a poslední řádek sedí, prostředek podobný (jen u bloků ≥ 3 řádků)
    if k >= 3 {
        let norm = |l: &str| collapse_ws(&unicode_norm(l));
        let (first, last) = (norm(old_lines[0]), norm(old_lines[k - 1]));
        if first.is_empty() || last.is_empty() {
            return Found::None;
        }
        let slack = (k / 4).max(2);
        let middle_old = old_lines[1..k - 1]
            .iter()
            .map(|l| norm(l))
            .collect::<Vec<_>>()
            .join("\n");
        let mut hits = Vec::new();
        for i in 0..lines.len() {
            if norm(text(&lines[i])) != first {
                continue;
            }
            let lo = (i + k - 1).saturating_sub(slack).max(i + 2);
            let hi = (i + k - 1 + slack).min(lines.len().saturating_sub(1));
            for j in lo..=hi {
                if j >= lines.len() || norm(text(&lines[j])) != last {
                    continue;
                }
                let middle_file = lines[i + 1..j]
                    .iter()
                    .map(|l| norm(text(l)))
                    .collect::<Vec<_>>()
                    .join("\n");
                let ratio = similar::TextDiff::from_chars(&middle_old, &middle_file).ratio();
                if ratio >= 0.75 {
                    hits.push((i, j));
                }
            }
        }
        match hits.len() {
            0 => {}
            1 => return Found::One(make(hits[0].0, hits[0].1, "kotva první/poslední řádek")),
            n => {
                return Found::Ambiguous {
                    strategy: "kotva první/poslední řádek",
                    count: n,
                };
            }
        }
    }
    Found::None
}

/// `new_text` pro tolerantní shodu: přeodsazení podle souboru a konce řádků souboru.
pub fn adapt_new(new: &str, m: &Match, crlf: bool) -> String {
    let new = new.replace("\r\n", "\n");
    let (old_ind, file_ind) = &m.indent;
    let new = if old_ind != file_ind {
        new.split('\n')
            .map(|l| {
                if l.trim().is_empty() {
                    l.to_string()
                } else if let Some(rest) = l.strip_prefix(old_ind.as_str()) {
                    format!("{file_ind}{rest}")
                } else {
                    l.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        new
    };
    if crlf { new.replace('\n', "\r\n") } else { new }
}

/// Nejpodobnější úsek souboru k `old` (řádky od 1 včetně, podobnost 0–1) – nápověda, když nic
/// nesedí. U velkých souborů se nepočítá.
pub fn closest(content: &str, old: &str) -> Option<(usize, usize, f32)> {
    let old = old.replace("\r\n", "\n");
    let old_lines: Vec<&str> = old
        .trim_end_matches('\n')
        .split('\n')
        .map(str::trim)
        .collect();
    let lines: Vec<&str> = content.lines().map(str::trim).collect();
    let k = old_lines.len().min(lines.len());
    let target = old_lines.join("\n");
    if k == 0 || target.is_empty() || lines.len().saturating_mul(target.len()) > 3_000_000 {
        return None;
    }
    // rychlé síto: okno musí sdílet aspoň jedno slovo (≥ 3 znaky) s hledaným textem
    let words = |l: &str| -> Vec<String> {
        l.split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|w| w.chars().count() >= 3)
            .map(str::to_string)
            .collect()
    };
    let wanted: std::collections::HashSet<String> =
        old_lines.iter().flat_map(|l| words(l)).collect();
    let shares: Vec<bool> = lines
        .iter()
        .map(|l| words(l).iter().any(|w| wanted.contains(w)))
        .collect();
    let mut best = (0usize, 0f32);
    for i in 0..=lines.len() - k {
        if !shares[i..i + k].iter().any(|&b| b) {
            continue;
        }
        let r = similar::TextDiff::from_chars(target.as_str(), lines[i..i + k].join("\n")).ratio();
        if r > best.1 {
            best = (i, r);
        }
    }
    (best.1 >= 0.5).then(|| (best.0 + 1, best.0 + k, best.1))
}

static GUTTER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(\d+)(?:\t| ?→ ?| ?\| ?)").expect("regex čísel řádků"));

/// Text, ve kterém má každý neprázdný řádek číslo řádku z `read` (`  12\t…`, `12→…`,
/// `12 | …`) → text bez čísel. `None`, když tak nevypadá.
pub fn strip_gutter(s: &str) -> Option<String> {
    let mut seen = 0;
    let mut out = Vec::new();
    for l in s.split('\n') {
        let l = l.strip_suffix('\r').unwrap_or(l);
        if l.trim().is_empty() {
            out.push(String::new());
            continue;
        }
        let m = GUTTER.find(l)?;
        seen += 1;
        out.push(l[m.end()..].to_string());
    }
    (seen > 0).then(|| out.join("\n"))
}

/// Obsah zápisu vypadá jako výstup `read` (≥ 3 řádky, všechny s čísly jdoucími po sobě).
pub fn looks_numbered(s: &str) -> bool {
    let nums: Vec<u64> = s
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            GUTTER
                .captures(l)
                .and_then(|c| c[1].parse().ok())
                .unwrap_or(u64::MAX)
        })
        .collect();
    nums.len() >= 3
        && !nums.contains(&u64::MAX)
        && nums.windows(2).all(|w| w[1] > w[0] && w[1] - w[0] <= 3)
}

/// Jednořádkový obsah s doslovnými `\n` (model escapoval dvakrát) → skutečné řádky.
pub fn unescape_flat(content: &str, ext: &str) -> Option<String> {
    if content.len() < 200
        || content.contains('\n')
        || content.matches("\\n").count() < 5
        || ext.eq_ignore_ascii_case("json")
    {
        return None;
    }
    let mut out = String::with_capacity(content.len());
    let mut chars = content.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => {}
            Some('"') => out.push('"'),
            Some('\'') => out.push('\''),
            Some('\\') => out.push('\\'),
            Some(o) => {
                out.push('\\');
                out.push(o);
            }
            None => out.push('\\'),
        }
    }
    Some(out)
}

static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?im)^\s*(?://|#|/\*|<!--|--|;)?\s*(?:\.\.\.|…)\s*[\(\[]?\s*(?:rest|remaining|existing|other|previous|same|unchanged|zbytek|zbývající|ostatní|stávající|předchozí|původní|beze? změn)",
    )
    .expect("regex zkratky")
});

/// Řádek „… zbytek kódu beze změny“ v novém obsahu (a ne v původním) → zkrácený přepis.
pub fn placeholder_line(new: &str, old: &str) -> Option<String> {
    let m = PLACEHOLDER.find(new)?;
    let line = new[m.start()..]
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    (!old.contains(&line)).then_some(line)
}

/// Kontrola strukturovaného souboru před zápisem: `Err(popis)` = nejde načíst.
/// JSON s komentáři (tsconfig, nastavení editorů) se nekontroluje.
pub fn check_structured(path: &std::path::Path, text: &str) -> Result<(), String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let in_editor_dir = path
        .components()
        .any(|c| matches!(c.as_os_str().to_str(), Some(".vscode" | ".devcontainer")));
    match ext.as_str() {
        "json"
            if !(name.starts_with("tsconfig")
                || name.starts_with("jsconfig")
                || name.starts_with(".eslintrc")
                || in_editor_dir) =>
        {
            serde_json::from_str::<serde_json::Value>(text)
                .map(|_| ())
                .map_err(|e| format!("neplatný JSON: {e}"))
        }
        "toml" => toml::from_str::<toml::Table>(text)
            .map(|_| ())
            .map_err(|e| format!("neplatný TOML: {}", e.to_string().trim())),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(content: &str, old: &str, new: &str) -> Option<(String, &'static str)> {
        match find(content, old) {
            Found::One(m) => {
                let crlf = content.contains("\r\n");
                let mut s = content.to_string();
                s.replace_range(m.start..m.end, &adapt_new(new, &m, crlf));
                Some((s, m.strategy))
            }
            _ => None,
        }
    }

    #[test]
    fn trailing_whitespace_and_indentation() {
        let f = "def f():\n    x = 1   \n    return x\n";
        let (s, how) = apply(f, "    x = 1\n    return x", "    x = 2\n    return x").unwrap();
        assert_eq!(s, "def f():\n    x = 2\n    return x\n");
        assert_eq!(how, "bez koncových mezer");

        // model poslal blok bez odsazení → new_text se přeodsadí podle souboru
        let f = "class A:\n    def f(self):\n        return 1\n";
        let (s, how) = apply(
            f,
            "def f(self):\n    return 1\n",
            "def f(self):\n    return 2\n",
        )
        .unwrap();
        assert_eq!(s, "class A:\n    def f(self):\n        return 2\n");
        assert_eq!(how, "bez odsazení");
    }

    #[test]
    fn whitespace_unicode_and_crlf() {
        let f = "if  a ==  b:\r\n    print(\"ok\")\r\n";
        let (s, _) = apply(
            f,
            "if a == b:\n    print(\u{201C}ok\u{201D})",
            "if a != b:\n    print(\"no\")",
        )
        .unwrap();
        assert_eq!(s, "if a != b:\r\n    print(\"no\")\r\n");
    }

    #[test]
    fn block_anchor_with_similar_middle() {
        let f = "fn a() {\n    let x = compute(1, 2);\n    let y = x * 2;\n    y\n}\nfn b() {}\n";
        let old = "fn a() {\n    let x = compute(1,2);\n    let y = x*2;\n    y\n}";
        let (s, how) = apply(f, old, "fn a() {\n    3\n}").unwrap();
        assert_eq!(s, "fn a() {\n    3\n}\nfn b() {}\n");
        assert_eq!(how, "kotva první/poslední řádek");
        // úplně jiný prostředek se nepřijme
        assert_eq!(
            find(
                f,
                "fn a() {\n    úplně jiný kód tady\n    a ještě další\n    y\n}"
            ),
            Found::None
        );
    }

    #[test]
    fn closest_window_hint() {
        let f = "a\nb\ndef total(xs):\n    return sum(xs)\nc\n";
        let (from, to, r) = closest(f, "def total(items):\n    return sum(items)").unwrap();
        assert_eq!((from, to), (3, 4));
        assert!(r > 0.7, "{r}");
        assert!(closest(f, "úplně jiný text bez shody").is_none());
    }

    #[test]
    fn ambiguity_is_refused() {
        let f = "  x = 1\nfoo\n    x = 1\n";
        assert!(matches!(
            find(f, "x = 1"),
            Found::Ambiguous { count: 2, .. }
        ));
    }

    #[test]
    fn gutter_and_numbered_content() {
        assert_eq!(
            strip_gutter("  12\tdef f():\n  13\t    return 1").unwrap(),
            "def f():\n    return 1"
        );
        assert_eq!(
            strip_gutter("3→x = 1\n\n4→y = 2").unwrap(),
            "x = 1\n\ny = 2"
        );
        assert!(strip_gutter("def f():\n  12\tx").is_none());
        assert!(looks_numbered(
            "1\timport os\n2\t\n3\tprint(1)\n4\tprint(2)\n"
        ));
        assert!(!looks_numbered("1\t2\n5\t7\n100\t1\n"));
        assert!(!looks_numbered("id\tname\n1\ta\n2\tb\n"));
    }

    #[test]
    fn unescape_double_escaped_content() {
        let flat = "import sys\\n\\ndef main():\\n    print(\\\"a\\\\nb\\\")\\n\\nif __name__ == \\\"__main__\\\":\\n    main()\\n".repeat(3);
        let out = unescape_flat(&flat, "py").unwrap();
        assert!(
            out.starts_with("import sys\n\ndef main():\n    print(\"a\\nb\")\n"),
            "{out}"
        );
        assert!(unescape_flat(&flat, "json").is_none());
        assert!(unescape_flat("a\\nb", "py").is_none());
    }

    #[test]
    fn placeholder_and_structured() {
        assert!(
            placeholder_line(
                "def a():\n    pass\n# ... rest of the code unchanged\n",
                "def a(): pass\n"
            )
            .is_some()
        );
        assert!(placeholder_line("x = 1\n// … zbytek beze změny\n", "").is_some());
        assert!(placeholder_line("x = [1, 2, ...]\n", "").is_none());
        let p = std::path::Path::new;
        assert!(check_structured(p("a.json"), "{\"a\": 1,}").is_err());
        assert!(check_structured(p("tsconfig.json"), "{/* c */ \"a\": 1,}").is_ok());
        assert!(check_structured(p("Cargo.toml"), "[package]\nname = \"x\"\n").is_ok());
        assert!(check_structured(p("Cargo.toml"), "[package\nname = x").is_err());
        assert!(check_structured(p("a.py"), "{{{").is_ok());
    }
}
