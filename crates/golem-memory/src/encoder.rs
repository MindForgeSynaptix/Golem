//! Enkodér NCM (docs/06 kap. 4): po běhu agenta, na pozadí, v pomocném slotu.
//!
//! 1. salience bez LLM – když v epizodě není nic, co stojí za zapamatování, model se nevolá,
//! 2. extrakce kandidátů modelem (`prompts/memory/extract.md`, JSON vynucený schématem),
//! 3. deduplikace (≥ `dedup_threshold` = posílit existující, `SqliteMemory::remember_with_vector`),
//! 4. pásmo 0,60–0,92 rozhodne model (`prompts/memory/relate.md`): parafráze → posílit,
//!    rozpor → nová nahradí starou (`supersedes`, `valid_to`), jiný fakt → nová vzpomínka,
//! 5. propojení: `temporal_next` v relaci, entity; redakce tajemství při zápisu.

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use golem_llm::{ChatRequest, Delta, LlmBackend};
use golem_types::{ContentPart, Message, ProfileName, Role};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::anyhow_like::Result;
use crate::store::{NewMemory, SqliteMemory, embed_text};
use crate::{MemoryKind, Valence};

const DEFAULT_EXTRACT: &str = include_str!("../../../prompts/memory/extract.md");
const DEFAULT_RELATE: &str = include_str!("../../../prompts/memory/relate.md");

/// Dolní hranice pásma, kde o vztahu k podobné vzpomínce rozhoduje model. Skutečné změny
/// („make check“ → „just test“) mají u Qwen3 podobnost 0,63–0,79 (eval/reports/F3-blok6).
pub const RELATION_BAND_LOW: f32 = 0.60;
/// Kolik nejpodobnějších vzpomínek se s novou porovná (volání modelu na kandidáta).
const RELATION_MAX: usize = 3;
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
    ]) {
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

fn relation_schema() -> Value {
    json!({
        "type": "object", "required": ["relation"], "additionalProperties": false,
        "properties": {"relation": {"enum": ["duplicate", "contradicts", "different"]}}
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
fn names_project(user_text: &str) -> bool {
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

    pub(crate) async fn ask_json(&self, prompt: String, schema: Value) -> Result<Value> {
        let req = ChatRequest {
            messages: vec![Message {
                role: Role::User,
                content: vec![ContentPart::Text { text: prompt }],
                tool_calls: vec![],
                tool_call_id: None,
                reasoning: None,
            }],
            tools: vec![],
            profile: ProfileName(self.profile.clone()),
            slot: self.slot,
            json_schema: Some(schema),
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
        let text = tokio::time::timeout(self.timeout, collect)
            .await
            .map_err(|_| "model neodpověděl včas")??;
        match serde_json::from_str(text.trim()) {
            Ok(v) => Ok(v),
            Err(_) => golem_llm::repair_json(&text)
                .ok_or_else(|| format!("neplatný JSON: {}", clip(&text, 200)).into()),
        }
    }

    pub async fn extract(&self, episode_text: &str) -> Result<Vec<Candidate>> {
        let prompt = render(&self.extract_prompt, &[("episode", episode_text)]);
        let v = self.ask_json(prompt, candidates_schema()).await?;
        let list: Vec<Candidate> = serde_json::from_value(v["candidates"].clone())?;
        Ok(list)
    }

    pub async fn relation(&self, new: &str, old: &str) -> Result<Relation> {
        let prompt = render(&self.relate_prompt, &[("new", new), ("old", old)]);
        let v = self.ask_json(prompt, relation_schema()).await?;
        Ok(match v["relation"].as_str() {
            Some("duplicate") => Relation::Duplicate,
            Some("contradicts") => Relation::Contradicts,
            _ => Relation::Different,
        })
    }

    /// Celý průchod jedné epizody. Bez signálů salience nic nevolá.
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
            return Ok(rep);
        }
        rep.llm_calls += 1;
        let cands = self.extract(&render_episode(ep)).await?;
        rep.candidates = cands.len();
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
            let mut m = NewMemory::new(kind, scope, c.content.trim());
            m.entities = c.entities.clone();
            m.importance = c.importance.clamp(0.0, 1.0);
            m.confidence = c.confidence.clamp(0.0, 1.0);
            m.valence = parse_valence(&c.valence);
            m.session_id = ep.session_id.clone();
            m.provenance =
                json!({"author": "agent", "source": "encoder", "session_id": ep.session_id});
            m.summary = situation(&ep.user_text);
            let content_vec = mem.embed_document(&m.content).await;
            let vec = match &m.summary {
                Some(_) => {
                    mem.embed_document(&embed_text(&m.content, m.summary.as_deref()))
                        .await
                }
                None => content_vec.clone(),
            };
            // podobné obsahem: nad prahem duplicita, v pásmu rozhodne model
            let mut replaces: Vec<String> = vec![];
            let mut known: Option<String> = None;
            if let (Some(cv), Some(v)) = (&content_vec, &vec) {
                let mut asked = 0;
                for (old, sim) in mem.similar_by_content(cv, v, RELATION_BAND_LOW).await? {
                    // změna obecného pravidla uživatele, kterou model označil za projektovou
                    let widens = kind == MemoryKind::Preference
                        && old.kind == "preference"
                        && old.scope == "user"
                        && scopes.persona.is_none()
                        && !names_project(&ep.user_text);
                    if !(widens || scopes.may_replace(&m.scope, &old.scope)) {
                        continue;
                    }
                    if sim >= mem.config().dedup_threshold && old.scope == m.scope {
                        mem.reinforce(&old.id, m.importance).await?;
                        rep.reinforced.push(old.id.clone());
                        known = Some(old.id);
                        break;
                    }
                    if asked == RELATION_MAX {
                        break;
                    }
                    asked += 1;
                    rep.llm_calls += 1;
                    match self.relation(&m.content, &old.content).await {
                        Ok(Relation::Duplicate) => {
                            mem.reinforce(&old.id, m.importance).await?;
                            rep.reinforced.push(old.id.clone());
                            known = Some(old.id);
                            break;
                        }
                        Ok(Relation::Contradicts) => {
                            if widens {
                                m.scope = old.scope.clone();
                            }
                            replaces.push(old.id);
                        }
                        Ok(Relation::Different) | Err(_) => {}
                    }
                }
            }
            if let Some(id) = known {
                // duplikát, už posílen; co nová vzpomínka vyvrátila, vyvrací i on
                for old in replaces {
                    mem.supersede(&old, &id).await?;
                    rep.superseded.push((old, id.clone()));
                }
                continue;
            }
            let new_id = mem.insert_redacted(m, vec).await?;
            for old in replaces {
                mem.supersede(&old, &new_id).await?;
                rep.superseded.push((old, new_id.clone()));
            }
            rep.created.push(new_id);
        }
        Ok(rep)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(
            render(DEFAULT_RELATE, &[("new", "N"), ("old", "O")]).contains("Stará: O\nNová: N")
        );
    }
}
