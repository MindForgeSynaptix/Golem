//! Text pro ucho: proud odpovědi → věty k přečtení, Markdown → mluvená podoba, hlasové příkazy.

/// Skládá věty z proudu odpovědi. První věta jde ven hned, jak je celá, ať Golem začne mluvit.
#[derive(Default)]
pub struct Sentences {
    buf: String,
    /// Uvnitř bloku kódu se nečte.
    code: bool,
    /// Už něco zaznělo; do té doby se řeže i na čárce, ať Golem nemlčí.
    started: bool,
    /// Zbytek na konci odpovědi, nic dalšího už nepřijde.
    last: bool,
}

/// Delší kus se rozdělí i na čárce, aby první zvuk nečekal na konec souvětí.
const LONG: usize = 110;
/// Od této délky se první kus řízne na čárce.
const FIRST: usize = 12;
/// Když v první větě čárka není ani do této délky, řízne se před spojkou nebo předložkou.
const FIRST_LONG: usize = 40;
/// Kratší věta („Ano.“) se připojí k další; samostatně zní useknutě.
const SHORT: usize = 12;
/// Úplně první věta smí být kratší („Lisabon.“), čeká se na ni v tichu.
const FIRST_SHORT: usize = 6;

impl Sentences {
    pub fn push(&mut self, delta: &str) -> Vec<String> {
        self.buf.push_str(delta);
        let mut out = vec![];
        while let Some(end) = self.boundary() {
            let piece: String = self.buf.drain(..end).collect();
            self.take(&piece, &mut out);
        }
        out
    }

    /// Konec odpovědi: přečte i zbytek bez tečky.
    pub fn finish(&mut self) -> Vec<String> {
        let mut out = vec![];
        self.last = true;
        let rest = std::mem::take(&mut self.buf);
        for line in rest.split_inclusive('\n') {
            self.take(line, &mut out);
        }
        self.code = false;
        self.started = false;
        self.last = false;
        out
    }

    fn take(&mut self, piece: &str, out: &mut Vec<String>) {
        if piece.trim_start().starts_with("```") {
            self.code = !self.code;
            if self.code {
                out.push("Ukázka kódu je v chatu.".into());
            }
            return;
        }
        if self.code {
            return;
        }
        let mut said = spoken(piece);
        // čárka na konci kusu drží hlas nahoře, věta bude pokračovat
        let cut = !piece.ends_with('\n') && said.ends_with(char::is_alphanumeric) && !self.last;
        if piece.trim_end().ends_with(',') || cut {
            said.push(',');
        }
        if said.chars().any(char::is_alphanumeric) {
            self.started = true;
            out.push(said);
        }
    }

    fn boundary(&self) -> Option<usize> {
        // blok kódu i ohraničení se zpracují po řádcích
        if self.code
            || self.buf.trim_start().starts_with('`') && self.buf.trim_start().len() < 4
            || self.buf.trim_start().starts_with("```")
        {
            return self.buf.find('\n').map(|i| i + 1);
        }
        let mut chars = self.buf.char_indices().peekable();
        let mut comma = None;
        while let Some((i, c)) = chars.next() {
            let after = i + c.len_utf8();
            match c {
                '\n' => return Some(after),
                '.' | '!' | '?' | '…' | ':' => {
                    // konec věty je až mezera za znaménkem; „3.5“, „12. 5.“ a „např.“ nejsou konec
                    let (_, next) = chars.peek()?;
                    if !next.is_whitespace() || self.buf[..i].trim_start().chars().count() < if self.started { SHORT } else { FIRST_SHORT } {
                        continue;
                    }
                    if c == '.' && !ends_sentence(&self.buf[..i], &self.buf[after..]) {
                        continue;
                    }
                    let rest = &self.buf[after..];
                    if c == '.' && rest.trim_start().is_empty() && !rest.contains('\n') {
                        return None; // zatím nevíme, čím pokračuje
                    }
                    return Some(after);
                }
                ',' | ';'
                    if self.buf[after..].starts_with(' ')
                        && i > if self.started { LONG / 2 } else { FIRST } =>
                {
                    comma = Some(after)
                }
                _ => {}
            }
            if comma.is_some() && (i > LONG || !self.started) {
                return comma;
            }
        }
        if self.started || self.buf.chars().count() < FIRST_LONG {
            return None;
        }
        breath(&self.buf)
    }
}

/// Poslední místo, kde se člověk v dlouhé větě nadechne: před spojkou nebo předložkou.
fn breath(text: &str) -> Option<usize> {
    const BEFORE: [&str; 26] = [
        "a", "ale", "nebo", "i", "protože", "takže", "když", "než", "jako", "kde", "v", "ve", "na", "za", "do", "od",
        "z", "ze", "s", "k", "ke", "po", "pro", "pod", "při", "podle",
    ];
    let mut at = 0;
    let mut found = None;
    for word in text.split_inclusive(' ') {
        // („se“ bývá častěji zvratné zájmeno, proto chybí.) Poslední slovo ještě nemusí být celé
        let w = word.trim_end();
        if word.ends_with(' ') && BEFORE.contains(&w) && text[..at].chars().count() > FIRST {
            found = Some(at);
        }
        at += word.len();
    }
    found
}

fn ends_sentence(before: &str, after: &str) -> bool {
    let word = before
        .rsplit(|c: char| c.is_whitespace() || c == '(')
        .next()
        .unwrap_or("");
    const SHORTCUTS: [&str; 22] = [
        "např", "tzv", "tzn", "atd", "apod", "tj", "resp", "popř", "příp", "č", "čp", "str", "obr",
        "tab", "odst", "sv", "mj", "ing", "mgr", "bc", "dr", "min",
    ];
    if SHORTCUTS.contains(&word.to_lowercase().as_str()) {
        return false;
    }
    let next = after.trim_start().chars().next();
    // řadová číslovka nebo datum: za číslem a tečkou pokračuje malé písmeno nebo číslo
    if word.chars().last().is_some_and(|c| c.is_ascii_digit()) {
        return next.is_some_and(char::is_uppercase);
    }
    true
}

/// Markdown → to, co by člověk přečetl nahlas.
pub fn spoken(md: &str) -> String {
    let line = md.trim();
    // oddělovač tabulky nebo vodorovná čára
    if line
        .chars()
        .all(|c| matches!(c, '-' | '|' | ':' | ' ' | '*' | '_' | '='))
    {
        return String::new();
    }
    let line = line.trim_start_matches(['#', '>', ' ']);
    let line = line
        .strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("+ "))
        .unwrap_or(line);
    let line = line
        .strip_prefix("[ ] ")
        .or_else(|| line.strip_prefix("[x] "))
        .unwrap_or(line);
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        // citace vzpomínky `[m:ABC123]` se nečte
        if let Some(tail) = rest.strip_prefix("[m:")
            && let Some((_, tail)) = tail.split_once(']')
        {
            rest = tail;
            continue;
        }
        // odkaz nebo obrázek: přečíst jen popisek
        let label = rest.strip_prefix('!').unwrap_or(rest);
        if let Some(inner) = label.strip_prefix('[')
            && let Some((text, tail)) = inner.split_once("](")
            && !text.contains(['[', '\n'])
            && let Some((_, tail)) = tail.split_once(')')
        {
            out.push_str(text);
            rest = tail;
            continue;
        }
        if rest.starts_with("http://") || rest.starts_with("https://") {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            out.push_str("odkaz v chatu");
            rest = &rest[end..];
            continue;
        }
        rest = &rest[c.len_utf8()..];
        match c {
            '*' | '`' | '#' | '~' => {}
            '_' => out.push(' '),
            '|' => out.push_str(", "),
            '→' | '⇒' => out.push_str(" potom "),
            '&' => out.push_str(" a "),
            '%' => out.push_str(" procent"),
            '°' if rest.starts_with('C') => {
                out.push_str(" stupňů");
                rest = &rest[1..];
            }
            '=' => out.push_str(" se rovná "),
            '×' => out.push_str(" krát "),
            '{' | '}' | '<' | '>' | '[' | ']' | '\\' | '"' | '„' | '“' | '”' => out.push(' '),
            '(' | ')' => out.push_str(", "),
            '–' | '—' => out.push_str(", "),
            c if emoji(c) => {}
            c => out.push(c),
        }
    }
    tidy(&out)
}

fn emoji(c: char) -> bool {
    matches!(c as u32, 0x2190..=0x21FF | 0x2300..=0x27BF | 0x2B00..=0x2BFF | 0xFE00..=0xFE0F | 0x1F000..=0x1FAFF | 0x200D)
}

/// Jedna mezera mezi slovy, žádná před interpunkcí a žádná čárka navíc.
fn tidy(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for word in s.split_whitespace() {
        let punct = word
            .chars()
            .all(|c| matches!(c, ',' | '.' | ';' | ':' | '!' | '?'));
        if punct {
            let Some(mark) = word.chars().rev().find(|c| *c != ',').or(Some(',')) else {
                continue;
            };
            if out.ends_with(',') && mark != ',' {
                out.pop();
            }
            if !out.is_empty() && !out.ends_with([',', '.', ';', ':', '!', '?']) {
                out.push(mark);
            }
            continue;
        }
        let word = word.strip_prefix(',').unwrap_or(word);
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out.trim_matches([',', ' ']).to_string()
}

/// Častý pokyn hlasem, který se provede hned bez modelu.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Command {
    Stop,
    Yes,
    No,
    NewChat,
    ReadLast,
    Sleep,
    Open { view: &'static str },
    Persona { name: String },
    Mode { mode: &'static str },
}

fn plain(text: &str) -> String {
    let mut out = String::new();
    for c in text.to_lowercase().chars() {
        out.push(match c {
            'á' => 'a',
            'č' => 'c',
            'ď' => 'd',
            'é' | 'ě' => 'e',
            'í' => 'i',
            'ň' | 'ń' => 'n',
            'ł' => 'l',
            'ó' => 'o',
            'ř' => 'r',
            'š' => 's',
            'ť' => 't',
            'ú' | 'ů' => 'u',
            'ý' => 'y',
            'ž' => 'z',
            c if c.is_alphanumeric() => c,
            _ => ' ',
        });
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Opraví jméno, které přepis přeslechl: tvary, které česky nic neznamenají („Voleme“, „Koleme“), kdekoli;
/// skutečná slova („Voláme“, „Volám“) jen jako oslovení oddělené čárkou nebo tečkou na začátku věty.
pub fn fix_name(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut first = true;
    while let Some(start) = rest.find(char::is_alphanumeric) {
        let (gap, tail) = rest.split_at(start);
        let end = tail.find(|c: char| !c.is_alphanumeric()).unwrap_or(tail.len());
        let (word, after) = tail.split_at(end);
        let p = plain(word);
        let nonsense = matches!(
            p.as_str(),
            "voleme" | "koleme" | "goleme" | "golene" | "golemi" | "golemy" | "golmes" | "golame"
                | "goulme" | "boleme" | "gholeme"
        );
        let called = first && after.starts_with([',', '.', '!']) && matches!(p.as_str(), "volame" | "volam" | "golam" | "golin");
        out.push_str(gap);
        out.push_str(if nonsense || called { "Goleme" } else { word });
        first = first && matches!(p.as_str(), "hej" | "ahoj" | "hey" | "no" | "tak" | "ok");
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Oslovení na začátku věty („Goleme, …“): vrátí zbytek věty. `None` = Golema nikdo neoslovil.
pub fn addressed(text: &str) -> Option<&str> {
    let mut rest = text.trim_start();
    for _ in 0..2 {
        let end = rest
            .find(|c: char| !c.is_alphanumeric())
            .unwrap_or(rest.len());
        let word = plain(&rest[..end]);
        let tail = rest[end..].trim_start_matches(|c: char| !c.is_alphanumeric());
        // přepis slyší jméno různě (Golem, Goleme, Golém, Gólem, Kolem…)
        if matches!(
            word.as_str(),
            "golem" | "goleme" | "golema" | "golemi" | "gollem" | "golam" | "koleme"
        ) {
            return Some(tail);
        }
        if !matches!(word.as_str(), "hej" | "ahoj" | "hey" | "no" | "tak" | "ok") {
            return None;
        }
        rest = tail;
    }
    None
}

/// Pozná příkaz jen z celé krátké věty; cokoli navíc patří modelu.
pub fn command(text: &str) -> Option<Command> {
    let text = addressed(text).unwrap_or(text);
    let p = plain(text);
    Some(match p.as_str() {
        // vícejazyčný přepis slyší krátká slova i jako jiný slovanský jazyk
        "stop" | "стоп" | "stoj" | "zastav" | "zastaw" | "zastav se" | "zastaw se" | "ticho"
        | "tijo" | "tiho" | "dost" | "prestan" | "przestan" | "staci" | "to staci"
        | "dost to staci" | "stacilo" | "zmlkni" | "pockej" | "esto" | "estol" | "stop it"
        | "be quiet" | "quiet" | "silence" => Command::Stop,
        "ano" | "jo" | "ano povol" | "povol" | "povol to" | "povoluji" | "ano povoluji"
        | "povoluju" | "ano povoluju" | "povoluje" | "souhlasim" | "ano souhlasim"
        | "ano muzes" | "ano udelej to" | "yes" | "allow" | "yes allow" | "allow it"
        | "yes allow it" | "i allow it" | "approve" | "yes approve" | "approved" => Command::Yes,
        "ne" | "neh" | "nee" | "zamitam" | "ne zamitam" | "nepovoluji" | "ne nepovoluji"
        | "nepovoluju" | "ne nepovoluju" | "nepovoluj" | "ne nepovoluj" | "zamitni"
        // samotné anglické „no“ zní jako české „no“ (= ano), proto se nepočítá
        | "zamitnout" | "nesouhlasim" | "ne nesouhlasim" | "ne dekuji" | "deny" | "no deny"
        | "deny it" | "i deny it" | "do not allow" | "do not allow it" | "don t allow"
        | "don t allow it" | "reject" => Command::No,
        "novy chat" | "nova relace" | "novy rozhovor" | "zacni novy chat" | "otevri novy chat"
        | "new chat" | "start a new chat" | "open a new chat" => {
            Command::NewChat
        }
        "precti posledni odpoved"
        | "precti odpoved"
        | "precti to"
        | "zopakuj to"
        | "rekni to znovu"
        | "zopakuj odpoved"
        | "read the last answer"
        | "read it"
        | "say it again"
        | "repeat that" => Command::ReadLast,
        "konec poslechu" | "prestan poslouchat" | "vypni mikrofon" | "jdi spat"
        | "neposlouchej" | "stop listening" | "go to sleep" => Command::Sleep,
        "otevri pamet" | "ukaz pamet" | "open memory" | "show memory" => Command::Open { view: "memory" },
        "otevri rutiny" | "ukaz rutiny" | "open routines" | "show routines" => Command::Open { view: "routines" },
        "otevri monitoring" | "ukaz monitoring" | "open monitoring" | "show monitoring" => Command::Open { view: "monitor" },
        "otevri chat" | "zpet na chat" | "zpet do chatu" | "open chat" | "back to chat" => Command::Open { view: "chat" },
        "zapni planovani" | "rezim planovani" | "prepni na planovani" => {
            Command::Mode { mode: "plan" }
        }
        "ptej se" | "ptej se na zmeny" | "zacni se ptat" => Command::Mode { mode: "ask" },
        _ => {
            let name = p
                .strip_prefix("prepni na ")
                .or_else(|| p.strip_prefix("prepni se na "))?;
            let name = name.strip_prefix("personu ").unwrap_or(name);
            if name.split(' ').count() > 2 {
                return None;
            }
            Command::Persona {
                name: name.to_string(),
            }
        }
    })
}

/// „Povoluji“ s jednou nebo dvěma přeslechnutými hláskami („Poholuji“, „Pomaluju“); zápor nikdy.
fn like_allow(w: &str) -> bool {
    let near = |a: &str| {
        a.len() == w.len() && a.bytes().zip(w.bytes()).filter(|(x, y)| x != y).count() <= 2
    };
    w.starts_with("po") && w.ends_with(['i', 'u', 'e']) && (near("povoluji") || near("povoluju") || near("povoluje"))
}

/// Odpověď na otázku „Smím…?“. Volá se, jen když Golem na souhlas čeká, proto je volnější než [`command`]:
/// snese opakování, výplňová slova i tvary, které přepis přeslechl („Povoluje, povoluje.“, „Povolují.“).
/// Cokoli, čemu nerozumí, i ano a ne v jedné větě, není souhlas (`None`).
pub fn consent(text: &str) -> Option<bool> {
    if let Some(c) = command(text) {
        return match c {
            Command::Yes => Some(true),
            Command::No => Some(false),
            _ => None,
        };
    }
    let (mut yes, mut no) = (false, false);
    for w in plain(&fix_name(text)).split(' ') {
        match w {
            "ano" | "jo" | "jasne" | "jiste" | "urcite" | "souhlasim" | "souhlas" | "povol" | "povoluji" | "povoluju"
            | "povoluje" | "povoluj" | "povoli" | "povolit" | "povoleno" | "povolte" | "povolto" | "potvrzuji"
            | "potvrzuju" | "potvrzuje" | "potvrzuj" | "potvrd" | "potvrdit" | "potvrzeno" | "yes" | "allow" | "approve" => {
                yes = true;
            }
            "ne" | "nee" | "neh" | "zamitam" | "zamita" | "zamitni" | "zamitnout" | "odmitam" | "nesmis" | "nechci"
            | "nedelej" | "nesouhlasim" | "nesouhlas" | "deny" | "reject" | "not" | "don" => no = true,
            w if w.starts_with("nepovol") || w.starts_with("nepotvr") => no = true,
            w if like_allow(w) => yes = true,
            "goleme" | "golem" | "to" | "ti" | "tak" | "prosim" | "klidne" | "muzes" | "udelej" | "dobre" | "ok" | "okej"
            | "rikam" | "ja" | "it" | "i" | "do" | "t" | "please" => {}
            _ => return None,
        }
    }
    (yes != no).then_some(yes)
}

/// Jak se hodí začít, než model odpoví.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reply {
    /// Otázka nebo sdělení: „Hmm.“
    Think,
    /// Úkol: „Jdu na to.“
    Task,
}

/// Jen slovesa, po kterých „Jdu na to“ dává smysl; „řekni“ nebo „vysvětli“ sem nepatří.
const TASKS: &str = " udelej udelat vytvor vytvorit napis napsat najdi najit vyhledej vyhledat spust spustit pust \
    pustit otevri otevrit zavri zavrit oprav opravit uprav upravit zmen zmenit pridej pridat smaz smazat odstran \
    odstranit stahni stahnout zkontroluj zkontrolovat zjisti zjistit podivej podivat projdi projit prohledej \
    prohledat nakresli nakreslit sloz slozit preloz prelozit shrn shrnout priprav pripravit nastav nastavit uloz \
    ulozit prejmenuj prejmenovat presun presunout zkopiruj zkopirovat vypni vypnout zapni zapnout nainstaluj \
    nainstalovat otestuj otestovat prepis prepsat vygeneruj vygenerovat preved prevest vypis vypsat ukaz ukazat \
    pokracuj pokracovat zkus zkusit naprogramuj naprogramovat porovnej porovnat spocitej spocitat precti precist \
    posli poslat naplanuj naplanovat dokonci dokoncit \
    make create write find search run open close fix change add remove delete download check look draw compose \
    translate summarize prepare set save rename move copy install test generate convert show continue try build \
    compare calculate read send plan finish ";

/// `None` = pozdrav, poděkování nebo pár slov, na která se nic neříká.
pub fn reply(text: &str) -> Option<Reply> {
    let text = addressed(text).unwrap_or(text);
    let p = plain(text);
    let words: Vec<&str> = p.split(' ').filter(|w| !w.is_empty()).collect();
    let first = *words.first()?;
    if command(text).is_some() || matches!(first, "diky" | "dik" | "dekuji" | "dekuju" | "thanks" | "thank") {
        return None;
    }
    // „Jak otevřít soubor?“ je otázka, „Můžeš otevřít soubor?“ úkol
    let asks = matches!(
        first,
        "jak" | "jaky" | "jaka" | "jake" | "kdo" | "kde" | "kdy" | "kam" | "kolik" | "proc" | "co" | "ktery" | "ktera"
            | "ktere" | "mam" | "je" | "jsou" | "da" | "how" | "what" | "why" | "when" | "where" | "who" | "which"
            | "is" | "are" | "do" | "does" | "should"
    );
    if !asks && words.iter().take(5).any(|w| TASKS.contains(&format!(" {w} "))) {
        return Some(Reply::Task);
    }
    (words.len() > 3 || text.trim_end().ends_with('?')).then_some(Reply::Think)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(text: &str, step: usize) -> Vec<String> {
        let mut s = Sentences::default();
        let chars: Vec<char> = text.chars().collect();
        let mut out = vec![];
        for c in chars.chunks(step) {
            out.extend(s.push(&c.iter().collect::<String>()));
        }
        out.extend(s.finish());
        out
    }

    #[test]
    fn sentences_do_not_depend_on_chunking() {
        let t = "Hotovo, test prošel. Verze 3.5 běží od 12. 5. 2026, např. na portu 7700. Ano. To je vše!\n\n- první bod\n- druhý **bod**\n";
        let whole = feed(t, 1000);
        assert_eq!(
            whole,
            [
                "Hotovo, test prošel.",
                "Verze 3.5 běží od 12. 5. 2026, např. na portu 7700.",
                "Ano. To je vše!",
                "první bod",
                "druhý bod"
            ]
        );
        for step in [1, 2, 3, 7] {
            assert_eq!(feed(t, step), whole, "po {step} znacích");
        }
    }

    #[test]
    fn reply_fits_what_was_said() {
        for t in ["Vytvoř mi novou složku.", "Goleme, najdi ty faktury.", "Můžeš mi prosím otevřít ten soubor?", "Oprav to.", "Please run the tests."] {
            assert_eq!(reply(t), Some(Reply::Task), "{t}");
        }
        for t in ["Proč?", "Jak otevřít ten soubor?", "Kolik je sedm krát osm?", "Je mi dneska nějak smutno.", "Udělal jsem včera velkou chybu.", "Opravdu to takhle funguje?", "Řekni mi něco o Praze.", "What should I write there?"] {
            assert_eq!(reply(t), Some(Reply::Think), "{t}");
        }
        for t in ["", "Ahoj.", "Dobré ráno, Goleme.", "Díky, to mi hodně pomohlo.", "Stop.", "Ano."] {
            assert_eq!(reply(t), None, "{t}");
        }
    }

    #[test]
    fn only_sentence_is_spoken_at_the_end_of_line() {
        let mut s = Sentences::default();
        assert!(s.push("Dvě a půl hodiny mají 150 minut.").is_empty());
        assert_eq!(s.push("\n"), ["Dvě a půl hodiny mají 150 minut."]);
        assert!(s.push("Je to 56.").is_empty());
        assert_eq!(s.push("\n"), ["Je to 56."]);
        assert!(s.finish().is_empty());
    }

    #[test]
    fn long_first_sentence_is_cut_where_one_breathes() {
        let mut s = Sentences::default();
        let text = "Protože sluneční světlo se v atmosféře rozptyluje na molekulách vzduchu a modré nejvíc. Konec věty.";
        let mut out = vec![];
        for c in text.chars() {
            out.extend(s.push(&c.to_string()));
        }
        out.extend(s.finish());
        assert_eq!(
            out,
            ["Protože sluneční světlo se,", "v atmosféře rozptyluje na molekulách vzduchu a modré nejvíc.", "Konec věty."]
        );
    }

    #[test]
    fn first_sentence_comes_out_before_the_end() {
        let mut s = Sentences::default();
        assert!(
            s.push("Opravil jsem chybu ve sčítání.").is_empty(),
            "může přijít cokoli"
        );
        assert_eq!(s.push(" Testy"), ["Opravil jsem chybu ve sčítání."]);
        let long = "Tohle je velmi dlouhé souvětí, které pokračuje dál a dál bez tečky, protože model rád píše, ".repeat(3);
        let mut s = Sentences::default();
        assert!(
            !s.push(&long).is_empty(),
            "dlouhé souvětí se rozdělí na čárce"
        );
    }

    #[test]
    fn code_and_tables_are_not_read() {
        let t = "Spusť tohle v konzoli:\n```bash\ncargo test --workspace\n```\nPak je hotovo.\n\n| A | B |\n|---|---|\n| 1 | 2 |\n";
        for step in [1, 5, 1000] {
            assert_eq!(
                feed(t, step),
                [
                    "Spusť tohle v konzoli:",
                    "Ukázka kódu je v chatu.",
                    "Pak je hotovo.",
                    "A, B",
                    "1, 2"
                ],
                "{step}"
            );
        }
    }

    #[test]
    fn markdown_to_speech() {
        assert_eq!(
            spoken("## **Výsledek**: [dokumentace](https://example.com/a) 🎉"),
            "Výsledek: dokumentace"
        );
        assert_eq!(
            spoken("Viz https://example.com/x (nové)."),
            "Viz odkaz v chatu, nové."
        );
        assert_eq!(
            spoken("`golem_store` má 85 % a 47 °C"),
            "golem store má 85 procent a 47 stupňů"
        );
        assert_eq!(
            spoken("Vím z paměti [m:348279], že máš kočku."),
            "Vím z paměti, že máš kočku."
        );
        assert_eq!(spoken("---"), "");
    }

    #[test]
    fn misheard_name_is_fixed() {
        for (heard, right) in [
            ("Voleme, řekni mi příběh.", "Goleme, řekni mi příběh."),
            ("Voláme, slyšíme se.", "Goleme, slyšíme se."),
            ("Goláme. Slyšíme se.", "Goleme. Slyšíme se."),
            ("Hej, voleme, vypni mikrofon!", "Hej, Goleme, vypni mikrofon!"),
            ("Říkal jsem koleme.", "Říkal jsem Goleme."),
            // skutečná slova zůstanou
            ("Voláme záchranku.", "Voláme záchranku."),
            ("Zítra voláme, dnes ne.", "Zítra voláme, dnes ne."),
            ("Kolem domu, vole, nechoď.", "Kolem domu, vole, nechoď."),
            ("O golemovi", "O golemovi"),
        ] {
            assert_eq!(fix_name(heard), right);
        }
        assert_eq!(addressed(&fix_name("Volám, nový chat.")), Some("nový chat."));
    }

    #[test]
    fn commands_only_from_whole_sentence() {
        assert_eq!(command("Stop."), Some(Command::Stop));
        assert_eq!(command("Goleme, nový chat!"), Some(Command::NewChat));
        assert_eq!(command("Ano, povoluji."), Some(Command::Yes));
        assert_eq!(
            command("Přepni na kodéra"),
            Some(Command::Persona {
                name: "kodera".into()
            })
        );
        assert_eq!(command("Zastaw se."), Some(Command::Stop));
        assert_eq!(command("Ne, nepovoluji."), Some(Command::No));
        // „ah no“ je česky ano, anglicky ne → nic se nepovolí
        assert_eq!(command("Ah no."), None);
        assert_eq!(command("No."), None);
        assert_eq!(command("Yes, allow it."), Some(Command::Yes));
        assert_eq!(command("Don't allow it."), Some(Command::No));
        assert_eq!(command("Ano, ale nejdřív spusť testy"), None);
        assert_eq!(command("Stop tomu, co dělá ten skript"), None);
        assert_eq!(
            command("Otevři paměť"),
            Some(Command::Open { view: "memory" })
        );
    }

    #[test]
    fn consent_forgives_mishearing_but_never_a_doubt() {
        for t in [
            "Povoluji.", "Povoluje, povoluje.", "Povolují.", "To potvrď, souhlasím.", "Potvrzuji.", "Jo, jasně.",
            "Poholuji.", "Goleme, pomaluji.", "Voleme, povoluji!", "Ano ano, povoluju to.", "Tak jo, povol to prosím.", "Yes, please.",
        ] {
            assert_eq!(consent(t), Some(true), "{t}");
        }
        for t in ["Ne.", "Nepovolují.", "Nepovoluji.", "Nepovolil to.", "Ne, nedělej to.", "Goleme, zamítám.", "Ne ne ne.", "Don't allow it."] {
            assert_eq!(consent(t), Some(false), "{t}");
        }
        // vlastní otázka Golema z reproduktoru, ano i ne naráz, podmínka, cizí věta
        for t in [
            "Řekni povoluji, nebo zamítám.", "Povoluji, zamítám.", "Ano, ale nejdřív spusť testy.", "Povoluji až zítra.",
            "Ah no.", "No.", "Dobře.", "Mm-hmm.", "Stop.", "Sou vacinho.", "", "Povolil bych to.", "Do it.", "Potřebuji.", "Pokračuj.", "Popisuje to.", "Pane, povoluji ne.",
        ] {
            assert_eq!(consent(t), None, "{t}");
        }
    }

    #[test]
    fn wake_word() {
        assert_eq!(addressed("Goleme, spusť testy."), Some("spusť testy."));
        assert_eq!(addressed("Hej Golem! Jak se máš?"), Some("Jak se máš?"));
        assert_eq!(addressed("Golem"), Some(""));
        assert_eq!(addressed("Včera jsem četl o golemovi"), None);
    }
}
