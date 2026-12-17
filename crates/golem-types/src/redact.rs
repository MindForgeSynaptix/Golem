//! Skrytí tajných údajů (klíče, hesla, tokeny) v textu, který opouští proces nebo se trvale
//! ukládá: zprávy do Telegramu, vzpomínky NCM (docs/06 kap. 4, krok 6), exporty.

use std::sync::OnceLock;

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
                r"(?i)\b(password|passwd|pwd|heslo|secret|token|api[_-]?key|authorization)\b(\s*[:=]\s*|\s+)(bearer\s+)?[^\s,;]+",
                "$1$2[skryto]",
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
    let mut out = text.to_string();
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
    }
}
