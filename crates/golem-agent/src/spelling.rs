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
    /// Uživatel řeší jiný jazyk nebo jiné písmo, cizí slova v odpovědi mají být.
    pub languages: bool,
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
static LANGUAGES: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"(?i)\b(přelož\w*|přeložit|překlad\w*|translat\w+|cizí\w* (jazy\w+|řeč\w*|písm\w*)|azbuk\w*|cyril\w*|hiragan\w*|katakan\w*|kanji|",
        r"rusk\w*|rušti\w*|ruštin\w*|ukrajin\w*|bulhar\w*|srbsk\w*|srbšti\w*|čínsk\w*|čínšti\w*|japon\w*|korej\w*|řeck\w*|řečti\w*|arab\w*|hebrej\w*|",
        r"russian|ukrainian|bulgarian|serbian|chinese|japanese|korean|greek|arabic|hebrew|cyrillic|unicode)\b",
    ))
});
/// Text, který si uživatel žádá psaním knihy apod., pokračuje i ve zprávách „ještě ho zkrať“.
const LOOK_BACK: usize = 3;

/// Přání podle posledních zpráv uživatele (nejnovější poslední).
pub fn wish(prompts: &[String]) -> Wish {
    let last = prompts.last().map(String::as_str).unwrap_or("");
    let review = REVIEW.is_match(last);
    let public = prompts.iter().rev().take(LOOK_BACK).any(|p| PUBLIC.is_match(p) && WRITE.is_match(p));
    let recent = || prompts.iter().rev().take(LOOK_BACK);
    let languages = recent().any(|p| LANGUAGES.is_match(p) || golem_tools::spell::has_other_script(p));
    Wish { public: public || review, review, languages }
}

/// Soubor s textem pro lidi, ne s kódem nebo daty.
fn prose_file(path: &str) -> bool {
    let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
    ["md", "markdown", "txt", "html", "htm", "tex", "rst", "adoc", "srt", "vtt"].contains(&ext.as_str())
}

/// Nástroj, který text někam odešle nebo zveřejní.
fn sends(tool: &str) -> bool {
    named(tool, &["send", "mail", "email", "gmail", "post", "publish", "reply", "draft", "comment", "tweet", "message"])
}

/// Nástroj, který text ukládá do souboru nebo poznámek (`save_guide` z Transcripty).
fn saves(tool: &str) -> bool {
    named(tool, &["save", "write", "create", "add", "append", "update"]) && named(tool, &["guide", "note", "notes", "document", "doc", "page"])
}

fn named(tool: &str, words: &[&str]) -> bool {
    tool.starts_with("mcp__") && tool.to_lowercase().split(|c: char| !c.is_alphabetic()).any(|w| words.contains(&w))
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
    /// Text pro ostatní se kontroluje i na zatoulaná anglická slova.
    pub fn check(&self, sp: &Speller, text: &str) -> Vec<Finding> {
        let found = sp.check_with(text, self.wish.public && !self.wish.languages).into_iter();
        found.filter(|f| !self.kept.contains(&f.bad.to_lowercase()) && !(f.stray && self.wish.languages)).collect()
    }

    /// Co opravit v textu pro nástroj. V návodech a poznámkách bývají odborné názvy, tam jen slova jiným písmem.
    pub fn check_for(&self, sp: &Speller, tool: &str, text: &str) -> Vec<Finding> {
        let mut found = self.check(sp, text);
        if saves(tool) && !sends(tool) {
            found.retain(|f| f.stray && golem_tools::spell::has_other_script(&f.bad));
        }
        found
    }

    /// Co opravit v odpovědi v chatu: v textu pro ostatní všechno, jinak jen slova jiným písmem.
    pub fn check_answer(&self, sp: &Speller, text: &str) -> Vec<Finding> {
        if self.wish.public {
            return self.check(sp, text);
        }
        if self.wish.languages || !golem_tools::spell::has_other_script(text) {
            return vec![];
        }
        self.check(sp, text).into_iter().filter(|f| f.stray).collect()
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
            _ if sends(tool) || saves(tool) || (self.wish.public && tool == "browser_type") => texts(args, "", &mut out),
            _ => {}
        }
        out
    }

    /// Kontrola hotového textu, o kterou uživatel stojí: seznam k výsledku nástroje `read`.
    pub fn review(&self, sp: &Speller, tool: &str, args: &Value, output: &str) -> String {
        // „oprav překlep v kódu“ je taky přání, zdrojový kód ale slovník jen mate
        if tool != "read" || !self.wish.review || !prose_file(args["path"].as_str().unwrap_or("")) {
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

pub const SYSTEM: &str = "Jsi korektor češtiny a angličtiny. Dostaneš očíslovaná podezřelá slova, každé s kouskem věty, ve které stojí, a někdy s návrhy.\n\
    Oprav:\n\
    - slovo s písmeny jiného písma (azbuka, čínština) vždycky, nahraď ho českým slovem, které do věty patří\n\
    - anglické slovo, které se do české věty zatoulalo omylem a má běžný český výraz\n\
    - slepená slova, chybějící háčky a čárky, překlepy, neexistující tvary\n\
    Nech být: jména, značky, odborné a v češtině zavedené výrazy, nářečí a slova, která tak autor napsal schválně.\n\
    Oprava musí sedět do věty; pád, rod a slovní druh neměň. Odpověz řádkem pro každé číslo: číslo → oprava, nebo číslo → nic. Nic nevysvětluj.\n\n\
    Příklad\n\
    1. dnesráno   (…Přijeli dnesráno vlakem…)\n\
    2. очень   (…Byl to очень hezký den…)\n\
    3. Novotňák   (…Novotňák otevírá v osm…)\n\
    4. however   (…Pršelo, however jsme šli ven…)\n\
    5. server   (…Restartujte server a zkuste to znovu…)\n\
    Odpověď\n\
    1 → dnes ráno\n\
    2 → velmi\n\
    3 → nic\n\
    4 → přesto\n\
    5 → nic";

/// Zadání pro model: jen podezřelá slova, ne celý text.
pub fn ask(text: &str, found: &[Finding]) -> String {
    let lines = list(text, found);
    let numbered = lines.trim_start().split("\n- ").enumerate().map(|(i, l)| format!("{}. {}", i + 1, l.trim_start_matches("- ")));
    numbered.collect::<Vec<_>>().join("\n")
}

/// Opravy z odpovědi modelu: jen pro slova ze seznamu a jen za to, co slovník uzná a co je původnímu blízko
/// (zatoulané slovo jiného jazyka se opravě podobat nemusí).
pub fn answers(sp: &Speller, found: Vec<Finding>, reply: &str) -> Vec<(Finding, String)> {
    let clean = |s: &str| s.trim_matches(|c: char| !c.is_alphabetic()).to_string();
    // „3 → oprava“; některé odpovědi opakují i slovo: „3 → slovo → oprava“, „slovo → oprava“
    let pairs: Vec<(Option<usize>, String, String)> = reply
        .lines()
        .map(|l| l.replace("->", "→"))
        .filter_map(|l| {
            let (a, b) = l.split_once('→')?;
            let number = a.trim_matches(|c: char| !c.is_ascii_digit()).parse().ok().filter(|_| !a.contains(char::is_alphabetic));
            let to = b.rsplit('→').next().unwrap_or(b).split(['(', '/']).next().unwrap_or("");
            Some((number, clean(a).to_lowercase(), clean(to)))
        })
        .collect();
    found
        .into_iter()
        .enumerate()
        .filter_map(|(i, f)| {
            let bad = f.bad.to_lowercase();
            let to = pairs.iter().find(|(n, a, _)| *n == Some(i + 1) || *a == bad).map(|(_, _, b)| b.clone())?;
            if to.to_lowercase() == "nic" || golem_tools::spell::has_other_script(&to) {
                return None;
            }
            let words = to.split(' ').count();
            let close = (f.stray && words <= 3)
                || f.suggest.contains(&to.to_lowercase())
                || (similar::TextDiff::from_chars(bad.as_str(), to.to_lowercase().as_str()).ratio() >= 0.7 && words <= f.bad.split(' ').count() + 1);
            (to != f.bad && close && sp.accepts(&to)).then_some((f, to))
        })
        .collect()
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
        assert!(w(&["Jak se rusky řekne dobrý den?"]).languages && w(&["co znamená 机制"]).languages && !w(&["Napiš dopis do Ostravy"]).languages);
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
        let f = |bad: &str| Finding { bad: bad.into(), at: std::iter::once(0..bad.len()).collect(), suggest: vec![], stray: golem_tools::spell::has_other_script(bad) };
        let got = |bad: &str, reply: &str| answers(&sp, vec![f(bad)], reply).pop().map(|(_, to)| to);
        assert_eq!(got("nejak", "- **nejak** → `nějak`.").as_deref(), Some("nějak"));
        assert_eq!(got("nejak", "nejak -> auto"), None);
        assert_eq!(got("nejak", "nejak → nejaký"), None);
        assert_eq!(got("nejak", "nic"), None);
        assert_eq!(got("po传统ní", "po传统ní → po tradiční").as_deref(), Some("po tradiční"));
        // číslované odpovědi; „nic“ a cizí písmo opravou nejsou
        assert_eq!(got("nejak", "1 → nějak").as_deref(), Some("nějak"));
        assert_eq!(got("nejak", "1. → nejak → nějak").as_deref(), Some("nějak"));
        assert_eq!(got("прямо", "1 → auto").as_deref(), Some("auto"));
        for none in ["1 → nic", "1 → nejak → nic", "2 → nějak", "1 → прям", "1 →"] {
            assert_eq!(got("nejak", none), None, "{none}");
        }
        let two = "Ten nejak прямо přijel.";
        assert_eq!(ask(two, &[Finding { at: std::iter::once(4..9).collect(), ..f("nejak") }, Finding { at: std::iter::once(10..20).collect(), ..f("прямо") }]).lines().map(|l| &l[..3]).collect::<Vec<_>>(), ["1. ", "2. "]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_sending_tools_and_prose_files() {
        let dir = std::env::temp_dir().join(format!("golem-cteni-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (f, text) in [("cs_CZ.aff", "SET UTF-8\n"), ("cs_CZ.dic", "1\npes\n"), ("en_US.aff", "SET UTF-8\n"), ("en_US.dic", "1\nreceive\n")] {
            std::fs::write(dir.join(f), text).unwrap();
        }
        let sp = Speller::open(&dir, &[]).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let told = Told { wish: wish(&["Oprav překlep recieve v kódu i dokumentaci".into()]), ..Default::default() };
        let review = |path: &str| told.review(&sp, "read", &serde_json::json!({"path": path}), "recieve");
        assert!(review("docs/protokol.md").contains("receive") && review("net/client.py").is_empty());

        assert!(sends("mcp__gmail__send_message") && sends("mcp__slack__post-comment") && sends("mcp__gmail__create_draft"));
        // návod z Transcripty: jen cizí písmo, překlep nebo anglický název ne
        let args = serde_json::json!({"url": "abc", "markdown": "Pes a прямо."});
        assert_eq!(told.places("mcp__video-prepis__save_guide", &args), ["/markdown"]);
        assert!(told.places("mcp__video-prepis__get_transcript", &serde_json::json!({"url": "a b"})).is_empty());
        let guide = |text: &str| told.check_for(&sp, "mcp__video-prepis__save_guide", text).into_iter().map(|f| f.bad).collect::<Vec<_>>();
        assert_eq!(guide("Pes pes, pes a прямо pes recieve pes."), ["прямо"]);
        assert!(guide("Pes pes, pes a `прямо` pes recieve pes.").is_empty());
        assert!(!sends("mcp__video-prepis__get_transcript") && !sends("shell") && !sends("write"));
        assert!(prose_file("web/index.html") && prose_file("Kapitola 1.md") && !prose_file("src/main.rs") && !prose_file("data.json"));
    }
}
