//! Zakašlání, mručení a mumlání není řeč. Oba modely z něj přesto udělají slovo, Whisper klidně „Ano.“, a tím by se
//! dalo omylem něco povolit. Měření: `eval/reports/F9-hlas-cestina.md`.

/// Do kolika různých slov se přepis ověřuje druhým modelem; delší větu už si z hluku nevymyslí skoro nikdy.
const SHORT: usize = 5;
/// Jistota (průměrný logaritmus pravděpodobnosti), pod kterou se jedno až dvě slova berou jako výmysl.
/// Skutečné „Ano“ mívá −0,01, vymyšlené −0,36 až −0,45.
const SURE_WORD: f32 = -0.25;
const SURE_PHRASE: f32 = -0.35;
/// Od téhle podoby (0–1) se oba přepisy shodují a na jistotě nezáleží.
const ALIKE: f32 = 0.45;

fn letters(t: &str) -> Vec<char> {
    t.to_lowercase().chars().filter(|c| c.is_alphanumeric()).map(bare).collect()
}

fn bare(c: char) -> char {
    match c {
        'á' => 'a',
        'č' => 'c',
        'ď' => 'd',
        'é' | 'ě' => 'e',
        'í' => 'i',
        'ň' => 'n',
        'ó' => 'o',
        'ř' => 'r',
        'š' => 's',
        'ť' => 't',
        'ú' | 'ů' => 'u',
        'ý' => 'y',
        'ž' => 'z',
        c => c,
    }
}

fn distance(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut diag = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let next = (diag + usize::from(x != y)).min(row[j] + 1).min(row[j + 1] + 1);
            diag = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

fn alike(a: &str, b: &str) -> bool {
    let (a, b) = (letters(a), letters(b));
    // „No“ a „Ano“ jsou si podobné, a přitom to o ničem nesvědčí
    if a.len() <= 3 {
        return a == b;
    }
    1.0 - distance(&a, &b) as f32 / a.len().max(b.len()) as f32 >= ALIKE
}

/// „Povoluji“ slyší model často jen zhruba („Poboluje“, „Povolím“), z hluku ale nic podobného nevzniklo.
fn like_allow(t: &str) -> bool {
    let w = letters(t);
    let w = w.strip_prefix(&['n', 'e']).unwrap_or(&w);
    w.starts_with(&['p', 'o']) && distance(w, &letters("povoluji")) <= 3
}

/// Jen citoslovce: „Hmm.“, „Aha.“, „Uh huh.“, „Ha ha ha.“, „A.“
pub fn moan(t: &str, czech: bool) -> bool {
    let mut words = t.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).peekable();
    words.peek().is_some()
        && words.all(|w| {
            let l = letters(w);
            let same = l.iter().all(|c| *c == l[0]) && l[0].is_alphabetic();
            let sound = l.contains(&'h') && l.iter().all(|c| "aehmu".contains(*c));
            let known = ["aho", "oh", "ooh", "um", "uf", "oof", "uch", "grr", "hrr"].iter().any(|k| l.iter().copied().eq(k.chars()));
            same || sound || known || czech && l.iter().copied().eq("yeah".chars())
        })
}

/// Krátký přepis nebo zacyklený („a tak, a tak, a tak“).
pub fn doubtful(t: &str) -> bool {
    t.split_whitespace().map(letters).collect::<std::collections::HashSet<_>>().len() <= SHORT
}

/// Vymyslel si český model slova z hluku? `other` je přepis druhého modelu.
pub fn invented(t: &str, sure: f32, other: &str) -> bool {
    if other.is_empty() {
        return true;
    }
    let limit = if t.split_whitespace().count() <= 2 { SURE_WORD } else { SURE_PHRASE };
    sure < limit && !alike(t, other) && !like_allow(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cough_is_not_yes() {
        // co modely opravdu vrátily na mručení a „ehm“
        assert!(invented("Ano.", -0.36, "Yeah."));
        assert!(invented("Ano.", -0.45, "Um"));
        assert!(invented("Ano.", -0.36, "No."));
        assert!(invented("Ano.", -0.01, ""));
        assert!(invented("Konec.", -0.67, "Um"));
        // skutečná slova
        assert!(!invented("Ano.", -0.01, "I know."));
        assert!(!invented("Ne.", -0.12, "No."));
        assert!(!invented("Potvrzuji.", -0.05, "Отверзує."));
        assert!(!invented("Stop.", -0.51, "Stop."));
        assert!(!invented("Kolem mé otevří Seznam Marka.", -0.44, "Voleme otevřít seznam Marce."));
    }

    #[test]
    fn short_and_looped_text_is_doubtful() {
        assert!(doubtful("Ano.") && doubtful("A tak, a tak, a tak, a tak."));
        assert!(!doubtful("Goleme, otevři mi prohlížeč na Seznamu."));
    }

    #[test]
    fn misheard_consent_still_counts() {
        for w in ["Poboluje.", "Povolím.", "Povoluj.", "Nepovoluj.", "Pomaluji."] {
            assert!(!invented(w, -0.6, "Well of you."), "{w}");
        }
        for w in ["Podívej.", "Počkej.", "Půjčky."] {
            assert!(invented(w, -0.6, "Well of you."), "{w}");
        }
    }

    #[test]
    fn moans_are_dropped_and_words_stay() {
        for t in ["Hmm...", "Aha!", "Uh huh.", "Uh-huh.", "Ha ha ha ha.", "A", "A a", "M M M", "Ehm, ehm.", "Aho, aho.", "Uf!", "Oh,"] {
            assert!(moan(t, false), "{t}");
        }
        for t in ["Ano.", "Ne.", "No.", "Jo.", "Mám.", "Ahoj.", "5", "Haló?", "Hele, ano.", "Hmm, tak jo.", "", "OK."] {
            assert!(!moan(t, true), "{t}");
        }
        assert!(moan("Yeah.", true) && !moan("Yeah.", false));
    }
}
