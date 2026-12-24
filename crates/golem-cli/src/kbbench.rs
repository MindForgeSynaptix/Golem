//! `golem kb bench`: měření hledání v knowledge base (docs/16 kap. 4). Dokumenty projektu se
//! naimportují do vlastní databáze `data/eval/kb/bench.db` a stejné otázky jdou přes hledání bez
//! rerankeru a s ním. Bez hlavního modelu: správnost určují řetězce, které má úsek obsahovat.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use golem_app::GolemEnv;
use golem_app::kb::{KbSettings, import_path};
use futures::StreamExt;
use golem_llm::{ChatRequest, Delta, LlmBackend};
use golem_memory::{KbSearch, KnowledgeBase};
use golem_types::{ContentPart, Message, ProfileName, Role};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Co se prohledává (relativně ke kořeni GOLEMu).
const SOURCES: [&str; 3] = ["docs", "eval/reports", "skills"];
/// Kolik výsledků dostane agent a kolik se jich hodnotí.
const TOP: usize = 5;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Question {
    text: String,
    /// Úsek je správný, když obsahuje všechny řetězce…
    #[serde(default)]
    expect: Vec<String>,
    /// …nebo aspoň jeden z těchto.
    #[serde(default)]
    any: Vec<String>,
    /// Otázka na víc míst: za každé musí přijít úsek se všemi jeho řetězci.
    #[serde(default)]
    hops: Vec<Vec<String>>,
    kind: String,
}

/// Dotazy, které k otázce napsal hlavní model.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Asked {
    query: String,
    #[serde(default)]
    also: Vec<String>,
}

impl Question {
    /// Místa, která mají výsledky pokrýt (u běžné otázky jedno).
    fn places(&self) -> usize {
        self.hops.len().max(1)
    }

    fn answered_by(&self, place: usize, passage: &str) -> bool {
        // zalomení řádku uvnitř hledaného textu nevadí
        let norm = |s: &str| {
            s.split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase()
        };
        let p = norm(passage);
        let has = |s: &String| p.contains(&norm(s));
        if let Some(hop) = self.hops.get(place) {
            return hop.iter().all(has);
        }
        (!self.expect.is_empty() && self.expect.iter().all(has)) || self.any.iter().any(has)
    }

    /// Kolikátým výsledkem je odpověď úplná (od 1).
    fn rank(&self, r: &KbSearch) -> Option<usize> {
        let mut last = 0;
        for place in 0..self.places() {
            let at = r
                .hits
                .iter()
                .position(|h| self.answered_by(place, &format!("{}\n{}", h.context, h.content)))?;
            last = last.max(at + 1);
        }
        Some(last)
    }
}

#[derive(Debug, Deserialize)]
struct File {
    question: Vec<Question>,
}

fn load(path: &Path) -> anyhow::Result<Vec<Question>> {
    let text = std::fs::read_to_string(path).with_context(|| path.display().to_string())?;
    let f: File = toml::from_str(&text).with_context(|| path.display().to_string())?;
    if let Some(q) = f
        .question
        .iter()
        .find(|q| q.expect.is_empty() && q.any.is_empty() && q.hops.is_empty())
    {
        bail!("otázka bez `expect`, `any` i `hops`: {}", q.text);
    }
    Ok(f.question)
}

/// Jen Markdown: surové výsledky měření (JSON) by hledání zanášely, dokumentace to není.
fn markdown_files(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        if p.is_dir() {
            markdown_files(&p, out)?;
        } else if p.extension().is_some_and(|x| x == "md") {
            out.push(p);
        }
    }
    Ok(())
}

struct Row {
    rank: Option<usize>,
    ms: f64,
    reranked: bool,
}

/// `queries` = dotazy ke každé otázce; prázdné = hledá se její text.
async fn run(
    kb: &KnowledgeBase,
    questions: &[Question],
    queries: &[Vec<String>],
    k: usize,
) -> anyhow::Result<Vec<Row>> {
    let mut out = vec![];
    for (i, q) in questions.iter().enumerate() {
        let own = [q.text.clone()];
        let asked = queries.get(i).map_or(&own[..], |v| v);
        let r = kb
            .search_many(asked, &[], k)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        out.push(Row {
            rank: q.rank(&r),
            ms: r.total_ms,
            reranked: r.rerank_ms > 0.0,
        });
    }
    Ok(out)
}

/// Nechá model zavolat nástroj `kb`, jak by to udělal agent. Odpovědi se ukládají, ať další
/// měření běží se stejnými dotazy.
async fn ask_model(
    env: &GolemEnv,
    settings: &KbSettings,
    questions: &[Question],
) -> anyhow::Result<Vec<Asked>> {
    use golem_tools::Tool;
    let tool = golem_app::kb::KbTool::new(settings.clone());
    let spec = tool.spec();
    let schema = json!({"type": "function", "function": {
        "name": spec.name, "description": spec.description, "parameters": spec.input_schema,
    }});
    let system = "Jsi GOLEM, asistent uživatele. Na otázky k projektu odpovídáš podle dokumentů: \
                  nejdřív v nich hledej nástrojem kb (op search).";
    let file = env.data_dir().join("eval/kb/queries.jsonl");
    let mut cache: HashMap<String, Asked> = std::fs::read_to_string(&file)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<(String, Asked)>(l).ok())
        .collect();
    let llm = env.llm_client(&env.llm_url(None), &[])?;
    let mut out = vec![];
    for q in questions {
        let key = blake3::hash(format!("{schema}\u{1}{system}\u{1}{}", q.text).as_bytes())
            .to_hex()
            .to_string();
        if let Some(a) = cache.get(&key) {
            out.push(a.clone());
            continue;
        }
        let text = |role, text: &str| Message {
            role,
            content: vec![ContentPart::Text { text: text.into() }],
            tool_calls: vec![],
            tool_call_id: None,
            reasoning: None,
        };
        let req = ChatRequest {
            messages: vec![text(Role::System, system), text(Role::User, &q.text)],
            tools: vec![schema.clone()],
            profile: ProfileName("fast".into()),
            slot: None,
            json_schema: None,
        };
        let mut stream = llm.chat_stream(req).await.context("hlavní model neběží")?;
        let mut asked = None;
        while let Some(d) = stream.next().await {
            match d? {
                Delta::ToolCall(c) => {
                    asked = serde_json::from_value::<Asked>(c.arguments).ok();
                    break;
                }
                Delta::Done => break,
                _ => {}
            }
        }
        // model nehledal → platí text otázky
        let a = asked.unwrap_or_else(|| Asked {
            query: q.text.clone(),
            also: vec![],
        });
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&file)?;
        writeln!(f, "{}", serde_json::to_string(&(&key, &a))?)?;
        cache.insert(key, a.clone());
        out.push(a);
    }
    Ok(out)
}

fn summary(name: &str, rows: &[&Row]) -> String {
    let n = rows.len().max(1) as f64;
    let within = |k: usize| {
        let hit = rows.iter().filter(|r| r.rank.is_some_and(|x| x <= k));
        100.0 * hit.count() as f64 / n
    };
    let mrr = rows
        .iter()
        .filter_map(|r| r.rank)
        .map(|x| 1.0 / x as f64)
        .sum::<f64>()
        / n;
    let mut ms: Vec<f64> = rows.iter().map(|r| r.ms).collect();
    ms.sort_by(f64::total_cmp);
    let at = |p: f64| {
        ms.get(((ms.len() as f64 * p) as usize).min(ms.len().saturating_sub(1)))
            .copied()
            .unwrap_or(0.0)
    };
    format!(
        "| {name} | {} | {:.0} % | {:.0} % | {:.0} % | {mrr:.2} | {:.0} | {:.0} |",
        rows.len(),
        within(1),
        within(3),
        within(TOP),
        at(0.5),
        at(0.95)
    )
}

/// `rerank_candidates` = kolik kandidátů reranker přečte (jinak podle `[kb]`).
pub async fn cmd(
    env: &GolemEnv,
    settings: &KbSettings,
    questions: Option<&PathBuf>,
    candidates: Option<usize>,
    model: bool,
) -> anyhow::Result<bool> {
    let path = questions
        .cloned()
        .unwrap_or_else(|| env.root.join("eval/kb/questions.toml"));
    let questions = load(&path)?;
    let mut settings = settings.clone();
    settings.db = env.data_dir().join("eval/kb/bench.db");
    if let Some(dir) = settings.db.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if let Some(n) = candidates {
        settings.cfg.rerank_candidates = n;
    }
    let ranked = settings
        .open_fresh()
        .await
        .context("měřicí databáze nejde otevřít")?;
    let mut files = vec![];
    for s in SOURCES {
        markdown_files(&env.root.join(s), &mut files)?;
    }
    for f in &files {
        let r = import_path(&ranked, &settings, f, "global", None).await?;
        if !r.errors.is_empty() {
            bail!("import {}: {:?}", f.display(), r.errors);
        }
    }
    ranked
        .reembed_missing(usize::MAX)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let stats = ranked.stats().await.map_err(|e| anyhow::anyhow!("{e}"))?;
    if stats["missing_vectors"] != 0 {
        bail!("embedding server neběží ([llm.embed]) – bez vektorů měření nic neříká");
    }
    let mut plain = settings.clone();
    plain.cfg.rerank_candidates = 0;
    let plain = plain.open_fresh().await.context("měřicí databáze")?;
    println!(
        "{} otázek nad {} dokumenty ({} úseků)\n",
        questions.len(),
        stats["documents"],
        stats["chunks"]
    );
    // strop rerankeru: správný úsek musí být mezi kandidáty, které přečte
    let n = settings.cfg.rerank_candidates;
    let mut pool = settings.clone();
    pool.cfg.rerank_candidates = 0;
    pool.cfg.per_doc = usize::MAX;
    pool.cfg.token_budget = usize::MAX;
    let pool = pool.open_fresh().await.context("měřicí databáze")?;
    let reachable = run(&pool, &questions, &[], n)
        .await?
        .iter()
        .filter(|r| r.rank.is_some())
        .count();
    println!(
        "Správný úsek je mezi prvními {n} kandidáty u {reachable} z {} otázek (strop rerankeru).\n",
        questions.len()
    );
    let a = run(&plain, &questions, &[], TOP).await?;
    let b = run(&ranked, &questions, &[], TOP).await?;
    let mut extra: Vec<(&str, Vec<Row>)> = vec![];
    if model {
        let asked = ask_model(env, &settings, &questions).await?;
        let more = asked.iter().filter(|a| !a.also.is_empty()).count();
        println!("Model přidal další dotazy u {more} z {} otázek.\n", asked.len());
        let single: Vec<Vec<String>> = asked.iter().map(|a| vec![a.query.clone()]).collect();
        let many: Vec<Vec<String>> = asked
            .iter()
            .map(|a| std::iter::once(&a.query).chain(&a.also).cloned().collect())
            .collect();
        extra.push(("jen první dotaz modelu", run(&ranked, &questions, &single, TOP).await?));
        extra.push(("dotazy modelu", run(&ranked, &questions, &many, TOP).await?));
        for (q, a) in questions.iter().zip(&asked) {
            println!("  {} → {} | {}", q.text, a.query, a.also.join(" | "));
        }
    }
    let used = b.iter().filter(|r| r.reranked).count();
    println!("| řazení | otázek | 1. místo | do 3 | do {TOP} | MRR | ms medián | ms p95 |");
    println!("|---|---|---|---|---|---|---|---|");
    let mut kinds: Vec<&str> = questions.iter().map(|q| q.kind.as_str()).collect();
    kinds.sort_unstable();
    kinds.dedup();
    let mut arms: Vec<(&str, &[Row])> = vec![("RRF", &a)];
    if used > 0 {
        arms.push(("RRF + reranker", &b));
    }
    arms.extend(extra.iter().map(|(n, r)| (*n, r.as_slice())));
    for (name, rows) in arms {
        println!("{}", summary(name, &rows.iter().collect::<Vec<_>>()));
        for kind in &kinds {
            let part: Vec<&Row> = rows
                .iter()
                .zip(&questions)
                .filter(|(_, q)| q.kind == *kind)
                .map(|(r, _)| r)
                .collect();
            println!("{}", summary(&format!("{name}: {kind}"), &part));
        }
    }
    let show = |r: Option<usize>| r.map_or("–".to_string(), |x| x.to_string());
    println!("\nBez rerankeru → s ním (– = není mezi prvními {TOP}):");
    for ((q, x), y) in questions.iter().zip(&a).zip(&b) {
        if x.rank != y.rank || x.rank.is_none() {
            println!("  {} → {}  {}", show(x.rank), show(y.rank), q.text);
        }
    }
    if used < questions.len() {
        println!(
            "\nReranker odpověděl u {used} z {} otázek.",
            questions.len()
        );
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_are_answerable_from_docs() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut questions = load(&root.join("eval/kb/questions.toml")).unwrap();
        questions.extend(load(&root.join("eval/kb/questions-test.toml")).unwrap());
        assert!(questions.len() >= 70);
        let mut files = vec![];
        for s in SOURCES {
            markdown_files(&root.join(s), &mut files).unwrap();
        }
        let texts: Vec<String> = files
            .iter()
            .map(|f| std::fs::read_to_string(f).unwrap())
            .collect();
        for q in &questions {
            for place in 0..q.places() {
                let found = texts.iter().any(|t| {
                    t.replace("\r\n", "\n")
                        .split("\n\n")
                        .any(|p| q.answered_by(place, p))
                });
                assert!(found, "odpověď v dokumentech není: {} ({place})", q.text);
            }
        }
    }
}
