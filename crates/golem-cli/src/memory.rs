//! `golem memory`: dlouhodobá paměť NCM (docs/06) z příkazové řádky – přehled, výpis, hledání,
//! detail, archivace, připnutí, konsolidace („spánek“), export a import JSONL.

use std::io::Write;
use std::path::PathBuf;

use clap::Subcommand;
use golem_app::GolemEnv;
use golem_app::memory::{
    ConsolidationSchedule, MemorySettings, last_consolidation, run_consolidation,
};
use golem_memory::store::NodeRow;
use golem_memory::{ConsolidationReport, Cue, SqliteMemory, short_id};
use golem_store::SqliteStore;

#[derive(Subcommand)]
pub enum MemoryAction {
    /// Přehled: počty podle stavu, druhu a scope, poslední konsolidace (výchozí)
    Stats,
    /// Nejnovější vzpomínky
    List {
        /// Jen jeden scope (global, user, project:<cesta>, persona:<id>)
        #[arg(long)]
        scope: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Hledání jako při vybavování (vektory + fulltext + aktivace)
    Search {
        query: String,
        #[arg(long)]
        scope: Option<String>,
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    /// Detail vzpomínky a její hrany (id plné nebo krátké m:xxxxxx)
    Show { id: String },
    /// Archivace: z vybavování zmizí, z disku ne
    Forget { id: String },
    /// Připnout (nikdy se nezapomene); --off připnutí zruší
    Pin {
        id: String,
        #[arg(long)]
        off: bool,
    },
    /// Záznamy rozhovorů, ze kterých nevznikla vzpomínka (zjištěno nástrojem / neověřeno)
    Records {
        #[arg(long)]
        scope: Option<String>,
        /// Jen záznamy obsahující tato slova
        #[arg(long)]
        text: Option<String>,
        #[arg(long, short = 'n', default_value_t = 20)]
        limit: usize,
    },
    /// Profil uživatele (výběr vzpomínek ve scope user, který dostává systémový prompt);
    /// vždy se přepočítá z aktuální paměti
    Profile,
    /// Konsolidace („spánek“): vektory, reflexe ze shluků, rozpory, archivace starých
    Consolidate {
        /// Jen ukázat plán (bez modelu a bez zápisu)
        #[arg(long)]
        dry_run: bool,
    },
    /// Export do JSONL (schemas/memory.schema.json), bez vektorů
    Export {
        /// Soubor (jinak standardní výstup)
        #[arg(long, short)]
        out: Option<PathBuf>,
        /// I nahrazené a archivované
        #[arg(long)]
        all: bool,
        #[arg(long)]
        scope: Option<String>,
    },
    /// Import JSONL (existující id se přeskočí), pak doplnění vektorů
    Import { file: PathBuf },
    /// Benchmark paměti proti samotnému vektorovému hledání (eval/memory)
    Bench(crate::membench::BenchArgs),
}

fn line(r: &NodeRow) -> String {
    let flag = match (r.pinned, r.status.as_str()) {
        (true, _) => " 📌",
        (_, "active") => "",
        (_, "superseded") => " (nahrazená)",
        _ => " (archiv)",
    };
    format!(
        "[m:{}] {:<10} {:<5.1} {}  {}{flag}\n           {}",
        short_id(&r.id),
        r.kind,
        r.importance,
        r.created_at.format("%-d. %-m. %Y"),
        r.scope,
        r.content.replace('\n', " ")
    )
}

async fn open(env: &GolemEnv) -> anyhow::Result<(MemorySettings, std::sync::Arc<SqliteMemory>)> {
    let settings = MemorySettings::from_env(env)
        .ok_or_else(|| anyhow::anyhow!("paměť je vypnutá ([memory] enabled = false)"))?;
    let mem = settings.open().await.ok_or_else(|| {
        anyhow::anyhow!("paměť se nepodařilo otevřít ({})", settings.db.display())
    })?;
    Ok((settings, mem))
}

async fn find(mem: &SqliteMemory, raw: &str) -> anyhow::Result<NodeRow> {
    if let Some(r) = mem
        .resolve(raw, true)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?
    {
        return Ok(r);
    }
    let short = raw
        .trim()
        .trim_start_matches("[m:")
        .trim_start_matches("m:")
        .trim_end_matches(']');
    let n = mem
        .find_short(short, true)
        .await
        .map(|v| v.len())
        .unwrap_or(0);
    if n > 1 {
        anyhow::bail!("krátké id {raw} není jednoznačné ({n} vzpomínek) – použij celé id");
    }
    anyhow::bail!("vzpomínku {raw} nenacházím")
}

pub fn print_report(r: &ConsolidationReport) {
    let what = if r.dry_run {
        "Plán konsolidace"
    } else {
        "Konsolidace"
    };
    println!(
        "{what} (vzpomínky od {}):",
        r.since
            .map(|t| t
                .with_timezone(&chrono::Local)
                .format("%-d. %-m. %Y %H:%M")
                .to_string())
            .unwrap_or("–".into())
    );
    if r.dry_run {
        println!("  bez vektoru: {}", r.missing_vectors);
    } else {
        println!(
            "  doplněné vektory: {} (chybělo {})",
            r.reembedded, r.missing_vectors
        );
    }
    println!("  shluky k zobecnění: {}", r.clusters.len());
    for c in &r.clusters {
        println!(
            "    {} vzpomínek v {}: {}",
            c.ids.len(),
            c.scope,
            c.ids
                .iter()
                .map(|i| format!("m:{}", short_id(i)))
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
    if !r.dry_run {
        println!(
            "  reflexe: {} nových, {} posílených, {} zahozených (volání modelu: {})",
            r.reflections.len(),
            r.reinforced.len(),
            r.skipped,
            r.llm_calls
        );
    }
    if !r.superseded.is_empty() {
        println!("  změny nalezené při porovnání: {}", r.superseded.len());
        for (old, new) in &r.superseded {
            println!("    [m:{}] nahradila [m:{}]", short_id(new), short_id(old));
        }
    }
    if !r.contradictions.is_empty() {
        println!("  rozpory k rozhodnutí ({}):", r.contradictions.len());
        for k in &r.contradictions {
            println!(
                "    {}: {}",
                k.ids
                    .iter()
                    .map(|i| format!("m:{}", short_id(i)))
                    .collect::<Vec<_>>()
                    .join(" × "),
                k.description
            );
        }
    }
    println!(
        "  {}: {}",
        if r.dry_run {
            "k archivaci"
        } else {
            "archivováno"
        },
        r.archived.len()
    );
    if r.expired_records > 0 {
        println!("  prošlé záznamy rozhovorů: {}", r.expired_records);
    }
    for e in &r.errors {
        println!("  ⚠ {e}");
    }
}

pub async fn cmd(action: Option<&MemoryAction>) -> anyhow::Result<bool> {
    let env = GolemEnv::load()?;
    if let Some(MemoryAction::Bench(args)) = action {
        return crate::membench::run(&env, args).await;
    }
    let (settings, mem) = open(&env).await?;
    let err = |e: golem_memory::anyhow_like::Error| anyhow::anyhow!("{e}");
    match action.unwrap_or(&MemoryAction::Stats) {
        MemoryAction::Bench(_) => unreachable!("vyřízeno výš"),
        MemoryAction::Stats => {
            let s = mem.stats().await.map_err(err)?;
            println!("Paměť: {}", settings.db.display());
            let fmt = |v: &serde_json::Value| {
                v.as_object()
                    .map(|m| {
                        m.iter()
                            .map(|(k, v)| format!("{k} {v}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .filter(|t| !t.is_empty())
                    .unwrap_or("–".into())
            };
            println!("  stav:   {}", fmt(&s["status"]));
            println!("  druhy:  {}", fmt(&s["kind"]));
            println!("  scope:  {}", fmt(&s["scope"]));
            println!(
                "  hrany {} · připnuté {} · vektory v RAM {} · bez vektoru {} · záznamy rozhovorů {}",
                s["edges"], s["pinned"], s["indexed"], s["missing_vectors"], s["records"]
            );
            let sched = ConsolidationSchedule::from_env(&env);
            let store = SqliteStore::open(&settings.db).await.ok();
            let last = match &store {
                Some(st) => last_consolidation(st).await,
                None => None,
            };
            println!(
                "  konsolidace: {} · poslední {}",
                sched
                    .cron
                    .as_deref()
                    .map(|c| format!("démon podle „{c}“ po {} min nečinnosti", sched.idle_min))
                    .unwrap_or("jen ručně (consolidation_cron není nastavený)".into()),
                last.map(|t| t
                    .with_timezone(&chrono::Local)
                    .format("%-d. %-m. %Y %H:%M")
                    .to_string())
                    .unwrap_or("nikdy".into())
            );
        }
        MemoryAction::List { scope, limit } => {
            let rows = mem.list(scope.as_deref(), *limit).await.map_err(err)?;
            if rows.is_empty() {
                println!("Žádné vzpomínky.");
            }
            for r in rows {
                println!("{}", line(&r));
            }
        }
        MemoryAction::Search {
            query,
            scope,
            limit,
        } => {
            let mut cue = Cue::new(query.clone());
            cue.scopes = scope.iter().cloned().collect();
            cue.k_max = *limit;
            cue.token_budget = 100_000;
            let r = mem.recall(&cue).await.map_err(err)?;
            if r.is_empty() {
                println!("Nic nenalezeno.");
            }
            for i in &r.items {
                println!(
                    "[m:{}] {:<10} skóre {:.2}  {}\n           {}",
                    short_id(&i.id),
                    i.kind,
                    i.score,
                    i.scope,
                    i.text()
                );
            }
            for x in &r.records {
                println!("{}\n           relevance {:.2}", x.line(), x.relevance);
            }
            eprintln!(
                "— {} kandidátů, {:.0} ms (embedding {:.0} ms)",
                r.candidates, r.timings.total_ms, r.timings.embed_ms
            );
        }
        MemoryAction::Show { id } => {
            let r = find(&mem, id).await?;
            println!("{}", line(&r));
            println!(
                "  id {} · jistota {:.2} · síla {:.1} · valence {}{}",
                r.id,
                r.confidence,
                r.strength,
                r.valence,
                r.session_id
                    .as_deref()
                    .map(|s| format!(" · relace {s}"))
                    .unwrap_or_default()
            );
            let edges = mem.edges_of(&r.id).await.map_err(err)?;
            for (src, dst, kind, w) in edges {
                let (dir, other) = if src == r.id {
                    ("→", dst)
                } else {
                    ("←", src)
                };
                let text = mem
                    .get(&other)
                    .await
                    .ok()
                    .flatten()
                    .map(|o| o.content.chars().take(70).collect::<String>())
                    .unwrap_or_default();
                println!("  {dir} {kind:<13} {w:.2} [m:{}] {text}", short_id(&other));
            }
            for e in mem.episodes_of(&r.id).await.map_err(err)? {
                println!(
                    "  původní záznam {}:",
                    e["created_at"]
                        .as_str()
                        .unwrap_or("")
                        .get(..10)
                        .unwrap_or("")
                );
                for l in e["text"].as_str().unwrap_or("").lines() {
                    println!("    {l}");
                }
            }
        }
        MemoryAction::Forget { id } => {
            if let Some((rid, _)) = mem.resolve_record(id).await.map_err(err)? {
                mem.delete_records(std::slice::from_ref(&rid))
                    .await
                    .map_err(err)?;
                println!("Záznam rozhovoru [m:{}] smazán.", short_id(&rid));
                return Ok(true);
            }
            let r = find(&mem, id).await?;
            if mem.archive(&r.id).await.map_err(err)? {
                settings.refresh_profile(&mem).await;
                println!("Archivováno: [m:{}] {}", short_id(&r.id), r.content);
            } else {
                println!("[m:{}] už není aktivní ({}).", short_id(&r.id), r.status);
            }
        }
        MemoryAction::Pin { id, off } => {
            let r = find(&mem, id).await?;
            mem.set_pinned(&r.id, !off).await.map_err(err)?;
            settings.refresh_profile(&mem).await;
            println!(
                "{} [m:{}] {}",
                if *off { "Odepnuto:" } else { "Připnuto:" },
                short_id(&r.id),
                r.content
            );
        }
        MemoryAction::Records { scope, text, limit } => {
            let v = mem
                .list_records(scope.as_deref(), text.as_deref(), None, *limit)
                .await
                .map_err(err)?;
            let items = v["items"].as_array().cloned().unwrap_or_default();
            if items.is_empty() {
                println!("Žádné záznamy.");
            }
            for r in items {
                let s = |k: &str| r[k].as_str().unwrap_or("").to_string();
                println!(
                    "[m:{}] {}  {}  {}\n           {}",
                    s("short"),
                    match r["origin"].as_str() {
                        Some("tools") => format!("zjištěno: {}", s("source")),
                        _ => "neověřeno".into(),
                    },
                    s("created_at").get(..10).unwrap_or(""),
                    s("scope"),
                    s("text").replace('\n', "\n           ")
                );
            }
        }
        MemoryAction::Profile => {
            let text = settings.refresh_profile(&mem).await.unwrap_or_default();
            if text.is_empty() {
                println!("Profil uživatele je prázdný (žádná aktivní vzpomínka ve scope user).");
            } else {
                print!("{text}");
                if let Some(p) = settings.profile_path() {
                    println!(
                        "\n(uloženo do {}; dostává ho systémový prompt)",
                        p.display()
                    );
                }
            }
        }
        MemoryAction::Consolidate { dry_run } => {
            let store = SqliteStore::open(&settings.db).await.ok();
            let rep = run_consolidation(&env, *dry_run, store.as_ref()).await?;
            print_report(&rep);
            return Ok(rep.errors.is_empty());
        }
        MemoryAction::Export { out, all, scope } => {
            let lines = mem
                .export_jsonl(scope.as_deref(), *all)
                .await
                .map_err(err)?;
            let mut text = lines.join("\n");
            text.push('\n');
            match out {
                Some(p) => {
                    std::fs::write(p, text)?;
                    eprintln!("Exportováno {} řádků do {}", lines.len(), p.display());
                }
                None => std::io::stdout().write_all(text.as_bytes())?,
            }
        }
        MemoryAction::Import { file } => {
            let text = std::fs::read_to_string(file)?;
            let rep = mem.import_jsonl(&text).await.map_err(err)?;
            println!(
                "Import: {} vzpomínek, {} epizod, {} hran, {} už existovalo, {} neplatných řádků",
                rep.nodes,
                rep.episodes,
                rep.edges,
                rep.existing,
                rep.invalid.len()
            );
            for (n, why) in rep.invalid.iter().take(20) {
                println!("  řádek {n}: {why}");
            }
            let episodes = mem.embed_episodes(100_000).await.unwrap_or(0);
            match mem.reembed_missing(100_000).await.map(|n| n + episodes) {
                Ok(n) if n > 0 => println!("Doplněné vektory: {n}"),
                Ok(_) => {}
                Err(e) => println!("⚠ vektory se nedoplnily ({e}) – doplní je konsolidace"),
            }
            return Ok(rep.invalid.is_empty());
        }
    }
    Ok(true)
}
