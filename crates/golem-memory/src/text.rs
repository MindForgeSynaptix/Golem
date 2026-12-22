//! Textové pomůcky paměti bez modelu: konkrétní hodnoty v textu (čísla, cesty, příkazy, jména)
//! a pokrytí slov dotazu.

use std::collections::BTreeSet;

/// Malá písmena bez české a slovenské diakritiky (stejně jako tokenizér FTS5).
pub fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'ä' => 'a',
            'č' => 'c',
            'ď' => 'd',
            'é' | 'ě' => 'e',
            'í' => 'i',
            'ĺ' | 'ľ' => 'l',
            'ň' => 'n',
            'ó' | 'ô' | 'ö' => 'o',
            'ŕ' | 'ř' => 'r',
            'š' => 's',
            'ť' => 't',
            'ú' | 'ů' | 'ü' => 'u',
            'ý' => 'y',
            'ž' => 'z',
            c => c,
        })
        .collect()
}

/// Oříznuté slovo: bez interpunkce na krajích (tečka uvnitř `8.5` nebo `a.rs` zůstane).
fn trim_word(w: &str) -> &str {
    w.trim_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '/' | '\\' | '%' | '°'))
}

/// Slovo, které nese konkrétní hodnotu: číslo, cesta, příkaz, identifikátor.
fn is_value(w: &str) -> bool {
    w.chars().any(|c| c.is_ascii_digit())
        || w.contains(['_', '/', '\\', '@', '='])
        || w.trim_matches('.').contains('.')
}

/// Vlastní jméno uvnitř věty (`Netlify`, `Podman`): velké písmeno, ale ne první slovo věty.
fn is_name(w: &str, sentence_start: bool) -> bool {
    !sentence_start && w.chars().count() >= 3 && w.chars().next().is_some_and(char::is_uppercase)
}

/// Konkrétní hodnoty v textu, malými písmeny. `names` přidá i vlastní jména.
pub fn value_tokens(text: &str, names: bool) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut start = true;
    for raw in text.split_whitespace() {
        let w = trim_word(raw);
        if !w.is_empty() && (is_value(w) || (names && is_name(w, start))) {
            out.insert(w.to_lowercase());
        }
        start = raw.ends_with(['.', '!', '?', ':']);
    }
    out
}

/// Text bez mezer a velikosti písmen – pro test, jestli hodnota v jiném textu zazněla
/// („16 GB“ i „16GB“, „8 h“ i „8h“).
pub fn squash(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Slovo dotazu pro fulltext: kmen a jestli stačí začátek slova. Čeština skloňuje
/// („port“ → „portu“, „aktualizace“ → „aktualizovat“), proto se u delších slov hledá začátek.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    pub stem: String,
    pub prefix: bool,
}

impl Term {
    pub fn fts(&self) -> String {
        if self.prefix {
            format!("\"{}\"*", self.stem)
        } else {
            format!("\"{}\"", self.stem)
        }
    }
}

const STOP: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "jak", "proč", "pro", "kde", "kdy", "jsem",
    "jsou", "není", "nebo", "ale", "což", "také", "tak", "které", "který", "která", "když", "aby",
    "jako", "mám", "mít", "být", "byl", "bylo", "při", "pod", "nad", "před", "mezi", "jsme", "jsi",
    "jaký", "jaká", "jaké", "jakou", "jakém", "jakým", "kolik", "kam", "čem", "čím", "teď", "něco",
    "můj", "moje", "naše", "náš", "nás", "nám", "mě", "ještě", "už", "taky", "tady", "ten",
    "tohle", "toho", "nějaký", "máme", "chci", "bude", "budu",
];

/// Významová slova dotazu (nejvýš 24).
pub fn terms(text: &str) -> Vec<Term> {
    let mut out: Vec<Term> = vec![];
    for w in text.split(|c: char| !c.is_alphanumeric() && c != '_') {
        let w = w.to_lowercase();
        let n = w.chars().count();
        if n < 3 || STOP.contains(&w.as_str()) || w.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let keep = match n {
            0..=3 => n,
            4..=5 => 4,
            6..=7 => 5,
            _ => 6,
        };
        let t = Term {
            stem: w.chars().take(keep).collect(),
            prefix: n > 3,
        };
        if !out.contains(&t) {
            out.push(t);
        }
        if out.len() >= 24 {
            break;
        }
    }
    out
}

/// Kolik „váhy“ slov dotazu text pokrývá (0–1). Váha slova = jeho vzácnost v paměti (IDF),
/// takže shoda v běžném slově sama o sobě skoro nic neznamená – na rozdíl od pořadí BM25,
/// kde má nejlepší nález vždycky plný počet, i když je o ničem.
pub fn coverage(terms: &[(Term, f64)], text: &str) -> f64 {
    let total: f64 = terms.iter().map(|(_, w)| w).sum();
    if total <= 0.0 {
        return 0.0;
    }
    let folded = fold(text);
    let words: Vec<&str> = folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let hit: f64 = terms
        .iter()
        .filter(|(t, _)| {
            let stem = fold(&t.stem);
            if stem.contains('_') {
                return folded.contains(&stem);
            }
            words.iter().any(|w| {
                if t.prefix {
                    w.starts_with(&stem)
                } else {
                    *w == stem
                }
            })
        })
        .map(|(_, w)| w)
        .sum();
    hit / total
}

/// Podíl významových slov `part`, která jsou i ve `whole` (podle začátku slova).
pub fn contained(part: &str, whole: &str) -> f64 {
    let stems = |s: &str| -> BTreeSet<String> {
        fold(s)
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.chars().count() >= 4 || w.chars().any(|c| c.is_ascii_digit()))
            .map(|w| w.chars().take(5).collect())
            .collect()
    };
    let (p, w) = (stems(part), stems(whole));
    if p.is_empty() {
        return 1.0;
    }
    p.intersection(&w).count() as f64 / p.len() as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_and_names() {
        let v = value_tokens(
            "Služba běží na portu 8020 (python manage.py runserver). Hosting je Netlify, verze 8.5.",
            true,
        );
        let v: Vec<&str> = v.iter().map(String::as_str).collect();
        assert_eq!(v, ["8.5", "8020", "manage.py", "netlify"]);
        assert!(value_tokens("Hosting je Netlify.", false).is_empty());
        assert!(squash("paměť 16 GB").contains(&squash("16GB")));
    }

    #[test]
    fn terms_and_coverage() {
        let t = terms("Na jakém portu běží Grafana?");
        let stems: Vec<&str> = t.iter().map(|t| t.stem.as_str()).collect();
        assert_eq!(stems, ["port", "běží", "grafa"]);
        let w: Vec<(Term, f64)> = t.into_iter().zip([1.0, 1.0, 4.0]).collect();
        assert!((coverage(&w, "Grafana poslouchá na 3000") - 4.0 / 6.0).abs() < 1e-9);
        assert_eq!(coverage(&w, "Něco úplně jiného"), 0.0);
        assert_eq!(coverage(&[], "cokoli"), 0.0);
        assert!(contained("Port je 8020.", "Backend má port 8020") > 0.99);
        assert!(contained("Port je 8020 a databáze MariaDB", "Backend má port 8020") < 0.6);
    }
}
