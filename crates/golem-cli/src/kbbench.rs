//! `golem kb bench`: měření hledání v knowledge base (docs/16 kap. 4). Dokumenty projektu se
//! naimportují do vlastní databáze `data/eval/kb/bench.db` a stejné otázky jdou přes hledání bez
//! rerankeru a s ním. Bez hlavního modelu: správnost určují řetězce, které má úsek obsahovat.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use golem_app::GolemEnv;
use golem_app::kb::{KbSettings, import_path};
use golem_memory::{KbSearch, KnowledgeBase};
use serde::Deserialize;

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
    kind: String,
}

impl Question {
    fn answered_by(&self, passage: &str) -> bool {
        // zalomení řádku uvnitř hledaného textu nevadí
        let norm = |s: &str| {
            s.split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase()
        };
        let p = norm(passage);
        let has = |s: &String| p.contains(&norm(s));
        (!self.expect.is_empty() && self.expect.iter().all(has)) || self.any.iter().any(has)
    }

    /// Pořadí prvního správného výsledku (od 1).
    fn rank(&self, r: &KbSearch) -> Option<usize> {
        r.hits
            .iter()
            .position(|h| self.answered_by(&format!("{}\n{}", h.context, h.content)))
            .map(|i| i + 1)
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
        .find(|q| q.expect.is_empty() && q.any.is_empty())
    {
        bail!("otázka bez `expect` i `any`: {}", q.text);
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

async fn run(kb: &KnowledgeBase, questions: &[Question], k: usize) -> anyhow::Result<Vec<Row>> {
    let mut out = vec![];
    for q in questions {
        let r = kb
            .search(&q.text, &[], k)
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
        let r = import_path(&ranked, &settings, f, "global").await?;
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
    let reachable = run(&pool, &questions, n)
        .await?
        .iter()
        .filter(|r| r.rank.is_some())
        .count();
    println!(
        "Správný úsek je mezi prvními {n} kandidáty u {reachable} z {} otázek (strop rerankeru).\n",
        questions.len()
    );
    let a = run(&plain, &questions, TOP).await?;
    let b = run(&ranked, &questions, TOP).await?;
    let used = b.iter().filter(|r| r.reranked).count();
    println!("| řazení | otázek | 1. místo | do 3 | do {TOP} | MRR | ms medián | ms p95 |");
    println!("|---|---|---|---|---|---|---|---|");
    let mut kinds: Vec<&str> = questions.iter().map(|q| q.kind.as_str()).collect();
    kinds.sort_unstable();
    kinds.dedup();
    let arms: &[(&str, &[Row])] = if used > 0 {
        &[("RRF", &a), ("RRF + reranker", &b)]
    } else {
        &[("RRF", &a)]
    };
    for &(name, rows) in arms {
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
        let questions = load(&root.join("eval/kb/questions.toml")).unwrap();
        assert!(questions.len() >= 30);
        let mut files = vec![];
        for s in SOURCES {
            markdown_files(&root.join(s), &mut files).unwrap();
        }
        let texts: Vec<String> = files
            .iter()
            .map(|f| std::fs::read_to_string(f).unwrap())
            .collect();
        for q in &questions {
            let found = texts.iter().any(|t| {
                t.replace("\r\n", "\n")
                    .split("\n\n")
                    .any(|p| q.answered_by(p))
            });
            assert!(found, "odpověď v dokumentech není: {}", q.text);
        }
    }
}
