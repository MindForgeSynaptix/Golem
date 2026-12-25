//! `golem kb`: knowledge base (docs/06 kap. 8) z příkazové řádky – přidání souborů, složek
//! a webových stránek, výpis, hledání, detail, odebrání, doplnění vektorů.

use std::path::PathBuf;
use std::sync::Arc;

use clap::Subcommand;
use golem_app::GolemEnv;
use golem_app::kb::{KbSettings, fill_vectors, import_path, import_url};
use golem_app::memory::project_scope;
use golem_app::scan::{Scans, may_be_scan};
use golem_memory::{AddOutcome, KnowledgeBase};

#[derive(Subcommand)]
pub enum KbAction {
    /// Přehled: počet dokumentů, úseků a vektorů (výchozí)
    Stats,
    /// Přidá soubory, složky (rekurzivně, podle .gitignore) nebo URL; změněný obsah = nová verze
    Add {
        /// Cesty nebo http(s) adresy
        #[arg(required = true)]
        targets: Vec<String>,
        /// Kde dokument platí: global (všude) nebo project (jen v aktuální složce)
        #[arg(long, default_value = "global")]
        scope: String,
    },
    /// Dokumenty
    List {
        /// global, project, nebo celý scope (project:<cesta>)
        #[arg(long)]
        scope: Option<String>,
    },
    /// Hledání jako nástroj agenta (vektory + fulltext)
    Search {
        query: String,
        #[arg(long)]
        scope: Option<String>,
        #[arg(long, default_value_t = 5)]
        limit: usize,
    },
    /// Úsek (kb:xxxxxx) se sousedními, nebo dokument (id, krátké id, cesta) s osnovou
    Show { id: String },
    /// Odebere dokument (id, krátké id nebo zdroj)
    Remove { id: String },
    /// Doplní chybějící vektory (výpadek embedding serveru, nový model)
    Reembed,
    /// Změří hledání na otázkách z eval/kb/questions.toml, bez rerankeru a s ním
    Bench {
        /// Jiný soubor s otázkami
        #[arg(long)]
        questions: Option<PathBuf>,
        /// Kolik kandidátů reranker přečte (výchozí podle [kb] rerank_candidates)
        #[arg(long)]
        candidates: Option<usize>,
        /// Nechá hlavní model napsat dotazy, jako když nástroj `kb` volá agent, a změří i je
        #[arg(long)]
        model: bool,
    },
}

fn scope_arg(raw: &str) -> anyhow::Result<String> {
    Ok(match raw {
        "global" => "global".into(),
        "project" => project_scope(&std::env::current_dir()?),
        s if s.starts_with("project:") => s.to_string(),
        other => anyhow::bail!("neznámý scope {other:?} (global, project, project:<cesta>)"),
    })
}

async fn open(env: &GolemEnv) -> anyhow::Result<(KbSettings, Arc<KnowledgeBase>)> {
    let settings = KbSettings::from_env(env)
        .ok_or_else(|| anyhow::anyhow!("knowledge base je vypnutá ([kb] enabled = false)"))?;
    let kb = settings.open().await.ok_or_else(|| {
        anyhow::anyhow!("knowledge base nejde otevřít ({})", settings.db.display())
    })?;
    Ok((settings, kb))
}

fn kb_err(e: golem_memory::anyhow_like::Error) -> anyhow::Error {
    anyhow::anyhow!("{e}")
}

/// `false` = příkaz selhal (exit 1).
pub async fn cmd(action: Option<&KbAction>) -> anyhow::Result<bool> {
    let env = GolemEnv::load()?;
    if let Some(KbAction::Bench {
        questions,
        candidates,
        model,
    }) = action
    {
        let settings = KbSettings::from_env(&env)
            .ok_or_else(|| anyhow::anyhow!("knowledge base je vypnutá ([kb] enabled = false)"))?;
        return crate::kbbench::cmd(&env, &settings, questions.as_ref(), *candidates, *model).await;
    }
    let (settings, kb) = open(&env).await?;
    match action.unwrap_or(&KbAction::Stats) {
        KbAction::Bench { .. } => unreachable!("vyřízeno výš"),
        KbAction::Stats => {
            let s = kb.stats().await.map_err(kb_err)?;
            println!("Knowledge base: {}", settings.db.display());
            println!(
                "  dokumenty {} · úseky {} · vektory v RAM {} · bez vektoru {}",
                s["documents"], s["chunks"], s["indexed"], s["missing_vectors"]
            );
            if let Some(m) = s["scope"].as_object() {
                for (k, v) in m {
                    println!("  {k}: {v}");
                }
            }
            if s["documents"] == 0 {
                println!("\nPřidej dokumenty: golem kb add <soubor|složka|url> [--scope project]");
            }
            Ok(true)
        }
        KbAction::Add { targets, scope } => {
            let scope = scope_arg(scope)?;
            let mut ok = true;
            let mut scans = None;
            if targets.iter().any(|t| may_be_scan(t)) {
                scans = Scans::from_env(&env, settings.scan_pages).await;
            }
            if let Some(s) = &mut scans {
                s.on_page = Some(Arc::new(|n, total| eprintln!("  sken: strana {n} z {total}")));
            }
            for t in targets {
                if t.starts_with("http://") || t.starts_with("https://") {
                    let Some(web) = env.web_config() else {
                        eprintln!("{t}: web je vypnutý ([web] enabled = false)");
                        ok = false;
                        continue;
                    };
                    match import_url(&kb, &web, t, &scope).await {
                        Ok(AddOutcome::Added { chunks, .. }) => {
                            println!("+ {t} ({chunks} úseků, obsah z webu = nedůvěryhodný)")
                        }
                        Ok(AddOutcome::Updated {
                            version, chunks, ..
                        }) => println!("~ {t} verze {version} ({chunks} úseků)"),
                        Ok(AddOutcome::Unchanged { .. }) => println!("= {t} beze změny"),
                        Err(e) => {
                            eprintln!("{t}: {e}");
                            ok = false;
                        }
                    }
                    continue;
                }
                let rep = import_path(&kb, &settings, &PathBuf::from(t), &scope, scans.as_ref()).await?;
                println!(
                    "{t}: přidáno {}, aktualizováno {}, beze změny {}, úseků {}",
                    rep.added, rep.updated, rep.unchanged, rep.chunks
                );
                for (s, why) in rep.skipped.iter().take(15) {
                    println!("  přeskočeno {s}: {why}");
                }
                if rep.skipped.len() > 15 {
                    println!("  … přeskočeno dalších {}", rep.skipped.len() - 15);
                }
                for (s, e) in &rep.errors {
                    eprintln!("  chyba {s}: {e}");
                    ok = false;
                }
            }
            if let Err(e) = fill_vectors(&env, &settings, &kb, usize::MAX >> 1).await {
                eprintln!("vektory se nepodařilo dopočítat: {e:#}");
            }
            let missing = kb.missing_vectors().await.map_err(kb_err)?;
            if missing > 0 {
                println!(
                    "\n{missing} úseků nemá vektor (embedding server neběží?) – najde je fulltext; \
                     doplní je `golem kb reembed` nebo noční konsolidace."
                );
            }
            Ok(ok)
        }
        KbAction::List { scope } => {
            let scopes = match scope {
                Some(s) => vec![scope_arg(s)?],
                None => vec![],
            };
            let docs = kb.list(&scopes).await.map_err(kb_err)?;
            if docs.is_empty() {
                println!("Žádné dokumenty.");
            }
            for d in docs {
                println!(
                    "[{}] {}  v{} · {} úseků · {} kB · {}{}\n         {}",
                    d.short,
                    d.title,
                    d.version,
                    d.chunks,
                    (d.bytes + 1023) / 1024,
                    d.scope,
                    if d.trust == "local" { "" } else { " · web" },
                    d.source
                );
            }
            Ok(true)
        }
        KbAction::Search {
            query,
            scope,
            limit,
        } => {
            let scopes = match scope {
                Some(s) => vec![scope_arg(s)?],
                None => vec![],
            };
            let r = kb.search(query, &scopes, *limit).await.map_err(kb_err)?;
            println!(
                "{} výsledků z {} kandidátů · embedding {:.0} ms · reranker {} · celkem {:.0} ms\n",
                r.hits.len(),
                r.candidates,
                r.embed_ms,
                match (&r.rerank_error, r.rerank_ms) {
                    (Some(e), _) => format!("neodpověděl ({e})"),
                    (None, ms) if ms > 0.0 => format!("{ms:.0} ms"),
                    _ => "vypnutý".into(),
                },
                r.total_ms
            );
            for h in &r.hits {
                println!(
                    "{}\n   (skóre {:.4}, {})\n",
                    h.render(),
                    h.score,
                    h.via.join("+")
                );
            }
            Ok(!r.hits.is_empty())
        }
        KbAction::Show { id } => {
            if let Some(hits) = kb.read(id, 1, &[]).await.map_err(kb_err)? {
                for h in hits {
                    println!("{}\n", h.render());
                }
                return Ok(true);
            }
            let Some(d) = kb.resolve_doc(id).await.map_err(kb_err)? else {
                eprintln!("{id} není úsek ani dokument (nebo krátké id není jednoznačné).");
                return Ok(false);
            };
            println!(
                "{}\n  zdroj {} ({})\n  id {} · verze {} · {} · {} · {} kB · změna {}",
                d.title,
                d.source,
                d.source_kind,
                d.id,
                d.version,
                d.format,
                d.scope,
                (d.bytes + 1023) / 1024,
                d.updated_at
            );
            for c in kb.outline(&d.id).await.map_err(kb_err)? {
                println!("  [kb:{}] ř. {}–{}  {}", c.0, c.1, c.2, c.3);
            }
            Ok(true)
        }
        KbAction::Remove { id } => {
            let Some(d) = kb.resolve_doc(id).await.map_err(kb_err)? else {
                eprintln!("Dokument {id} neexistuje (nebo krátké id není jednoznačné).");
                return Ok(false);
            };
            kb.remove(&d.id).await.map_err(kb_err)?;
            golem_app::scan::forget(&env.data_dir(), &d.source);
            println!("Odebráno: {} ({})", d.title, d.source);
            Ok(true)
        }
        KbAction::Reembed => {
            let n = fill_vectors(&env, &settings, &kb, 100_000).await?;
            println!(
                "Doplněno vektorů: {n}, chybí: {}",
                kb.missing_vectors().await.map_err(kb_err)?
            );
            Ok(true)
        }
    }
}
