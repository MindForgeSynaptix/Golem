//! Latence vybavování (docs/06 kap. 10: p95). Naplní soubor SQLite N syntetickými vzpomínkami
//! (text z české slovní zásoby, náhodné jednotkové vektory, ~3 hrany a ~4 přístupy na uzel) a
//! změří `recall` s dotazy přes skutečný embedding server.
//!
//! cargo run --release -p golem-memory --example recall_bench -- \
//!     --db <soubor.db> --nodes 10000 --queries 100 --embed http://127.0.0.1:7702

use std::sync::Arc;
use std::time::Instant;

use golem_llm::{EmbedKind, Embedder, HttpEmbedder};
use golem_memory::{Cue, EdgeKind, MemoryConfig, MemoryKind, NewMemory, SqliteMemory};

const WORDS: &[&str] = &[
    "parser",
    "konfigurace",
    "test",
    "build",
    "linker",
    "soubor",
    "projekt",
    "model",
    "server",
    "port",
    "chyba",
    "oprava",
    "commit",
    "větev",
    "relace",
    "agent",
    "nástroj",
    "politika",
    "schválení",
    "paměť",
    "vzpomínka",
    "dotaz",
    "embedding",
    "kontext",
    "token",
    "slot",
    "cache",
    "démon",
    "supervisor",
    "restart",
    "timeout",
    "spojení",
    "Telegram",
    "zpráva",
    "uživatel",
    "persona",
    "skill",
    "plán",
    "krok",
    "úloha",
    "benchmark",
    "měření",
    "latence",
    "grafika",
    "okno",
    "terminál",
    "příkaz",
    "shell",
    "cesta",
    "Windows",
    "Linux",
    "Python",
    "Rust",
    "cargo",
    "pytest",
    "závislost",
    "verze",
    "aktualizace",
    "záloha",
    "obnova",
    "export",
    "import",
    "schéma",
    "migrace",
    "tabulka",
    "index",
    "fulltext",
    "vektor",
    "hrana",
    "graf",
    "aktivace",
    "skóre",
    "váha",
    "rozpočet",
    "monitor",
    "GPU",
    "VRAM",
    "procesor",
    "vlákno",
    "fronta",
    "zámek",
    "race",
    "condition",
    "assert",
    "panika",
    "log",
    "událost",
    "audit",
    "hash",
    "podpis",
];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
    }
}

fn arg(name: &str, default: &str) -> String {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
        .unwrap_or_else(|| default.to_string())
}

fn pct(sorted: &[f64], p: f64) -> f64 {
    sorted[((sorted.len() as f64 - 1.0) * p).round() as usize]
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let db = arg("--db", "recall_bench.db");
    let n: usize = arg("--nodes", "10000").parse()?;
    let queries: usize = arg("--queries", "100").parse()?;
    let url = arg("--embed", "http://127.0.0.1:7702");
    let instruction = "Given a question or situation from an AI coding agent's work, retrieve memories that help with it";
    let embedder = HttpEmbedder::new(&url, "qwen3-embedding-0.6b")?
        .with_query_instruction(Some(instruction.into()));
    let dim = embedder
        .embed(&["test".into()], EmbedKind::Document)
        .await?[0]
        .len();
    let embedder: Arc<dyn Embedder> = Arc::new(embedder);

    let store = golem_store::SqliteStore::open(&db).await?;
    let mem = SqliteMemory::open(
        store.pool().clone(),
        Some(embedder.clone()),
        MemoryConfig::default(),
    )
    .await?;
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let have = mem.count().await? as usize;
    if have < n {
        let t = Instant::now();
        let mut ids: Vec<String> = Vec::with_capacity(n);
        for i in have..n {
            let len = 8 + rng.below(16);
            let text: Vec<&str> = (0..len).map(|_| WORDS[rng.below(WORDS.len())]).collect();
            let mut m = NewMemory::new(
                [
                    MemoryKind::Episodic,
                    MemoryKind::Semantic,
                    MemoryKind::Procedural,
                ][i % 3],
                ["global", "user", "project:golem", "project:jiny"][i % 4],
                format!("Vzpomínka {i}: {}.", text.join(" ")),
            );
            m.entities = vec![WORDS[rng.below(WORDS.len())].to_string()];
            m.importance = rng.below(100) as f32 / 100.0;
            let mut v: Vec<f32> = (0..dim).map(|_| rng.unit()).collect();
            let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            v.iter_mut().for_each(|x| *x /= norm);
            let id = mem.remember_with_vector(m, Some(v)).await?.id().to_string();
            if !ids.is_empty() {
                for _ in 0..3 {
                    let other = ids[rng.below(ids.len())].clone();
                    mem.add_edge(
                        &id,
                        &other,
                        EdgeKind::Semantic,
                        0.3 + rng.below(70) as f32 / 100.0,
                    )
                    .await?;
                }
            }
            if i % 2 == 0 {
                mem.record_access(&[id.clone(), id.clone(), id.clone()], "retrieved")
                    .await?;
            }
            ids.push(id);
        }
        eprintln!(
            "naplněno {} uzlů za {:.1} s",
            n - have,
            t.elapsed().as_secs_f64()
        );
    }
    let mem = SqliteMemory::open(
        store.pool().clone(),
        Some(embedder),
        MemoryConfig::default(),
    )
    .await?;
    eprintln!(
        "uzlů {} | vektorů v RAM {} × {dim}",
        mem.count().await?,
        mem.indexed()
    );

    let cues = [
        "Proč padá test parseru konfigurace po aktualizaci?",
        "Jak restartovat démona, když server neodpovídá na portu?",
        "Linker hlásí chybu při build projektu v cargo",
        "Kolik VRAM zabírá model a jak zmenšit kontext?",
        "Uživatel chce zálohu paměti a export do JSONL",
        "race condition ve frontě úloh, assert selhává náhodně",
        "Jak nastavit politiku schválení pro shell příkazy?",
        "Telegram zpráva nedorazila, timeout spojení",
    ];
    let mut total = vec![];
    let (mut emb, mut search, mut graph, mut score) = (vec![], vec![], vec![], vec![]);
    let mut items = 0usize;
    let mut cands = 0usize;
    for q in 0..queries + 3 {
        let mut cue = Cue::new(cues[q % cues.len()]);
        cue.scopes = vec!["project:golem".into(), "user".into(), "global".into()];
        cue.entities = vec![WORDS[rng.below(WORDS.len())].to_string()];
        let r = mem.recall(&cue).await?;
        if q < 3 {
            continue; // zahřátí
        }
        items += r.items.len();
        cands += r.candidates;
        total.push(r.timings.total_ms);
        emb.push(r.timings.embed_ms);
        search.push(r.timings.search_ms);
        graph.push(r.timings.graph_ms);
        score.push(r.timings.score_ms);
    }
    for v in [&mut total, &mut emb, &mut search, &mut graph, &mut score] {
        v.sort_by(f64::total_cmp);
    }
    println!(
        "dotazů {queries} | průměrně {:.1} kandidátů → {:.1} vzpomínek",
        cands as f64 / queries as f64,
        items as f64 / queries as f64
    );
    for (name, v) in [
        ("celkem", &total),
        ("embedding", &emb),
        ("hledání", &search),
        ("graf", &graph),
        ("skóre+MMR", &score),
    ] {
        println!(
            "{name:>10}: p50 {:6.1} ms | p95 {:6.1} ms | max {:6.1} ms",
            pct(v, 0.5),
            pct(v, 0.95),
            v[v.len() - 1]
        );
    }
    Ok(())
}
