//! Zákaz tokenů s cizím písmem (docs/03 kap. 4). Malý kvant občas vloží do české věty čínské
//! slovo, azbuku nebo arabštinu; `logit_bias` takové tokeny z výběru vyřadí. Zákaz se nepoužije
//! na písmo, které je v zadání nebo v přečtených souborech, ani když je řeč o cizím jazyce nebo
//! je přiložený obrázek.
//! Latinka, řečtina, matematika a emoji zůstávají.
//! Měření: `eval/reports/F8-cizi-slova.md`.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;

use golem_types::{ContentPart, Message, Role};

use crate::openai::part_to_text;

/// Skupiny písem, které se povolují zvlášť.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Script {
    Cyrillic,
    /// Čínština, japonština, korejština.
    Cjk,
    /// Arabština, hebrejština, indická písma, thajština, gruzínština… a znaky, které má jen vietnamština.
    Other,
}

pub fn script_of(c: char) -> Option<Script> {
    match c {
        '\u{0400}'..='\u{052F}' => Some(Script::Cyrillic),
        '\u{1100}'..='\u{11FF}'
        | '\u{2E80}'..='\u{9FFF}'
        | '\u{AC00}'..='\u{D7AF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{FF00}'..='\u{FFEF}'
        | '\u{20000}'..='\u{3FFFF}' => Some(Script::Cjk),
        '\u{0530}'..='\u{10FF}' | '\u{1EA0}'..='\u{1EFF}' => Some(Script::Other),
        _ => None,
    }
}

/// Tokeny slovníku podle cizího písma, které obsahují.
#[derive(Debug, Default, PartialEq)]
pub struct ForeignTokens {
    cyrillic: Vec<u32>,
    cjk: Vec<u32>,
    other: Vec<u32>,
}

impl ForeignTokens {
    /// Slovník ze souboru modelu; čte jen hlavičku, ne váhy.
    pub fn from_gguf(path: &Path) -> io::Result<Self> {
        Self::read(&mut BufReader::with_capacity(1 << 20, File::open(path)?))
    }

    fn read(r: &mut impl Read) -> io::Result<Self> {
        let (tokens, byte_level) = read_vocab(r)?;
        let bytes = byte_level.then(byte_alphabet);
        let mut out = Self::default();
        for (id, token) in tokens.iter().enumerate() {
            let raw = match &bytes {
                // mimo abecedu jsou řídicí tokeny (`<|im_end|>` projde, cizí písmo v něm není)
                Some(map) => match token.chars().map(|c| map.get(&c).copied()).collect() {
                    Some(raw) => raw,
                    None => continue,
                },
                None => token.clone().into_bytes(),
            };
            let list = match script_in(&raw) {
                Some(Script::Cyrillic) => &mut out.cyrillic,
                Some(Script::Cjk) => &mut out.cjk,
                Some(Script::Other) => &mut out.other,
                None => continue,
            };
            list.push(id as u32);
        }
        Ok(out)
    }

    /// Tokeny, které se mají u těchto zpráv zakázat.
    pub fn banned(&self, messages: &[Message]) -> Vec<u32> {
        let allowed = allowed(messages);
        [
            (Script::Cyrillic, &self.cyrillic),
            (Script::Cjk, &self.cjk),
            (Script::Other, &self.other),
        ]
        .into_iter()
        .filter(|(s, _)| !allowed.contains(s))
        .flat_map(|(_, ids)| ids.iter().copied())
        .collect()
    }
}

/// Cizí písmo v bajtech tokenu. Token může končit nebo začínat uprostřed znaku, proto se
/// u neúplných znaků rozhoduje podle prvního bajtu.
fn script_in(raw: &[u8]) -> Option<Script> {
    raw.utf8_chunks().find_map(|chunk| {
        chunk.valid().chars().find_map(script_of).or_else(|| {
            chunk.invalid().iter().find_map(|b| match b {
                0xD0..=0xD4 => Some(Script::Cyrillic),
                0xE3..=0xED => Some(Script::Cjk),
                0xD5..=0xE0 => Some(Script::Other),
                _ => None,
            })
        })
    })
}

const ALL: [Script; 3] = [Script::Cyrillic, Script::Cjk, Script::Other];

/// Jazyky s jiným písmem: kdo o nich mluví (překlad, výuka), smí cizí znaky dostat.
const LANGUAGES: &[&str] = &[
    "čínšt", "čínsk", "japonšt", "japonsk", "korejšt", "korejsk", "ruštin", "rusky", "ruské",
    "ruský", "ruská", "ukrajin", "bulharš", "bulharsk", "srbšt", "srbsk", "makedon", "bělorus",
    "arabšt", "arabsk", "hebrej", "peršt", "persk", "hindšt", "hindsk", "thajšt", "thajsk",
    "gruzín", "armén", "vietnam", "azbuk", "cyrilic", "kandži", "kanji", "hiragan", "katakan", "pinyin",
    "chinese", "japanese", "korean", "russian", "ukrainian", "bulgarian", "serbian", "arabic",
    "hebrew", "persian", "hindi", "cyrillic", "unicode",
];

/// Písma, která model v tomhle rozhovoru smí použít. Vlastní zprávy modelu se nepočítají (jeden
/// úlet by zákaz zrušil) ani výsledky webu: odkazy na jiné jazyky má skoro každá stránka.
fn allowed(messages: &[Message]) -> Vec<Script> {
    let web: Vec<&str> = messages
        .iter()
        .flat_map(|m| &m.tool_calls)
        .filter(|c| c.name == "web" || c.name.starts_with("browser_"))
        .map(|c| c.id.as_str())
        .collect();
    let mut out = Vec::new();
    for m in messages {
        let from_web = m.tool_call_id.as_deref().is_some_and(|id| web.contains(&id));
        if m.role == Role::Assistant || from_web {
            continue;
        }
        // co je na obrázku, se odsud nepozná; přepis cizího textu musí projít
        if m.content.iter().any(|p| matches!(p, ContentPart::Image { .. })) {
            return ALL.to_vec();
        }
        for text in m.content.iter().filter_map(part_to_text) {
            for s in text.chars().filter_map(script_of) {
                if !out.contains(&s) {
                    out.push(s);
                }
            }
            if m.role != Role::Tool {
                let low = text.to_lowercase();
                if LANGUAGES.iter().any(|l| low.contains(l)) {
                    return ALL.to_vec();
                }
            }
        }
    }
    out
}

/// Abeceda, kterou slovníky GPT-2/Qwen zapisují bajty: tisknutelné samy sebou, ostatní od U+0100.
fn byte_alphabet() -> HashMap<char, u8> {
    let mut next = 0x100;
    (0..=255u8)
        .map(|b| match b {
            0x21..=0x7E | 0xA1..=0xAC | 0xAE..=0xFF => (b as char, b),
            _ => {
                next += 1;
                (char::from_u32(next - 1).unwrap_or('\0'), b)
            }
        })
        .collect()
}

// ---------------------------------------------------------------- hlavička GGUF

fn bad(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("GGUF: {why}"))
}

fn u32_le(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn u64_le(r: &mut impl Read) -> io::Result<u64> {
    let mut b = [0; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

fn skip(r: &mut impl Read, n: u64) -> io::Result<()> {
    match io::copy(&mut r.take(n), &mut io::sink())? == n {
        true => Ok(()),
        false => Err(bad("soubor je neúplný")),
    }
}

fn string(r: &mut impl Read) -> io::Result<String> {
    let n = u64_le(r)?;
    if n > 1 << 24 {
        return Err(bad("nesmyslně dlouhý text"));
    }
    let mut b = vec![0; n as usize];
    r.read_exact(&mut b)?;
    Ok(String::from_utf8_lossy(&b).into_owned())
}

/// Přeskočí hodnotu daného typu.
fn skip_value(r: &mut impl Read, kind: u32) -> io::Result<()> {
    let size = |kind| match kind {
        0 | 1 | 7 => Some(1),
        2 | 3 => Some(2),
        4..=6 => Some(4),
        10..=12 => Some(8),
        _ => None,
    };
    match (kind, size(kind)) {
        (_, Some(n)) => skip(r, n),
        (8, _) => {
            let n = u64_le(r)?;
            skip(r, n)
        }
        (9, _) => {
            let (item, n) = (u32_le(r)?, u64_le(r)?);
            match size(item) {
                Some(s) => skip(r, s.saturating_mul(n)),
                None if item == 8 => (0..n).try_for_each(|_| skip_value(r, item)),
                None => Err(bad("neznámý typ pole")),
            }
        }
        _ => Err(bad("neznámý typ hodnoty")),
    }
}

/// Texty tokenů a jestli jsou zapsané po bajtech (`tokenizer.ggml.model = gpt2`).
fn read_vocab(r: &mut impl Read) -> io::Result<(Vec<String>, bool)> {
    let mut magic = [0; 4];
    r.read_exact(&mut magic)?;
    if &magic != b"GGUF" || u32_le(r)? < 2 {
        return Err(bad("neznámý formát"));
    }
    let (_tensors, pairs) = (u64_le(r)?, u64_le(r)?);
    let (mut tokens, mut model) = (None, None);
    for _ in 0..pairs {
        let (key, kind) = (string(r)?, u32_le(r)?);
        match (key.as_str(), kind) {
            ("tokenizer.ggml.model", 8) => model = Some(string(r)?),
            ("tokenizer.ggml.tokens", 9) => {
                if u32_le(r)? != 8 {
                    return Err(bad("tokeny nejsou texty"));
                }
                let n = u64_le(r)?;
                tokens = Some((0..n).map(|_| string(r)).collect::<io::Result<Vec<_>>>()?);
            }
            _ => skip_value(r, kind)?,
        }
        if let (Some(t), Some(m)) = (&mut tokens, &model) {
            return Ok((std::mem::take(t), m == "gpt2"));
        }
    }
    Err(bad("chybí slovník"))
}

#[cfg(test)]
mod tests {
    use golem_types::ToolCall;
    use serde_json::json;

    use super::*;

    fn msg(role: Role, text: &str) -> Message {
        Message {
            role,
            content: vec![ContentPart::Text { text: text.into() }],
            tool_calls: vec![],
            tool_call_id: None,
            reasoning: None,
        }
    }

    fn put(out: &mut Vec<u8>, s: &str) {
        out.extend((s.len() as u64).to_le_bytes());
        out.extend(s.as_bytes());
    }

    /// Hlavička modelu se slovníkem zapsaným po bajtech.
    fn gguf(tokens: &[&[u8]]) -> Vec<u8> {
        let back: HashMap<u8, char> = byte_alphabet().into_iter().map(|(c, b)| (b, c)).collect();
        let mut o = b"GGUF".to_vec();
        o.extend(3u32.to_le_bytes());
        o.extend(0u64.to_le_bytes());
        o.extend(4u64.to_le_bytes());
        put(&mut o, "general.count");
        o.extend(4u32.to_le_bytes());
        o.extend(7u32.to_le_bytes());
        put(&mut o, "general.tags");
        o.extend(9u32.to_le_bytes());
        o.extend(8u32.to_le_bytes());
        o.extend(2u64.to_le_bytes());
        put(&mut o, "a");
        put(&mut o, "bb");
        put(&mut o, "tokenizer.ggml.model");
        o.extend(8u32.to_le_bytes());
        put(&mut o, "gpt2");
        put(&mut o, "tokenizer.ggml.tokens");
        o.extend(9u32.to_le_bytes());
        o.extend(8u32.to_le_bytes());
        o.extend((tokens.len() as u64).to_le_bytes());
        for t in tokens {
            put(&mut o, &t.iter().map(|b| back[b]).collect::<String>());
        }
        o
    }

    fn sample() -> ForeignTokens {
        let tokens: [&[u8]; 12] = [
            "řeka".as_bytes(),
            " разговор".as_bytes(),
            "需要".as_bytes(),
            " mấy".as_bytes(),
            "论it".as_bytes(),
            &[0xE8, 0xAE],
            &[0xD0],
            &[0xE2, 0x80],
            "„“–€→".as_bytes(),
            "λπ∑".as_bytes(),
            "🙂".as_bytes(),
            &[0xC5],
        ];
        ForeignTokens::read(&mut gguf(&tokens).as_slice()).unwrap()
    }

    #[test]
    fn vocabulary_is_split_by_script() {
        let t = sample();
        assert_eq!(t.cyrillic, [1, 6]);
        assert_eq!(t.cjk, [2, 4, 5]);
        assert_eq!(t.other, [3]);
        assert!(ForeignTokens::read(&mut &b"nic"[..]).is_err());
        let whole = gguf(&[b"a"]);
        assert!(ForeignTokens::read(&mut &whole[..whole.len() - 1]).is_err());
    }

    #[test]
    fn ban_respects_the_conversation() {
        let t = sample();
        let user = |s: &str| vec![msg(Role::User, s)];
        assert_eq!(t.banned(&user("Vysvětli mi TCP.")), [1, 6, 2, 4, 5, 3]);
        // písmo ze zadání smí použít, ostatní ne
        assert_eq!(t.banned(&user("Co znamená разговор?")), [2, 4, 5, 3]);
        assert!(t.banned(&user("Přelož to do japonštiny.")).is_empty());
        assert!(t.banned(&user("Translate it to Russian")).is_empty());

        // obrázek může být naskenovaná stránka v azbuce
        let mut scan = user("Přepiš tu stránku.");
        scan[0].content.push(ContentPart::Image { blob: "b".into(), mime: "image/png".into() });
        assert!(t.banned(&scan).is_empty());

        // vlastní úlet modelu zákaz neruší
        let mut chat = user("Ahoj");
        chat.push(msg(Role::Assistant, "co需要 sdílet"));
        assert_eq!(t.banned(&chat).len(), 6);

        // soubor s azbukou jde upravit, odkazy na jazyky na webu nic nemění
        let with_tool = |name: &str| {
            let mut call = msg(Role::Assistant, "");
            call.tool_calls = vec![ToolCall {
                id: "c1".into(),
                name: name.into(),
                arguments: json!({}),
            }];
            let mut result = msg(Role::Tool, "title = \"Привет\"");
            result.tool_call_id = Some("c1".into());
            t.banned(&[msg(Role::User, "Podívej se"), call, result])
        };
        assert_eq!(with_tool("read"), [2, 4, 5, 3]);
        assert_eq!(with_tool("web").len(), 6);
    }
}
