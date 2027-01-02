//! Enkodér NCM (docs/06 kap. 4): po běhu agenta, na pozadí, v pomocném slotu.
//!
//! 1. salience bez LLM – když v epizodě není nic, co stojí za zapamatování, model se nevolá,
//! 2. extrakce kandidátů modelem (`prompts/memory/extract.md`, JSON vynucený schématem),
//! 3. deduplikace (≥ `dedup_threshold` = posílit existující, `SqliteMemory::remember_with_vector`),
//! 4. podobné vzpomínky porovná model jedním voláním (`prompts/memory/relate.md`): parafráze →
//!    posílit, rozpor → nová nahradí starou (`supersedes`, `valid_to`) a převezme z ní, co dál
//!    platí, jiný fakt → nová vzpomínka,
//! 5. propojení: původní epizoda (`episodes.rs`), `temporal_next` v relaci, entity; redakce
//!    tajemství při zápisu.

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use golem_llm::{ChatRequest, Delta, LlmBackend};
use golem_types::{ContentPart, Message, ProfileName, Role};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::anyhow_like::Result;
use crate::records::Origin;
use crate::store::{NewMemory, NodeRow, SqliteMemory, embed_text};
use crate::text::{squash, value_tokens};
use crate::{MemoryKind, Valence};

const DEFAULT_EXTRACT: &str = include_str!("../../../prompts/memory/extract.md");
const DEFAULT_RELATE: &str = include_str!("../../../prompts/memory/relate.md");

/// Dolní hranice pásma, kde o vztahu k podobné vzpomínce rozhoduje model. Skutečné změny
/// („make check“ → „just test“) mají u Qwen3 podobnost 0,63–0,79 (eval/reports/F3-blok6), když
/// obě věty říkají i něco dalšího, jen 0,48 („npm“ → „pnpm“, F3-blok8).
pub const RELATION_BAND_LOW: f32 = 0.45;
/// Kolik nejpodobnějších vzpomínek se s novou porovná (jedním voláním modelu).
pub(crate) const RELATION_MAX: usize = 6;
/// Verze postupu zápisu: změna znamená, že starší stavby benchmarku neplatí.
pub const ENCODER_VERSION: u32 = 7;
/// Nejdelší sloučené znění po změně.
const MERGED_CHARS: usize = 600;
/// Nejvýš kandidátů z jedné epizody.
const MAX_CANDIDATES: usize = 6;
/// Nejvýš znaků epizody pro model.
const MAX_EPISODE_CHARS: usize = 8000;

/// Co agent v běhu dělal – vstup enkodéru (sestaví runtime po konci běhu).
#[derive(Debug, Clone, Default)]
pub struct Episode {
    pub session_id: Option<String>,
    /// Zpráva uživatele bez runtime bloků.
    pub user_text: String,
    /// Zprávy běhu (asistent, volání nástrojů, výsledky).
    pub messages: Vec<Message>,
    pub final_text: String,
    pub tool_errors: u32,
    /// Běh skončil normálně (ne chyba, ne přerušení).
    pub completed: bool,
    /// Agent měnil soubory nebo plnil úkoly.
    pub worked: bool,
    /// Texty z paměti, které agent v běhu dostal (odpověď, která je jen opakuje, se neukládá).
    pub recalled: Vec<String>,
}

/// Podobnost, od které se vzpomínka z projektu a obecná vzpomínka o uživateli porovnají
/// i bez společné hodnoty.
const CROSS_SCOPE_MIN: f32 = 0.6;

/// Může údaj z práce na projektu měnit obecný fakt o uživateli, nebo pravidlo uživatele údaj
/// projektu? Při nízké podobnosti jen když mluví o téže konkrétní věci (společná hodnota nebo
/// jméno). Jinak noční záloha databáze projektu zrušila „zálohy všech projektů jdou na NAS“
/// a pravidlo o délce lekcí se slilo s nastavením renderu, které tak skončilo v profilu.
///
/// `work` = údaj vzešel z práce na projektu. Projekt sám nestačí, ten má každá relace: sdělení
/// „Aktualizoval jsem na Fedoru 43“ mluví o uživateli, i když zaznělo ve složce projektu.
pub(crate) fn same_subject(
    work: bool,
    scope: &str,
    new: &str,
    old_scope: &str,
    old: &str,
    sim: f32,
) -> bool {
    let crosses =
        (work && old_scope == "user") || (scope == "user" && old_scope.starts_with("project:"));
    !crosses || sim >= CROSS_SCOPE_MIN || shares_value(new, old)
}

fn shares_value(a: &str, b: &str) -> bool {
    let b = value_tokens(b, true);
    value_tokens(a, true)
        .iter()
        .any(|t| b.contains(t) || b.iter().any(|o| same_name(t, o)))
}

/// Totéž jméno v jiném pádu („Fedora“ × „Fedoře“): společný začátek a jiná nejvýš dvě písmena.
fn same_name(a: &str, b: &str) -> bool {
    if ![a, b].iter().all(|w| w.chars().all(char::is_alphabetic)) {
        return false;
    }
    let common = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    common >= 4 && a.chars().count() <= common + 2 && b.chars().count() <= common + 2
}

/// Kam vzpomínky patří (persona / projekt / uživatel).
#[derive(Debug, Clone, Default)]
pub struct ScopePolicy {
    /// `project:<id>` aktivního projektu.
    pub project: Option<String>,
    /// `persona:<id>` – vše jde sem (persona s vlastní pamětí).
    pub persona: Option<String>,
}

impl ScopePolicy {
    pub fn scope_for(&self, kind: MemoryKind, hint: Option<&str>) -> String {
        if let Some(p) = &self.persona {
            return p.clone();
        }
        match (hint, kind) {
            (Some("user"), _) | (None, MemoryKind::Preference) => "user".into(),
            (Some("global"), _) => "global".into(),
            _ => self.project.clone().unwrap_or_else(|| "global".into()),
        }
    }

    /// Smí nová vzpomínka nahradit starou s jiným scope? Širší platnost nahradí i užší
    /// (nové pravidlo uživatele staré projektové), projektová výjimka obecné pravidlo neruší.
    pub fn may_replace(&self, new: &str, old: &str) -> bool {
        new == old
            || (matches!(new, "user" | "global")
                && self.persona.is_none()
                && self.recall_scopes().iter().any(|s| s == old))
    }

    /// Smí se nová vzpomínka porovnávat se starou (a případně ji nahradit)? Fakt je jen jeden,
    /// ať ho enkodér zařadil k projektu nebo k uživateli; projektová **preference** ale obecné
    /// pravidlo uživatele neruší, když uživatel mluví výslovně o projektu.
    pub(crate) fn comparable(
        &self,
        kind: MemoryKind,
        scope: &str,
        old: &NodeRow,
        names_project: bool,
    ) -> bool {
        if self.may_replace(scope, &old.scope) {
            return true;
        }
        self.persona.is_none()
            && old.scope == "user"
            && (old.kind != "preference" || (kind == MemoryKind::Preference && !names_project))
    }

    /// Scope pro vybavování od nejkonkrétnějšího.
    pub fn recall_scopes(&self) -> Vec<String> {
        match &self.persona {
            Some(p) => vec![p.clone()],
            None => self
                .project
                .iter()
                .cloned()
                .chain(["user".to_string(), "global".to_string()])
                .collect(),
        }
    }
}

/// Signály salience (docs/06 kap. 4 krok 1). Prázdné = model se nevolá.
pub fn salience(ep: &Episode) -> Vec<&'static str> {
    let user = ep.user_text.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| user.contains(w));
    let mut out = vec![];
    if has(&[
        "zapamatuj",
        "pamatuj si",
        "ulož si",
        "poznamenej si",
        "nezapomeň",
        "příště",
        "remember",
        "don't forget",
    ]) {
        out.push("explicitní žádost");
    }
    if has(&[
        "vždy ",
        "vždycky",
        "nikdy ",
        "radši",
        "preferuj",
        "nechci",
        "nepoužívej",
        "používej ",
        "always",
        "never",
        "prefer",
        "klidně",
        ", ne ",
        "pracuju od",
        "pracuji od",
    ]) || negative_imperative(&user)
    {
        out.push("preference");
    }
    if has(&[
        "není pravda",
        "je špatně",
        "mýlíš",
        "to není",
        "špatně jsi",
        "oprav se",
        "that's wrong",
    ]) {
        out.push("korekce");
    }
    // změna dřívějšího stavu (nová informace nahrazuje starou → rozpor se vzpomínkou)
    let fin = ep.final_text.to_lowercase();
    if has(&[
        "změna",
        "změnil",
        "od teď",
        "odteď",
        "od dneška",
        "už ne",
        "zrušil",
        "místo toho",
        "nově ",
        "přešli jsme",
        "from now on",
        "no longer",
        "changed",
    ]) || ["zastaral", "outdated"].iter().any(|w| fin.contains(w))
    {
        out.push("změna");
    }
    // rozhovor bez práce, který není otázka: uživatel něco sděluje („Aktualizoval jsem na …“,
    // „Balíčky spravuj přes …“). Co z toho stojí za zapamatování, rozhodne model.
    if out.is_empty() && ep.completed && !ep.worked && is_statement(ep) {
        out.push("sdělení");
    }
    if ep.tool_errors > 0 && ep.completed {
        out.push("chyba a oprava");
    }
    if ep.worked && ep.completed {
        out.push("dokončený úkol");
    }
    if ["rozhodl", "zvolil", "příčina", "příčinou", "root cause"]
        .iter()
        .any(|w| fin.contains(w))
    {
        out.push("rozhodnutí nebo příčina");
    }
    out
}

/// Oznamovací nebo rozkazovací zpráva bez použití nástrojů (ne otázka, ne pozdrav).
fn is_statement(ep: &Episode) -> bool {
    let t = ep.user_text.trim();
    !t.contains('?')
        && t.split_whitespace().count() >= 4
        && ep.messages.iter().all(|m| m.tool_calls.is_empty())
}

/// Zápor v rozkazovacím způsobu („neposílej“, „nespouštěj“, „nedávej“, „nepoužívej“): pokyn,
/// jak se chovat, i bez slov „vždy“ / „nikdy“ (blok 7: „neposílej mi notifikace“ prošlo bez zápisu).
fn negative_imperative(text: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric()).any(|w| {
        w.chars().count() >= 5
            && w.starts_with("ne")
            && ["ej", "ěj", "uj", "ij"].iter().any(|e| w.ends_with(e))
    })
}

pub(crate) fn clip(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        return s.to_string();
    }
    let head: String = s.chars().take(max).collect();
    format!("{head}…")
}

fn text_of(m: &Message) -> String {
    m.content
        .iter()
        .filter_map(|p| match p {
            ContentPart::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Epizoda jako text pro model: zpráva uživatele, kroky (zkrácené), závěr.
pub fn render_episode(ep: &Episode) -> String {
    let mut lines = vec![format!("Uživatel: {}", clip(&ep.user_text, 1500))];
    for m in &ep.messages {
        let text = text_of(m);
        match m.role {
            Role::Assistant => {
                if !text.trim().is_empty() {
                    lines.push(format!("Agent: {}", clip(&text, 600)));
                }
                for c in &m.tool_calls {
                    lines.push(format!(
                        "→ {} {}",
                        c.name,
                        clip(&c.arguments.to_string(), 200)
                    ));
                }
            }
            Role::Tool => {
                let status = if text.starts_with("CHYBA") || text.starts_with("ZAMÍTNUTO") {
                    "CHYBA"
                } else {
                    "výsledek"
                };
                let max = if status == "CHYBA" { 500 } else { 250 };
                lines.push(format!("← {status}: {}", clip(&text, max)));
            }
            Role::User => {
                let t = text.trim();
                if !t.is_empty() && !t.starts_with("[runtime]") && !t.starts_with("[hook]") {
                    lines.push(format!("Uživatel: {}", clip(t, 600)));
                }
            }
            Role::System => {}
        }
    }
    if !ep.final_text.trim().is_empty() {
        lines.push(format!("Agent (závěr): {}", clip(&ep.final_text, 1200)));
    }
    let all = lines.join("\n");
    let n = all.chars().count();
    if n <= MAX_EPISODE_CHARS {
        return all;
    }
    // začátek (zadání) a konec (výsledek) jsou nejcennější
    let head: String = all.chars().take(MAX_EPISODE_CHARS / 2).collect();
    let tail: String = all.chars().skip(n - MAX_EPISODE_CHARS / 2).collect();
    format!("{head}\n… [vynecháno] …\n{tail}")
}

/// Kandidát z extrakce (schemas/memory.schema.json → candidates).
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Candidate {
    pub kind: String,
    pub content: String,
    #[serde(default)]
    pub entities: Vec<String>,
    pub importance: f32,
    pub valence: String,
    pub confidence: f32,
    #[serde(default)]
    pub scope: Option<String>,
}

pub fn candidates_schema() -> Value {
    json!({
        "type": "object",
        "required": ["analysis", "candidates"],
        "additionalProperties": false,
        // analysis jde před candidates (klíče jsou podle abecedy): bez ní model často rovnou
        // zavřel prázdný seznam i u epizod, které stojí za zapamatování
        "properties": {"analysis": {"type": "string", "maxLength": 400}, "candidates": {"type": "array", "maxItems": MAX_CANDIDATES, "items": {
            "type": "object",
            "required": ["kind", "content", "importance", "valence", "confidence", "scope"],
            "additionalProperties": false,
            "properties": {
                "kind": {"enum": ["episodic", "semantic", "procedural", "preference", "entity"]},
                "content": {"type": "string"},
                "entities": {"type": "array", "items": {"type": "string"}},
                "importance": {"type": "number"},
                "valence": {"enum": ["success", "failure", "failure_fixed", "neutral"]},
                "confidence": {"type": "number"},
                "scope": {"enum": ["user", "project", "global"]}
            }
        }}}
    })
}

/// Klíče jdou podle abecedy: id, zdůvodnění, verdikt; sloučené znění až po verdiktech.
fn relations_schema(n: usize) -> Value {
    json!({
        "type": "object", "required": ["items", "merged"], "additionalProperties": false,
        "properties": {
            "items": {"type": "array", "minItems": n, "maxItems": n, "items": {
                "type": "object", "required": ["id", "reason", "relation"], "additionalProperties": false,
                "properties": {
                    "id": {"type": "integer"},
                    "reason": {"type": "string", "maxLength": 240},
                    "relation": {"enum": ["duplicate", "contradicts", "different"]}
                }
            }},
            "merged": {"type": "string", "maxLength": MERGED_CHARS}
        }
    })
}

/// Šablona bez úvodního komentáře `{# … #}`, s dosazenými proměnnými.
pub(crate) fn render(template: &str, vars: &[(&str, &str)]) -> String {
    let mut t = template.trim_start();
    if t.starts_with("{#")
        && let Some(end) = t.find("#}")
    {
        t = t[end + 2..].trim_start();
    }
    let mut out = t.to_string();
    for (k, v) in vars {
        out = out.replace(&format!("{{{{ {k} }}}}"), v);
    }
    out
}

/// Situace, ze které vzpomínka vznikla (začátek zprávy uživatele), do `summary`.
fn situation(user_text: &str) -> Option<String> {
    let t = user_text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!t.is_empty()).then(|| clip(&t, 240))
}

/// Mluví uživatel výslovně o tomto projektu? Pak je pravidlo výjimka, ne změna obecného.
pub(crate) fn names_project(user_text: &str) -> bool {
    let t = user_text.to_lowercase();
    ["projekt", "repozitář", "repu", "tady", "zde "]
        .iter()
        .any(|w| t.contains(w))
}

fn parse_valence(s: &str) -> Valence {
    match s {
        "success" => Valence::Success,
        "failure" => Valence::Failure,
        "failure_fixed" => Valence::FailureFixed,
        _ => Valence::Neutral,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    Duplicate,
    Contradicts,
    Different,
}

/// Co enkodér s epizodou udělal (event `memory.written`).
#[derive(Debug, Clone, Default)]
pub struct EncodeReport {
    pub signals: Vec<&'static str>,
    pub candidates: usize,
    pub created: Vec<String>,
    pub reinforced: Vec<String>,
    /// (stará, nová)
    pub superseded: Vec<(String, String)>,
    pub skipped: usize,
    pub llm_calls: u32,
    /// Běh bez vzpomínky uložený jako záznam rozhovoru (id, původ odpovědi).
    pub record: Option<(String, Origin)>,
    /// Nepovedená porovnání s podobnými vzpomínkami (dožene je konsolidace).
    pub errors: Vec<String>,
}

pub struct Encoder {
    llm: Arc<dyn LlmBackend>,
    profile: String,
    slot: Option<u32>,
    extract_prompt: String,
    relate_prompt: String,
    timeout: Duration,
}

impl Encoder {
    pub fn new(llm: Arc<dyn LlmBackend>, profile: impl Into<String>, slot: Option<u32>) -> Self {
        Self {
            llm,
            profile: profile.into(),
            slot,
            extract_prompt: DEFAULT_EXTRACT.into(),
            relate_prompt: DEFAULT_RELATE.into(),
            timeout: Duration::from_secs(180),
        }
    }

    /// Šablony z `prompts/memory/` (RSI je smí ladit bez překladu).
    pub fn with_prompts(mut self, extract: Option<String>, relate: Option<String>) -> Self {
        if let Some(e) = extract {
            self.extract_prompt = e;
        }
        if let Some(r) = relate {
            self.relate_prompt = r;
        }
        self
    }

    /// Odpověď ve tvaru `schema`. Engine, který ho neumí vynutit (Strata), dostane při chybě druhý
    /// pokus i s popisem tvaru.
    pub(crate) async fn ask_json(&self, prompt: String, schema: Value) -> Result<Value> {
        let say = |role, text: String| Message {
            role,
            content: vec![ContentPart::Text { text }],
            tool_calls: vec![],
            tool_call_id: None,
            reasoning: None,
        };
        let parse = |text: &str| serde_json::from_str(text.trim()).ok().or_else(|| golem_llm::repair_json(text));
        let wrong = |v: &Option<Value>| match v {
            Some(v) => golem_llm::check_schema(v, &schema).err(),
            None => Some("odpověď není JSON".into()),
        };
        let mut messages = vec![say(Role::User, prompt)];
        let text = self.ask(messages.clone(), &schema).await?;
        let first = parse(&text);
        let Some(why) = wrong(&first) else { return Ok(first.unwrap_or_default()) };
        messages.push(say(Role::Assistant, text.clone()));
        messages.push(say(
            Role::User,
            format!("Neplatná odpověď ({why}). Vrať ji znovu, jen jako JSON podle tohoto schématu, bez dalšího textu:\n{schema}"),
        ));
        let second = parse(&self.ask(messages, &schema).await?);
        match wrong(&second) {
            None => Ok(second.unwrap_or_default()),
            // z neúplné odpovědi se dá použít aspoň část
            Some(_) => first.or(second).ok_or_else(|| format!("neplatný JSON: {}", clip(&text, 200)).into()),
        }
    }

    async fn ask(&self, messages: Vec<Message>, schema: &Value) -> Result<String> {
        let req = ChatRequest {
            messages,
            tools: vec![],
            profile: ProfileName(self.profile.clone()),
            slot: self.slot,
            json_schema: Some(schema.clone()),
        };
        let collect = async {
            let mut stream = self.llm.chat_stream(req).await?;
            let mut text = String::new();
            while let Some(d) = stream.next().await {
                match d? {
                    Delta::Text(t) => text.push_str(&t),
                    Delta::Done => break,
                    _ => {}
                }
            }
            Ok::<_, golem_llm::LlmError>(text)
        };
        Ok(tokio::time::timeout(self.timeout, collect)
            .await
            .map_err(|_| "model neodpověděl včas")??)
    }

    pub async fn extract(&self, episode_text: &str) -> Result<Vec<Candidate>> {
        let prompt = render(&self.extract_prompt, &[("episode", episode_text)]);
        let v = self.ask_json(prompt, candidates_schema()).await?;
        let list: Vec<Candidate> = serde_json::from_value(v["candidates"].clone())?;
        Ok(list)
    }

    /// Vztah nové vzpomínky ke starším (stejné pořadí) a sloučené znění po změně.
    pub async fn relations(
        &self,
        new: &str,
        situation: &str,
        olds: &[String],
    ) -> Result<(Vec<Relation>, Option<String>)> {
        let list: Vec<String> = olds
            .iter()
            .enumerate()
            .map(|(i, o)| format!("[id {}] {}", i + 1, clip(&o.replace('\n', " "), 600)))
            .collect();
        let prompt = render(
            &self.relate_prompt,
            &[
                ("new", new),
                ("situation", situation),
                ("olds", &list.join("\n")),
            ],
        );
        let v = self.ask_json(prompt, relations_schema(olds.len())).await?;
        let mut out = vec![Relation::Different; olds.len()];
        for it in v["items"].as_array().into_iter().flatten() {
            let Some(i) = it["id"].as_u64().and_then(|i| (i as usize).checked_sub(1)) else {
                continue;
            };
            if let Some(slot) = out.get_mut(i) {
                *slot = match it["relation"].as_str() {
                    Some("duplicate") => Relation::Duplicate,
                    Some("contradicts") => Relation::Contradicts,
                    _ => Relation::Different,
                };
            }
        }
        let merged = v["merged"]
            .as_str()
            .map(str::trim)
            .filter(|m| m.chars().count() >= 12)
            .map(String::from);
        Ok((out, merged))
    }

    /// Celý průchod jedné epizody. Bez signálů salience model nevolá; běh, ze kterého nevznikne
    /// vzpomínka, může zůstat jako záznam rozhovoru (`records.rs`).
    pub async fn encode(
        &self,
        mem: &SqliteMemory,
        ep: &Episode,
        scopes: &ScopePolicy,
    ) -> Result<EncodeReport> {
        let mut rep = EncodeReport {
            signals: salience(ep),
            ..Default::default()
        };
        if rep.signals.is_empty() {
            rep.record = mem.store_record(ep, scopes, false).await?;
            return Ok(rep);
        }
        rep.llm_calls += 1;
        let cands = match self.extract(&render_episode(ep)).await {
            Ok(c) => c,
            Err(e) => {
                // model nedoběhl: zůstane aspoň doložený údaj z rozhovoru
                mem.store_record(ep, scopes, true).await?;
                return Err(e);
            }
        };
        rep.candidates = cands.len();
        let text = render_episode(ep);
        let mut episode: Option<String> = None;
        for c in cands.into_iter().take(MAX_CANDIDATES) {
            let Some(kind) = MemoryKind::parse(&c.kind) else {
                rep.skipped += 1;
                continue;
            };
            if c.confidence < 0.5 || c.importance < 0.2 || c.content.trim().chars().count() < 12 {
                rep.skipped += 1;
                continue;
            }
            let scope = scopes.scope_for(kind, c.scope.as_deref());
            let mut m = NewMemory::new(kind, scope, strip_foreign(c.content.trim(), &text));
            m.entities = c.entities.clone();
            m.importance = c.importance.clamp(0.0, 1.0);
            m.confidence = c.confidence.clamp(0.0, 1.0);
            m.valence = parse_valence(&c.valence);
            m.session_id = ep.session_id.clone();
            m.provenance = json!({"author": "agent", "source": "encoder",
                                  "session_id": ep.session_id, "compared": true});
            m.summary = situation(&ep.user_text);
            let id = self.settle(mem, m, ep, scopes, &mut rep).await?;
            // původní znění ke vzpomínce (i k posílené: nový rozhovor může mít další údaje)
            if episode.is_none() {
                episode = mem
                    .store_episode(ep.session_id.as_deref(), &text)
                    .await
                    .ok();
            }
            if let Some(e) = &episode {
                mem.link_episode(&id, e).await?;
            }
        }
        if rep.created.is_empty() && rep.reinforced.is_empty() {
            rep.record = mem.store_record(ep, scopes, true).await?;
        }
        Ok(rep)
    }

    /// Zařadí kandidáta: posílí existující, nebo zapíše novou vzpomínku a nahradí ty, které už
    /// neplatí. Vrací id vzpomínky, která údaj nese.
    async fn settle(
        &self,
        mem: &SqliteMemory,
        mut m: NewMemory,
        ep: &Episode,
        scopes: &ScopePolicy,
        rep: &mut EncodeReport,
    ) -> Result<String> {
        let content_vec = mem.embed_document(&m.content).await;
        let mut vec = match &m.summary {
            Some(_) => {
                mem.embed_document(&embed_text(&m.content, m.summary.as_deref()))
                    .await
            }
            None => content_vec.clone(),
        };
        let mut replaces: Vec<String> = vec![];
        let mut known: Option<String> = None;
        if let (Some(cv), Some(v)) = (&content_vec, &vec) {
            let mut near: Vec<NodeRow> = vec![];
            for (old, sim) in mem.similar_by_content(cv, v, RELATION_BAND_LOW).await? {
                if !scopes.comparable(m.kind, &m.scope, &old, names_project(&ep.user_text))
                    || !same_subject(
                        ep.worked,
                        &m.scope,
                        &m.content,
                        &old.scope,
                        &old.content,
                        sim,
                    )
                {
                    continue;
                }
                // skoro stejný text a stejné hodnoty = duplicita bez modelu; jiná hodnota
                // („port 8020“ → „port 8035“) je změna, i když jsou si věty hodně podobné
                if sim >= mem.config().dedup_threshold
                    && old.scope == m.scope
                    && value_tokens(&m.content, false) == value_tokens(&old.content, false)
                {
                    known.get_or_insert(old.id);
                    continue;
                }
                near.push(old);
            }
            near.truncate(RELATION_MAX);
            if !near.is_empty() {
                rep.llm_calls += 1;
                let olds: Vec<String> = near.iter().map(|o| o.content.clone()).collect();
                let sit = m.summary.clone().unwrap_or_default();
                match self.relations(&m.content, &sit, &olds).await {
                    Ok((rels, merged)) => {
                        let mut changed: Vec<&NodeRow> = vec![];
                        for (old, rel) in near.iter().zip(rels) {
                            match rel {
                                Relation::Duplicate => {
                                    known.get_or_insert(old.id.clone());
                                }
                                Relation::Contradicts => changed.push(old),
                                Relation::Different => {}
                            }
                        }
                        replaces = changed.iter().map(|o| o.id.clone()).collect();
                        // širší platnost staré vzpomínky se změnou neztratí
                        if let Some(o) = changed.iter().find(|o| o.scope == "user") {
                            m.scope = o.scope.clone();
                        }
                        m.pinned = changed.iter().any(|o| o.pinned);
                        // sloučené znění jen z toho, co v některé ze vzpomínek opravdu stojí
                        if known.is_none()
                            && !changed.is_empty()
                            && let Some(t) = merged
                            && grounded(
                                &t,
                                &m.content,
                                &sit,
                                &changed
                                    .iter()
                                    .map(|o| o.content.as_str())
                                    .collect::<Vec<_>>(),
                            )
                        {
                            for o in &changed {
                                m.importance = m.importance.max(o.importance as f32);
                            }
                            m.content =
                                strip_foreign(&t, &format!("{}{}", m.content, olds.join(" ")));
                            vec = mem
                                .embed_document(&embed_text(&m.content, m.summary.as_deref()))
                                .await;
                        }
                    }
                    Err(e) => {
                        m.provenance["compared"] = json!(false);
                        rep.errors.push(format!("porovnání: {e}"));
                    }
                }
            }
        }
        let id = match known {
            Some(id) => {
                mem.reinforce(&id, m.importance).await?;
                rep.reinforced.push(id.clone());
                id
            }
            None => {
                let id = mem.insert_redacted(m, vec).await?;
                rep.created.push(id.clone());
                id
            }
        };
        for old in replaces.into_iter().filter(|o| *o != id) {
            mem.supersede(&old, &id).await?;
            rep.superseded.push((old, id.clone()));
        }
        Ok(id)
    }
}

/// Model občas vloží do české věty slovo v čínštině („Uživatel要求: …“). Znaky východoasijských
/// písem, které v epizodě nejsou, se vypustí.
fn strip_foreign(text: &str, source: &str) -> String {
    let cjk = |c: char| matches!(c, '\u{3000}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}' | '\u{ff00}'..='\u{ffef}');
    if !text.contains(cjk) || source.contains(cjk) {
        return text.to_string();
    }
    let t: String = text.chars().map(|c| if cjk(c) { ' ' } else { c }).collect();
    let mut t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    for p in [",", ".", ":", ";"] {
        t = t.replace(&format!(" {p}"), p);
    }
    t
}

/// Sloučené znění smí obsahovat jen hodnoty z nové a nahrazovaných vzpomínek a musí nést
/// všechny hodnoty, které přinesla až ta nová. Hodnotu, kterou má i stará, může vynechat: nová ji
/// často jen zmiňuje jako zrušenou („port 5433 se už nepoužívá“).
fn grounded(merged: &str, new: &str, situation: &str, olds: &[&str]) -> bool {
    let mut source = squash(new);
    source.push_str(&squash(situation));
    for o in olds {
        source.push_str(&squash(o));
    }
    let old: String = olds.iter().map(|o| squash(o)).collect();
    let text = squash(merged);
    let values: Vec<String> = value_tokens(new, false)
        .iter()
        .map(|t| squash(t))
        .filter(|t| !t.contains("[skryto"))
        .collect();
    value_tokens(merged, false)
        .iter()
        .all(|t| source.contains(&squash(t)))
        && values
            .iter()
            .all(|t| text.contains(t) || old.contains(t.as_str()))
        && (values.is_empty() || values.iter().any(|t| text.contains(t)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_fact_needs_shared_subject() {
        let nas = "Zálohy projektů se ukládají na NAS cestu \\\\nas\\projekty.";
        assert!(!shares_value(
            "Databáze PostgreSQL se zálohuje každou noc ve 2:30 do D:\\zalohy\\sklad.",
            nas
        ));
        assert!(shares_value("Zálohy na NAS jsou zrušené.", nas));

        let rule = "Lekce nesmí být delší než 12 minut.";
        let render = "Pro render lekcí se používá enkodér h264_nvenc s CQ 23.";
        let p = "project:kurz";
        assert!(!same_subject(true, "user", rule, p, render, 0.5));
        assert!(!same_subject(true, p, render, "user", rule, 0.5));
        assert!(same_subject(true, "user", rule, p, render, 0.7));
        assert!(same_subject(true, p, rule, p, render, 0.5));

        // sdělení uživatele mění fakt o uživateli, i když relace běží v projektu
        let old = "Pracovní stanice: 64 GB RAM, operační systém Fedora 41.";
        assert!(same_subject(
            false,
            "user",
            "Systém je aktuální.",
            "user",
            old,
            0.5
        ));
        assert!(shares_value("Uživatel má na počítači Fedoru 43.", old));
        assert!(shares_value("Systém běží na Fedoře 43.", old));
        assert!(!shares_value("Editor je Neovim.", "Terminál je Netlify."));
    }

    #[test]
    fn merged_text_must_be_grounded() {
        let old = ["Projekt je na FastAPI, databáze PostgreSQL 16 běží na portu 5433."];
        let new =
            "Databáze běží na portu 5432, port 5433 se už nepoužívá, zálohy jdou do D:\\zalohy.";
        let ok = |m: &str| grounded(m, new, "", &old);
        assert!(ok(
            "Projekt je na FastAPI, PostgreSQL 16 na portu 5432, zálohy v D:\\zalohy."
        ));
        assert!(
            !ok("Projekt je na FastAPI, PostgreSQL 16 na portu 5433."),
            "chybí nový údaj"
        );
        assert!(
            !ok("PostgreSQL 17 na portu 5432, zálohy v D:\\zalohy."),
            "vymyšlená verze"
        );
    }

    #[test]
    fn foreign_script_is_stripped() {
        assert_eq!(
            strip_foreign("Uživatel要求: před commitem spustit testy.", "Spusť testy."),
            "Uživatel: před commitem spustit testy."
        );
        let same = "Název složky je 要求.";
        assert_eq!(strip_foreign(same, same), same);
        assert_eq!(
            strip_foreign("a  .b", ""),
            "a  .b",
            "bez cizího písma beze změny"
        );
    }

    #[test]
    fn salience_and_scopes() {
        let ep = Episode {
            user_text: "Ahoj, jak se máš?".into(),
            completed: true,
            ..Default::default()
        };
        assert!(salience(&ep).is_empty(), "pozdrav nestojí za zapamatování");
        let ep = Episode {
            user_text: "Zapamatuj si, že commity píšu česky.".into(),
            ..Default::default()
        };
        assert_eq!(salience(&ep), ["explicitní žádost"]);
        let ep = Episode {
            user_text: "Oprav testy".into(),
            tool_errors: 2,
            worked: true,
            completed: true,
            ..Default::default()
        };
        assert_eq!(salience(&ep), ["chyba a oprava", "dokončený úkol"]);
        let ep = Episode {
            user_text: "Pozor, make check jsme zrušili, od dneška just test.".into(),
            completed: true,
            ..Default::default()
        };
        assert_eq!(salience(&ep), ["změna"]);
        // pokyny bez „vždy/nikdy“: zápor v rozkazu, „X, ne Y“, „klidně …“, pracovní doba
        for text in [
            "Pracuju od 8 do 16, potom mi s prací neposílej notifikace.",
            "Nástroje instaluj přes winget, ne přes Chocolatey.",
            "Notifikace mi klidně posílej až do 18:00.",
            "Docker Desktop nespouštěj, kontejnery mám v Podmanu.",
        ] {
            let ep = Episode {
                user_text: text.into(),
                ..Default::default()
            };
            assert_eq!(salience(&ep), ["preference"], "{text}");
        }
        for text in [
            "Nejdřív oprav testy",
            "Nemůžu najít soubor",
            "Kolik je 15 % z 2400?",
        ] {
            let ep = Episode {
                user_text: text.into(),
                ..Default::default()
            };
            assert!(salience(&ep).is_empty(), "{text}");
        }

        let s = ScopePolicy {
            project: Some("project:golem".into()),
            persona: None,
        };
        assert_eq!(s.scope_for(MemoryKind::Preference, None), "user");
        assert_eq!(
            s.scope_for(MemoryKind::Procedural, Some("project")),
            "project:golem"
        );
        assert_eq!(s.scope_for(MemoryKind::Semantic, Some("global")), "global");
        assert_eq!(s.recall_scopes(), ["project:golem", "user", "global"]);
        assert!(names_project("V tomhle projektu piš komentáře anglicky."));
        assert!(!names_project("Commity od teď anglicky."));
        assert!(s.may_replace("user", "project:golem"));
        assert!(!s.may_replace("project:golem", "user"));
        assert!(!s.may_replace("user", "project:jiny"));
        let p = ScopePolicy {
            project: Some("project:golem".into()),
            persona: Some("persona:vypravec".into()),
        };
        assert_eq!(
            p.scope_for(MemoryKind::Preference, Some("user")),
            "persona:vypravec"
        );
        assert_eq!(p.recall_scopes(), ["persona:vypravec"]);
    }

    #[test]
    fn episode_rendering_and_templates() {
        let ep = Episode {
            user_text: "Oprav build".into(),
            messages: vec![
                Message {
                    role: Role::Assistant,
                    content: vec![],
                    tool_calls: vec![golem_types::ToolCall {
                        id: "1".into(),
                        name: "shell".into(),
                        arguments: json!({"command": "cargo build"}),
                    }],
                    tool_call_id: None,
                    reasoning: None,
                },
                Message {
                    role: Role::Tool,
                    content: vec![ContentPart::Text {
                        text: "CHYBA: LNK1104 nelze otevřít golem.exe".into(),
                    }],
                    tool_calls: vec![],
                    tool_call_id: Some("1".into()),
                    reasoning: None,
                },
                Message {
                    role: Role::User,
                    content: vec![ContentPart::Text {
                        text: "[runtime] poznámka".into(),
                    }],
                    tool_calls: vec![],
                    tool_call_id: None,
                    reasoning: None,
                },
            ],
            final_text: "Příčinou byl běžící démon.".into(),
            ..Default::default()
        };
        let t = render_episode(&ep);
        assert!(t.contains("→ shell {\"command\":\"cargo build\"}"), "{t}");
        assert!(t.contains("← CHYBA: CHYBA: LNK1104"));
        assert!(!t.contains("[runtime]"));
        assert!(t.ends_with("Agent (závěr): Příčinou byl běžící démon."));
        let r = render("{# komentář #}\nA {{ episode }} B", &[("episode", "x")]);
        assert_eq!(r, "A x B");
        assert!(
            render(DEFAULT_EXTRACT, &[("episode", "EP")])
                .trim_end()
                .ends_with("EP")
        );
        let relate = render(
            DEFAULT_RELATE,
            &[("new", "N"), ("situation", "S"), ("olds", "[id 1] O")],
        );
        assert!(relate.contains("Nová: N\n") && relate.contains("Starší:\n[id 1] O\n"));
        assert!(!relate.contains("{{"));
    }
}
