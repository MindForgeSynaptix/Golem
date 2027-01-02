//! Pojistky smyčky agenta pro malý lokální model (eval/reports/F2-hermes-pruzkum.md):
//!
//! - **B – konec tahu**: odpověď bez nástroje, která jen ohlásí akci („teď spustím testy“), je
//!   prázdná, obsahuje jen uvažování nebo má `finish_reason=tool_calls` bez volání → agent dostane
//!   výzvu pokračovat ([`stall_kind`]). Konec po změně kódu bez spuštění/testu nebo s otevřenými
//!   úkoly v `todo` → výzva ověřit/dokončit ([`verify_note`]). Každá výzva má limit za běh, aby
//!   se agent nikdy nezasekl.
//! - **E – smyčky**: [`LoopGuard`] nejdřív varuje (poznámka k výsledku nástroje), teprve potom
//!   zastaví; neúspěšný `shell` (červené testy) není „stejná chyba“; opakovaný byte-identický
//!   výsledek čtení se nahradí odkazem; cyklus A,B,A,B se ohlásí.
//! - **H – brána plánu**: první zápis kódového souboru vyžaduje plán v `todo` ([`plan_gate`]).

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};

use golem_tools::todo::{TodoItem, TodoStatus};
use golem_types::ToolCall;

/// Nastavení pojistek (`[agent.guards]` v `config/golem.toml`).
#[derive(Debug, Clone)]
pub struct Guards {
    /// Kolikrát za běh vrátit agenta, který skončil slibem / prázdnou odpovědí.
    pub stall_nudges: u32,
    /// Nepustit konec po změně kódu bez spuštění/testu nebo s otevřenými úkoly.
    pub verify_on_stop: bool,
    pub verify_nudges: u32,
    /// Před prvním zápisem kódového souboru vyžadovat plán v `todo`.
    pub plan_gate: bool,
    pub plan_min_items: usize,
    /// Stejné volání (nástroj + argumenty): varování / zastavení.
    pub same_call_warn: u32,
    pub same_call_stop: u32,
    /// Stejná chyba nástroje (mimo `shell`): varování / zastavení.
    pub same_error_warn: u32,
    pub same_error_stop: u32,
    /// Přechodná chyba spojení s modelem (přerušený stream, server se restartuje): kolikrát
    /// tah modelu zopakovat a první prodleva v ms (dál se zdvojnásobuje, nejvýš
    /// `MAX_MODEL_RETRY_DELAY_MS`). Výchozí 5× = 2 + 4 + 8 + 16 + 30 s, déle než načtení modelu.
    pub model_retries: u32,
    pub model_retry_delay_ms: u64,
}

/// Strop prodlevy mezi opakováními tahu modelu.
pub const MAX_MODEL_RETRY_DELAY_MS: u64 = 30_000;

impl Default for Guards {
    fn default() -> Self {
        Self {
            stall_nudges: 2,
            verify_on_stop: true,
            verify_nudges: 2,
            plan_gate: true,
            plan_min_items: 3,
            same_call_warn: 3,
            same_call_stop: 5,
            same_error_warn: 2,
            same_error_stop: 4,
            model_retries: 5,
            model_retry_delay_ms: 2000,
        }
    }
}

impl Guards {
    /// Bez pojistek konce tahu a brány plánu (testy se skriptovaným modelem); hlídač smyček
    /// zůstává s původními limity, opakování tahu po chybě spojení bez prodlevy.
    pub fn off() -> Self {
        Self {
            stall_nudges: 0,
            verify_on_stop: false,
            verify_nudges: 0,
            plan_gate: false,
            model_retry_delay_ms: 0,
            ..Self::default()
        }
    }

    /// Subagent dostává úzce vymezený úkol od hlavního agenta – bez brány plánu.
    pub fn for_subagent(&self) -> Self {
        Self {
            plan_gate: false,
            ..self.clone()
        }
    }
}

// ---------------------------------------------------------------- B: konec tahu

/// Proč odpověď bez volání nástroje nevypadá jako konec práce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stall {
    /// Prázdná odpověď.
    Empty,
    /// Jen uvažování, žádný text ani volání.
    ReasoningOnly,
    /// `finish_reason=tool_calls`, ale volání se ztratilo.
    DroppedCall,
    /// Text končí ohlášením akce („teď spustím testy:“).
    Announced,
}

impl Stall {
    pub fn as_str(self) -> &'static str {
        match self {
            Stall::Empty => "empty",
            Stall::ReasoningOnly => "reasoning_only",
            Stall::DroppedCall => "dropped_call",
            Stall::Announced => "announced",
        }
    }

    /// Výzva, která se vloží do historie jako zpráva uživatele.
    pub fn note(self) -> &'static str {
        match self {
            Stall::Empty => {
                "[runtime] Tvoje odpověď byla prázdná. Pokračuj v práci voláním nástroje; \
                 když je úloha hotová, napiš závěrečné shrnutí."
            }
            Stall::ReasoningOnly => {
                "[runtime] Odpověď obsahovala jen přemýšlení – bez textu a bez volání nástroje. \
                 Už nepřemýšlej: zavolej potřebný nástroj, nebo napiš závěrečnou odpověď."
            }
            Stall::DroppedCall => {
                "[runtime] Ohlásil jsi volání nástroje, ale žádné nepřišlo. Pošli to volání teď."
            }
            Stall::Announced => {
                "[runtime] Napsal jsi, co uděláš, ale nezavolal jsi nástroj – odpověď bez nástroje \
                 ukončuje práci. Proveď to teď voláním nástroje. Pokud je úloha opravdu hotová, \
                 napiš závěrečné shrnutí (co je hotové a ověřené)."
            }
        }
    }
}

/// Odpověď bez volání nástroje, která nevypadá jako konec práce.
pub fn stall_kind(text: &str, reasoning: &str, finish: &str) -> Option<Stall> {
    if finish == "tool_calls" {
        return Some(Stall::DroppedCall);
    }
    if text.trim().is_empty() {
        return Some(if reasoning.trim().is_empty() {
            Stall::Empty
        } else {
            Stall::ReasoningOnly
        });
    }
    announces_action(text).then_some(Stall::Announced)
}

/// Slovesa v 1. osobě, kterými model ohlašuje svůj další krok.
const ACTION_VERBS: &[&str] = &[
    "spustím",
    "spouštím",
    "pustím",
    "ověřím",
    "ověřuji",
    "ověřuju",
    "zkontroluji",
    "zkontroluju",
    "kontroluji",
    "podívám",
    "opravím",
    "opravuji",
    "upravím",
    "upravuji",
    "přidám",
    "napíšu",
    "vytvořím",
    "otestuji",
    "otestuju",
    "projdu",
    "přečtu",
    "nainstaluji",
    "zkusím",
    "provedu",
    "doplním",
    "smažu",
    "přepíšu",
    "commitnu",
    "zjistím",
    "prověřím",
    "aktualizuji",
    "implementuji",
    "pokračuji",
    "pokračuju",
    "jdu",
    "zapíšu",
    "spočítám",
];

/// Úvod věty, který ohlašuje akci (anglicky stačí sám).
const INTENT_STARTS_EN: &[&str] = &[
    "let me",
    "let's",
    "i'll",
    "i will",
    "i'm going to",
    "i am going to",
    "now i",
    "next, i",
    "next i",
];
const INTENT_STARTS_CS: &[&str] = &[
    "teď",
    "nyní",
    "nejdřív",
    "nejprve",
    "hned",
    "dále",
    "pak",
    "potom",
    "ještě",
    "nakonec",
];

/// Poslední řádek textu ohlašuje akci, kterou model neprovedl (bez otázky na uživatele).
pub fn announces_action(text: &str) -> bool {
    let Some(line) = text.lines().map(str::trim).rfind(|l| !l.is_empty()) else {
        return false;
    };
    let line = line
        .trim_start_matches(['#', '>', '-', '*', ' ', '_'])
        .trim_end_matches(['*', '_', ' '])
        .to_lowercase();
    // poslední věta řádku („Soubor je hotový. Teď spustím testy.“)
    let body = line.trim_end_matches(['.', '!', ' ']);
    let line = match body.rfind(['.', '!']) {
        Some(i) if body[i + 1..].starts_with(' ') => line[i + 1..].trim().to_string(),
        _ => line.clone(),
    };
    if line.contains('?') || line.chars().count() > 300 {
        return false;
    }
    let words: Vec<&str> = line
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .collect();
    let has_verb = words.iter().any(|w| ACTION_VERBS.contains(w));
    let ends_open = line.ends_with(':') || line.ends_with('…') || line.ends_with("...");
    if INTENT_STARTS_EN.iter().any(|s| line.starts_with(s)) {
        return true;
    }
    let starts_cs = words.first().is_some_and(|w| INTENT_STARTS_CS.contains(w));
    (starts_cs && has_verb) || (ends_open && has_verb)
}

/// Soubor s kódem (jeho změna vyžaduje spuštění nebo test). Konfigurace a dokumentace ne.
pub fn is_code_path(path: &str) -> bool {
    const EXT: &[&str] = &[
        "py", "rs", "js", "mjs", "cjs", "ts", "tsx", "jsx", "go", "java", "kt", "c", "h", "cc",
        "cpp", "hpp", "cs", "rb", "php", "swift", "scala", "lua", "sh", "ps1", "bat", "html",
        "htm", "css", "scss", "vue", "svelte", "sql", "r", "dart", "zig",
    ];
    std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXT.contains(&e.to_ascii_lowercase().as_str()))
}

/// Soubor, který se zkouší otevřením stránky v prohlížeči.
pub fn is_page_part(path: &str) -> bool {
    std::path::Path::new(path).extension().and_then(|e| e.to_str()).is_some_and(|e| {
        ["html", "htm", "css", "scss", "js", "mjs", "ts", "tsx", "jsx", "vue", "svelte"].contains(&e.to_ascii_lowercase().as_str())
    })
}

/// Adresa stránky z projektu nebo ze serveru na tomto počítači.
pub fn is_own_address(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    let rest = u.strip_prefix("http://").or_else(|| u.strip_prefix("https://"));
    match rest {
        Some(r) => {
            let host = r.split(['/', '?', '#']).next().unwrap_or("");
            let name = if host.starts_with('[') { host.split(']').next().unwrap_or("") } else { host.split(':').next().unwrap_or("") };
            matches!(name, "localhost" | "127.0.0.1" | "[::1")
        }
        None => !u.is_empty(),
    }
}

/// Příkaz shellu, který kód spouští nebo testuje (důkaz ověření po změně). Text v uvozovkách
/// (zpráva commitu, argument `-c`) se nepočítá; spustitelný soubor musí být na místě příkazu.
pub fn is_verify_command(command: &str) -> bool {
    static QUOTED: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#""[^"]*"|'[^']*'"#).expect("regex uvozovek")
    });
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"(?i)(?:^|[\s;&|(])(?:pytest|python3?|py|node|deno|bun|npx|pnpm|yarn|make|ctest|jest|",
            r"vitest|mvn|gradle|ruby|php|java|tsc|gcc|g\+\+|clang|rustc)(?:\.exe)?(?:\s|$)",
            r"|\bcargo\s+(?:test|run|check|build|clippy)\b|\bnpm\s+(?:test|run|start|t)\b",
            r"|\bgo\s+(?:test|run|build|vet)\b|\bdotnet\s+(?:test|run|build)\b",
            r"|\bbash\s+\S+\.sh\b|-file\s+\S+\.ps1\b",
            r"|(?:^|[;&|]\s*)(?:&\s*)?\.?[/\\]?[\w./\\-]+\.(?:ps1|sh|bat|cmd|exe)\b",
            r"|(?:^|[;&|]\s*)\.[/\\]\S",
        ))
        .expect("regex ověření")
    });
    RE.is_match(&QUOTED.replace_all(command, " "))
}

/// Výzva před koncem: změněný kód bez spuštění/testu a otevřené úkoly v `todo`.
pub fn verify_note(unverified_file: Option<&str>, todos: &[TodoItem]) -> Option<String> {
    let open: Vec<&TodoItem> = todos
        .iter()
        .filter(|t| matches!(t.status, TodoStatus::Pending | TodoStatus::InProgress))
        .collect();
    if unverified_file.is_none() && open.is_empty() {
        return None;
    }
    let mut note = String::from("[runtime] Ještě nekonči.");
    if let Some(file) = unverified_file {
        note.push_str(&format!(
            " Od poslední změny kódu ({file}) neproběhlo žádné spuštění ani test. Spusť testy nebo \
             program, přečti výsledek a porovnej ho s každým bodem zadání; chyby oprav. Když \
             ověřit opravdu nejde, napiš v závěru proč."
        ));
    }
    if !open.is_empty() {
        note.push_str(" V seznamu `todo` zůstaly nedokončené položky:");
        for t in open.iter().take(12) {
            note.push_str(&format!("\n- {}", t.text));
        }
        note.push_str(
            "\nDokonči je a označ `done`, nebo je označ `cancelled` a v závěru napiš proč.",
        );
    }
    Some(note)
}

/// Poznámka k nové zprávě, když předchozí úkol chatu neskončil (přerušený běh nebo otevřené kroky
/// v `todo`). Bez ní se model k rozdělané práci z historie vracel sám, i když uživatel chtěl
/// něco jiného. Jeden odstavec: `user_prompt_text` ho ze zprávy zase odřízne.
pub fn leftover_note(interrupted: bool, todos: &[TodoItem]) -> Option<String> {
    let open: Vec<&TodoItem> = todos
        .iter()
        .filter(|t| matches!(t.status, TodoStatus::Pending | TodoStatus::InProgress))
        .collect();
    if !interrupted && open.is_empty() {
        return None;
    }
    let mut note = String::from(
        "[runtime] Předchozí úkol v tomhle chatu zůstal nedokončený. Když na něj zpráva níže navazuje \
         (třeba „pokračuj“ nebo oprava postupu), pokračuj v něm. Když chce něco jiného, je to nový \
         samostatný úkol: splň ho celý a stejně důkladně jako v novém chatu a k předchozímu úkolu se \
         nevracej, ani vedle toho.",
    );
    if !open.is_empty() {
        note.push_str(
            " Seznam kroků je teď prázdný; když budeš pokračovat, zapiš ho znovu do `todo`. Zbývalo:",
        );
        for t in open.iter().take(12) {
            note.push_str(&format!("\n- {}", t.text.replace('\n', " ")));
        }
    }
    Some(note)
}

// ---------------------------------------------------------------- H: brána plánu

/// Brána plánu před prvním zápisem kódového souboru: `Err(zpráva)` = zápis neprovést.
/// Nikdy neblokuje natrvalo: krátký plán vrátí jen jednou, prázdný nejvýš dvakrát.
pub fn plan_gate(todos: &[TodoItem], min_items: usize, blocks_so_far: u32) -> Result<(), String> {
    let n = todos.len();
    if n >= min_items || (n > 0 && blocks_so_far >= 1) || blocks_so_far >= 2 {
        return Ok(());
    }
    let format = "Každá položka ve tvaru „požadavek – hotovo, když: konkrétní kontrola“; poslední \
                  položka je ověření (spustit testy/program a porovnat se zadáním).";
    Err(if n == 0 {
        format!(
            "ZATÍM NEZAPSÁNO: před prvním zápisem kódu si založ plán. Tvoje další akce musí být \
             volání nástroje `todo` s aspoň {min_items} položkami (ne plán v textu). {format} \
             Potom zápis zopakuj."
        )
    } else {
        format!(
            "ZATÍM NEZAPSÁNO: plán v `todo` má jen {n} položk{} – rozepiš ho aspoň na \
             {min_items} kontrolovatelné kroky (nástroj `todo`, celý seznam). {format} Potom zápis \
             zopakuj.",
            if n == 1 { "u" } else { "y" }
        )
    })
}

// ---------------------------------------------------------------- E: smyčky

/// Verdikt hlídače smyček k jednomu volání.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoopVerdict {
    Ok,
    /// Poznámka, která se připojí k výsledku nástroje.
    Warn(String),
    /// Agent je zaseknutý → zastavit a shrnout.
    Stop(String),
}

/// Hlídač zacyklení (nástupce `StuckDetector`): nejdřív varuje, pak zastaví.
#[derive(Debug, Default)]
pub struct LoopGuard {
    calls: HashMap<String, u32>,
    errors: HashMap<String, u32>,
    /// klíč volání → hash posledního výsledku (jen nástroje pro čtení)
    results: HashMap<String, u64>,
    recent: VecDeque<String>,
    cycle_warned: bool,
    /// kroky ve stránce, které už proběhly (střídání dvou stejných kliků pořád je smyčka)
    page_steps: std::collections::HashSet<String>,
}

/// Klíč všech příkazů, které jen vypíšou pevný text.
const IDLE_KEY: &str = "shell:(jen výpis textu)";

/// Příkaz, který jen vypíše pevný text (`echo "teď zavolám edit"`, `python -c "print('ok')"`). Nic nezjistí ani nezmění;
/// Inkling jich 2. 1. 2027 poslal přes deset za sebou místo úpravy souboru, pokaždé s jiným textem.
fn only_prints_text(command: &str) -> bool {
    fn literal(s: &str) -> bool {
        ['"', '\''].iter().any(|&q| {
            s.len() >= 2
                && s.strip_prefix(q)
                    .and_then(|r| r.strip_suffix(q))
                    .is_some_and(|r| !r.contains(q) && (q == '\'' || !r.contains(['$', '`', '%'])))
        })
    }
    let (head, rest) = command.trim().split_once(char::is_whitespace).unwrap_or((command.trim(), ""));
    let rest = rest.trim();
    match head.to_lowercase().as_str() {
        "echo" | "write-output" | "write-host" => {
            literal(rest) || !rest.contains(['"', '\'', '$', '`', '%', '(', '@', '|', ';', '&', '<', '>', '\n'])
        }
        "python" | "python3" | "py" => rest
            .strip_prefix("-c")
            .map(str::trim)
            .and_then(|r| r.strip_prefix('"')?.strip_suffix('"')?.trim().strip_prefix("print(")?.strip_suffix(')'))
            .is_some_and(|arg| arg.starts_with('\'') && literal(arg)),
        _ => false,
    }
}

fn call_key(call: &ToolCall) -> String {
    if call.name == "shell"
        && call.arguments.get("command").and_then(|c| c.as_str()).is_some_and(only_prints_text)
    {
        return IDLE_KEY.into();
    }
    format!("{}:{}", call.name, call.arguments)
}

/// Nástroje, které mění stránku v prohlížeči.
fn changes_page(tool: &str) -> bool {
    matches!(tool, "browser_open" | "browser_eval" | "browser_click" | "browser_type" | "browser_key")
}

/// Klíč volání, jehož výsledek závisí na stavu stránky.
fn is_page_call(key: &str) -> bool {
    let tool = key.split(':').next().unwrap_or("");
    tool == "browser_snapshot" || tool == "browser_click" || tool == "browser_key"
}

fn hash_text(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

impl LoopGuard {
    /// Úspěšná změna souboru: opakování téhož příkazu (testů) po opravě není smyčka a dřívější
    /// výsledky čtení už nemusí platit. Počítadlo stejných chyb zůstává.
    pub fn progress(&mut self) {
        self.calls.clear();
        self.results.clear();
        self.recent.clear();
        self.cycle_warned = false;
        self.page_steps.clear();
    }

    /// Byte-identický výsledek téhož čtení jako minule (≥ 512 znaků) → krátký odkaz místo
    /// opakování výstupu v kontextu. `None` = výsledek použít celý.
    pub fn dedup_read(
        &mut self,
        call: &ToolCall,
        read_only: bool,
        ok: bool,
        result: &str,
    ) -> Option<String> {
        if !read_only || !ok || result.len() < 512 {
            return None;
        }
        let h = hash_text(result);
        let key = call_key(call);
        if self.results.insert(key, h) == Some(h) {
            Some(format!(
                "[runtime] Výsledek je stejný jako u předchozího stejného volání {} – \
                 najdeš ho výše v historii. Neopakuj ho; pracuj s tím, co už máš.",
                call.name
            ))
        } else {
            None
        }
    }

    /// Zaznamená volání a jeho chybu (`None` = úspěch).
    pub fn observe(&mut self, g: &Guards, call: &ToolCall, error: Option<&str>) -> LoopVerdict {
        let key = call_key(call);
        // Nový krok ve stránce (jiný skript, adresa, prvek) ji změnil: další snímek nebo klik na [1]
        // pak není opakování, i když má stejné argumenty.
        if error.is_none() && changes_page(&call.name) && self.page_steps.insert(key.clone()) {
            self.calls.retain(|k, _| !is_page_call(k));
            self.recent.retain(|k| !is_page_call(k));
        }
        let idle = key == IDLE_KEY;
        let n = self.calls.entry(key.clone()).or_insert(0);
        *n += 1;
        // stejná klávesa se při zkoušení hry mačká opakovaně, smyčka je to až po mnoha stiscích
        let n = if call.name == "browser_key" { *n / 5 } else { *n };
        if idle && n >= g.same_call_stop {
            return LoopVerdict::Stop(format!("{n}× příkaz, který jen vypsal text, a žádná změna souboru"));
        }
        if n >= g.same_call_stop {
            return LoopVerdict::Stop(format!(
                "nástroj {} volán {n}× se stejnými argumenty",
                call.name
            ));
        }
        // neúspěšný shell (červené testy, chyba překladu) je běžná práce, ne „stejná chyba“
        let mut err_count = 0;
        if let Some(e) = error.filter(|_| call.name != "shell") {
            let short: String = e.chars().take(200).collect();
            let m = self.errors.entry(short).or_insert(0);
            *m += 1;
            err_count = *m;
            if err_count >= g.same_error_stop {
                return LoopVerdict::Stop(format!(
                    "stejná chyba {err_count}×: {}",
                    e.chars().take(120).collect::<String>()
                ));
            }
        }
        self.recent.push_back(key);
        if self.recent.len() > 8 {
            self.recent.pop_front();
        }
        if err_count >= g.same_error_warn {
            return LoopVerdict::Warn(format!(
                "[runtime] Tahle chyba se opakuje už {err_count}×. Stejný postup neopakuj: přečti \
                 chybu, ověř předpoklady (cesta, aktuální obsah souboru) a zkus jiný přístup."
            ));
        }
        if idle && n >= g.same_call_warn {
            return LoopVerdict::Warn(format!(
                "[runtime] Už {n}× jsi pustil příkaz, který jen vypsal text. Nic nezjistí ani nezmění. Příští volání musí být \
                 přímo nástroj, který potřebuješ: soubor upravíš přes `edit` nebo `write`, ne přes `shell`. Když je hotovo, \
                 napiš závěrečnou odpověď."
            ));
        }
        if n >= g.same_call_warn {
            return LoopVerdict::Warn(format!(
                "[runtime] Stejné volání {} se stejnými argumenty už {n}×. Neopakuj ho – změň \
                 argumenty, použij jiný nástroj, nebo pokračuj s tím, co už víš.",
                call.name
            ));
        }
        if !self.cycle_warned
            && let Some(p) = self.cycle_period()
        {
            self.cycle_warned = true;
            return LoopVerdict::Warn(format!(
                "[runtime] Posledních {} volání se opakuje v kruhu bez změny souborů. Zastav se, \
                 shrň si, co už víš, a zvol jiný další krok.",
                p * 2
            ));
        }
        LoopVerdict::Ok
    }

    /// Cyklus A,B / A,B,C / A,B,C,D zopakovaný dvakrát po sobě (alespoň dvě různá volání).
    fn cycle_period(&self) -> Option<usize> {
        let r: Vec<&String> = self.recent.iter().collect();
        (2..=4).find(|&p| {
            r.len() >= 2 * p && {
                let tail = &r[r.len() - 2 * p..];
                tail[..p] == tail[p..] && tail[..p].iter().any(|k| *k != tail[0])
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(name: &str, args: serde_json::Value) -> ToolCall {
        ToolCall {
            id: "1".into(),
            name: name.into(),
            arguments: args,
        }
    }

    #[test]
    fn stall_detection() {
        assert_eq!(stall_kind("", "", "stop"), Some(Stall::Empty));
        assert_eq!(stall_kind("  ", "hmm", "stop"), Some(Stall::ReasoningOnly));
        assert_eq!(stall_kind("x", "", "tool_calls"), Some(Stall::DroppedCall));
        for t in [
            "Soubor je připravený. Teď spustím testy.",
            "Opravil jsem funkci, nyní ověřím výstup:",
            "Let me run the tests now.",
            "Implementace hotová.\n\nNejdřív zkontroluji, že projdou testy…",
            "**Teď přidám test pro mezní případ.**",
        ] {
            assert_eq!(stall_kind(t, "", "stop"), Some(Stall::Announced), "{t}");
        }
        for t in [
            "Hotovo: funkce `slugify` je doplněná a všech 12 testů prochází.",
            "Mám ještě přidat testy pro prázdný vstup?",
            "Pokud chceš, upravím ještě README.",
            "Shrnutí:\n- opraveno\n- ověřeno testy (6 passed)",
        ] {
            assert_eq!(stall_kind(t, "", "stop"), None, "{t}");
        }
    }

    #[test]
    fn code_paths_and_verify_commands() {
        assert!(
            is_code_path("src/main.rs")
                && is_code_path("C:/x/app.PY")
                && is_code_path("index.html")
        );
        assert!(
            !is_code_path("README.md") && !is_code_path("config.json") && !is_code_path("Makefile")
        );
        for c in [
            "python -m pytest -q",
            "cargo test -p x",
            "npm test",
            "python wordfreq.py sample.txt --top 3",
            ".\\run.ps1",
            "./build.sh",
            "node app.js",
            "cd sub; python -m pytest",
            "py -3 main.py",
        ] {
            assert!(is_verify_command(c), "{c}");
        }
        for c in [
            "git status",
            "Get-Content a.py",
            "ls",
            "cat test.py",
            "type node.js",
            "git commit -m 'fix: python 3 kompatibilita'",
            "git add -A; git commit -m \"feat: py\"",
        ] {
            assert!(!is_verify_command(c), "{c}");
        }
    }

    #[test]
    fn opening_the_own_page_checks_page_files_only() {
        assert!(is_page_part("hra.html") && is_page_part("src/App.TSX") && !is_page_part("app.py"));
        for u in ["hra.html", "http://localhost:8123/a.html?v=6", "http://127.0.0.1/", "http://[::1]:80/"] {
            assert!(is_own_address(u), "{u}");
        }
        for u in ["https://seznam.cz", "http://localhost.evil.cz/", "http://127.0.0.1.evil.cz", ""] {
            assert!(!is_own_address(u), "{u}");
        }
    }

    #[test]
    fn verify_note_lists_open_todos() {
        let todos = vec![
            TodoItem {
                text: "a".into(),
                status: TodoStatus::Done,
            },
            TodoItem {
                text: "b – hotovo, když: test".into(),
                status: TodoStatus::Pending,
            },
            TodoItem {
                text: "c".into(),
                status: TodoStatus::Cancelled,
            },
        ];
        assert!(verify_note(None, &todos[..1]).is_none());
        let n = verify_note(Some("app.py"), &todos).unwrap();
        assert!(
            n.contains("app.py") && n.contains("- b – hotovo") && !n.contains("- c"),
            "{n}"
        );
        assert!(verify_note(None, &todos).unwrap().contains("nedokončené"));
    }

    #[test]
    fn leftover_note_only_for_unfinished_work() {
        let item = |text: &str, status| TodoItem { text: text.into(), status };
        let closed = [item("a", TodoStatus::Done), item("b", TodoStatus::Cancelled)];
        assert!(leftover_note(false, &[]).is_none() && leftover_note(false, &closed).is_none());
        let n = leftover_note(true, &closed).unwrap();
        assert!(!n.contains("todo") && !n.contains("\n"), "{n}");
        let n = leftover_note(false, &[item("a", TodoStatus::Done), item("c\n\nd", TodoStatus::Pending)]).unwrap();
        assert!(n.contains("- c  d") && !n.contains("- a") && !n.contains("\n\n"), "{n}");
    }

    #[test]
    fn plan_gate_never_blocks_forever() {
        let item = |t: &str| TodoItem {
            text: t.into(),
            status: TodoStatus::Pending,
        };
        assert!(plan_gate(&[], 3, 0).unwrap_err().contains("`todo`"));
        assert!(plan_gate(&[], 3, 1).is_err());
        assert!(plan_gate(&[], 3, 2).is_ok());
        let short = vec![item("a")];
        assert!(
            plan_gate(&short, 3, 0)
                .unwrap_err()
                .contains("jen 1 položku")
        );
        assert!(plan_gate(&short, 3, 1).is_ok());
        let full = vec![item("a"), item("b"), item("c")];
        assert!(plan_gate(&full, 3, 0).is_ok());
    }

    #[test]
    fn loop_guard_warns_before_stopping() {
        let g = Guards::default();
        let mut lg = LoopGuard::default();
        let read = call("read", json!({"path": "a.py"}));
        assert_eq!(lg.observe(&g, &read, None), LoopVerdict::Ok);
        assert_eq!(lg.observe(&g, &read, None), LoopVerdict::Ok);
        assert!(matches!(lg.observe(&g, &read, None), LoopVerdict::Warn(_)));
        assert!(matches!(lg.observe(&g, &read, None), LoopVerdict::Warn(_)));
        assert!(matches!(lg.observe(&g, &read, None), LoopVerdict::Stop(_)));

        // stejná chyba: varování na 2., stop na 4.; neúspěšný shell se nepočítá
        let mut lg = LoopGuard::default();
        let edit = |i: u32| call("edit", json!({"path": "a.py", "n": i}));
        assert_eq!(
            lg.observe(&g, &edit(1), Some("text nenalezen")),
            LoopVerdict::Ok
        );
        assert!(matches!(
            lg.observe(&g, &edit(2), Some("text nenalezen")),
            LoopVerdict::Warn(_)
        ));
        assert!(matches!(
            lg.observe(&g, &edit(3), Some("text nenalezen")),
            LoopVerdict::Warn(_)
        ));
        assert!(matches!(
            lg.observe(&g, &edit(4), Some("text nenalezen")),
            LoopVerdict::Stop(_)
        ));
        let mut lg = LoopGuard::default();
        for i in 0..6 {
            let v = lg.observe(
                &g,
                &call("shell", json!({"command": format!("pytest {i}")})),
                Some("exit code: 1"),
            );
            assert_eq!(v, LoopVerdict::Ok);
        }
    }

    #[test]
    fn loop_guard_progress_resets_and_cycles_warn_once() {
        let g = Guards::default();
        let mut lg = LoopGuard::default();
        let tests = call("shell", json!({"command": "python -m pytest -q"}));
        for _ in 0..10 {
            assert!(!matches!(
                lg.observe(&g, &tests, None),
                LoopVerdict::Stop(_)
            ));
            lg.progress();
        }
        let mut lg = LoopGuard::default();
        let a = call("read", json!({"path": "a"}));
        let b = call("grep", json!({"pattern": "x"}));
        assert_eq!(lg.observe(&g, &a, None), LoopVerdict::Ok);
        assert_eq!(lg.observe(&g, &b, None), LoopVerdict::Ok);
        assert_eq!(lg.observe(&g, &a, None), LoopVerdict::Ok);
        assert!(
            matches!(lg.observe(&g, &b, None), LoopVerdict::Warn(ref w) if w.contains("v kruhu"))
        );
    }

    /// Prázdné příkazy s pokaždé jiným textem jsou tatáž smyčka, i když mezi nimi model něco přečte.
    #[test]
    fn commands_that_only_print_text_are_one_loop() {
        for c in [
            "echo done",
            "echo \"this is wrong; calling edit\"",
            "Write-Output 'ok'",
            "echo",
            "python -c \"print('final check')\"",
        ] {
            assert!(only_prints_text(c), "{c}");
        }
        for c in [
            "echo $env:PATH",
            "echo \"$HOME\"",
            "echo %TEMP%",
            "echo ahoj > a.txt",
            "echo a; python hra.py",
            "echo (Get-Date)",
            "echo \"a\" | Set-Content \"b\"",
            "python -c \"import textutil; print('import ok')\"",
            "python -c \"print(len('abc'))\"",
            "python -c \"print('a' + str(f('b')))\"",
            "python test.py",
            "Get-Content a.py",
        ] {
            assert!(!only_prints_text(c), "{c}");
        }
        let g = Guards::default();
        let mut lg = LoopGuard::default();
        let sh = |c: String| call("shell", json!({"command": c}));
        for i in 1..=5 {
            let v = lg.observe(&g, &sh(format!("echo \"krok {i}\"")), None);
            match i {
                1 | 2 => assert_eq!(v, LoopVerdict::Ok),
                3 | 4 => assert!(matches!(v, LoopVerdict::Warn(ref w) if w.contains("`edit`")), "{i} {v:?}"),
                _ => assert!(matches!(v, LoopVerdict::Stop(_)), "{i} {v:?}"),
            }
            assert_eq!(lg.observe(&g, &sh(format!("python -m pytest t{i}.py")), None), LoopVerdict::Ok);
        }
        // po změně souboru se počítá znovu
        let mut lg = LoopGuard::default();
        for i in 0..9 {
            assert_eq!(lg.observe(&g, &sh(format!("echo {i}")), None), LoopVerdict::Ok);
            lg.progress();
        }
    }

    /// Snímek nebo klik na [1] po jiném skriptu či stránce není opakování (27. 12. 2026 kvůli tomu
    /// Golem skončil rozdělanou kontrolu hry); klikání bez jiné změny opakování je.
    #[test]
    fn page_steps_between_the_same_calls_are_progress() {
        let g = Guards::default();
        let snap = call("browser_snapshot", json!({"image": true}));
        let click = |i: u32| call("browser_click", json!({"ref": i}));
        let mut lg = LoopGuard::default();
        for i in 0..8 {
            let js = call("browser_eval", json!({"js": format!("krok({i})")}));
            for c in [&js, &snap, &click(1)] {
                assert_eq!(lg.observe(&g, c, None), LoopVerdict::Ok, "{i} {}", c.name);
            }
        }
        // tentýž skript dokola nic nového nepřináší
        let stops = |calls: &[ToolCall]| {
            let mut lg = LoopGuard::default();
            (0..8).any(|_| {
                calls
                    .iter()
                    .any(|c| matches!(lg.observe(&g, c, None), LoopVerdict::Stop(_)))
            })
        };
        let js = call("browser_eval", json!({"js": "stav()"}));
        assert!(stops(&[js, snap.clone()]));
        assert!(stops(&[click(1), snap.clone()]));
        assert!(stops(&[click(1), click(2)]));
        // neúspěšný krok stránku nezměnil
        let mut lg = LoopGuard::default();
        let mut last = LoopVerdict::Ok;
        for i in 0..5 {
            let js = call("browser_eval", json!({"js": format!("chyba({i})")}));
            lg.observe(&g, &js, Some(&format!("jiná chyba {i}")));
            last = lg.observe(&g, &snap, None);
        }
        assert!(matches!(last, LoopVerdict::Stop(_)));
    }

    #[test]
    fn identical_read_result_is_deduplicated() {
        let mut lg = LoopGuard::default();
        let read = call("read", json!({"path": "a.py"}));
        let big = "x".repeat(600);
        assert!(lg.dedup_read(&read, true, true, &big).is_none());
        assert!(lg.dedup_read(&read, true, true, &big).is_some());
        assert!(lg.dedup_read(&read, true, true, &"y".repeat(600)).is_none());
        assert!(lg.dedup_read(&read, true, true, "krátké").is_none());
        assert!(
            lg.dedup_read(&call("shell", json!({})), false, true, &big)
                .is_none()
        );
        lg.dedup_read(&read, true, true, &big);
        lg.progress();
        assert!(lg.dedup_read(&read, true, true, &big).is_none());
    }
}
