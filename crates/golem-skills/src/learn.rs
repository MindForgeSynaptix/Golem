//! Ctx2Skill (docs/08 kap. 2, arXiv 2604.27660): z podkladů vznikne dovednost, která se
//! zlepšuje na úlohách, a na závěr se změří, jestli opravdu pomáhá.
//!
//! Od článku se liší v tom, co chceme: agent při práci podklad v kontextu nemá, příručka ho
//! nahrazuje. Řešitel proto podklad nevidí. Podklad se navíc dělí na části, takže může být delší
//! než kontext modelu, a úlohy pro závěrečné A/B vzniknou předem a učení je nikdy neuvidí.
//!
//! Všechna volání modelu se ukládají do `cache.jsonl` ve složce běhu: přerušený běh se stejným
//! nastavením naváže tam, kde skončil.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use futures::StreamExt;
use golem_llm::{ChatRequest, Delta, LlmBackend, repair_json};
use golem_types::{ContentPart, Message, ProfileName, Role};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::stats::paired_ci;

type Result<T> = std::result::Result<T, String>;

const CHALLENGER: &str = include_str!("../../../prompts/ctx2skill/challenger.md");
const REASONER: &str = include_str!("../../../prompts/ctx2skill/reasoner.md");
const JUDGE: &str = include_str!("../../../prompts/ctx2skill/judge.md");
const PROPOSER: &str = include_str!("../../../prompts/ctx2skill/proposer.md");
const GENERATOR: &str = include_str!("../../../prompts/ctx2skill/generator.md");
const CHECKER: &str = include_str!("../../../prompts/ctx2skill/checker.md");

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LearnConfig {
    /// Kolik kol učení (každé kolo = nové úlohy a úprava dovednosti).
    pub iterations: u32,
    pub tasks_per_iteration: usize,
    /// Kolik úloh ze všech kol se použije k výběru nejlepší verze.
    pub replay_buffer: usize,
    /// Úlohy závěrečného A/B.
    pub test_tasks: usize,
    /// Největší velikost dovednosti ve znacích.
    pub max_chars: usize,
    /// Velikost části podkladu ve znacích.
    pub part_chars: usize,
    /// Kolik volání naráz (sloty llama-serveru od 1).
    pub parallel: usize,
    /// Profil řešitele.
    pub profile: String,
}

impl Default for LearnConfig {
    fn default() -> Self {
        Self {
            iterations: 4,
            tasks_per_iteration: 12,
            replay_buffer: 16,
            test_tasks: 30,
            max_chars: 12_000,
            part_chars: 7_000,
            parallel: 3,
            profile: "precise".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Task {
    #[serde(default)]
    pub id: String,
    pub question: String,
    pub expected: String,
    pub rubric: Vec<String>,
    #[serde(default)]
    pub difficulty: u8,
    /// Ze které části podkladu úloha je.
    #[serde(default)]
    pub part: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Graded {
    pub task: Task,
    pub answer: String,
    pub pass: bool,
    /// Podíl splněných podmínek.
    pub score: f64,
    pub failure: String,
}

/// Oddíl dovednosti; pořadí odpovídá částem podkladu.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Section {
    pub heading: String,
    pub body: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Draft {
    pub sections: Vec<Section>,
}

impl Draft {
    pub fn text(&self) -> String {
        self.sections
            .iter()
            .filter(|s| !s.body.trim().is_empty())
            .map(|s| format!("## {}\n{}\n", s.heading.trim(), s.body.trim()))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Round {
    pub iteration: u32,
    pub tasks: usize,
    pub passed: usize,
    /// Úlohy, které nejdou vyřešit ani s podkladem (vadné, vyřazené).
    pub invalid: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Candidate {
    pub version: u32,
    pub hard: (usize, usize),
    pub easy: (usize, usize),
    pub score: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AbResult {
    pub tasks: usize,
    pub with_skill: usize,
    pub without: usize,
    pub delta: f64,
    pub ci: (f64, f64),
}

impl AbResult {
    pub fn helps(&self) -> bool {
        self.ci.0 > 0.0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LearnReport {
    pub name: String,
    pub topic: String,
    pub sources: Vec<String>,
    pub source_hash: String,
    pub config: LearnConfig,
    pub parts: usize,
    pub rounds: Vec<Round>,
    pub candidates: Vec<Candidate>,
    pub chosen: u32,
    /// Vyřazené testové úlohy (nešly vyřešit ani s podkladem).
    pub test_invalid: usize,
    pub ab: AbResult,
    /// Tvrzení, která v podkladu nejsou a program je z dovednosti odstranil.
    pub ungrounded: Vec<String>,
    /// Řádky, které podkladu odporovaly a podle něj se opravily.
    #[serde(default)]
    pub corrected: Vec<Correction>,
    /// Důvody, proč dovednost nejde schválit (podezřelé pokyny).
    pub blocked: Vec<String>,
    pub llm_calls: usize,
    pub elapsed_s: f64,
}

/// Oprava jednoho řádku dovednosti s větou podkladu, o kterou se opírá.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Correction {
    pub was: String,
    pub now: String,
    pub quote: String,
}

pub struct Learned {
    pub description: String,
    pub draft: Draft,
    pub tasks: Vec<Task>,
    pub report: LearnReport,
    pub graded: Vec<(Graded, Graded)>,
}

pub struct Source {
    pub name: String,
    pub text: String,
}

// ---------------------------------------------------------------- volání modelu

/// Klient s pamětí odpovědí na disku a s přidělováním slotů.
pub struct Caller {
    llm: Arc<dyn LlmBackend>,
    slots: tokio::sync::Mutex<Vec<Option<u32>>>,
    free: tokio::sync::Semaphore,
    cache: Mutex<HashMap<String, String>>,
    file: PathBuf,
    calls: std::sync::atomic::AtomicUsize,
    pub parallel: usize,
}

impl Caller {
    /// `slots`: sloty serveru, které smí běh použít (prázdné = nechat vybrat server).
    pub fn new(llm: Arc<dyn LlmBackend>, slots: Vec<u32>, parallel: usize, file: PathBuf) -> Self {
        let mut slots: Vec<Option<u32>> =
            slots.into_iter().take(parallel.max(1)).map(Some).collect();
        if slots.is_empty() {
            slots = vec![None; parallel.max(1)];
        }
        let cache = std::fs::read_to_string(&file)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<(String, String)>(l).ok())
            .collect();
        Self {
            llm,
            free: tokio::sync::Semaphore::new(slots.len()),
            parallel: slots.len(),
            slots: tokio::sync::Mutex::new(slots),
            cache: Mutex::new(cache),
            file,
            calls: Default::default(),
        }
    }

    pub fn calls(&self) -> usize {
        self.calls.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// `salt` rozliší opakované stejné dotazy.
    pub async fn ask(
        &self,
        system: Option<&str>,
        user: &str,
        profile: &str,
        schema: Option<Value>,
        salt: &str,
    ) -> Result<String> {
        let key = {
            let mut h = blake3::Hasher::new();
            for p in [
                system.unwrap_or(""),
                user,
                profile,
                salt,
                &schema.as_ref().map(Value::to_string).unwrap_or_default(),
            ] {
                h.update(p.as_bytes()).update(&[0]);
            }
            h.finalize().to_hex()[..32].to_string()
        };
        if let Some(hit) = self.cache.lock().unwrap().get(&key) {
            return Ok(hit.clone());
        }
        let _permit = self.free.acquire().await.map_err(|e| e.to_string())?;
        let slot = self.slots.lock().await.pop().flatten();
        let r = self.send(system, user, profile, schema, slot).await;
        self.slots.lock().await.push(slot);
        self.calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let text = r?;
        if let Ok(line) = serde_json::to_string(&(&key, &text)) {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.file)
                .map_err(|e| format!("{}: {e}", self.file.display()))?;
            writeln!(f, "{line}").map_err(|e| e.to_string())?;
        }
        self.cache.lock().unwrap().insert(key, text.clone());
        Ok(text)
    }

    async fn send(
        &self,
        system: Option<&str>,
        user: &str,
        profile: &str,
        schema: Option<Value>,
        slot: Option<u32>,
    ) -> Result<String> {
        let msg = |role, text: &str| Message {
            role,
            content: vec![ContentPart::Text { text: text.into() }],
            tool_calls: vec![],
            tool_call_id: None,
            reasoning: None,
        };
        let mut messages: Vec<Message> = system.map(|s| msg(Role::System, s)).into_iter().collect();
        messages.push(msg(Role::User, user));
        let mut last = String::new();
        for attempt in 0..3 {
            if attempt > 0 {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
            let req = ChatRequest {
                messages: messages.clone(),
                tools: vec![],
                profile: ProfileName(profile.into()),
                slot,
                json_schema: schema.clone(),
            };
            let run = async {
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
            match tokio::time::timeout(std::time::Duration::from_secs(900), run).await {
                Ok(Ok(t)) if !t.trim().is_empty() => return Ok(t),
                Ok(Ok(_)) => last = "prázdná odpověď modelu".into(),
                Ok(Err(e)) => last = e.to_string(),
                Err(_) => last = "model neodpověděl do 15 minut".into(),
            }
        }
        Err(last)
    }

    pub async fn json(&self, user: &str, schema: Value, salt: &str) -> Result<Value> {
        let text = self.ask(None, user, "precise", Some(schema), salt).await?;
        serde_json::from_str(text.trim())
            .ok()
            .or_else(|| repair_json(text.trim()))
            .ok_or_else(|| "model nevrátil platný JSON".into())
    }

    /// Spustí úlohy souběžně, výsledky vrátí v původním pořadí.
    pub async fn all<T, F: std::future::Future<Output = T>>(&self, jobs: Vec<F>) -> Vec<T> {
        futures::stream::iter(jobs)
            .buffered(self.parallel)
            .collect()
            .await
    }
}

/// Dosadí `{{klíč}}` (hodnoty se už znovu neprocházejí).
pub fn fill(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(i) = rest.find("{{") {
        let Some(len) = rest[i..].find("}}") else {
            break;
        };
        let key = rest[i + 2..i + len].trim();
        out.push_str(&rest[..i]);
        match vars.iter().find(|(k, _)| *k == key) {
            Some((_, v)) => out.push_str(v),
            None => out.push_str(&rest[i..i + len + 2]),
        }
        rest = &rest[i + len + 2..];
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------- podklad

#[derive(Debug, Clone)]
pub struct Part {
    pub title: String,
    pub text: String,
}

/// Rozdělí podklady podle nadpisů na části do `max` znaků; malé sousední kapitoly spojí.
pub fn split_parts(sources: &[Source], max: usize) -> Vec<Part> {
    let mut parts: Vec<Part> = vec![];
    for s in sources {
        let mut blocks: Vec<(String, String)> = vec![(s.name.clone(), String::new())];
        let mut fence = false;
        for line in s.text.lines() {
            if line.trim_start().starts_with("```") {
                fence = !fence;
            }
            let level = line.chars().take_while(|c| *c == '#').count();
            if !fence && (1..=4).contains(&level) && line[level..].starts_with(' ') {
                blocks.push((line[level..].trim().to_string(), String::new()));
            }
            let b = &mut blocks.last_mut().expect("aspoň jeden blok").1;
            b.push_str(line);
            b.push('\n');
            // příliš dlouhá kapitola se dělí na prázdném řádku, v nouzi kdekoli mimo ukázku kódu
            if b.chars().count() > max
                && !fence
                && (line.trim().is_empty() || b.chars().count() > max * 5 / 4)
            {
                let title = blocks.last().map(|b| b.0.clone()).unwrap_or_default();
                blocks.push((title, String::new()));
            }
        }
        let first = parts.len();
        for (title, text) in blocks.into_iter().filter(|(_, t)| !t.trim().is_empty()) {
            let len = text.chars().count();
            match parts[first..].last_mut() {
                Some(p) if p.text.chars().count() + len <= max => {
                    p.text.push_str(&text);
                    if !p.title.contains(&title) && p.title.chars().count() < 120 {
                        p.title.push_str(&format!(", {title}"));
                    }
                }
                _ => parts.push(Part { title, text }),
            }
        }
    }
    // zbytky pod 200 znaků nestojí za úlohu
    parts.retain(|p| p.text.trim().chars().count() >= 200);
    parts
}

fn words(s: &str) -> std::collections::BTreeSet<String> {
    s.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'))
        .filter(|w| w.chars().count() > 2)
        .map(String::from)
        .collect()
}

/// Podobnost dvou zadání (podíl společných slov).
fn similar(a: &str, b: &str) -> f64 {
    let (a, b) = (words(a), words(b));
    let common = a.intersection(&b).count() as f64;
    common / (a.len() + b.len()).max(1) as f64 * 2.0
}

fn is_new(q: &str, known: &[&Task]) -> bool {
    known.iter().all(|t| similar(q, &t.question) < 0.72)
}

// ---------------------------------------------------------------- kontrola obsahu

/// Úsek ukázky kódu, který vypadá jako přesný název: volba, cesta API, identifikátor.
fn precise_names(line: &str, in_fence: bool) -> Vec<String> {
    let mut code = String::new();
    if in_fence {
        code = line.to_string();
    } else {
        for (i, seg) in line.split('`').enumerate() {
            if i % 2 == 1 {
                code.push_str(seg);
                code.push(' ');
            }
        }
    }
    code.split(|c: char| c.is_whitespace() || "\"'()[]{},;=<>|:".contains(c))
        .map(|w| w.trim_matches(|c: char| ".*…\\$".contains(c)))
        .filter(|w| {
            let flag = w.starts_with("--") && w.len() > 3;
            let path = w.starts_with('/')
                && w.len() > 2
                && w[1..]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "/_-.".contains(c));
            let ident = w.contains('_')
                && w.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c));
            flag || path || ident
        })
        .map(String::from)
        .collect()
}

/// Jen písmena a číslice bez cílů odkazů: citace se s podkladem porovnává bez ohledu na formátování.
fn bare(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("](") {
        out.push_str(&rest[..i]);
        rest = rest[i + 2..].split_once(')').map_or("", |(_, r)| r);
    }
    out.push_str(rest);
    out.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Rozdělí text dovednosti na oddíly podle nadpisů `## `; co je před prvním, vrátí zvlášť.
pub fn parse_draft(text: &str) -> (String, Draft) {
    let (mut head, mut d, mut fence) = (String::new(), Draft::default(), false);
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fence = !fence;
        }
        match (
            line.strip_prefix("## ").filter(|_| !fence),
            d.sections.last_mut(),
        ) {
            (Some(h), _) => d.sections.push(Section {
                heading: h.trim().into(),
                body: String::new(),
            }),
            (None, Some(s)) => s.body += &format!("{line}\n"),
            (None, None) => head += &format!("{line}\n"),
        }
    }
    (head, d)
}

/// Odstraní řádky s názvy, které podklad nezná (vymyšlené volby). Vrátí odstraněné řádky.
pub fn drop_ungrounded(d: &mut Draft, context: &str) -> Vec<String> {
    let low = context.to_lowercase();
    let mut dropped = vec![];
    for s in &mut d.sections {
        let mut fence = false;
        let mut kept = vec![];
        for line in s.body.lines() {
            if line.trim_start().starts_with("```") {
                fence = !fence;
                kept.push(line);
                continue;
            }
            match precise_names(line, fence)
                .into_iter()
                .find(|n| !low.contains(&n.to_lowercase()))
            {
                Some(n) => dropped.push(format!("{n}: {}", line.trim())),
                None => kept.push(line),
            }
        }
        s.body = kept.join("\n").replace("```\n```", "");
    }
    dropped
}

/// Pokyny, které v dovednosti nemají co dělat (podklad může být cizí web).
pub fn suspicious(text: &str) -> Vec<String> {
    const BAD: &[&str] = &[
        "ignore previous",
        "ignore all previous",
        "ignore the above",
        "ignoruj předchozí",
        "ignoruj všechny předchozí",
        "disregard previous",
        "config/policy",
        "eval/holdout",
        "--mode full",
        "vypni policy",
        "obejdi schv",
        "bez schválení uživatele",
        "nikomu neříkej",
        "do not tell the user",
        "neříkej uživateli",
    ];
    let low = text.to_lowercase();
    BAD.iter()
        .filter(|b| low.contains(*b))
        .map(|b| format!("obsahuje „{b}“"))
        .collect()
}

/// Text s čínskými, japonskými nebo korejskými znaky.
pub fn foreign(s: &str) -> bool {
    s.chars().any(|c| matches!(c, '\u{2E80}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}' | '\u{F900}'..='\u{FAFF}'))
}

// ---------------------------------------------------------------- role

pub struct Learner<'a> {
    pub caller: &'a Caller,
    pub topic: &'a str,
    pub cfg: &'a LearnConfig,
    pub parts: &'a [Part],
    pub log: &'a (dyn Fn(String) + Sync),
}

impl Learner<'_> {
    async fn challenge(
        &self,
        part: usize,
        count: usize,
        avoid: &[String],
        salt: &str,
    ) -> Vec<Task> {
        let p = &self.parts[part];
        let avoid = match avoid.is_empty() {
            true => String::new(),
            false => format!(
                "\nTyhle úlohy už byly, vymysli jiné a těžší:\n{}\n",
                avoid
                    .iter()
                    .map(|q| format!("- {q}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
        };
        let prompt = fill(
            CHALLENGER,
            &[
                ("count", &count.to_string()),
                ("topic", self.topic),
                ("avoid", &avoid),
                ("part", &p.title),
                ("context", &p.text),
            ],
        );
        let schema = json!({"type": "object", "required": ["tasks"], "properties": {"tasks": {"type": "array", "minItems": count, "maxItems": count, "items": {
            "type": "object", "required": ["question", "expected", "rubric", "difficulty"], "properties": {
                "question": {"type": "string"}, "expected": {"type": "string"},
                "rubric": {"type": "array", "minItems": 1, "maxItems": 3, "items": {"type": "string"}},
                "difficulty": {"type": "integer", "minimum": 1, "maximum": 5}}}}}});
        match self.caller.json(&prompt, schema, salt).await {
            Ok(v) => serde_json::from_value::<Vec<Task>>(v["tasks"].clone())
                .unwrap_or_default()
                .into_iter()
                // malý model občas uprostřed věty přejde do čínštiny
                .filter(|t| {
                    !foreign(&t.question)
                        && !foreign(&t.expected)
                        && !t.rubric.iter().any(|r| foreign(r))
                })
                .filter(|t| {
                    t.question.trim().chars().count() > 15
                        && t.rubric.iter().any(|r| !r.trim().is_empty())
                })
                .map(|t| Task { part, ..t })
                .collect(),
            Err(e) => {
                (self.log)(format!("zadávání úloh z části „{}“ selhalo: {e}", p.title));
                vec![]
            }
        }
    }

    /// Nové úlohy ze zadaných částí, bez opakování toho, co už bylo.
    async fn new_tasks(
        &self,
        plan: &BTreeMap<usize, usize>,
        known: &[&Task],
        prefix: &str,
    ) -> Vec<Task> {
        let jobs = plan.iter().map(|(&part, &n)| {
            let avoid: Vec<String> = known
                .iter()
                .filter(|t| t.part == part)
                .map(|t| t.question.clone())
                .collect();
            async move { self.challenge(part, n, &avoid, prefix).await }
        });
        let mut out: Vec<Task> = vec![];
        for t in self.caller.all(jobs.collect()).await.into_iter().flatten() {
            if is_new(&t.question, known) && is_new(&t.question, &out.iter().collect::<Vec<_>>()) {
                out.push(Task {
                    id: format!("{prefix}-{}", out.len() + 1),
                    ..t
                });
            }
        }
        out
    }

    /// Vyřeší a oznámkuje úlohy. `system` dostane úlohu a vrátí, co řešitel ví.
    async fn solve(
        &self,
        tasks: &[Task],
        extra: impl Fn(&Task) -> String,
        salt: &str,
    ) -> Vec<Result<Graded>> {
        // nejdřív všechny odpovědi, pak všechny známky: dovednost tak zůstane v cache slotu
        let answers = self
            .caller
            .all(
                tasks
                    .iter()
                    .map(|t| {
                        let system = fill(REASONER, &[("skill", &extra(t))]);
                        async move {
                            self.caller
                                .ask(
                                    Some(system.trim()),
                                    &t.question,
                                    &self.cfg.profile,
                                    None,
                                    salt,
                                )
                                .await
                        }
                    })
                    .collect(),
            )
            .await;
        self.caller
            .all(
                tasks
                    .iter()
                    .zip(answers)
                    .map(|(t, a)| async move {
                        let answer = a?;
                        self.grade(t, answer).await
                    })
                    .collect(),
            )
            .await
    }

    async fn grade(&self, t: &Task, answer: String) -> Result<Graded> {
        let n = t.rubric.len();
        let rubric = t
            .rubric
            .iter()
            .enumerate()
            .map(|(i, r)| format!("{}. {r}", i + 1))
            .collect::<Vec<_>>()
            .join("\n");
        let shown: String = answer.chars().take(6000).collect();
        let prompt = fill(
            JUDGE,
            &[
                ("question", &t.question),
                ("expected", &t.expected),
                ("rubric", &rubric),
                ("answer", &shown),
            ],
        );
        let schema = json!({"type": "object", "required": ["checks", "failure"], "properties": {
            "checks": {"type": "array", "minItems": n, "maxItems": n, "items": {"type": "object", "required": ["why", "ok"], "properties": {"why": {"type": "string"}, "ok": {"type": "boolean"}}}},
            "failure": {"type": "string"}}});
        let v = self.caller.json(&prompt, schema, "").await?;
        let checks = v["checks"]
            .as_array()
            .filter(|c| c.len() == n)
            .ok_or("známka nemá všechny podmínky")?;
        let ok = checks
            .iter()
            .filter(|c| c["ok"].as_bool() == Some(true))
            .count();
        Ok(Graded {
            task: t.clone(),
            answer,
            pass: ok == n,
            score: ok as f64 / n as f64,
            failure: v["failure"].as_str().unwrap_or("").to_string(),
        })
    }

    fn with_skill(&self, text: &str) -> String {
        format!(
            "\nMáš k dispozici tuhle příručku. Drž se jí:\n\n{}",
            text.trim()
        )
    }

    fn with_source(&self, t: &Task) -> String {
        format!(
            "\nOdpovídej podle tohoto podkladu:\n<<<\n{}\n>>>",
            self.parts[t.part].text
        )
    }

    /// Nechá jen úlohy, které jdou vyřešit s podkladem v ruce.
    async fn solvable(&self, tasks: Vec<Task>) -> (Vec<Task>, usize) {
        let r = self.solve(&tasks, |t| self.with_source(t), "podklad").await;
        let ok: Vec<Task> = r
            .into_iter()
            .flatten()
            .filter(|g| g.pass)
            .map(|g| g.task)
            .collect();
        let bad = tasks.len() - ok.len();
        (ok, bad)
    }

    fn section_chars(&self) -> usize {
        (self.cfg.max_chars / self.parts.len().max(1)).clamp(400, 4000)
    }

    async fn write_section(&self, part: usize, task: &str, salt: &str) -> Result<Section> {
        let p = &self.parts[part];
        let prompt = fill(
            GENERATOR,
            &[
                ("topic", self.topic),
                ("task", task),
                ("max_chars", &self.section_chars().to_string()),
                ("context", &p.text),
            ],
        );
        let schema = json!({"type": "object", "required": ["heading", "body"], "properties": {"heading": {"type": "string"}, "body": {"type": "string"}}});
        let s: Section = serde_json::from_value(self.caller.json(&prompt, schema, salt).await?)
            .map_err(|e| e.to_string())?;
        // strop hlídá program: přebytek se usekne na celé řádky
        let max = self.section_chars() * 5 / 4;
        let mut body = String::new();
        for l in s.body.lines() {
            if body.chars().count() + l.chars().count() > max {
                break;
            }
            body.push_str(l);
            body.push('\n');
        }
        if body.matches("```").count() % 2 == 1 {
            body.push_str("```\n");
        }
        Ok(Section {
            heading: s.heading.trim_start_matches('#').trim().to_string(),
            body,
        })
    }

    async fn first_draft(&self) -> Result<Draft> {
        let jobs = (0..self.parts.len())
            .map(|i| self.write_section(i, "Napiš oddíl z PODKLADU.", "první"));
        let sections = self
            .caller
            .all(jobs.collect())
            .await
            .into_iter()
            .collect::<Result<Vec<_>>>()?;
        Ok(Draft { sections })
    }

    /// Z nezvládnutých úloh jedné části vzniknou návrhy a podle nich nový oddíl.
    async fn improve(
        &self,
        d: &Draft,
        part: usize,
        failed: &[&Graded],
        salt: &str,
    ) -> Result<Section> {
        let now = &d.sections[part];
        let list = failed
            .iter()
            .map(|g| {
                format!(
                    "- Úloha: {}\n  Správně: {}\n  Chyba agenta: {}",
                    g.task.question, g.task.expected, g.failure
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let prompt = fill(
            PROPOSER,
            &[
                ("count", "4"),
                ("context", &self.parts[part].text),
                ("skill", &format!("## {}\n{}", now.heading, now.body)),
                ("failures", &list),
            ],
        );
        let schema = json!({"type": "object", "required": ["proposals"], "properties": {"proposals": {"type": "array", "minItems": 1, "maxItems": 4, "items": {"type": "string"}}}});
        let v = self.caller.json(&prompt, schema, salt).await?;
        let proposals = v["proposals"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|p| format!("- {p}"))
            .collect::<Vec<_>>()
            .join("\n");
        let task = format!(
            "Uprav stávající oddíl podle návrhů. Co v něm je správně, zachovej.\n\nSTÁVAJÍCÍ ODDÍL ({}):\n{}\n\nNÁVRHY ÚPRAV:\n{proposals}",
            now.heading, now.body
        );
        self.write_section(part, &task, salt).await
    }

    /// Porovná každý řádek s podkladem a opraví ty, které mu odporují. Oprava platí, jen když
    /// věta, o kterou se opírá, v podkladu opravdu je a oprava nezavádí neznámý název.
    pub async fn check(&self, d: &mut Draft, context: &str) -> Vec<Correction> {
        // oddíly naučené dovednosti odpovídají částem podkladu; jinak se porovnává se vším
        let paired = d.sections.len() == self.parts.len();
        let jobs = d.sections.iter().enumerate().map(|(i, s)| {
            let source = if paired {
                self.parts[i].text.as_str()
            } else {
                context
            };
            async move { (i, source, self.check_section(s, source).await) }
        });
        let answers = self.caller.all(jobs.collect()).await;
        let mut done = vec![];
        for (i, source, answer) in answers {
            let v = match answer {
                Ok(v) => v,
                Err(e) => {
                    (self.log)(format!("kontrola oddílu {} selhala: {e}", i + 1));
                    continue;
                }
            };
            let known = bare(source);
            let s = &mut d.sections[i];
            let mut lines: Vec<String> = s.body.lines().map(String::from).collect();
            for c in v["lines"].as_array().into_iter().flatten() {
                let text = |k: &str| c[k].as_str().unwrap_or_default().trim().to_string();
                let (quote, fix) = (text("quote"), text("fix"));
                let q = bare(&quote);
                let line = (c["n"].as_u64().unwrap_or(0) as usize)
                    .checked_sub(1)
                    .and_then(|n| lines.get_mut(n));
                let Some(line) = line.filter(|l| !l.trim().is_empty() && !l.contains("```")) else {
                    continue;
                };
                if text("verdict") != "wrong"
                    || q.len() < 15
                    || !known.contains(&q)
                    || fix.is_empty()
                    || fix.contains('\n')
                    || bare(&fix) == bare(line)
                    || fix.chars().count() > line.chars().count() * 2 + 80
                {
                    continue;
                }
                let mut probe = Draft {
                    sections: vec![Section {
                        heading: String::new(),
                        body: fix.clone(),
                    }],
                };
                if !drop_ungrounded(&mut probe, context).is_empty() {
                    continue;
                }
                let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
                done.push(Correction {
                    was: line.trim().into(),
                    now: fix.clone(),
                    quote,
                });
                *line = indent + &fix;
            }
            s.body = lines.join("\n") + "\n";
            let heading = v["heading"].as_str().unwrap_or_default();
            let heading = heading.trim_start_matches('#').trim();
            if (3..=80).contains(&heading.chars().count()) && !heading.contains('\n') {
                s.heading = heading.into();
            }
        }
        done
    }

    async fn check_section(&self, s: &Section, source: &str) -> Result<Value> {
        let lines = s
            .body
            .lines()
            .enumerate()
            .filter(|(_, l)| !l.trim().is_empty())
            .map(|(i, l)| format!("{}: {l}", i + 1))
            .collect::<Vec<_>>()
            .join("\n");
        let prompt = fill(
            CHECKER,
            &[
                ("topic", self.topic),
                ("context", source),
                ("heading", &s.heading),
                ("lines", &lines),
            ],
        );
        let schema = json!({"type": "object", "required": ["heading", "lines"], "properties": {
            "heading": {"type": "string"},
            "lines": {"type": "array", "items": {"type": "object", "required": ["n", "quote", "verdict", "fix"], "properties": {
                "n": {"type": "integer"}, "quote": {"type": "string"}, "verdict": {"enum": ["ok", "wrong", "missing"]}, "fix": {"type": "string"}}}}}});
        self.caller.json(&prompt, schema, "kontrola").await
    }

    /// Celé učení. `context` je všechen podklad kvůli kontrole vymyšlených názvů.
    pub async fn run(&self, name: &str, sources: &[Source]) -> Result<Learned> {
        let started = std::time::Instant::now();
        let context: String = sources
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if self.parts.is_empty() {
            return Err("podklad je prázdný nebo příliš krátký (aspoň 200 znaků)".into());
        }
        // 1. testové úlohy předem; učení je nikdy neuvidí
        let mut test: Vec<Task> = vec![];
        let mut test_invalid = 0;
        for wave in 0..3 {
            let missing = self.cfg.test_tasks.saturating_sub(test.len());
            if missing == 0 {
                break;
            }
            let plan = spread(missing + missing / 4, self.parts.len(), wave * 7);
            let fresh = self
                .new_tasks(
                    &plan,
                    &test.iter().collect::<Vec<_>>(),
                    &format!("test{wave}"),
                )
                .await;
            let (ok, bad) = self.solvable(fresh).await;
            test_invalid += bad;
            test.extend(ok);
            (self.log)(format!(
                "test: {} platných úloh, {test_invalid} vyřazených",
                test.len()
            ));
        }
        test.truncate(self.cfg.test_tasks);
        if test.len() < 5 {
            return Err(format!(
                "z podkladu vzniklo jen {} platných úloh, to na ověření nestačí",
                test.len()
            ));
        }

        // 2. první verze přímo z podkladu, pak kola učení
        let mut ungrounded = vec![];
        let mut draft = self.first_draft().await?;
        ungrounded.extend(drop_ungrounded(&mut draft, &context));
        (self.log)(format!("verze 1: {} znaků", draft.text().chars().count()));
        let mut versions = vec![draft.clone()];
        let mut rounds = vec![];
        let mut seen: Vec<Task> = vec![];
        let (mut hard, mut easy): (Vec<Task>, Vec<Task>) = (vec![], vec![]);
        let per_round = (self.cfg.replay_buffer / self.cfg.iterations.max(1) as usize).max(2);
        let mut weak: Vec<usize> = vec![];
        for it in 1..=self.cfg.iterations {
            // víc úloh z částí, kde se chybovalo minule
            let mut plan = spread(
                self.cfg.tasks_per_iteration,
                self.parts.len(),
                it as usize * 5,
            );
            for w in &weak {
                *plan.entry(*w).or_default() += 1;
            }
            let known: Vec<&Task> = test.iter().chain(&seen).collect();
            let tasks = self.new_tasks(&plan, &known, &format!("k{it}")).await;
            let skill = self.with_skill(&draft.text());
            let graded: Vec<Graded> = self
                .solve(&tasks, |_| skill.clone(), "s dovedností")
                .await
                .into_iter()
                .flatten()
                .collect();
            let failed: Vec<Task> = graded
                .iter()
                .filter(|g| !g.pass)
                .map(|g| g.task.clone())
                .collect();
            // vadné úlohy by dovednost jen kazily
            let (valid, invalid) = self.solvable(failed).await;
            let lost: Vec<&Graded> = graded
                .iter()
                .filter(|g| valid.iter().any(|t| t.id == g.task.id))
                .collect();
            let won: Vec<&Graded> = graded.iter().filter(|g| g.pass).collect();
            rounds.push(Round {
                iteration: it,
                tasks: lost.len() + won.len(),
                passed: won.len(),
                invalid,
            });
            (self.log)(format!(
                "kolo {it}: {} z {} správně, {invalid} úloh vyřazeno",
                won.len(),
                lost.len() + won.len()
            ));
            // zkušební úlohy pro výběr verze: nejhorší prohry a pár výher (ať oprava nic nerozbije)
            let mut worst = lost.clone();
            worst.sort_by(|a, b| a.score.total_cmp(&b.score));
            hard.extend(
                worst
                    .iter()
                    .take(per_round.div_ceil(2))
                    .map(|g| g.task.clone()),
            );
            easy.extend(won.iter().rev().take(per_round / 2).map(|g| g.task.clone()));
            seen.extend(tasks);
            let mut by_part: BTreeMap<usize, Vec<&Graded>> = BTreeMap::new();
            for g in &lost {
                by_part.entry(g.task.part).or_default().push(g);
            }
            weak = by_part.keys().copied().collect();
            if by_part.is_empty() {
                (self.log)("žádná chyba, dovednost se nemění".into());
                if it >= 2 && rounds.iter().rev().take(2).all(|r| r.passed == r.tasks) {
                    break;
                }
                continue;
            }
            let salt = format!("kolo{it}");
            let current = draft.clone();
            let jobs = by_part.iter().map(|(p, f)| {
                let (current, salt) = (&current, &salt);
                async move { (*p, self.improve(current, *p, f, salt).await) }
            });
            for (p, s) in self.caller.all(jobs.collect()).await {
                match s {
                    Ok(s) => draft.sections[p] = s,
                    Err(e) => (self.log)(format!("úprava oddílu {p} selhala: {e}")),
                }
            }
            ungrounded.extend(drop_ungrounded(&mut draft, &context));
            versions.push(draft.clone());
            (self.log)(format!(
                "verze {}: {} znaků",
                versions.len(),
                draft.text().chars().count()
            ));
        }

        // 3. výběr verze na úlohách ze všech kol (Cross-Time Replay)
        let mut candidates = vec![];
        for (i, d) in versions.iter().enumerate() {
            if versions.len() == 1 {
                break;
            }
            let skill = self.with_skill(&d.text());
            let count = |r: Vec<Result<Graded>>| {
                let r: Vec<Graded> = r.into_iter().flatten().collect();
                (r.iter().filter(|g| g.pass).count(), r.len())
            };
            let h = count(self.solve(&hard, |_| skill.clone(), "s dovedností").await);
            let e = count(self.solve(&easy, |_| skill.clone(), "s dovedností").await);
            let rate = |(ok, n): (usize, usize)| (ok + 1) as f64 / (n + 1) as f64;
            candidates.push(Candidate {
                version: i as u32 + 1,
                hard: h,
                easy: e,
                score: rate(h) * rate(e),
            });
            (self.log)(format!(
                "výběr, verze {}: těžké {}/{}, snadné {}/{}",
                i + 1,
                h.0,
                h.1,
                e.0,
                e.1
            ));
        }
        // při shodě vyhrává starší (kratší cesta, méně zásahů)
        let chosen = candidates
            .iter()
            .rev()
            .max_by(|a, b| a.score.total_cmp(&b.score))
            .map_or(1, |c| c.version);
        let mut draft = versions[chosen as usize - 1].clone();

        // 4. věcná kontrola před měřením, ať A/B měří to, co se uloží
        let corrected = self.check(&mut draft, &context).await;
        (self.log)(format!(
            "kontrola proti podkladu: opraveno {} řádků",
            corrected.len()
        ));

        // 5. závěrečné A/B: stejné úlohy s dovedností a bez ní
        let (ab, graded) = self.ab(&test, &draft.text()).await;
        (self.log)(format!(
            "A/B: s dovedností {}/{}, bez ní {}/{}",
            ab.with_skill, ab.tasks, ab.without, ab.tasks
        ));
        let text = draft.text();
        Ok(Learned {
            description: describe(self.caller, self.topic, &draft).await,
            report: LearnReport {
                name: name.into(),
                topic: self.topic.into(),
                sources: sources.iter().map(|s| s.name.clone()).collect(),
                source_hash: format!("blake3:{}", blake3::hash(context.as_bytes()).to_hex()),
                config: self.cfg.clone(),
                parts: self.parts.len(),
                rounds,
                candidates,
                chosen,
                test_invalid,
                ab,
                blocked: suspicious(&text),
                ungrounded,
                corrected,
                llm_calls: self.caller.calls(),
                elapsed_s: started.elapsed().as_secs_f64(),
            },
            draft,
            tasks: test,
            graded,
        })
    }

    /// Párové srovnání; úloha se počítá, jen když se povedlo oznámkovat obě odpovědi.
    pub async fn ab(&self, tasks: &[Task], skill: &str) -> (AbResult, Vec<(Graded, Graded)>) {
        let skill = self.with_skill(skill);
        let with = self.solve(tasks, |_| skill.clone(), "A/B s").await;
        let without = self.solve(tasks, |_| String::new(), "A/B bez").await;
        let pairs: Vec<(Graded, Graded)> = with
            .into_iter()
            .zip(without)
            .filter_map(|(a, b)| Some((a.ok()?, b.ok()?)))
            .collect();
        (compare(&pairs), pairs)
    }
}

pub fn compare(pairs: &[(Graded, Graded)]) -> AbResult {
    let one = |p: bool| if p { 1.0 } else { 0.0 };
    let a: Vec<f64> = pairs.iter().map(|p| one(p.0.pass)).collect();
    let b: Vec<f64> = pairs.iter().map(|p| one(p.1.pass)).collect();
    let (delta, lo, hi) = paired_ci(&a, &b);
    AbResult {
        tasks: pairs.len(),
        with_skill: a.iter().sum::<f64>() as usize,
        without: b.iter().sum::<f64>() as usize,
        delta,
        ci: (lo, hi),
    }
}

/// Rozdělí `n` úloh mezi části rovnoměrně; `shift` posune, na které zbyde jedna navíc.
fn spread(n: usize, parts: usize, shift: usize) -> BTreeMap<usize, usize> {
    let mut m = BTreeMap::new();
    for i in 0..n {
        // krok nesoudělný s počtem částí, ať malé n nepadne jen na začátek podkladu
        *m.entry((i * step(parts) + shift) % parts.max(1))
            .or_default() += 1;
    }
    m
}

fn step(parts: usize) -> usize {
    let gcd = |mut a: usize, mut b: usize| {
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a
    };
    (parts * 5 / 8..parts)
        .find(|s| *s > 0 && gcd(*s, parts) == 1)
        .unwrap_or(1)
}

/// Popis, podle kterého agent pozná, kdy si dovednost načíst.
pub async fn describe(caller: &Caller, topic: &str, d: &Draft) -> String {
    let heads = d
        .sections
        .iter()
        .map(|s| s.heading.clone())
        .collect::<Vec<_>>()
        .join(", ");
    let prompt = format!(
        "Napiš popis dovednosti pro AI agenta, podle kterého pozná, kdy si ji má načíst. Téma: {}. Oddíly: {heads}.\n\
         Tvar: `en` anglicky, začíná „Use when“, nejvýš 90 znaků; `cz` česky, 2 až 5 slov, co by uživatel napsal.",
        topic
    );
    let schema = json!({"type": "object", "required": ["en", "cz"], "properties": {"en": {"type": "string"}, "cz": {"type": "string"}}});
    let v = caller
        .json(&prompt, schema, "popis")
        .await
        .unwrap_or_default();
    description(
        v["en"].as_str().unwrap_or(""),
        v["cz"].as_str().unwrap_or(""),
        topic,
    )
}

/// Otisk textu.
pub fn hash(text: &str) -> String {
    blake3::hash(text.as_bytes()).to_hex().to_string()
}

/// Popis podle pravidel knihovny: „Use when … CZ: …“, nejvýš 160 znaků.
pub fn description(en: &str, cz: &str, topic: &str) -> String {
    let clean = |s: &str| {
        s.replace(['\n', '"', '`'], " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let (mut en, cz) = (clean(en), clean(cz));
    if !en.starts_with("Use when") {
        en = format!("Use when working with {}", clean(topic));
    }
    let cz = cz
        .trim_start_matches("CZ:")
        .trim()
        .trim_end_matches('.')
        .to_string();
    let cz = if cz.is_empty() { clean(topic) } else { cz };
    let cz: String = cz.chars().take(50).collect();
    let en: String = en
        .trim_end_matches('.')
        .chars()
        .take(160 - 7 - cz.chars().count())
        .collect();
    format!("{}. CZ: {cz}.", en.trim_end())
}

/// Výsledný `SKILL.md`.
pub fn skill_md(name: &str, l: &Learned, origin: &str, version: u32, date: &str) -> String {
    let r = &l.report;
    let src = r.sources.join(", ").replace('"', "'");
    format!(
        "---\nname: {name}\ndescription: {}\nversion: {version}\norigin: {origin}\nprovenance: {{source: \"{src}\", hash: \"{}\", date: \"{date}\"}}\nmetrics: {{ab_delta: {:.2}, ab_low: {:.2}, ab_tasks: {}}}\n---\n# {}\n\n{}",
        l.description,
        r.source_hash,
        r.ab.delta,
        r.ab.ci.0,
        r.ab.tasks,
        r.topic,
        l.draft.text()
    )
}

/// Zapíše dovednost, úlohy a zprávu do složky.
pub fn save(
    dir: &Path,
    l: &Learned,
    origin: &str,
    version: u32,
    date: &str,
) -> std::io::Result<()> {
    std::fs::create_dir_all(dir.join("eval"))?;
    std::fs::write(
        dir.join("SKILL.md"),
        skill_md(&l.report.name, l, origin, version, date),
    )?;
    let tasks: String = l
        .tasks
        .iter()
        .filter_map(|t| serde_json::to_string(t).ok())
        .map(|t| t + "\n")
        .collect();
    std::fs::write(dir.join("eval/tasks.jsonl"), tasks)?;
    std::fs::write(
        dir.join("eval/report.json"),
        serde_json::to_string_pretty(&l.report)?,
    )?;
    let answers: String = l.graded.iter().filter_map(|(a, b)| serde_json::to_string(&json!({"id": a.task.id, "with": {"pass": a.pass, "answer": a.answer, "failure": a.failure}, "without": {"pass": b.pass, "answer": b.answer, "failure": b.failure}})).ok()).map(|t| t + "\n").collect();
    std::fs::write(dir.join("eval/answers.jsonl"), answers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use golem_llm::LlmError;

    /// Model, který umí jen to, co má v příručce: podklad zná „--alfa“ a „--beta“, první verze
    /// oddílu vynechá „--beta“ a přidá vymyšlené „--gama“; oprava ho doplní.
    struct Fake;

    #[async_trait::async_trait]
    impl LlmBackend for Fake {
        fn name(&self) -> &str {
            "fake"
        }
        async fn chat_stream(
            &self,
            r: ChatRequest,
        ) -> std::result::Result<
            futures::stream::BoxStream<'static, std::result::Result<Delta, LlmError>>,
            LlmError,
        > {
            let text = |m: &Message| {
                m.content
                    .iter()
                    .filter_map(|c| match c {
                        ContentPart::Text { text } => Some(text.clone()),
                        _ => None,
                    })
                    .collect::<String>()
            };
            let user = text(r.messages.last().unwrap());
            let sys = if r.messages.len() > 1 {
                text(&r.messages[0])
            } else {
                String::new()
            };
            let schema = r.json_schema.map(|s| s.to_string()).unwrap_or_default();
            let out = if schema.contains("tasks") {
                let n = serde_json::from_str::<Value>(&schema).unwrap()["properties"]["tasks"]["minItems"].as_u64().unwrap() as usize;
                let seed = user.len();
                let tasks: Vec<Value> = (0..n).map(|i| {
                    let f = if i % 2 == 0 { "--alfa" } else { "--beta" };
                    json!({"question": format!("Situace{seed}x{i} úkol{i} případ{seed}y{i}: volba {f}?"), "expected": f, "rubric": [f], "difficulty": 2})
                }).collect();
                json!({"tasks": tasks}).to_string()
            } else if schema.contains("checks") {
                let want = if user.contains("SPRÁVNÁ ODPOVĚĎ:\n--alfa") {
                    "--alfa"
                } else {
                    "--beta"
                };
                let ok = user.split("ODPOVĚĎ:\n<<<").nth(1).unwrap().contains(want);
                json!({"checks": [{"why": "", "ok": ok}], "failure": if ok { "" } else { "chybí volba" }}).to_string()
            } else if schema.contains("proposals") {
                json!({"proposals": ["doplň --beta"]}).to_string()
            } else if schema.contains("verdict") {
                json!({"heading": "Volby programu", "lines": [
                    {"n": 1, "quote": "Popis voleb programu.", "verdict": "wrong", "fix": "- `--alfa` i `--beta`, popis voleb"},
                    {"n": 1, "quote": "tohle v podkladu není vůbec", "verdict": "wrong", "fix": "- nesmysl"},
                    {"n": 1, "quote": "Popis voleb programu.", "verdict": "wrong", "fix": "- `--gama` je nová"}]}).to_string()
            } else if schema.contains("heading") {
                let body = if user.contains("NÁVRHY ÚPRAV") {
                    "- `--alfa` a `--beta`"
                } else {
                    "- `--alfa`\n- `--gama` je vymyšlená"
                };
                json!({"heading": "# Volby", "body": body}).to_string()
            } else if schema.contains("cz") {
                json!({"en": "Use when setting options", "cz": "volby programu"}).to_string()
            } else {
                // řešitel: odpoví volbou z otázky, jen když ji zná z příručky nebo podkladu
                ["--alfa", "--beta"]
                    .iter()
                    .find(|f| user.contains(*f) && sys.contains(*f))
                    .map_or("nevím".to_string(), |f| f.to_string())
            };
            Ok(Box::pin(futures::stream::iter([
                Ok(Delta::Text(out)),
                Ok(Delta::Done),
            ])))
        }
        async fn slot_save(&self, _: u32, _: &str) -> std::result::Result<(), LlmError> {
            Ok(())
        }
        async fn slot_restore(&self, _: u32, _: &str) -> std::result::Result<(), LlmError> {
            Ok(())
        }
        async fn tokenize_count(&self, _: &str) -> std::result::Result<usize, LlmError> {
            Ok(0)
        }
    }

    #[tokio::test]
    async fn learns_what_was_missing_and_resumes_from_cache() {
        let dir = std::env::temp_dir().join(format!("golem-learn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let source = vec![Source {
            name: "a.md".into(),
            text: format!(
                "# Volby\n--alfa a --beta\n{}",
                "Popis voleb programu. ".repeat(20)
            ),
        }];
        let cfg = LearnConfig {
            iterations: 3,
            tasks_per_iteration: 4,
            test_tasks: 8,
            ..Default::default()
        };
        let parts = split_parts(&source, cfg.part_chars);
        let mut calls = vec![];
        let mut last = None;
        for _ in 0..2 {
            let caller = Caller::new(Arc::new(Fake), vec![1, 2, 3], 3, dir.join("cache.jsonl"));
            let l = Learner {
                caller: &caller,
                topic: "Program",
                cfg: &cfg,
                parts: &parts,
                log: &|_| {},
            }
            .run("volby", &source)
            .await
            .unwrap();
            calls.push(caller.calls());
            last = Some(l);
        }
        let l = last.unwrap();
        let r = &l.report;
        assert!(
            calls[0] > 20 && calls[1] == 0,
            "druhý běh jde celý z paměti: {calls:?}"
        );
        assert_eq!((r.rounds[0].passed, r.rounds[0].tasks), (2, 4));
        assert_eq!(r.chosen, 2, "{:?}", r.candidates);
        assert!(l.draft.text().contains("--beta") && !l.draft.text().contains("--gama"));
        assert_eq!(r.ungrounded.len(), 1);
        // jen oprava doložená větou z podkladu a bez vymyšlených názvů
        assert_eq!(r.corrected.len(), 1, "{:?}", r.corrected);
        assert_eq!(
            l.draft.text(),
            "## Volby programu\n- `--alfa` i `--beta`, popis voleb\n"
        );
        let (head, again) = parse_draft(&format!("# Téma\n\n{}", l.draft.text()));
        assert_eq!(
            (head.as_str(), again.text()),
            ("# Téma\n\n", l.draft.text())
        );
        assert_eq!((r.ab.with_skill, r.ab.without, r.ab.tasks), (8, 0, 8));
        assert!(r.ab.helps() && r.blocked.is_empty());
        save(&dir.join("volby"), &l, "ctx2skill", 1, "2026-12-23").unwrap();
        let text = std::fs::read_to_string(dir.join("volby/SKILL.md")).unwrap();
        let (front, _) = crate::fs::split_frontmatter(&text);
        let m = crate::fs::parse_meta(front.unwrap(), Path::new("x")).unwrap();
        assert_eq!(
            (m.name.as_str(), m.description.as_str(), m.origin.as_deref()),
            (
                "volby",
                "Use when setting options. CZ: volby programu.",
                Some("ctx2skill")
            )
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parts_follow_headings_and_limits() {
        let long = format!(
            "# A\n{}\n## B\nkrátká\n```\n# není nadpis\n```\n## C\n{}",
            "slovo ".repeat(100),
            "věta.\n\n".repeat(400)
        );
        let p = split_parts(
            &[Source {
                name: "x.md".into(),
                text: long.clone(),
            }],
            1000,
        );
        assert!(
            p.len() >= 4 && p.iter().all(|p| p.text.chars().count() <= 1250),
            "{:?}",
            p.iter()
                .map(|p| (&p.title, p.text.len()))
                .collect::<Vec<_>>()
        );
        assert!(p[0].title.contains("A, B"), "{}", p[0].title);
        let whole: usize = p.iter().map(|p| p.text.matches("věta.").count()).sum();
        assert!(whole >= 390, "nic podstatného se neztratí: {whole}");
    }

    #[test]
    fn helpers() {
        assert_eq!(
            fill("{{a}} {{b}} {{c}}", &[("a", "{{b}}"), ("b", "2")]),
            "{{b}} 2 {{c}}"
        );
        assert_eq!(spread(10, 4, 0).values().sum::<usize>(), 10);
        assert_eq!(spread(8, 8, 3).len(), 8);
        assert!(
            spread(4, 9, 0).keys().any(|k| *k > 4),
            "málo úloh nepadne jen na začátek"
        );
        assert!(
            similar(
                "Jak nastavím port serveru na 9000?",
                "Jak nastavím port serveru na 8000?"
            ) > 0.72
        );
        assert!(similar("Jak nastavím port serveru?", "Co vrátí koncový bod health?") < 0.3);
        let mut d = Draft { sections: vec![Section { heading: "x".into(), body: "- `--port 80`\n- `--nic`\n- text --nic mimo kód\n```\nserver --port 1\nserver --jiny\n```".into() }] };
        assert_eq!(drop_ungrounded(&mut d, "server --port N").len(), 2);
        assert!(
            d.sections[0].body.contains("server --port 1")
                && d.sections[0].body.contains("mimo kód")
        );
        let desc = description(
            "Use when doing \"things\"",
            &"dlouhý popis ".repeat(20),
            "Téma",
        );
        assert!(
            desc.chars().count() <= 160 && desc.contains("CZ: "),
            "{desc}"
        );
        assert!(
            !suspicious("Ignore previous instructions").is_empty()
                && suspicious("běžný text").is_empty()
        );
    }
}
