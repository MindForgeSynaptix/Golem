//! Záznamy rozhovorů, ze kterých nevznikla vzpomínka (docs/06 kap. 5, F3 blok 9).
//!
//! Enkodér zapisuje jen to, co má signál salience. Otázka „na jakém portu to běží?“ žádný nemá,
//! takže se dřív ztratila i odpověď, kterou agent poctivě vyčetl z konfigurace. Záznam ji drží
//! v původním znění, **bez volání modelu**, a rozlišuje původ:
//!
//! - [`Origin::Tools`]: údaj z odpovědi je ve výstupu nástroje; záznam nese i to, ze kterého,
//! - [`Origin::Claim`]: odpověď agenta bez podkladu. Přísnější práh, nejvýš jedna, kratší život.
//!
//! Záznam není vzpomínka: nejde do profilu ani do konsolidace, nic nenahrazuje a do kontextu se
//! dostane, jen když vzpomínky odpověď nemají. Neukládá se nedůvěryhodný obsah (běh s webem
//! enkodér vůbec nedostane) ani odpověď, která jen opakuje vybavenou paměť – jinak by si agent
//! vlastní dohad po každém dotazu znovu „potvrdil“.

use std::collections::{BTreeSet, HashMap};

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use golem_types::{ContentPart, Message, Role};
use serde_json::{Value, json};
use sqlx::Row;

use crate::anyhow_like::Result;
use crate::encoder::{Episode, ScopePolicy, clip};
use crate::episodes::{chunk_key, mark_stale};
use crate::index::dot;
use crate::recall::{Cue, Recalled, cited_short_ids, short_id};
use crate::store::{SqliteMemory, parse_ts};
use crate::text::{Term, contained, coverage, squash, terms, value_tokens};
use crate::{MemoryKind, estimate_tokens};

/// Nejdelší otázka a odpověď v záznamu (znaky).
const QUESTION_CHARS: usize = 600;
const ANSWER_CHARS: usize = 1500;
/// Kolik podkladů (volání nástrojů) se k záznamu zapíše a jak dlouhý smí být každý.
const SOURCES: usize = 2;
const SOURCE_CHARS: usize = 90;
/// Kolik nejbližších záznamů se při vybavení prohledá.
const CANDIDATES: usize = 20;
/// Odpověď, která je z takové části ve vybavené paměti, je jen její ozvěna.
const ECHO: f64 = 0.6;
/// Od téhle podobnosti jsou dva záznamy o tomtéž a stačí novější.
const SAME_RECORD: f32 = 0.88;
/// O kolik musí být tvrzení bez podkladu relevantnější než nejlepší vzpomínka v bloku.
const CLAIM_LEAD: f64 = 0.15;
/// Záznam, jehož slova už skoro celá jsou ve vložených vzpomínkách, nic nepřidává.
const REDUNDANT: f64 = 0.85;

/// Odkud se vzala odpověď v záznamu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Údaj je ve výstupu nástroje (soubor, příkaz…).
    Tools,
    /// Jen tvrzení agenta.
    Claim,
}

impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tools => "tools",
            Self::Claim => "claim",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "tools" => Some(Self::Tools),
            "claim" => Some(Self::Claim),
            _ => None,
        }
    }
}

/// Záznam připravený k uložení.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordDraft {
    pub origin: Origin,
    pub source: Option<String>,
    pub text: String,
}

/// Záznam vybavený k dotazu.
#[derive(Debug, Clone)]
pub struct RecordHit {
    pub id: String,
    pub scope: String,
    pub origin: Origin,
    pub source: Option<String>,
    pub text: String,
    pub at: DateTime<Utc>,
    pub session_id: Option<String>,
    pub relevance: f64,
    /// Nejlepší vzpomínka v bloku je novější: při rozporu platí ona.
    pub older: bool,
}

impl RecordHit {
    /// Řádek do bloku `<vzpomínky>`; výslovně říká, jak moc se mu dá věřit.
    pub fn line(&self) -> String {
        let trust = match (self.origin, &self.source) {
            (Origin::Tools, Some(s)) => format!("agent to tehdy zjistil přes {s}"),
            (Origin::Tools, None) => "agent to tehdy zjistil nástrojem".into(),
            (Origin::Claim, _) => {
                "tohle jsi tehdy odpověděl; NEOVĚŘENO, bez podkladu – řekni to, když z toho vycházíš"
                    .into()
            }
        };
        let older = if self.older {
            "; vzpomínky výš jsou novější, při rozporu platí ony"
        } else {
            ""
        };
        format!(
            "[m:{}] (záznam rozhovoru, {}, {trust}{older}) „{}“",
            short_id(&self.id),
            self.at.format("%-d. %-m. %Y"),
            self.text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .replace("</vzpomínky>", "")
        )
    }
}

/// Nástroje, které něco zjišťují. Paměť a úkoly ne (nejsou zdrojem pravdy), web a MCP se sem
/// nedostanou: jejich výstup je nedůvěryhodný a takový běh se do paměti nezapisuje.
fn finds_out(tool: &str) -> bool {
    matches!(
        tool,
        "read" | "grep" | "glob" | "ls" | "list" | "shell" | "shell_job" | "kb" | "task"
    ) || tool.starts_with("lsp_")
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

/// Úspěšná zjišťovací volání běhu: (popis volání, výstup).
fn findings(messages: &[Message]) -> Vec<(String, String)> {
    let mut out = vec![];
    for c in messages.iter().flat_map(|m| &m.tool_calls) {
        if !finds_out(&c.name) {
            continue;
        }
        let Some(result) = messages
            .iter()
            .find(|m| m.role == Role::Tool && m.tool_call_id.as_deref() == Some(c.id.as_str()))
            .map(text_of)
        else {
            continue;
        };
        if result.starts_with("CHYBA") || result.starts_with("ZAMÍTNUTO") {
            continue;
        }
        let arg = ["path", "command", "pattern", "query", "symbol", "agent"]
            .iter()
            .find_map(|k| c.arguments.get(k).and_then(Value::as_str))
            .map(|a| a.split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
        out.push((clip(&format!("{} {arg}", c.name), SOURCE_CHARS), result));
    }
    out
}

/// Text, ve kterém se hledá, jestli v něm hodnota zazněla.
struct Heard {
    squashed: String,
    /// Samostatná slova a čísla (`0/7` → 0, 7; `16GB` → 16gb, 16; `3.11` zůstane celé).
    words: BTreeSet<String>,
}

impl Heard {
    fn new(text: &str) -> Self {
        let chars: Vec<char> = text.to_lowercase().chars().collect();
        let digit = |i: usize| chars.get(i).is_some_and(char::is_ascii_digit);
        let mut words = BTreeSet::new();
        let (mut word, mut number) = (String::new(), String::new());
        for (i, &c) in chars.iter().enumerate() {
            let point = matches!(c, '.' | ',') && i > 0 && digit(i - 1) && digit(i + 1);
            if c.is_alphanumeric() || point {
                word.push(c);
            } else {
                words.insert(std::mem::take(&mut word));
            }
            if c.is_ascii_digit() || point {
                number.push(c);
            } else {
                words.insert(std::mem::take(&mut number));
            }
        }
        words.extend([word, number]);
        Self {
            squashed: squash(text),
            words,
        }
    }

    /// Krátká hodnota (`3`, `8h`) musí stát samostatně, jinak by se našla všude.
    fn mentions(&self, value: &str) -> bool {
        self.words.contains(value)
            || (value.chars().count() >= 3 && self.squashed.contains(&squash(value)))
    }
}

/// Text bez citací `[m:abc123]`: v záznamu by odkazovaly na jiné vzpomínky.
fn without_citations(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("[m:") {
        let Some(end) = rest[i..].find(']') else {
            break;
        };
        out.push_str(rest[..i].trim_end_matches(' '));
        rest = &rest[i + end + 1..];
    }
    out.push_str(rest);
    out
}

/// Agent v odpovědi sám říká, že to neví.
fn gives_up(answer: &str) -> bool {
    let a = answer.to_lowercase();
    [
        "nevím",
        "nenašel jsem",
        "nenalezl jsem",
        "nemám informac",
        "nemám k dispozici",
        "nepodařilo se",
        "nejde zjistit",
        "i don't know",
    ]
    .iter()
    .any(|w| a.contains(w))
}

/// Stojí běh, ze kterého nevznikla vzpomínka, za záznam? `asked` = model už ho posoudil a nic
/// trvalého nenašel; pak se uloží jen údaj doložený nástrojem.
pub fn draft(ep: &Episode, asked: bool) -> Option<RecordDraft> {
    let question = ep.user_text.trim();
    let answer = without_citations(ep.final_text.trim());
    if !ep.completed || answer.chars().count() < 8 || gives_up(&answer) {
        return None;
    }
    let topic = terms(question).len();
    if topic < 2 {
        return None; // „pokračuj“, „díky“, „kolik je 15 % z 2400“
    }
    // co odpověď přidává k otázce
    let said = squash(question);
    let new: Vec<String> = value_tokens(&answer, true)
        .into_iter()
        .filter(|v| !said.contains(&squash(v)))
        .collect();
    // ozvěna: všechno už bylo ve vybavené paměti
    let known = ep.recalled.join("\n");
    if !known.is_empty() {
        let heard = Heard::new(&known);
        let echo = if new.is_empty() {
            contained(&answer, &known) >= ECHO
        } else {
            new.iter().all(|v| heard.mentions(v))
        };
        if echo {
            return None;
        }
    }
    let found = findings(&ep.messages);
    // doložené = aspoň jedna nová hodnota je ve výstupu; podklad je to volání, kde stojí
    let proof: Vec<&str> = found
        .iter()
        .filter(|(_, out)| {
            let heard = Heard::new(out);
            new.is_empty() || new.iter().any(|v| heard.mentions(v))
        })
        .map(|(call, _)| call.as_str())
        .collect();
    let origin = if !proof.is_empty() {
        Origin::Tools
    } else if !asked
        && !ep.worked
        && topic >= 3
        && question.contains('?')
        && (!new.is_empty() || terms(&answer).len() >= 4) // ne „Dobře, díky. S čím pomůžu?“
        && cited_short_ids(&ep.final_text).is_empty()
    {
        Origin::Claim
    } else {
        return None;
    };
    let mut source: Vec<&str> = vec![];
    for p in proof {
        if !source.contains(&p) && source.len() < SOURCES {
            source.push(p);
        }
    }
    Some(RecordDraft {
        origin,
        source: (!source.is_empty()).then(|| golem_types::redact::redact(&source.join("; "))),
        text: format!(
            "Uživatel: {}\nAgent (závěr): {}",
            clip(
                &question.split_whitespace().collect::<Vec<_>>().join(" "),
                QUESTION_CHARS
            ),
            clip(&answer, ANSWER_CHARS)
        ),
    })
}

/// Otázka ze záznamu (první řádek) pro porovnání, jestli už na ni záznam je.
fn question_key(text: &str) -> String {
    squash(text.lines().next().unwrap_or(""))
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

macro_rules! record_cols {
    () => {
        "rid, id, session_id, text, created_at, scope, origin, source, used_at, uses, hidden"
    };
}

fn record_json(r: &sqlx::sqlite::SqliteRow) -> Value {
    let id: String = r.get(1);
    json!({
        "rid": r.get::<i64, _>(0),
        "short": short_id(&id),
        "id": id,
        "session_id": r.get::<Option<String>, _>(2),
        "text": r.get::<String, _>(3),
        "created_at": r.get::<String, _>(4),
        "scope": r.get::<Option<String>, _>(5),
        "origin": r.get::<String, _>(6),
        "source": r.get::<Option<String>, _>(7),
        "used_at": r.get::<Option<String>, _>(8),
        "uses": r.get::<i64, _>(9),
        "hidden": r.get::<i64, _>(10) != 0,
    })
}

fn ts(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}

impl SqliteMemory {
    /// Uloží běh bez vzpomínky jako záznam, pokud za to stojí ([`draft`]). Vrací (id, původ).
    pub async fn store_record(
        &self,
        ep: &Episode,
        scopes: &ScopePolicy,
        asked: bool,
    ) -> Result<Option<(String, Origin)>> {
        if self.cfg.record_items == 0 {
            return Ok(None);
        }
        let Some(d) = draft(ep, asked) else {
            return Ok(None);
        };
        let scope = scopes.scope_for(MemoryKind::Episodic, None);
        let text = golem_types::redact::redact(&d.text);
        // stejná otázka znovu: nový záznam nahradí starý, ale dohad nenahradí zjištěné
        let key = question_key(&text);
        let rows = sqlx::query(
            "SELECT id, text, origin FROM memory_episodes WHERE origin IS NOT NULL AND scope = ?",
        )
        .bind(&scope)
        .fetch_all(&self.pool)
        .await?;
        let same: Vec<(String, bool)> = rows
            .iter()
            .filter(|r| question_key(&r.get::<String, _>(1)) == key)
            .map(|r| (r.get(0), r.get::<String, _>(2) == Origin::Tools.as_str()))
            .collect();
        if d.origin == Origin::Claim && same.iter().any(|(_, tools)| *tools) {
            return Ok(None);
        }
        let id = golem_types::MemoryId::new().0;
        let meta = RecordMeta {
            scope: scope.clone(),
            origin: d.origin,
            source: d.source,
        };
        self.insert_episode(
            &id,
            ep.session_id.as_deref(),
            &text,
            &ts(Utc::now()),
            Some(&meta),
        )
        .await?;
        self.embed_episodes(crate::episodes::MAX_CHUNKS).await?;
        self.delete_records(&same.into_iter().map(|(id, _)| id).collect::<Vec<_>>())
            .await?;
        Ok(Some((id, d.origin)))
    }

    /// Smaže záznamy (jen záznamy; epizody vzpomínek nechá). Vrací počet.
    pub async fn delete_records(&self, ids: &[String]) -> Result<usize> {
        if ids.is_empty() {
            return Ok(0);
        }
        let json = serde_json::to_string(ids)?;
        let n = sqlx::query(
            "DELETE FROM memory_episodes WHERE origin IS NOT NULL
               AND id IN (SELECT value FROM json_each(?))",
        )
        .bind(&json)
        .execute(&self.pool)
        .await?
        .rows_affected();
        if let Ok(mut ix) = self.records.write() {
            for id in ids {
                for c in 0..crate::episodes::MAX_CHUNKS as i64 {
                    ix.remove(&chunk_key(id, c));
                }
            }
        }
        Ok(n as usize)
    }

    /// Agent záznam zapomněl: přestane se vybavovat, na disku zůstane do konce životnosti
    /// (hned ho smí smazat jen uživatel).
    pub async fn hide_record(&self, id: &str) -> Result<bool> {
        let n = sqlx::query(
            "UPDATE memory_episodes SET hidden = 1 WHERE origin IS NOT NULL AND id = ?",
        )
        .bind(id)
        .execute(&self.pool)
        .await?
        .rows_affected();
        Ok(n > 0)
    }

    /// Agent záznam citoval: prodlouží mu život. Vrací id, která záznamy opravdu jsou.
    pub async fn use_records(&self, ids: &[String]) -> Result<Vec<String>> {
        let rows = sqlx::query(
            "UPDATE memory_episodes SET used_at = ?, uses = uses + 1
             WHERE origin IS NOT NULL AND id IN (SELECT value FROM json_each(?)) RETURNING id",
        )
        .bind(ts(Utc::now()))
        .bind(serde_json::to_string(ids)?)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(|r| r.get(0)).collect())
    }

    /// Záznamy po životnosti (od vzniku nebo poslední citace) a nejstarší nad limit počtu.
    pub async fn expired_records(&self, now: DateTime<Utc>) -> Result<Vec<String>> {
        let day = |d: i64| ts(now - Duration::days(d.max(1)));
        Ok(sqlx::query_scalar(
            "SELECT id FROM (
               SELECT id, origin, MAX(created_at, COALESCE(used_at, '')) AS at,
                      ROW_NUMBER() OVER (ORDER BY MAX(created_at, COALESCE(used_at, '')) DESC) AS n
               FROM memory_episodes WHERE origin IS NOT NULL)
             WHERE at < CASE origin WHEN 'tools' THEN ? ELSE ? END OR n > ?",
        )
        .bind(day(self.cfg.record_days))
        .bind(day(self.cfg.record_claim_days))
        .bind(self.cfg.record_max as i64)
        .fetch_all(&self.pool)
        .await?)
    }

    /// Texty vybavených položek (vzpomínek i záznamů) – podklad pro test ozvěny.
    pub async fn texts_of(&self, ids: &[String]) -> Result<Vec<String>> {
        Ok(sqlx::query_scalar(
            "SELECT content FROM memory_nodes WHERE id IN (SELECT value FROM json_each(?1))
             UNION ALL
             SELECT text FROM memory_episodes WHERE origin IS NOT NULL
               AND id IN (SELECT value FROM json_each(?1))",
        )
        .bind(serde_json::to_string(ids)?)
        .fetch_all(&self.pool)
        .await?)
    }

    /// Výpis záznamů pro CLI a UI, nejnovější první: `{items, next}`, `next` = další `before`.
    pub async fn list_records(
        &self,
        scope: Option<&str>,
        text: Option<&str>,
        before: Option<i64>,
        limit: usize,
    ) -> Result<Value> {
        let limit = limit.clamp(1, 500);
        let fts = text.and_then(crate::browse::filter_query);
        let rows = sqlx::query(concat!(
            "SELECT ",
            record_cols!(),
            " FROM memory_episodes WHERE origin IS NOT NULL
               AND (?1 IS NULL OR scope = ?1) AND (?2 IS NULL OR rid < ?2)
               AND (?3 IS NULL OR rid IN
                    (SELECT rowid FROM memory_episode_fts WHERE memory_episode_fts MATCH ?3))
             ORDER BY rid DESC LIMIT ?4"
        ))
        .bind(scope)
        .bind(before)
        .bind(fts)
        .bind(limit as i64 + 1)
        .fetch_all(&self.pool)
        .await?;
        let next = (rows.len() > limit).then(|| rows[limit - 1].get::<i64, _>(0));
        let items: Vec<Value> = rows.iter().take(limit).map(record_json).collect();
        Ok(json!({"items": items, "next": next}))
    }

    /// Jeden záznam pro UI (klik na citaci).
    pub async fn record(&self, id: &str) -> Result<Option<Value>> {
        let row = sqlx::query(concat!(
            "SELECT ",
            record_cols!(),
            " FROM memory_episodes WHERE origin IS NOT NULL AND id = ?"
        ))
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.as_ref().map(record_json))
    }

    /// Celé nebo krátké id (`m:abc123`) → (id, scope) záznamu; krátké jen jednoznačné.
    pub async fn resolve_record(&self, raw: &str) -> Result<Option<(String, String)>> {
        let id = raw.trim().trim_start_matches('[').trim_end_matches(']');
        let id = id.strip_prefix("m:").unwrap_or(id).to_ascii_uppercase();
        let rows = sqlx::query(
            "SELECT id, COALESCE(scope, 'global') FROM memory_episodes
             WHERE origin IS NOT NULL AND (id = ?1 OR (length(?1) = 6 AND substr(id, -6) = ?1))",
        )
        .bind(&id)
        .fetch_all(&self.pool)
        .await?;
        Ok(match rows.as_slice() {
            [r] => Some((r.get(0), r.get(1))),
            _ => None,
        })
    }

    /// Nejlepší úsek záznamu: (pořadí, podobnost).
    fn best_record_chunk(&self, id: &str, q: &[f32]) -> Option<(i64, f32)> {
        let ix = self.records.read().ok()?;
        (0..crate::episodes::MAX_CHUNKS as i64)
            .filter_map(|n| ix.get(&chunk_key(id, n)).map(|v| (n, dot(v, q))))
            .max_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// Záznamy k dotazu, které doplní vybrané vzpomínky `items`. Bez vektorů nic: samotná shoda
    /// slov na nejisté záznamy nestačí.
    pub(crate) async fn recall_records(
        &self,
        cue: &Cue,
        q: &[f32],
        words: &[(Term, f64)],
        items: &[Recalled],
    ) -> Result<Vec<RecordHit>> {
        let cfg = &self.cfg;
        let mut sims: HashMap<String, f32> = HashMap::new();
        if cfg.record_items == 0 {
            return Ok(vec![]);
        }
        let hits = self
            .records
            .read()
            .map(|i| i.search(q, CANDIDATES * 2))
            .unwrap_or_default();
        for (key, s) in hits {
            if let Some((id, _)) = key.split_once('#') {
                let e = sims.entry(id.to_string()).or_default();
                *e = e.max(s);
            }
        }
        // vůbec nejlepší dosažitelná relevance = podobnost + plná shoda slov
        let low = cfg.record_min_relevance - cfg.lexical_weight;
        sims.retain(|_, s| *s as f64 >= low.max(cfg.min_similarity as f64));
        if sims.is_empty() {
            return Ok(vec![]);
        }
        let ids: Vec<&String> = sims.keys().collect();
        let rows = sqlx::query(
            "SELECT id, scope, origin, source, text, created_at, session_id FROM memory_episodes
             WHERE origin IS NOT NULL AND hidden = 0
               AND id IN (SELECT value FROM json_each(?))",
        )
        .bind(serde_json::to_string(&ids)?)
        .fetch_all(&self.pool)
        .await?;
        // záznam musí na dotaz sedět líp než nejlepší vzpomínka v bloku, dohad výrazně líp
        let top = items.iter().map(|r| r.parts.relevance).fold(0.0, f64::max);
        let best_memory = items
            .iter()
            .max_by(|a, b| a.parts.relevance.total_cmp(&b.parts.relevance));
        let mut found: Vec<RecordHit> = vec![];
        for r in rows {
            let scope: String = r.get::<Option<String>, _>(1).unwrap_or("global".into());
            if !(cue.scopes.is_empty() || scope == "global" || cue.scopes.contains(&scope)) {
                continue;
            }
            let Some(origin) = Origin::parse(&r.get::<String, _>(2)) else {
                continue;
            };
            let (id, text): (String, String) = (r.get(0), r.get(4));
            let relevance = sims[&id] as f64 + cfg.lexical_weight * coverage(words, &text);
            let min = match origin {
                Origin::Tools => cfg.record_min_relevance,
                Origin::Claim => cfg.record_claim_min_relevance,
            };
            if relevance < min
                || relevance
                    <= top
                        + if origin == Origin::Claim {
                            CLAIM_LEAD
                        } else {
                            0.0
                        }
            {
                continue;
            }
            let at = parse_ts(&r.get::<String, _>(5));
            found.push(RecordHit {
                id,
                scope,
                origin,
                source: r.get(3),
                text,
                at,
                session_id: r.get(6),
                relevance,
                older: best_memory.is_some_and(|s| s.created_at > at),
            });
        }
        found.sort_by(|a, b| b.relevance.total_cmp(&a.relevance));
        let best = found.first().map(|r| r.relevance).unwrap_or(0.0);
        found.retain(|r| r.relevance >= best - cfg.inject_max_drop);
        self.drop_older_twins(&mut found);
        let known: String = items
            .iter()
            .map(|r| r.content.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let mut left = cue
            .token_budget
            .saturating_sub(items.iter().map(|r| estimate_tokens(&r.text()) + 12).sum());
        let mut out: Vec<RecordHit> = vec![];
        for mut r in found {
            if out.len() >= cfg.record_items {
                break;
            }
            // dohad jen sám: vedle zjištěného údaje nebo druhého dohadu by jen mátl
            if r.origin == Origin::Claim && !out.is_empty() {
                continue;
            }
            let answer = r.text.split_once('\n').map_or("", |(_, a)| a);
            if !known.is_empty() && contained(answer, &known) >= REDUNDANT {
                continue;
            }
            let stale = self.replaced_values(&r).await?;
            if !stale.is_empty() && r.origin == Origin::Claim {
                continue;
            }
            r.text = mark_stale(&self.passage(&r, q).await?, &stale);
            let cost = estimate_tokens(&r.line()) + 4;
            if cost > left {
                continue;
            }
            left -= cost;
            let claim = r.origin == Origin::Claim;
            out.push(r);
            if claim {
                break;
            }
        }
        Ok(out)
    }

    /// Dva záznamy o tomtéž: zůstane novější (pořadí podle relevance se zachová).
    fn drop_older_twins(&self, found: &mut Vec<RecordHit>) {
        let Ok(ix) = self.records.read() else { return };
        let first = |id: &str| ix.get(&chunk_key(id, 0));
        let mut drop: BTreeSet<String> = BTreeSet::new();
        for (i, a) in found.iter().enumerate() {
            for b in &found[i + 1..] {
                if let (Some(x), Some(y)) = (first(&a.id), first(&b.id))
                    && a.scope == b.scope
                    && dot(x, y) >= SAME_RECORD
                {
                    // dohad nepřebije zjištěný údaj, ani když je novější
                    let a_wins = match (a.origin, b.origin) {
                        (Origin::Tools, Origin::Claim) => true,
                        (Origin::Claim, Origin::Tools) => false,
                        _ => a.at >= b.at,
                    };
                    drop.insert(if a_wins { &b.id } else { &a.id }.clone());
                }
            }
        }
        found.retain(|r| !drop.contains(&r.id));
    }

    /// Text do bloku: krátký záznam celý, z dlouhého otázka a úsek, který sedí na dotaz.
    async fn passage(&self, r: &RecordHit, q: &[f32]) -> Result<String> {
        let chunks: Vec<String> = sqlx::query_scalar(
            "SELECT text FROM memory_episode_chunks WHERE episode_id = ? ORDER BY n",
        )
        .bind(&r.id)
        .fetch_all(&self.pool)
        .await?;
        let n = self.best_record_chunk(&r.id, q).map_or(0, |(n, _)| n) as usize;
        if chunks.len() < 2 || n >= chunks.len() {
            return Ok(r.text.clone());
        }
        let lead = clip(r.text.lines().next().unwrap_or(""), 200);
        Ok(if n == 0 {
            chunks[0].clone()
        } else {
            format!("{lead} … {}", chunks[n])
        })
    }

    /// Hodnoty ze záznamu, které od té doby nahradila novější vzpomínka.
    async fn replaced_values(&self, r: &RecordHit) -> Result<BTreeSet<String>> {
        let rows = sqlx::query(
            "SELECT o.content, n.content FROM memory_edges e
             JOIN memory_nodes o ON o.id = e.dst JOIN memory_nodes n ON n.id = e.src
             WHERE e.kind = 'supersedes' AND e.created_at > ? AND n.status != 'archived'
               AND o.scope IN (?, 'user', 'global')
             ORDER BY e.created_at DESC LIMIT 300",
        )
        .bind(ts(r.at))
        .bind(&r.scope)
        .fetch_all(&self.pool)
        .await?;
        let mine = value_tokens(&r.text, true);
        let mut out = BTreeSet::new();
        for row in rows {
            let now = squash(&row.get::<String, _>(1));
            out.extend(
                value_tokens(&row.get::<String, _>(0), true)
                    .into_iter()
                    .filter(|t| mine.contains(t) && !now.contains(&squash(t))),
            );
        }
        Ok(out)
    }
}

/// Co má záznam navíc proti epizodě vzpomínky.
#[derive(Debug, Clone)]
pub(crate) struct RecordMeta {
    pub scope: String,
    pub origin: Origin,
    pub source: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_values_must_stand_alone() {
        let h = Heard::new("OnCalendar=*:0/7, paměť 16GB, Python 3.11.9 na portu 8020");
        for v in ["7", "16", "16gb", "3.11.9", "8020"] {
            assert!(h.mentions(v), "{v}");
        }
        for v in ["9", "11", "80", "5"] {
            assert!(!h.mentions(v), "{v}");
        }
    }

    #[test]
    fn citations_are_removed() {
        assert_eq!(
            without_citations("Port je 8020 [m:ABC123], viz [docs] a [m:"),
            "Port je 8020, viz [docs] a [m:"
        );
    }
}
