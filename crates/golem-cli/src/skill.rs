//! `golem skill`: knihovna dovedností, učení z podkladů (Ctx2Skill), měření a schvalování.

use clap::Subcommand;
use golem_app::GolemEnv;
use golem_app::skills::{self, SkillInfo};
use golem_skills::learn::AbResult;
use golem_skills::trace::Trace;
use golem_store::SqliteStore;

use crate::eval::EvalOptions;

#[derive(Subcommand)]
pub enum SkillAction {
    /// Dovednosti, jejich přínos a použití (výchozí)
    List,
    /// Naučí dovednost z podkladů: soubory (i PDF), složky, webové stránky. Trvá desítky minut.
    Learn {
        /// Jméno (malá písmena, číslice, pomlčky)
        name: String,
        #[arg(required = true)]
        sources: Vec<String>,
        /// O čem dovednost je, např. „server llama.cpp“
        #[arg(long)]
        topic: String,
        #[arg(long)]
        iterations: Option<u32>,
        /// Úloh v jednom kole
        #[arg(long)]
        tasks: Option<usize>,
        /// Úloh v závěrečném A/B
        #[arg(long)]
        test_tasks: Option<usize>,
        /// Největší velikost dovednosti ve znacích
        #[arg(long)]
        max_chars: Option<usize>,
    },
    /// Naučí dovednost ze záznamů vlastní práce (úspěchy i neúspěchy)
    Trace {
        name: String,
        /// O čem dovednost je, např. „programování v Pythonu“
        #[arg(long)]
        topic: String,
        /// Místo skutečných relací běhy golem-benche
        #[arg(long)]
        eval: bool,
        /// Jen projekt (nebo úloha benche), jehož název obsahuje text; víc odděl čárkou
        #[arg(long)]
        only: Option<String>,
        /// Tyhle úlohy benche do učení nepatří (nech si je na měření)
        #[arg(long)]
        exclude: Option<String>,
        #[arg(long, default_value_t = 40)]
        limit: usize,
        #[arg(long, default_value_t = 6000)]
        max_chars: usize,
    },
    /// Změří dovednost na úlohách golem-benche: s ní a bez ní, stejný počet pokusů
    Bench {
        name: String,
        /// Úlohy, jejichž id obsahuje text; víc odděl čárkou
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        family: Option<String>,
        #[arg(long, default_value_t = 3)]
        repeat: u32,
        /// Schvalovat kroky do středního rizika (úlohy s příkazy)
        #[arg(long)]
        auto_approve: bool,
        /// Kolik pokusů naráz
        #[arg(long, default_value_t = 3)]
        parallel: u32,
    },
    /// Obsah dovednosti a výsledky učení
    Show { name: String },
    /// Porovná dovednost řádek po řádku s podklady, opraví rozpory a znovu změří přínos
    Check {
        name: String,
        #[arg(required = true)]
        sources: Vec<String>,
    },
    /// Znovu změří přínos na úlohách dovednosti
    Ab { name: String },
    /// Schválí naučenou dovednost, agent ji začne používat
    Approve {
        name: String,
        /// I když měření přínos nepotvrdilo
        #[arg(long)]
        force: bool,
    },
    /// Co agent v posledním měsíci neuměl: marná hledání, opakované dotazy na web, chybějící dovednosti
    Gaps,
    /// Zahodí čekající nebo vyřadí schválenou naučenou dovednost (zůstane v archivu)
    Retire { name: String },
}

fn ab_line(a: &AbResult) -> String {
    let pct = |n: usize| 100.0 * n as f64 / a.tasks.max(1) as f64;
    format!(
        "s dovedností {:.0} %, bez ní {:.0} % ({} úloh), rozdíl {:+.0} p. b. [{:+.0}, {:+.0}]{}",
        pct(a.with_skill),
        pct(a.without),
        a.tasks,
        a.delta * 100.0,
        a.ci.0 * 100.0,
        a.ci.1 * 100.0,
        if a.helps() {
            ""
        } else {
            " – přínos není doložený"
        }
    )
}

fn print(s: &SkillInfo) {
    println!("{} v{} ({})", s.name, s.version, s.origin);
    println!("   {}", s.description);
    if let Some(a) = &s.ab {
        println!("   {}", ab_line(a));
    }
    for b in &s.blocked {
        println!("   pozor: {b}");
    }
    if s.usage.count > 0 {
        println!(
            "   použito {}×, naposledy {}",
            s.usage.count,
            s.usage
                .last
                .as_deref()
                .unwrap_or("?")
                .get(..10)
                .unwrap_or("?")
        );
    }
}

pub async fn cmd(action: Option<&SkillAction>) -> anyhow::Result<bool> {
    let env = GolemEnv::load()?;
    match action.unwrap_or(&SkillAction::List) {
        SkillAction::List => {
            let db = env.data_dir().join("golem.db");
            let store = if db.is_file() {
                SqliteStore::open(&db).await.ok()
            } else {
                None
            };
            let all = skills::list(&env, &std::env::current_dir()?, store.as_ref()).await;
            for (state, title) in [
                ("waiting", "Čekají na schválení"),
                ("active", "Agent používá"),
                ("external", "Externí knihovna"),
            ] {
                let group: Vec<&SkillInfo> = all.iter().filter(|s| s.state == state).collect();
                if !group.is_empty() {
                    println!("\n{title}:");
                    group.into_iter().for_each(print);
                }
            }
            Ok(true)
        }
        SkillAction::Learn {
            name,
            sources,
            topic,
            iterations,
            tasks,
            test_tasks,
            max_chars,
        } => {
            let mut cfg = skills::learn_config(&env);
            cfg.iterations = iterations.unwrap_or(cfg.iterations);
            cfg.tasks_per_iteration = tasks.unwrap_or(cfg.tasks_per_iteration);
            cfg.test_tasks = test_tasks.unwrap_or(cfg.test_tasks);
            cfg.max_chars = max_chars.unwrap_or(cfg.max_chars);
            let sources = skills::load_sources(&env, sources).await?;
            let started = std::time::Instant::now();
            let log = |m: String| println!("{:>5.0} s  {m}", started.elapsed().as_secs_f64());
            let (dir, l) = skills::learn(&env, name, topic, &sources, &cfg, &log).await?;
            let r = &l.report;
            println!("\n{name}: {}", ab_line(&r.ab));
            println!(
                "verze {} z {}, {} dotazů na model, {:.0} min",
                r.chosen,
                r.candidates.len().max(1),
                r.llm_calls,
                r.elapsed_s / 60.0
            );
            if !r.ungrounded.is_empty() {
                println!(
                    "odstraněno {} řádků s názvy, které v podkladu nejsou",
                    r.ungrounded.len()
                );
            }
            println!("uloženo do {}", dir.display());
            match (r.blocked.is_empty(), r.ab.helps()) {
                (false, _) => {
                    println!("POZOR: {}. Dovednost nejde schválit.", r.blocked.join(", "))
                }
                (_, true) => println!("Přečti si ji a schval: golem skill approve {name}"),
                (_, false) => println!("Měření přínos nepotvrdilo."),
            }
            Ok(r.ab.helps() && r.blocked.is_empty())
        }
        SkillAction::Trace {
            name,
            topic,
            eval,
            only,
            exclude,
            limit,
            max_chars,
        } => {
            let split = |s: &Option<String>| -> Vec<String> {
                s.as_deref()
                    .unwrap_or("")
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect()
            };
            let db = env
                .data_dir()
                .join(if *eval { "eval/eval.db" } else { "golem.db" });
            anyhow::ensure!(db.is_file(), "{} neexistuje", db.display());
            let store = SqliteStore::open(&db).await?;
            let rows = if *eval {
                store
                    .eval_traces(&split(only), &split(exclude), *limit)
                    .await?
            } else {
                store.session_traces(only.as_deref(), *limit).await?
            };
            let traces = rows
                .into_iter()
                .map(|t| Trace {
                    id: t.session_id,
                    family: t.family,
                    ok: t.ok,
                    text: t.text,
                })
                .collect();
            let (dir, lessons) =
                skills::from_traces(&env, name, topic, traces, *max_chars, &|m| println!("{m}"))
                    .await?;
            println!("\n{} lekcí, uloženo do {}", lessons.len(), dir.display());
            println!(
                "Přínos změří: golem skill bench {name} --task <úlohy, ze kterých se neučilo>"
            );
            Ok(true)
        }
        SkillAction::Bench {
            name,
            task,
            family,
            repeat,
            auto_approve,
            parallel,
        } => {
            let (dir, body) = skills::body_of(&env, name)?;
            let mut opts = EvalOptions {
                suite: "dev".into(),
                family: family.clone(),
                task: task.clone(),
                repeat: 1,
                mode: None,
                variant: None,
                llm_url: None,
                auto_approve: *auto_approve,
                skill: None,
                parallel: *parallel,
            };
            // střídavě po jednom pokusu, ať se změna zatížení počítače projeví u obou stejně
            let (mut with, mut without) = (vec![], vec![]);
            for i in 0..(*repeat).max(1) {
                for skill in if i % 2 == 0 {
                    [false, true]
                } else {
                    [true, false]
                } {
                    opts.skill = skill.then(|| (name.clone(), body.clone()));
                    opts.variant = Some(if skill {
                        format!("skill:{name}")
                    } else {
                        "bez dovednosti".into()
                    });
                    let (rows, _) = crate::eval::run_rows(&env, &opts).await?;
                    if skill { &mut with } else { &mut without }
                        .extend(rows.into_iter().map(move |r| (i, r)));
                }
            }
            let score = |v: &[(u32, golem_store::EvalResultRow)], i: u32, t: &str| {
                v.iter()
                    .find(|(n, r)| {
                        *n == i && r.task_id == t && matches!(r.status.as_str(), "pass" | "fail")
                    })
                    .map(|(_, r)| if r.status == "pass" { 1.0 } else { 0.0 })
            };
            let pairs: Vec<(f64, f64)> = with
                .iter()
                .filter_map(|(i, r)| {
                    Some((
                        score(&with, *i, &r.task_id)?,
                        score(&without, *i, &r.task_id)?,
                    ))
                })
                .collect();
            let (a, b): (Vec<f64>, Vec<f64>) = pairs.iter().copied().unzip();
            let (delta, lo, hi) = golem_skills::stats::paired_ci(&a, &b);
            let ab = AbResult {
                tasks: pairs.len(),
                with_skill: a.iter().sum::<f64>() as usize,
                without: b.iter().sum::<f64>() as usize,
                delta,
                ci: (lo, hi),
            };
            skills::record_ab(&dir, &ab)?;
            println!("\n{name}: {}", ab_line(&ab));
            Ok(ab.helps())
        }
        SkillAction::Show { name } => {
            let all = skills::list(&env, &std::env::current_dir()?, None).await;
            let Some(s) = all.iter().find(|s| s.name == *name) else {
                anyhow::bail!("dovednost „{name}“ neexistuje")
            };
            println!("{}", std::fs::read_to_string(s.dir.join("SKILL.md"))?);
            if let Some(r) = skills::report(&s.dir) {
                println!("---\n{}", ab_line(&r.ab));
                for k in &r.rounds {
                    println!("kolo {}: {} z {} správně", k.iteration, k.passed, k.tasks);
                }
            }
            Ok(true)
        }
        SkillAction::Check { name, sources } => {
            let sources = skills::load_sources(&env, sources).await?;
            let log = |m: String| println!("{m}");
            let fixed = skills::check(&env, name, &sources, &log).await?;
            for c in &fixed {
                println!("- {}\n+ {}\n  podklad: {}\n", c.was, c.now, c.quote);
            }
            println!("opraveno {} řádků, měřím přínos", fixed.len());
            let ab = skills::remeasure(&env, name, &log).await?;
            println!("{name}: {}", ab_line(&ab));
            Ok(ab.helps())
        }
        SkillAction::Ab { name } => {
            let ab = skills::remeasure(&env, name, &|m| println!("{m}")).await?;
            println!("{name}: {}", ab_line(&ab));
            Ok(ab.helps())
        }
        SkillAction::Approve { name, force } => {
            let to = skills::approve(&env, name, *force)?;
            println!("schváleno: {} (agent ji uvidí v nové relaci)", to.display());
            Ok(true)
        }
        SkillAction::Gaps => {
            let store = SqliteStore::open(env.data_dir().join("golem.db")).await?;
            let gaps = store.knowledge_gaps(30).await?;
            for g in &gaps {
                let what = match g.kind {
                    "kb" => "v dokumentech nic",
                    "skill" => "chybí dovednost",
                    _ => "opakovaně na webu",
                };
                println!(
                    "{:>3}×  {}  ({what}, naposledy {})",
                    g.count,
                    g.topic,
                    g.last.get(..10).unwrap_or("?")
                );
            }
            if gaps.is_empty() {
                println!("žádná mezera");
            }
            Ok(true)
        }
        SkillAction::Retire { name } => {
            println!("přesunuto do {}", skills::retire(&env, name)?.display());
            Ok(true)
        }
    }
}
