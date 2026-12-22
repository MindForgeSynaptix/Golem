//! Skrytí tajných údajů (klíče, hesla, tokeny) v textu, který opouští proces nebo se trvale
//! ukládá: zprávy do Telegramu, vzpomínky NCM (docs/06 kap. 4, krok 6), exporty.

use std::sync::OnceLock;

/// Běžná slova po „token“ nebo „heslo“ bez dvojtečky či rovnítka: „token čte ze souboru .env“ není
/// tajný údaj. Seznam je schválně krátký a pevný; všechno ostatní se skryje.
const PLAIN: &[&str] = &[
    "z",
    "ze",
    "do",
    "v",
    "ve",
    "na",
    "od",
    "pro",
    "k",
    "ke",
    "s",
    "se",
    "si",
    "a",
    "i",
    "ani",
    "nebo",
    "je",
    "jsou",
    "byl",
    "byla",
    "bylo",
    "není",
    "má",
    "musí",
    "nesmí",
    "čte",
    "načítá",
    "bere",
    "ukládá",
    "uložený",
    "uložen",
    "from",
    "in",
    "is",
    "to",
    "for",
    "and",
    "or",
    "of",
    "the",
];

/// Nahradí soukromé klíče, `heslo = …`/`token: …` a známé formáty tokenů značkou `[skryto]`.
pub fn redact(text: &str) -> String {
    static RES: OnceLock<Vec<(regex::Regex, &'static str)>> = OnceLock::new();
    let res = RES.get_or_init(|| {
        [
            (
                r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(-----END [A-Z ]*PRIVATE KEY-----|$)",
                "[soukromý klíč skryt]",
            ),
            (
                r"\b(sk-[A-Za-z0-9_\-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|xox[baprs]-[A-Za-z0-9\-]{10,}|AKIA[0-9A-Z]{16}|\d{8,10}:[A-Za-z0-9_\-]{35})\b",
                "[skryto]",
            ),
        ]
        .into_iter()
        .filter_map(|(p, r)| regex::Regex::new(p).ok().map(|re| (re, r)))
        .collect()
    });
    static NAMED: OnceLock<Option<regex::Regex>> = OnceLock::new();
    let named = NAMED.get_or_init(|| {
        // „heslo je X“ i „heslo X“; skrývá se až hodnota
        regex::Regex::new(
            r"(?i)\b(password|passwd|pwd|heslo|secret|token|api[_-]?key|authorization)\b(\s*[:=]\s*|\s+(?:(?:je|zní|is)\s+)?)(bearer\s+)?([^\s,;]+)",
        )
        .ok()
    });
    let mut out = match named {
        Some(re) => re
            .replace_all(text, |c: &regex::Captures| {
                let plain = !c[2].contains([':', '='])
                    && c.get(3).is_none()
                    && PLAIN.contains(&c[4].to_lowercase().as_str());
                if plain {
                    c[0].to_string()
                } else {
                    format!("{}{}[skryto]", &c[1], &c[2])
                }
            })
            .into_owned(),
        None => text.to_string(),
    };
    for (re, rep) in res {
        out = re.replace_all(&out, *rep).into_owned();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::redact;

    #[test]
    fn hides_secrets_keeps_text() {
        let r = redact("export API_KEY=abc123 a heslo = tajne; konec");
        assert!(
            !r.contains("abc123") && !r.contains("tajne") && r.contains("konec"),
            "{r}"
        );
        assert_eq!(redact("cargo test --workspace"), "cargo test --workspace");
        // hodnota po „je“ se skryje, běžná věta o tokenu zůstane
        assert_eq!(redact("Heslo je tajne123."), "Heslo je [skryto]");
        assert_eq!(redact("heslo tajne123, konec"), "heslo [skryto], konec");
        assert_eq!(redact("token: ze"), "token: [skryto]");
        assert_eq!(
            redact("Authorization: Bearer abc.def"),
            "Authorization: [skryto]"
        );
        for same in [
            "Služba čte token ze souboru /etc/home-bot.env.",
            "Token načítá z proměnné prostředí BOT_TOKEN.",
            "Token je v souboru .env.",
        ] {
            assert_eq!(redact(same), same);
        }
    }
}
