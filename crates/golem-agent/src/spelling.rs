//! Kdy a jak se kontroluje pravopis (modul Pravopis; samotná kontrola je v `golem_tools::spell`).
//!
//! - Zápis textu na web nebo do dokumentu a odeslání zprávy: před spuštěním nástroje.
//! - Odpověď v chatu: jen když uživatel chce text pro ostatní (e-mail, článek, knihu…).
//! - Přečtený soubor: jen když uživatel chce zkontrolovat pravopis.
//!
//! Když slovník něco najde, model dostane jen podezřelá slova s kouskem věty a napíše dvojice
//! „špatně → správně“; do textu je dosadí Golem. Celý text se nepíše znovu a model neopravuje slovo
//! po slovu přes `edit` (při zkoušce na to spotřeboval i 19 tahů). Běžný chat a kód se nekontrolují.

use std::collections::HashSet;
use std::sync::LazyLock;

use golem_tools::spell::{Finding, Speller};
use regex::Regex;
use serde_json::Value;

/// Co z úkolu uživatele plyne pro pravopis.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Wish {
    /// Text půjde ven: e-mail, web, kniha…
    pub public: bool,
    /// Uživatel chce zkontrolovat pravopis hotového textu.
    pub review: bool,
}

/// Paměť relace.
#[derive(Debug, Clone, Default)]
pub struct Told {
    pub wish: Wish,
    /// Slova, která model nechal být (jména, odborné výrazy); znovu se na ně neptá.
    kept: HashSet<String>,
}

fn re(s: &str) -> Regex {
    Regex::new(s).expect("regex pravopisu")
}

static PUBLIC: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"(?i)\b(e-?mail\w*|mail(u|em|y)?|dopis\w*|člán(ek|k)\w*|příspěv\w*|blog\w*|web(u|y|ov\w+|em)?|stránk\w*|",
        r"knih\w*|knížk\w*|kapitol\w*|román\w*|povídk\w*|pohádk\w*|bás(eň|n)\w*|leták\w*|inzerát\w*|životopis\w*|",
        r"motivační|popis(ek|ku|ky)|reklam\w*|slogan\w*|tiskov\w+ zpráv\w*|pozvánk\w*|recenz\w*|facebook\w*|instagram\w*|",
        r"linkedin\w*|newsletter\w*|žádost\w*|stížnost\w*|reklamac\w*|nabídk\w*|smlouv\w*|proslov\w*|esej\w*|titulk\w*|",
        r"letter|article|post|website|web ?page|book|novel|chapter|story|poem|essay|flyer|resume|cv|cover letter|",
        r"press release|review|caption|ad|announcement|invitation|complaint|speech|readme)\b",
    ))
});
/// Psaní, ne čtení: „napiš e-mail“ ano, „najdi na webu“ ne.
static WRITE: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"(?i)\b((na|se|pře|do|roze|při)?(piš|psat|píš\w*)\w*|sepiš\w*|sepsat|vytvoř\w*|udělej\w*|přelož\w*|přeložit|připrav\w*|navrhni|navrhn\w*|",
        r"vymysl\w*|uprav\w*|oprav\w*|zkrať\w*|vylepši\w*|odpověz na|text\w* (na|pro|do)|pokračuj\w*|",
        r"write|draft|compose|create|make|translate|prepare|rewrite|improve|shorten|edit|proofread|continue)\b",
    ))
});
static REVIEW: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)\b(pravopis\w*|překlep\w*|gramati\w*|hrubk\w*|korektur\w*|spelling|spell-?check\w*|typos?|proofread\w*|grammar)\b")
});
/// Text, který si uživatel žádá psaním knihy apod., pokračuje i ve zprávách „ještě ho zkrať“.
const LOOK_BACK: usize = 3;

/// Přání podle posledních zpráv uživatele (nejnovější poslední).
pub fn wish(prompts: &[String]) -> Wish {
    let last = prompts.last().map(String::as_str).unwrap_or("");
    let review = REVIEW.is_match(last);
    let public = prompts.iter().rev().take(LOOK_BACK).any(|p| PUBLIC.is_match(p) && WRITE.is_match(p));
    Wish { public: public || review, review }
}

/// Soubor s textem pro lidi, ne s kódem nebo daty.
fn prose_file(path: &str) -> bool {
    let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
    ["md", "markdown", "txt", "html", "htm", "tex", "rst", "adoc", "srt", "vtt"].contains(&ext.as_str())
}

/// Nástroj, který text někam odešle nebo zveřejní.
fn sends(tool: &str) -> bool {
    tool.starts_with("mcp__")
        && tool.to_lowercase().split(|c: char| !c.is_alphabetic()).any(|w| {
            ["send", "mail", "email", "gmail", "post", "publish", "reply", "draft", "comment", "tweet", "message"].contains(&w)
        })
}

/// Souvislé texty v argumentech (předmět, tělo zprávy…).
fn texts(v: &Value, at: &str, out: &mut Vec<String>) {
    match v {
        Value::String(s) if s.contains(' ') => out.push(at.to_string()),
        Value::Array(a) => a.iter().enumerate().for_each(|(i, v)| texts(v, &format!("{at}/{i}"), out)),
        Value::Object(o) => o.iter().for_each(|(k, v)| texts(v, &format!("{at}/{}", k.replace('~', "~0").replace('/', "~1")), out)),
        _ => {}
    }
}

fn list(text: &str, found: &[Finding]) -> String {
    found
        .iter()
        .map(|f| {
            let r = &f.at[0];
            let before: String = text[..r.start].chars().rev().take_while(|c| *c != '\n').take(50).collect::<Vec<_>>().into_iter().rev().collect();
            let after: String = text[r.end..].chars().take_while(|c| *c != '\n').take(50).collect();
            let hint = if f.suggest.is_empty() { String::new() } else { format!(" → {}", f.suggest.join(" / ")) };
            format!("\n- {}{hint}   (…{before}{}{after}…)", f.bad, f.bad)
        })
        .collect()
}

impl Told {
    /// Podezřelá slova, o kterých model ještě nerozhodl.
    pub fn check(&self, sp: &Speller, text: &str) -> Vec<Finding> {
        sp.check(text).into_iter().filter(|f| !self.kept.contains(&f.bad.to_lowercase())).collect()
    }

    /// Zapamatuje si slova, která model neopravil.
    pub fn keep<'a>(&mut self, words: impl Iterator<Item = &'a str>) {
        self.kept.extend(words.map(str::to_lowercase));
    }

    /// Kde v argumentech nástroje je text pro lidi (ukazatele JSON); prázdné = nic ke kontrole.
    pub fn places(&self, tool: &str, args: &Value) -> Vec<String> {
        let path = args["path"].as_str().unwrap_or("");
        let mut out = vec![];
        match tool {
            "write" if prose_file(path) => out.push("/content".into()),
            "edit" if prose_file(path) => out.push("/new_text".into()),
            _ if sends(tool) || (self.wish.public && tool == "browser_type") => texts(args, "", &mut out),
            _ => {}
        }
        out
    }

    /// Kontrola hotového textu, o kterou uživatel stojí: seznam k výsledku nástroje `read`.
    pub fn review(&self, sp: &Speller, tool: &str, output: &str) -> String {
        if tool != "read" || !self.wish.review {
            return String::new();
        }
        let found = self.check(sp, output);
        let rest = "Shodu podmětu s přísudkem (y/i), čárky a slova zaměněná za jiné správné slovo slovník nepozná, projdi je sám.";
        if found.is_empty() {
            return format!("\n\n[pravopis] Slovník tu žádný překlep nenašel. {rest}");
        }
        format!(
            "\n\n[pravopis] Slova, která slovník nezná, s návrhem opravy. Jména, odborné a záměrné výrazy nech být. {rest}{}",
            list(output, &found)
        )
    }
}

pub const SYSTEM: &str = "Jsi korektor češtiny a angličtiny. Dostaneš slova, která slovník nezná, každé s kouskem věty a s návrhy oprav. \
    U každého rozhodni podle věty, jestli je to chyba. Chybějící háček nebo čárka je chyba vždy. Vypiš jen chyby, každou na vlastní řádek ve tvaru\nšpatně → správně\n\
    Správné slovo smí být i jiné než návrh, musí ale sedět do věty. Slovní druh, pád a rod neměň. Jména, značky, odborné, cizí a záměrné \
    výrazy vynech. Nic nevysvětluj. Když žádná chyba není, napiš jen: nic";

/// Zadání pro model: jen podezřelá slova, ne celý text.
pub fn ask(text: &str, found: &[Finding]) -> String {
    list(text, found).trim_start().to_string()
}

/// Opravy z odpovědi modelu: jen pro slova ze seznamu a jen za to, co slovník uzná a co je původnímu blízko.
pub fn answers(sp: &Speller, found: Vec<Finding>, reply: &str) -> Vec<(Finding, String)> {
    let clean = |s: &str| s.trim_matches(|c: char| !c.is_alphabetic()).to_string();
    let pairs: Vec<(String, String)> = reply
        .lines()
        .filter_map(|l| l.split_once('→').or_else(|| l.split_once("->")))
        .map(|(a, b)| (clean(a).to_lowercase(), clean(b.split(['(', '/']).next().unwrap_or(""))))
        .collect();
    found
        .into_iter()
        .filter_map(|f| {
            let bad = f.bad.to_lowercase();
            let to = pairs.iter().find(|(a, _)| *a == bad).map(|(_, b)| b.clone())?;
            // „po传统ní“: do slova se zamíchalo cizí písmo, podoba nic neříká
            let close = foreign(&f.bad)
                || f.suggest.contains(&to.to_lowercase())
                || (similar::TextDiff::from_chars(bad.as_str(), to.to_lowercase().as_str()).ratio() >= 0.7
                    && to.split(' ').count() <= f.bad.split(' ').count() + 1);
            (to != f.bad && close && sp.accepts(&to)).then_some((f, to))
        })
        .collect()
}

/// Jsou ve slově písmena mimo latinku?
fn foreign(word: &str) -> bool {
    word.chars().any(|c| c.is_alphabetic() && c > '\u{24F}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wish_from_user_messages() {
        let w = |p: &[&str]| wish(&p.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        for yes in [
            "Napiš e-mail zákazníkovi, že se dodávka zpozdí.",
            "vytvoř mi webovou stránku o kávě",
            "Pokračuj v psaní knihy, další kapitolu",
            "Write a short article about bees",
            "Přelož ten dopis do češtiny",
        ] {
            assert!(w(&[yes]).public, "{yes}");
        }
        for no in ["Najdi na webu cenu grafiky", "oprav chybu v main.rs", "Jak se máš?", "What is the capital of France?", "spusť testy"] {
            assert_eq!(w(&[no]), Wish::default(), "{no}");
        }
        // „ještě ho zkrať“ platí pro e-mail z minulé zprávy, po třech dalších už ne
        assert!(w(&["Napiš e-mail šéfovi", "ještě ho zkrať"]).public);
        assert!(!w(&["Napiš e-mail šéfovi", "díky", "kolik je hodin", "a zítra?"]).public);
        assert!(w(&["Zkontroluj pravopis v dopis.txt"]).review);
        assert!(!w(&["Zkontroluj pravopis v dopis.txt", "díky"]).review);
    }

    /// Oprava musí být ve slovníku a blízko původnímu slovu; slovo s cizím písmem smí být jiné.
    #[test]
    fn only_believable_answers() {
        let dir = std::env::temp_dir().join(format!("golem-odpovedi-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (f, text) in [("cs_CZ.aff", "SET UTF-8\n"), ("cs_CZ.dic", "4\nnějak\npo\ntradiční\nauto\n"), ("en_US.aff", "SET UTF-8\n"), ("en_US.dic", "1\nhello\n")] {
            std::fs::write(dir.join(f), text).unwrap();
        }
        let sp = Speller::open(&dir, &[]).unwrap();
        let f = |bad: &str| Finding { bad: bad.into(), at: std::iter::once(0..bad.len()).collect(), suggest: vec![] };
        let got = |bad: &str, reply: &str| answers(&sp, vec![f(bad)], reply).pop().map(|(_, to)| to);
        assert_eq!(got("nejak", "- **nejak** → `nějak`.").as_deref(), Some("nějak"));
        assert_eq!(got("nejak", "nejak -> auto"), None);
        assert_eq!(got("nejak", "nejak → nejaký"), None);
        assert_eq!(got("nejak", "nic"), None);
        assert_eq!(got("po传统ní", "po传统ní → po tradiční").as_deref(), Some("po tradiční"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_sending_tools_and_prose_files() {
        assert!(sends("mcp__gmail__send_message") && sends("mcp__slack__post-comment") && sends("mcp__gmail__create_draft"));
        assert!(!sends("mcp__video-prepis__get_transcript") && !sends("shell") && !sends("write"));
        assert!(prose_file("web/index.html") && prose_file("Kapitola 1.md") && !prose_file("src/main.rs") && !prose_file("data.json"));
    }
}
