//! Kontrola pravopisu češtiny a angličtiny podle slovníků Hunspell (modul Pravopis v obchodě).
//!
//! Běží přímo v Golemovi bez modelu: slovníky se načtou jednou (asi 0,2 s), kontrola stránky textu
//! pak trvá milisekundy. Pozná slova, která neexistují, a pár jistých chyb ve spojeních („by jsme“,
//! „v vodě“). Shodu y/i, čárky a správné slovo na špatném místě slovník poznat nemůže.
//!
//! Hlásí se jen to, co nejspíš je chyba: kód, adresy, názvy uprostřed věty a odborná slova
//! z angličtiny se přeskočí. O opravě rozhoduje model, seznam je pro něj nápověda.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use regex::Regex;
use spellbook::Dictionary;

/// Nejvýš tolik různých chyb z jednoho textu.
const MAX_FINDINGS: usize = 40;
const MAX_SUGGESTIONS: usize = 4;
const LETTERS: &str = "aábcčdďeéěfghiíjklmnňoópqrřsštťuúůvwxyýzž";

/// Soubory se slovníky ve složce modulu.
pub const FILES: [&str; 4] = ["cs_CZ.aff", "cs_CZ.dic", "en_US.aff", "en_US.dic"];

#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    pub bad: String,
    /// Kde všude v textu je (bajty).
    pub at: Vec<Range<usize>>,
    pub suggest: Vec<String>,
    /// Zatoulané slovo jiného jazyka: oprava se mu podobat nemusí.
    pub stray: bool,
}

pub struct Speller {
    cs: Dictionary,
    en: Dictionary,
    /// Slova, která za správná označil uživatel (`[spelling] words`), malými písmeny.
    own: HashSet<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Lang {
    Czech,
    English,
    /// Krátký úsek, uzná se obojí.
    Any,
}

fn re(s: &str) -> Regex {
    Regex::new(s).expect("regex pravopisu")
}

/// Co není text: kód, adresy, značky HTML a LaTeXu, názvy souborů.
static SKIP: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"(?is)```.*?(?:```|\z)|~~~.*?(?:~~~|\z)|`[^`\n]+`",
        r"|<!--.*?-->|<script\b.*?</script>|<style\b.*?</style>|<pre\b.*?</pre>|<code\b.*?</code>|<svg\b.*?</svg>",
        r"|</?[a-z][^<>]*>|<!doctype[^>]*>|&#?\w+;",
        r"|\b(?:https?|ftp|file)://\S+|\bwww\.\S+|[\w.+-]+@[\w-]+\.[\w.-]+",
        r"|[\w.~%$-]*[\\/][\w\\/.~%$-]+|\\[a-z]+|\$[^$\n]+\$",
        r"|\b\w+(?:\.\w+)+\b|[@#]\w+|\{\{.*?\}\}|\$\{.*?\}",
    ))
});
static WORD: LazyLock<Regex> = LazyLock::new(|| re(r"[\p{L}\p{M}]+(?:['’]\p{L}+)*"));
static PARAGRAPH: LazyLock<Regex> = LazyLock::new(|| re(r"\n[ \t\r]*\n"));

/// Spojení, která jsou v češtině chybně vždy: (vzor, oprava).
static PHRASES: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (r"(?i)\b(b|kdyb|ab)y jsem\b", "${1}ych"),
        (r"(?i)\b(b|kdyb|ab)y jsi\b", "${1}ys"),
        (r"(?i)\b(b|kdyb|ab)y js(?:me)\b", "${1}ychom"),
        (r"(?i)\b(b|kdyb|ab)y jste\b", "${1}yste"),
        (r"(?i)\b(b|kdyb|ab)ysme\b", "${1}ychom"),
        (r"\bmi jsme\b", "my jsme"),
        (r"\bMi jsme\b", "My jsme"),
        (r"(?i)\bz (mnou|tebou|námi|vámi|nimi)\b", "s ${1}"),
        (r"(?i)\bs toho (důvodu|vyplývá|plyne)\b", "z toho ${1}"),
        (r"\b([Ss]) ([szš]\p{Ll}+)", "${1}e ${2}"),
        (r"\b([Zz]) ([zs]\p{Ll}+)", "${1}e ${2}"),
        (r"\b([Vv]) ([vf]\p{Ll}+)", "${1}e ${2}"),
        (r"\b([Kk]) (k\p{Ll}+)", "${1}e ${2}"),
    ]
    .map(|(a, b)| (re(a), b))
    .into()
});
/// Slova, která se v češtině i angličtině smějí opakovat.
const DOUBLES: &[&str] = &[
    "had", "that", "ha", "ho", "ne", "no", "jo", "tak", "bla", "velmi", "moc", "dlouho", "pomalu", "nikdy", "very", "so", "to", "je", "se", "co", "ťuk",
];
/// Předpony, se kterými se slova skládají volně a ve slovníku proto nebývají.
const PREFIXES: &[&str] = &[
    "mikro", "makro", "foto", "video", "audio", "auto", "elektro", "bio", "eko", "multi", "super", "hyper", "ultra", "spolu", "znovu", "proti", "tele",
    "psycho", "socio", "geo", "meta", "mezi", "anti", "pseudo", "kyber", "nano", "mega", "mini", "neuro", "hydro", "termo", "radio", "moto", "velko",
    "malo", "jedno", "dvou", "tří", "čtyř", "více", "polo", "samo", "sebe", "celo", "vnitro", "nízko", "vysoko", "pod", "před", "nad", "de",
];
/// Koncovky, kterými čeština ohýbá anglická slova („commitu“, „parsuje“).
const ENDINGS: &[&str] = &[
    "ování", "ovaný", "ovaná", "ované", "ujeme", "ovou", "ovat", "oval", "ový", "ová", "ové", "ami", "ech", "uje", "ují", "em", "ům", "ně", "a", "u", "y", "e",
    "i", "í", "ů",
];

/// Písmeno bez háčků a čárek.
fn plain(c: char) -> char {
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

/// Písmeno jiného písma než latinky. Řecké samotné bývá značka (π, μ), proto se nepočítá.
fn other_letter(c: char) -> bool {
    c.is_alphabetic() && c > '\u{24F}' && !('\u{1E00}'..='\u{1EFF}').contains(&c) && !('\u{370}'..='\u{3FF}').contains(&c)
}

/// Je v textu slovo jiným písmem?
pub fn has_other_script(text: &str) -> bool {
    text.chars().any(other_letter)
}

/// Je celý text česky? Pozná se to podle háčků a čárek: v návodech plných anglických názvů je české slovo
/// s nimi aspoň každé desáté, písmena ě, ř a ů v jiných jazycích nebývají.
fn mostly_czech(text: &str) -> bool {
    let (mut all, mut accented) = (0, 0);
    for m in WORD.find_iter(text) {
        all += 1;
        accented += usize::from(m.as_str().to_lowercase().chars().any(|c| plain(c) != c));
    }
    accented * 10 >= all && text.contains(['ě', 'ř', 'ů'])
}

/// Azbuka, která vypadá jako latinka („vstalа“ s ruským а), přepsaná do latinky.
fn lookalikes(w: &str) -> Option<String> {
    const FROM: &str = "аеорсухіАЕОРСХВКМНТ";
    const TO: &str = "aeopcyxiAEOPCXBKMHT";
    let out: String = w.chars().map(|c| FROM.chars().position(|f| f == c).and_then(|i| TO.chars().nth(i)).unwrap_or(c)).collect();
    (!has_other_script(&out)).then_some(out)
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Slova v pořadí, v jakém je najde `check`, nahradí opravami.
pub fn apply(text: &str, fixes: &[(Finding, String)]) -> String {
    let mut all: Vec<(&Range<usize>, &str)> = fixes.iter().flat_map(|(f, to)| f.at.iter().map(move |r| (r, to.as_str()))).collect();
    all.sort_by_key(|(r, _)| r.start);
    let (mut out, mut end) = (String::with_capacity(text.len()), 0);
    for (r, to) in all {
        if r.start < end {
            continue;
        }
        out.push_str(&text[end..r.start]);
        // „způsobené不便y“: nahrazuje se jen konec slepence, mezera mezi slovy chyběla
        if text[..r.start].chars().next_back().is_some_and(char::is_alphabetic) {
            out.push(' ');
        }
        // „V future“ → „v budoucnu“: předložka už ve větě je
        let before = text[..r.start].trim_end().rsplit(|c: char| !c.is_alphabetic()).next().unwrap_or("").to_lowercase();
        let to = to.split_once(' ').filter(|(first, _)| !before.is_empty() && first.to_lowercase() == before).map_or(to, |(_, rest)| rest);
        let upper = text[r.clone()].chars().next().is_some_and(char::is_uppercase);
        out.push_str(&if upper { capitalize(to) } else { to.to_string() });
        end = r.end;
    }
    out.push_str(&text[end..]);
    out
}

impl Speller {
    pub fn open(dir: &Path, own: &[String]) -> Result<Self, String> {
        let dict = |name: &str| {
            let read = |ext: &str| {
                let f = dir.join(format!("{name}.{ext}"));
                std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))
            };
            Dictionary::new(&read("aff")?, &read("dic")?).map_err(|e| format!("slovník {name}: {e}"))
        };
        let (cs, en) = std::thread::scope(|s| {
            let en = s.spawn(|| dict("en_US"));
            (dict("cs_CZ"), en.join().unwrap_or_else(|_| Err("slovník en_US nejde načíst".into())))
        });
        Ok(Self { cs: cs?, en: en?, own: own.iter().map(|w| w.trim().to_lowercase()).collect() })
    }

    fn english(&self, w: &str) -> bool {
        // slovník je americký; britské psaní je správně taky
        self.en.check(w)
            || [("our", "or"), ("is", "iz"), ("ys", "yz"), ("tre", "ter"), ("ll", "l"), ("ence", "ense"), ("ogue", "og")]
                .iter()
                .any(|(gb, us)| w.match_indices(gb).any(|(i, _)| self.en.check(&format!("{}{us}{}", &w[..i], &w[i + gb.len()..]))))
    }

    /// Je slovo správně? `lang` rozhoduje, který slovník platí.
    fn valid(&self, w: &str, lang: Lang) -> bool {
        if self.own.contains(&w.to_lowercase()) {
            return true;
        }
        match lang {
            Lang::English => self.english(w) || (w.chars().any(|c| plain(c) != c) && self.cs.check(w)),
            _ => {
                self.cs.check(w)
                    || self.english(w)
                    || PREFIXES.iter().any(|p| {
                        w.to_lowercase().strip_prefix(p).is_some_and(|r| r.chars().count() >= 4 && self.cs.check(r))
                    })
            }
        }
    }

    /// Víceslovnou opravu tvoří jen správná slova.
    pub fn accepts(&self, text: &str) -> bool {
        WORD.is_match(text) && WORD.find_iter(text).all(|m| m.as_str().chars().count() == 1 || self.valid(m.as_str(), Lang::Any))
    }

    /// Stejné slovo s jinými háčky a čárkami (nejvýš tři místa), nejdřív s nejmenší změnou.
    fn accents(&self, w: &[char]) -> Vec<String> {
        const GROUPS: [&str; 13] = ["aá", "cč", "dď", "eéě", "ií", "nň", "oó", "rř", "sš", "tť", "uúů", "yý", "zž"];
        let options: Vec<Vec<char>> = w
            .iter()
            .map(|c| GROUPS.iter().find(|g| g.contains(*c)).map(|g| g.chars().filter(|x| x != c).collect()).unwrap_or_default())
            .collect();
        let mut out = vec![];
        let mut level = vec![(w.to_vec(), 0usize)];
        for _ in 0..3 {
            let mut next = vec![];
            for (word, from) in &level {
                for i in *from..word.len() {
                    for o in &options[i] {
                        let mut n = word.clone();
                        n[i] = *o;
                        if self.cs.check(&n.iter().collect::<String>()) {
                            out.push(n.iter().collect());
                        }
                        next.push((n, i + 1));
                    }
                }
            }
            if !out.is_empty() || next.len() > 1500 {
                break;
            }
            level = next;
        }
        out
    }

    /// Slova vzdálená jednu úpravu: prohozená, chybějící, přebytečná nebo jiná písmena.
    fn near(&self, w: &[char], lang: Lang) -> Vec<String> {
        const ALIKE: [&str; 8] = ["iyíý", "sz", "dt", "bp", "vf", "gk", "eě", "aeo"];
        let ok = |c: &[char]| {
            let s: String = c.iter().collect();
            (match lang {
                Lang::English => self.en.check(&s),
                Lang::Czech => self.cs.check(&s),
                Lang::Any => self.cs.check(&s) || self.en.check(&s),
            })
            .then_some(s)
        };
        let mut found: Vec<(u8, String)> = vec![];
        let mut add = |rank: u8, c: Vec<char>| {
            if let Some(s) = ok(&c)
                && !found.iter().any(|(_, f)| *f == s)
            {
                found.push((rank, s));
            }
        };
        for i in 0..w.len() {
            if i + 1 < w.len() && w[i] != w[i + 1] {
                let mut c = w.to_vec();
                c.swap(i, i + 1);
                add(0, c);
            }
            let mut c = w.to_vec();
            c.remove(i);
            add(if i > 0 && w[i - 1] == w[i] { 0 } else { 2 }, c);
            for l in LETTERS.chars().filter(|l| *l != w[i]) {
                let mut c = w.to_vec();
                c[i] = l;
                add(if ALIKE.iter().any(|g| g.contains(l) && g.contains(w[i])) { 0 } else { 3 }, c);
            }
        }
        for i in 0..=w.len() {
            for l in LETTERS.chars() {
                let mut c = w.to_vec();
                c.insert(i, l);
                let double = (i > 0 && w[i - 1] == l) || w.get(i) == Some(&l);
                add(if double { 0 } else { 1 }, c);
            }
        }
        found.sort_by_key(|(r, _)| *r);
        found.into_iter().map(|(_, s)| s).collect()
    }

    /// Anglické slovo s českou koncovkou.
    fn loanword(&self, w: &str) -> bool {
        ENDINGS.iter().any(|e| {
            w.strip_suffix(e).is_some_and(|stem| stem.chars().count() >= 3 && (self.en.check(stem) || self.en.check(&format!("{stem}e"))))
        })
    }

    /// Návrhy oprav; `None` = nejspíš je to v pořádku (odborné slovo, zkratka).
    fn judge(&self, word: &str, lang: Lang) -> Option<Vec<String>> {
        let lower: Vec<char> = word.to_lowercase().replace('’', "'").chars().collect();
        let s: String = lower.iter().collect();
        if lang != Lang::English {
            let mut accents = self.accents(&lower);
            if !accents.is_empty() {
                accents.truncate(MAX_SUGGESTIONS);
                return Some(accents);
            }
        }
        if lower.len() <= 3 || (lang != Lang::English && self.loanword(&s)) {
            return None;
        }
        let mut near = self.near(&lower, lang);
        near.truncate(MAX_SUGGESTIONS);
        let czech = lower.iter().any(|c| plain(*c) != *c);
        // bez návrhu jen slovo s českými písmeny; ostatní bývají názvy a odborné výrazy
        (!near.is_empty() || (czech && lang != Lang::English && lower.len() >= 5)).then_some(near)
    }

    /// Nejspíš chybná slova a spojení v textu, v pořadí výskytu.
    pub fn check(&self, text: &str) -> Vec<Finding> {
        self.check_with(text, false)
    }

    /// Jako [`Self::check`]; `english` (text pro ostatní) hlásí i osamocená anglická slova v české větě
    /// („žádost, request na posun“) a slova, která neznají ani slovníky, ani se ničemu nepodobají.
    pub fn check_with(&self, text: &str, english: bool) -> Vec<Finding> {
        // přeskočená místa nahradí stejně dlouhá výplň, ať pozice sedí
        let mut masked = String::with_capacity(text.len());
        let mut end = 0;
        for m in SKIP.find_iter(text) {
            masked.push_str(&text[end..m.start()]);
            masked.extend(m.as_str().bytes().map(|b| if b == b'\n' { '\n' } else { '\u{1}' }));
            end = m.end();
        }
        masked.push_str(&text[end..]);

        let czech = mostly_czech(&masked);
        // cizí písmo zvlášť, ať ho strop na ostatní nálezy nevytlačí
        let (mut found, mut strays): (Vec<Finding>, Vec<Finding>) = (vec![], vec![]);
        let mut index: HashMap<String, Option<usize>> = HashMap::new();
        let mut start = 0;
        let cuts: Vec<usize> = PARAGRAPH.find_iter(&masked).map(|m| m.end()).chain([masked.len()]).collect();
        for cut in cuts {
            if found.len() < MAX_FINDINGS || has_other_script(&masked[start..cut]) {
                self.paragraph(&masked, start..cut, (english, czech), &mut found, &mut strays, &mut index);
            }
            start = cut;
        }
        strays.truncate(MAX_FINDINGS);
        found.sort_by_key(|f| f.at[0].start);
        found.truncate(MAX_FINDINGS - strays.len());
        found.extend(strays);
        found.sort_by_key(|f| f.at[0].start);
        found
    }

    /// Slovo s jiným písmem: co z něj nahradit a případný návrh.
    fn other_script(&self, text: &str, r: &Range<usize>) -> Finding {
        let w = &text[r.clone()];
        let cut = w.find(other_letter).unwrap_or(0);
        let known = |s: &str| self.cs.check(s) || self.en.check(s);
        if let Some(latin) = lookalikes(w).filter(|l| known(l)) {
            return Finding { bad: w.into(), at: vec![r.clone()], suggest: vec![latin], stray: true };
        }
        // celé slovo před cizím písmem zůstane; „po“ z „po传统ní“ a název v „taiko鼓“ taky. Azbuka uprostřed bývá
        // jedno slovo dvěma abecedami („funkции“), tam zůstane jen české slovo před dalším celým slovem.
        let (head, tail) = (w[..cut].chars().count(), &w[cut..]);
        let keep = if tail.starts_with(|c| c >= '\u{2E80}') {
            head >= 2 && known(&w[..cut]) || head >= 4 && tail.chars().all(other_letter)
        } else {
            head >= 2 && tail.chars().count() >= 5 && self.cs.check(&w[..cut])
        };
        let from = if keep { r.start + cut } else { r.start };
        Finding { bad: text[from..r.end].into(), at: std::iter::once(from..r.end).collect(), suggest: vec![], stray: true }
    }

    /// `czech`: celý text je česky, i když je v tomhle odstavci víc anglických názvů než českých slov.
    fn paragraph(
        &self,
        text: &str,
        part: Range<usize>,
        (english, czech): (bool, bool),
        found: &mut Vec<Finding>,
        strays: &mut Vec<Finding>,
        index: &mut HashMap<String, Option<usize>>,
    ) {
        let words: Vec<Range<usize>> = WORD
            .find_iter(&text[part.clone()])
            .map(|m| part.start + m.start()..part.start + m.end())
            .filter(|r| {
                let glued = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
                !glued(text[..r.start].chars().next_back()) && !glued(text[r.end..].chars().next())
            })
            .collect();
        let (mut cs, mut en, mut known) = (0i32, 0i32, 0);
        for r in &words {
            let w = &text[r.clone()];
            let (c, e) = (self.cs.check(w), self.en.check(w));
            cs += i32::from(c);
            en += i32::from(e);
            known += usize::from(c || e);
        }
        // jiný jazyk než čeština a angličtina
        let foreign = words.len() >= 8 && known * 100 < words.len() * 60;
        let lang = match words.len() {
            0..4 => Lang::Any,
            _ if (en - cs) * 5 > words.len() as i32 => Lang::English,
            _ => Lang::Czech,
        };

        let other: Vec<bool> = words.iter().map(|r| has_other_script(&text[r.clone()])).collect();
        // víc takových slov za sebou je citát, výčet jazyků nebo název, ne zatoulané slovo
        let alone = |v: &[bool], i: usize| v[i] && !(i > 0 && v[i - 1]) && !v.get(i + 1).copied().unwrap_or(false);
        if czech || (!foreign && lang != Lang::English) {
            for (_, r) in words.iter().enumerate().filter(|(i, _)| alone(&other, *i)) {
                let f = self.other_script(text, r);
                if f.bad.chars().count() > 12 || self.own.contains(&text[r.clone()].to_lowercase()) {
                    continue;
                }
                match strays.iter_mut().find(|x| x.bad == f.bad) {
                    Some(x) => x.at.extend(f.at),
                    None => strays.push(f),
                }
            }
        }
        if foreign || found.len() >= MAX_FINDINGS {
            return;
        }
        let loose: Vec<bool> = words
            .iter()
            .map(|r| {
                let w = &text[r.clone()];
                english && lang == Lang::Czech && w.chars().count() >= 4 && w.chars().all(|c| c.is_ascii_lowercase()) && !self.cs.check(w) && self.en.check(w)
            })
            .collect();

        for (i, r) in words.iter().enumerate() {
            let w = &text[r.clone()];
            if other[i] {
                continue;
            }
            if loose[i] {
                let fits = alone(&loose, i) && !self.own.contains(w);
                match found.iter_mut().find(|x| x.bad == w) {
                    Some(x) if fits => x.at.push(r.clone()),
                    None if fits => found.push(Finding { bad: w.into(), at: vec![r.clone()], suggest: vec![], stray: true }),
                    _ => {}
                }
                continue;
            }
            let mut chars = w.chars();
            let first = chars.next().is_some_and(char::is_uppercase);
            // zkratky, názvy v kódu, první část složeniny („česko-anglický“)
            if w.chars().count() < 2 || chars.any(char::is_uppercase) || text[r.end..].starts_with('-') {
                continue;
            }
            if first && !sentence_start(&text[..r.start]) {
                continue; // jméno
            }
            let key = w.to_lowercase();
            if let Some(known) = index.get(&key) {
                if let Some(i) = known
                    && let Some(f) = found.get_mut(*i)
                {
                    f.at.push(r.clone());
                }
                continue;
            }
            // „např.“ je ve slovníku i s tečkou
            let short = text[r.end..].starts_with('.') && self.cs.check(&format!("{w}."));
            let bad = if short || self.valid(&w.replace('’', "'"), lang) { None } else { self.judge(w, lang).filter(|s| !first || !s.is_empty()) };
            // v textu pro ostatní i slovo, které ničemu neodpovídá („oboheb se omluvit“); jména a ohnutá anglická slova ne
            let odd = bad.is_none() && english && !short && !first && lang == Lang::Czech && w.chars().count() >= 5 && !self.valid(w, lang) && !self.loanword(&key);
            let bad = if odd { Some(vec![]) } else { bad };
            let slot = bad.map(|suggest| {
                found.push(Finding { bad: w.to_string(), at: vec![r.clone()], suggest, stray: odd });
                found.len() - 1
            });
            index.insert(key, slot);
            if found.len() >= MAX_FINDINGS {
                return;
            }
        }
        let mut add_phrase = |r: Range<usize>, suggest: String| {
            let bad = text[r.clone()].to_string();
            match found.iter_mut().find(|f| f.bad == bad) {
                Some(f) if f.at.contains(&r) => f.suggest = vec![suggest],
                Some(f) => f.at.push(r),
                None => found.push(Finding { bad, at: vec![r], suggest: vec![suggest], stray: false }),
            }
        };
        for p in words.windows(2) {
            let (a, b) = (&text[p[0].clone()], &text[p[1].clone()]);
            let gap = &text[p[0].end..p[1].start];
            if a == b && gap == " " && a.chars().count() > 1 && a.chars().all(char::is_lowercase) && !DOUBLES.contains(&a) {
                add_phrase(p[0].start..p[1].end, a.to_string());
            }
        }
        if lang == Lang::Czech {
            for (re, to) in PHRASES.iter() {
                for c in re.captures_iter(&text[part.clone()]) {
                    let Some(m) = c.get(0) else { continue };
                    // „vezmi si s sebou“ je správně, „se sebou“ znamená něco jiného
                    if m.as_str().eq_ignore_ascii_case("s sebou") {
                        continue;
                    }
                    // „s single“: cizí slovo se řídí výslovností, ne prvním písmenem
                    if m.as_str().split(' ').skip(1).any(|w| !self.cs.check(w)) {
                        continue;
                    }
                    let mut s = String::new();
                    c.expand(to, &mut s);
                    add_phrase(part.start + m.start()..part.start + m.end(), s);
                }
            }
        }
    }
}

/// Začíná tu věta nebo řádek? Jinak je velké písmeno nejspíš jméno.
fn sentence_start(before: &str) -> bool {
    let t = before.trim_end_matches([' ', '\t', '"', '„', '“', '(', '*', '_', '>', '#', '-', '•', '\'']);
    t.is_empty() || t.ends_with(['.', '!', '?', '\n', '\r'])
}

type Cached = Option<(PathBuf, Vec<String>, Arc<Speller>)>;

/// Slovníky ze složky modulu, v paměti jen jednou pro celý program.
pub fn shared(dir: &Path, own: &[String]) -> Result<Arc<Speller>, String> {
    static CACHE: Mutex<Cached> = Mutex::new(None);
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((d, o, s)) = c.as_ref()
        && d == dir
        && o == own
    {
        return Ok(s.clone());
    }
    let s = Arc::new(Speller::open(dir, own)?);
    *c = Some((dir.to_path_buf(), own.to_vec(), s.clone()));
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Malé slovníky, skutečné se s Golemem nedodávají (mají vlastní licenci).
    fn speller() -> Speller {
        let dir = std::env::temp_dir().join(format!("golem-spell-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dic = |words: &str| {
            let w: Vec<&str> = words.split_whitespace().collect();
            format!("{}\n{}\n", w.len(), w.join("\n"))
        };
        let cs = "dobrý den rádi bychom byste výjimku výjimka z pravidla nějak něco jsme přišli my mi vodě ve v domu se s stěhováky zpráva dorazila \
                  je to na tebou text sem napiš prosím nabídka standardní např. serializace a pes les dům velký byl včera ten byt by jste že ke kolu k složka sebou";
        let en = "the dog a we should have received your letter yesterday color is nice commit hello world and it was here token organize";
        std::fs::write(dir.join("cs_CZ.aff"), "SET UTF-8\n").unwrap();
        std::fs::write(dir.join("en_US.aff"), "SET UTF-8\n").unwrap();
        std::fs::write(dir.join("cs_CZ.dic"), dic(cs)).unwrap();
        std::fs::write(dir.join("en_US.dic"), dic(en)).unwrap();
        let s = Speller::open(&dir, &["Kvapilka".into()]).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        s
    }

    fn found(s: &Speller, text: &str) -> Vec<(String, String)> {
        s.check(text).into_iter().map(|f| (f.bad, f.suggest.first().cloned().unwrap_or_default())).collect()
    }

    #[test]
    fn czech_and_english_mistakes() {
        let s = speller();
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(found(&s, "Dobrý den, nejak jsme přišli."), [pair("nejak", "nějak")]);
        assert_eq!(found(&s, "Dobrý den, rádi bychom vyjímku z pravidla."), [pair("vyjímku", "výjimku")]);
        assert_eq!(found(&s, "Ten den by jsme rádi přišli k domu."), [pair("by jsme", "bychom")]);
        assert_eq!(found(&s, "Pes byl v vodě a mi jsme přišli."), [pair("v vodě", "ve vodě"), pair("mi jsme", "my jsme")]);
        assert_eq!(found(&s, "Ten ten pes byl velký, byl byl to pes."), [pair("byl byl", "byl")]);
        assert_eq!(found(&s, "We should have recieved the letter yesterday."), [pair("recieved", "received")]);
        // britské psaní je taky správně, česká slova v anglické větě ne
        assert_eq!(found(&s, "The colour is nice and we organise it."), []);
    }

    /// Kód, adresy, jména, zkratky, ohnutá anglická slova a cizí jazyk nejsou chyby.
    #[test]
    fn what_is_not_a_mistake() {
        let s = speller();
        for ok in [
            "Napiš prosím text `nejak = 1` na https://nejak.cz/vyjimku a nejak@vyjimka.cz.",
            "```\nnejak vyjimka\n```\nDobrý den",
            "<p class=\"nejak\">Dobrý den</p><script>let nejak = vyjimka;</script>",
            "Včera přišli Nejak a Vyjimka, zpráva je v souboru nejak.txt, složka src/nejak/vyjimka.",
            "To je ZKRTK, nejakaProměnná, nejak_neco a x86nejak.",
            "Nabídka je např. text commitu a tokenů.",
            "Pes byl včera na domu a text s sebou.",
            "Den mikroserializace a kvapilka je tu text.",
            "Sehr geehrte Damen und Herren, wir freuen uns sehr auf Ihre baldige Antwort.",
        ] {
            assert_eq!(found(&s, ok), [], "{ok}");
        }
    }

    /// Cizí písmo a zatoulaná anglická slova, jak je píše malý model.
    #[test]
    fn stray_words_of_other_languages() {
        let s = speller();
        let bad = |text: &str| s.check_with(text, true).into_iter().map(|f| f.bad).collect::<Vec<_>>();
        let cs = "Dobrý den, včera jsme rádi přišli k domu";
        assert_eq!(bad(&format!("{cs} прямо.")), ["прямо"]);
        assert_eq!(bad(&format!("{cs}机制 a zpráva dorazila.")), ["机制"]);
        assert_eq!(bad(&format!("{cs} should na to.")), ["should"]);
        assert_eq!(s.check(&format!("{cs} should na to.")), []);
        assert_eq!(bad(&format!("{cs} oboheb na to.")), ["oboheb"]);
        assert_eq!(s.check(&format!("{cs} oboheb na to.")), []);
        // ruské а místo a má jasnou opravu
        let f = s.check(&format!("{cs}, zpráva dorazilа."));
        assert_eq!((f[0].bad.as_str(), f[0].suggest[0].as_str()), ("dorazilа", "dorazila"));
        // odstavec plný anglických názvů v českém textu; anglický text zůstane, jak je
        let mixed = "hello world and it was here, the letter is nice иначе we should have it.";
        let guide = format!("{cs} ve vodě, zpráva dorazila, rádi bychom výjimku.\n\n- {mixed}");
        assert_eq!(s.check(&guide).into_iter().map(|f| f.bad).collect::<Vec<_>>(), ["иначе"]);
        assert_eq!(s.check(mixed), []);
        // strop na nálezy cizí písmo nevytlačí
        let many: String = ('a'..='z').flat_map(|a| ['b', 'd'].map(|b| format!("Rádi jsme přišli domu oboheb{a}{b}.\n\n"))).collect();
        let all = bad(&format!("{many}{cs} прямо."));
        assert!(all.len() == MAX_FINDINGS && all.last().is_some_and(|w| w == "прямо"), "{all:?}");
        // ze slepence se nahradí jen to, co do něj nepatří
        assert_eq!(bad(&format!("{cs} taiko鼓 a včeraпрямо a denции.")), ["鼓", "прямо", "denции"]);
        // citát, výčet jazyků, značka, slovo od uživatele, anglická věta
        for ok in ["очень красивый den.", "中文, 日本語.", "π a μ.", "hello world.", "`should` je kód."] {
            assert_eq!(bad(&format!("{cs} {ok}")), [] as [&str; 0], "{ok}");
        }
        assert_eq!(bad("We should have received the letter yesterday."), [] as [&str; 0]);
        // mezera, která ve slepenci chyběla, se doplní
        let text = format!("{cs}机制 a zpráva.");
        let f = s.check(&text).remove(0);
        assert_eq!(apply(&text, &[(f, "jako dům".into())]), format!("{cs} jako dům a zpráva."));
        let f = Finding { bad: "future".into(), at: std::iter::once(2..8).collect(), suggest: vec![], stray: true };
        assert_eq!(apply("V future budeme.", &[(f, "v budoucnu".into())]), "V budoucnu budeme.");
    }

    #[test]
    fn repairs_keep_everything_else() {
        let s = speller();
        let text = "Nejak jsme přišli, „nejak“ to je.\n`nejak` a v vodě byl pes 🐕.";
        let fixes: Vec<(Finding, String)> = s.check(text).into_iter().map(|f| {
            let to = f.suggest[0].clone();
            (f, to)
        }).collect();
        assert_eq!(apply(text, &fixes), "Nějak jsme přišli, „nějak“ to je.\n`nejak` a ve vodě byl pes 🐕.");
        assert!(s.accepts("ve vodě") && !s.accepts("ve vode") && !s.accepts(""));
    }
}
