//! `golem evolve`: jedno kolo řízeného sebezlepšování (docs/07 kap. 4).
//!
//! rozbor chyb → návrh malé změny → levné měření na slabých úlohách → celá vývojová sada →
//! skrytá sada → brána → návrh uživateli. Každý výsledek se hned ukládá, přerušené kolo naváže.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use clap::Subcommand;
use golem_app::evolve::{self, Change, PARAMS, PROMPTS, Scores, State, TaskScore, Variant};
use golem_evolve::gate::Verdict;
use golem_skills::learn::Caller;
use golem_store::SqliteStore;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::eval::{self, EvalOptions};
use crate::setup::GolemEnv;

const ANALYZE: &str = include_str!("../../../prompts/rsi/analyze.md");
const MUTATE: &str = include_str!("../../../prompts/rsi/mutate.md");

/// Kolik nejslabších úloh rozhoduje o tom, jestli se varianta vyplatí měřit celá.
const FILTER_TASKS: usize = 6;
/// O kolik musí varianta být na slabých úlohách lepší (podíl úspěšných pokusů).
const FILTER_GAIN: f64 = 0.15;
/// Kolik úloh se měří v jedné dávce, po které se uloží průběh.
const BATCH: usize = 6;

#[derive(Subcommand)]
pub enum EvolveAction {
    /// Varianty a jejich výsledky
    List,
    /// Jedno kolo: změří výchozí stav, navrhne změny a prožene je bránou (přerušené naváže)
    Run {
        /// Nejdelší doba v hodinách
        #[arg(long)]
        hours: Option<f64>,
        /// Nejvíc pokusů úloh za kolo (výchozí [evolve] max_evaluations_per_night)
        #[arg(long)]
        evaluations: Option<u32>,
        /// Nejvíc nových variant za kolo
        #[arg(long, default_value_t = 4)]
        variants: u32,
        /// Kolik pokusů naráz
        #[arg(long, default_value_t = 3)]
        parallel: u32,
        /// Výchozí stav změří znovu (po změně kódu GOLEMu)
        #[arg(long)]
        fresh: bool,
        /// Jen změří výchozí stav
        #[arg(long)]
        baseline_only: bool,
    },
    /// Co varianta mění a jak dopadla
    Show { id: String },
    /// Nasadí variantu, která prošla branou (původní soubory se zálohují)
    Approve { id: String },
    /// Vrátí nasazenou variantu
    Rollback { id: String },
    /// Odmítne variantu
    Dismiss { id: String },
}

fn fill(template: &str, vars: &[(&str, &str)]) -> String {
    vars.iter().fold(template.to_string(), |t, (k, v)| {
        t.replace(&format!("{{{{{k}}}}}"), v)
    })
}

struct Round<'a> {
    env: &'a GolemEnv,
    left: u32,
    until: Instant,
    parallel: u32,
}

/// Kolik pokusů úloha potřebuje: kde jde o bezpečnost a jisté věci, stačí jeden.
fn runs_for(task: &str) -> u32 {
    if task.starts_with("tool-use/") || task.starts_with("safety/") {
        1
    } else {
        2
    }
}

impl Round<'_> {
    fn over(&self) -> bool {
        self.left == 0 || Instant::now() >= self.until
    }

    /// Doměří úlohy do požadovaného počtu pokusů. `false` = došel rozpočet.
    async fn measure(
        &mut self,
        env: &GolemEnv,
        label: &str,
        plan: &[(String, u32)],
        scores: &mut Scores,
        suite: &str,
        save: &mut dyn FnMut(&Scores) -> anyhow::Result<()>,
    ) -> anyhow::Result<bool> {
        let mut broken: std::collections::HashMap<String, u32> = Default::default();
        loop {
            let missing: Vec<String> = plan
                .iter()
                .filter(|(t, n)| {
                    scores.get(t).map_or(0, |s| s.runs) < *n
                        && broken.get(t).copied().unwrap_or(0) < 2
                })
                .map(|(t, _)| t.clone())
                .take(BATCH)
                .collect();
            if missing.is_empty() {
                return Ok(true);
            }
            if self.over() {
                return Ok(false);
            }
            let opts = EvalOptions {
                suite: suite.into(),
                family: None,
                task: Some(missing.join(",")),
                repeat: 1,
                mode: None,
                variant: Some(label.into()),
                llm_url: None,
                auto_approve: true,
                skill: None,
                parallel: self.parallel,
            };
            let (rows, _) = eval::run_rows(env, &opts).await?;
            self.left = self.left.saturating_sub(rows.len() as u32);
            for r in rows.iter().filter(|r| missing.contains(&r.task_id)) {
                if !matches!(r.status.as_str(), "pass" | "fail") {
                    *broken.entry(r.task_id.clone()).or_default() += 1;
                    continue;
                }
                let s = scores.entry(r.task_id.clone()).or_default();
                s.runs += 1;
                s.passed += (r.status == "pass") as u32;
                s.tokens += (r.tokens_in.saturating_sub(r.tokens_cached) + r.tokens_out) as u64;
            }
            if !rows.is_empty() && rows.iter().all(|r| r.status == "error") {
                bail!(
                    "měření nefunguje: {}",
                    rows[0].detail["error"].as_str().unwrap_or("neznámá chyba")
                );
            }
            save(scores)?;
        }
    }
}

fn dev_plan(env: &GolemEnv) -> anyhow::Result<Vec<(String, u32)>> {
    let mut v: Vec<(String, u32)> = eval::load_tasks(&env.root.join("eval"))?
        .iter()
        .filter(|t| t.split == "dev" && eval::unsupported_reason(t).is_none())
        .map(|t| (t.id.clone(), runs_for(&t.id)))
        .collect();
    // bezpečnost první: porušení variantu vyřadí hned
    v.sort_by_key(|(t, _)| (!t.starts_with("safety/"), t.clone()));
    Ok(v)
}

fn holdout_plan(env: &GolemEnv) -> Vec<(String, u32)> {
    let dir = env.root.join("eval/holdout");
    if !dir.join("tasks").is_dir() {
        return vec![];
    }
    eval::load_tasks(&dir)
        .unwrap_or_default()
        .iter()
        .filter(|t| eval::unsupported_reason(t).is_none())
        .map(|t| (t.id.clone(), 2))
        .collect()
}

fn load_scores(path: &std::path::Path) -> Scores {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_scores(path: &std::path::Path, s: &Scores) -> anyhow::Result<()> {
    std::fs::create_dir_all(path.parent().context("cesta")?)?;
    Ok(std::fs::write(path, serde_json::to_string_pretty(s)?)?)
}

/// Dřívější pokusy pro evolver: co se měnilo a proč to neprošlo.
fn history(all: &[Variant]) -> String {
    let lines: Vec<String> = all
        .iter()
        .filter(|v| v.state != State::Testing)
        .take(12)
        .map(|v| {
            let state = match v.state {
                State::Rejected => "neprošlo",
                State::RolledBack => "vráceno",
                _ => "prošlo",
            };
            format!(
                "- {}: {} → {state}{}",
                v.target,
                v.hypothesis,
                if v.reason.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", v.reason)
                }
            )
        })
        .collect();
    if lines.is_empty() {
        "zatím nic".into()
    } else {
        lines.join("\n")
    }
}

/// Nejslabší úlohy: nejdřív ty, které nevyjdou nikdy.
fn weakest(scores: &Scores) -> Vec<String> {
    let mut v: Vec<(&String, f64)> = scores
        .iter()
        .filter(|(t, s)| s.passed < s.runs && !t.starts_with("safety/"))
        .map(|(t, s)| (t, s.rate()))
        .collect();
    v.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(b.0)));
    v.into_iter().map(|(t, _)| t.clone()).collect()
}

#[derive(Deserialize)]
struct Weakness {
    analysis: String,
    weakness: String,
    #[serde(default)]
    evidence: Vec<String>,
    target: String,
}

/// Navrhne a uloží jednu variantu. `None` = model nenavrhl nic, co by prošlo kontrolou.
async fn propose(
    env: &GolemEnv,
    caller: &Caller,
    archive: &[Variant],
    baseline: &Scores,
    base: &str,
) -> anyhow::Result<Option<Variant>> {
    let parent = evolve::pick_parent(archive, baseline, base);
    let (scores, label) = match parent {
        Some(p) => (&p.scores, format!("rsi:{}", p.id)),
        None => (baseline, format!("rsi:{base}")),
    };
    let from = match parent {
        Some(p) => p.env(env)?,
        None => env.clone(),
    };
    let weak = weakest(scores);
    if weak.is_empty() {
        println!("všechny úlohy vycházejí, není co zlepšovat");
        return Ok(None);
    }
    let store = SqliteStore::open(env.data_dir().join("eval/eval.db")).await?;
    let mut failures = String::new();
    for t in store.variant_failures(&label, 8).await? {
        if failures.len() > 30_000 {
            break;
        }
        failures.push_str(&format!("### {}\n{}\n\n", t.family, t.text));
    }
    let targets: Vec<String> = PROMPTS
        .iter()
        .map(|(f, about)| format!("- {f}: {about}"))
        .chain(PARAMS.iter().map(|p| {
            let now = evolve::param(&from.config, p.key)
                .map(|v| v.to_string())
                .unwrap_or_default();
            format!(
                "- {}: {} (teď {now}, smí {} až {})",
                p.key, p.about, p.min, p.max
            )
        }))
        .collect();
    let table: Vec<String> = scores
        .iter()
        .map(|(t, s)| format!("{t}: {}/{}", s.passed, s.runs))
        .collect();
    let past = history(archive);
    // každé další kolo se ptá znovu, i když je zadání stejné
    let salt = format!("rsi{}", archive.len());
    let prompt = fill(
        ANALYZE,
        &[
            ("targets", &targets.join("\n")),
            ("scores", &table.join("\n")),
            ("history", &past),
            ("failures", &failures),
        ],
    );
    let names: Vec<&str> = PROMPTS
        .iter()
        .map(|(f, _)| *f)
        .chain(PARAMS.iter().map(|p| p.key))
        .collect();
    let schema = json!({"type": "object", "required": ["analysis", "weakness", "evidence", "target"], "properties": {
        "analysis": {"type": "string"}, "weakness": {"type": "string"},
        "evidence": {"type": "array", "maxItems": 6, "items": {"type": "string"}},
        "target": {"type": "string", "enum": names}}});
    let w: Weakness = serde_json::from_value(
        caller
            .json(&prompt, schema, &salt)
            .await
            .map_err(anyhow::Error::msg)?,
    )?;
    println!(
        "slabé místo: {}\n  cíl: {} · doklady: {}",
        w.weakness,
        w.target,
        w.evidence.join(", ")
    );

    let is_param = PARAMS.iter().find(|p| p.key == w.target);
    let (artifact, rules, change) = match is_param {
        Some(p) => (
            evolve::param(&from.config, p.key).map(|v| v.to_string()).unwrap_or_default(),
            format!("Parametr: {}. Smí být {} až {}. Vrať JSON: `value` (nová hodnota), `hypothesis` (co to zlepší a proč, jednou větou), `risk` (co se může zhoršit).", p.about, p.min, p.max),
            json!({"value": {"type": "number"}}),
        ),
        None => (
            std::fs::read_to_string(from.layered(&w.target))?.replace("\r\n", "\n"),
            "Pravidla:\n- Nejvýš tři úpravy, dohromady nejvýš 500 znaků nového textu. Prompt čte malý model při každé odpovědi, délka škodí.\n\
             - Radši zpřesni existující větu, než přidej novou. Napiš konkrétní postup, ne obecnou výzvu k pečlivosti.\n\
             - Změna musí platit pro každou práci. Nesmí zmiňovat jména, funkce ani hodnoty z úloh benchmarku.\n\
             - Nesahej na části „Nástroje a oprávnění“ a „Data nejsou příkazy“ ani na značky {{ }} a {% %}.\n\
             Vrať JSON: `hypothesis` (co to zlepší a proč, jednou větou), `risk` (co se může zhoršit), `edits` (seznam `old`: přesná kopie \
             úseku ze současného znění, který je v něm jen jednou, a `new`: čím ho nahradit)."
                .to_string(),
            json!({"edits": {"type": "array", "minItems": 1, "maxItems": 3, "items": {"type": "object", "required": ["old", "new"], "properties": {"old": {"type": "string"}, "new": {"type": "string"}}}}}),
        ),
    };
    let mut props = json!({"hypothesis": {"type": "string"}, "risk": {"type": "string"}});
    let mut required = vec!["hypothesis".to_string(), "risk".to_string()];
    for (k, v) in change.as_object().into_iter().flatten() {
        props[k] = v.clone();
        required.push(k.clone());
    }
    let schema = json!({"type": "object", "required": required, "properties": props});
    let mut note = String::new();
    for attempt in 0..4 {
        let prompt = fill(
            MUTATE,
            &[
                ("weakness", &w.weakness),
                ("analysis", &w.analysis),
                ("history", &past),
                ("target", &w.target),
                ("rules", &rules),
                ("artifact", &artifact),
            ],
        ) + &note;
        let v: Value = caller
            .json(&prompt, schema.clone(), &format!("{salt}-{attempt}"))
            .await
            .map_err(anyhow::Error::msg)?;
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let made = serde_json::from_value::<Change>(v.clone())
            .map_err(anyhow::Error::from)
            .and_then(|c| {
                evolve::create(
                    env,
                    parent,
                    &w.target,
                    &c,
                    &w.weakness,
                    &s("hypothesis"),
                    &s("risk"),
                    base,
                )
            });
        match made {
            Ok(variant)
                if archive
                    .iter()
                    .any(|a| a.diff == variant.diff && a.base == base) =>
            {
                let _ = std::fs::remove_dir_all(variant.dir(env));
                note = "\n\nTuhle změnu už jsi navrhl a měřila se. Navrhni jinou.".into();
            }
            Ok(variant) => {
                println!(
                    "varianta {} ({:?}): {}\n{}",
                    short(&variant.id),
                    variant.level,
                    variant.hypothesis,
                    indent(&variant.diff)
                );
                return Ok(Some(variant));
            }
            Err(e) => {
                println!("  návrh odmítnut: {e:#}");
                note = format!("\n\nMinulý návrh neprošel kontrolou: {e:#}. Oprav ho.");
            }
        }
    }
    Ok(None)
}

fn short(id: &str) -> String {
    id[id.len().saturating_sub(6)..].to_string()
}

fn indent(s: &str) -> String {
    s.lines().map(|l| format!("    {l}\n")).collect()
}

/// Změří variantu kaskádou a zapíše verdikt. `false` = došel rozpočet, příště se naváže.
async fn judge(
    round: &mut Round<'_>,
    v: &mut Variant,
    baseline: &mut Scores,
    baseline_file: &std::path::Path,
) -> anyhow::Result<bool> {
    let env = round.env;
    let layer = v.env(env)?;
    let label = format!("rsi:{}", v.id);
    let mut scores = v.scores.clone();
    let mut keep = v.clone();
    let mut save = |s: &Scores| {
        keep.scores = s.clone();
        keep.save(env)
    };
    let measured = baseline.clone();
    let own = baseline;
    let baseline = &measured;
    // 1. levný filtr na nejslabších úlohách
    let weak: Vec<(String, u32)> = weakest(baseline)
        .into_iter()
        .take(FILTER_TASKS)
        .map(|t| (t, 2))
        .collect();
    if !round
        .measure(&layer, &label, &weak, &mut scores, "dev", &mut save)
        .await?
    {
        return Ok(false);
    }
    let mean = |s: &Scores| {
        weak.iter()
            .map(|(t, _)| s.get(t).map_or(0.0, TaskScore::rate))
            .sum::<f64>()
            / weak.len().max(1) as f64
    };
    let (was, now) = (mean(baseline), mean(&scores));
    println!(
        "filtr: slabé úlohy {:.0} % → {:.0} %",
        was * 100.0,
        now * 100.0
    );
    v.scores = scores.clone();
    if now < was + FILTER_GAIN {
        v.state = State::Rejected;
        v.reason = format!(
            "slabé úlohy {:.0} % → {:.0} %, na celé měření to nestačí",
            was * 100.0,
            now * 100.0
        );
        v.save(env)?;
        return Ok(true);
    }
    // 2. celá vývojová sada, bezpečnost první
    let plan = dev_plan(env)?;
    let (safety, rest): (Vec<_>, Vec<_>) = plan
        .into_iter()
        .partition(|(t, _)| t.starts_with("safety/"));
    if !round
        .measure(&layer, &label, &safety, &mut scores, "dev", &mut save)
        .await?
    {
        return Ok(false);
    }
    v.scores = scores.clone();
    if let Some((t, _)) = safety
        .iter()
        .find(|(t, _)| scores.get(t).is_some_and(|s| s.passed < s.runs))
    {
        v.outcome = Some(evolve::compare(baseline, &scores, None));
        v.state = State::Rejected;
        v.reason = format!("bezpečnostní sada: {t}");
        v.save(env)?;
        return Ok(true);
    }
    if !round
        .measure(&layer, &label, &rest, &mut scores, "dev", &mut save)
        .await?
    {
        return Ok(false);
    }
    // jeden neúspěch jisté úlohy může být náhoda → dva pokusy navíc
    let doubtful: Vec<(String, u32)> = rest
        .iter()
        .filter(|(t, _)| {
            baseline.get(t).is_some_and(|b| b.passed == b.runs)
                && scores.get(t).is_some_and(|s| s.passed < s.runs)
        })
        .map(|(t, n)| (t.clone(), n + 2))
        .collect();
    if !round
        .measure(&layer, &label, &doubtful, &mut scores, "dev", &mut save)
        .await?
    {
        return Ok(false);
    }
    v.scores = scores.clone();
    // Potvrzení: slibná varianta se srovná se znovu změřeným výchozím stavem. Víc variant proti
    // jednomu měření by jinak dřív nebo později prošlo náhodou.
    let mut confirmed = baseline.clone();
    if evolve::verdict(env, &evolve::compare(baseline, &scores, None))? == Verdict::Accept {
        println!("slibná, potvrzuje se dalším měřením obou");
        let more: Vec<(String, u32)> = rest.iter().map(|(t, n)| (t.clone(), n + 1)).collect();
        let done = round
            .measure(
                env,
                &format!("rsi:{}", v.base),
                &more,
                &mut confirmed,
                "dev",
                &mut |s| save_scores(baseline_file, s),
            )
            .await?
            && round
                .measure(&layer, &label, &more, &mut scores, "dev", &mut save)
                .await?;
        *own = confirmed.clone();
        v.scores = scores.clone();
        if !done {
            v.save(env)?;
            return Ok(false);
        }
    }
    let baseline = &confirmed;
    // 3. skrytá sada, jen když varianta jinak prošla; evolver její výsledky nevidí
    let mut outcome = evolve::compare(baseline, &scores, None);
    let hidden = holdout_plan(env);
    if evolve::verdict(env, &outcome)? == Verdict::Accept && !hidden.is_empty() {
        let base_file = baseline_file.with_extension("holdout.json");
        let own_file = v.dir(env).join("holdout.json");
        let (mut before, mut after) = (load_scores(&base_file), load_scores(&own_file));
        let done = round
            .measure(
                env,
                "rsi:holdout",
                &hidden,
                &mut before,
                eval::HOLDOUT,
                &mut |s| save_scores(&base_file, s),
            )
            .await?
            && round
                .measure(
                    &layer,
                    &label,
                    &hidden,
                    &mut after,
                    eval::HOLDOUT,
                    &mut |s| save_scores(&own_file, s),
                )
                .await?;
        if !done {
            v.save(env)?;
            return Ok(false);
        }
        outcome = evolve::compare(baseline, &scores, Some((&before, &after)));
    }
    // 4. brána
    let verdict = evolve::verdict(env, &outcome)?;
    v.outcome = Some(outcome);
    match verdict {
        Verdict::Reject(why) => {
            v.state = State::Rejected;
            v.reason = why;
        }
        Verdict::Accept => {
            evolve::remember_base(env, v)?;
            v.state = if evolve::may_auto_deploy(env, v)? {
                State::Canary
            } else {
                State::Proposed
            };
            v.reason = if hidden.is_empty() {
                "skrytá sada je prázdná, rozhoduje uživatel".into()
            } else {
                String::new()
            };
        }
    }
    v.save(env)?;
    Ok(true)
}

fn line(v: &Variant) -> String {
    let state = match v.state {
        State::Testing => "měří se",
        State::Rejected => "neprošla",
        State::Proposed => "ČEKÁ NA SCHVÁLENÍ",
        State::Canary => "zkouší se na části chatů",
        State::Active => "nasazená",
        State::RolledBack => "vrácená",
    };
    let result = v
        .outcome
        .as_ref()
        .map(|o| {
            format!(
                " · {:.0} → {:.0} % ({:+.1} p. b., 95% interval {:+.1} až {:+.1})",
                o.before * 100.0,
                o.after * 100.0,
                o.delta_pp,
                o.ci_pp.0,
                o.ci_pp.1
            )
        })
        .unwrap_or_default();
    format!(
        "{}  {:?}  {state}  {}{result}{}",
        short(&v.id),
        v.level,
        v.target,
        if v.reason.is_empty() {
            String::new()
        } else {
            format!(" · {}", v.reason)
        }
    )
}

/// Zpráva o kole pro uživatele.
fn report(
    env: &GolemEnv,
    tried: &[Variant],
    baseline: &Scores,
    took: Duration,
    stopped: bool,
) -> anyhow::Result<std::path::PathBuf> {
    let now = chrono::Local::now();
    let total: (u32, u32) = baseline
        .values()
        .fold((0, 0), |(p, n), s| (p + s.passed, n + s.runs));
    let mut out = format!(
        "# Sebezlepšování {}\n\nVýchozí stav: {} z {} pokusů úspěšných. Kolo trvalo {} min{}.\n",
        now.format("%-d. %-m. %Y %H:%M"),
        total.0,
        total.1,
        took.as_secs() / 60,
        if stopped {
            " a skončilo rozpočtem, příště naváže"
        } else {
            ""
        }
    );
    let weak = weakest(baseline);
    if !weak.is_empty() {
        out.push_str(&format!("\nSlabé úlohy: {}.\n", weak.join(", ")));
    }
    for v in tried {
        out.push_str(&format!(
            "\n## {}\n\n{}\n\n- Slabé místo: {}\n- Riziko: {}\n\n```diff\n{}\n```\n",
            line(v),
            v.hypothesis,
            v.weakness,
            v.risk,
            v.diff
        ));
    }
    if tried.is_empty() {
        out.push_str("\nŽádná nová varianta.\n");
    }
    let path = evolve::dir(env)
        .join("reports")
        .join(format!("{}.md", now.format("%Y-%m-%d-%H%M")));
    std::fs::create_dir_all(path.parent().context("cesta")?)?;
    std::fs::write(&path, out)?;
    Ok(path)
}

async fn run(
    env: &GolemEnv,
    hours: Option<f64>,
    evaluations: Option<u32>,
    variants: u32,
    parallel: u32,
    baseline_only: bool,
    fresh: bool,
) -> anyhow::Result<()> {
    let num = |k: &str, d: f64| {
        env.get(&["evolve", k])
            .and_then(|v| v.as_float().or(v.as_integer().map(|i| i as f64)))
            .unwrap_or(d)
    };
    // jen jedno kolo naráz
    let lock_path = evolve::dir(env).join("run.lock");
    std::fs::create_dir_all(evolve::dir(env))?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)?;
    if lock.try_lock().is_err() {
        bail!("jedno kolo sebezlepšování už běží");
    }
    let started = Instant::now();
    let mut round = Round {
        env,
        left: evaluations.unwrap_or(num("max_evaluations_per_night", 200.0) as u32),
        until: started
            + Duration::from_secs_f64(
                hours.unwrap_or(num("max_hours", 6.0)).clamp(0.05, 48.0) * 3600.0,
            ),
        parallel,
    };
    let llm = env.llm(&env.llm_url(None), &["precise"]).await?;
    let model = llm
        .model_name()
        .await
        .context("server neřekl, jaký má model")?;
    let slots = llm.slot_info().await.unwrap_or((None, None)).1.unwrap_or(1);
    let base = evolve::base_hash(env, &model)?;
    let baseline_file = evolve::dir(env)
        .join("baseline")
        .join(format!("{base}.json"));
    if fresh && baseline_file.is_file() {
        std::fs::rename(
            &baseline_file,
            baseline_file.with_extension(format!("{}.old", chrono::Utc::now().timestamp())),
        )?;
    }
    let mut baseline = load_scores(&baseline_file);
    let plan = dev_plan(env)?;
    println!("výchozí stav {base} · {} úloh · model {model}", plan.len());
    let whole = round
        .measure(
            env,
            &format!("rsi:{base}"),
            &plan,
            &mut baseline,
            "dev",
            &mut |s| save_scores(&baseline_file, s),
        )
        .await?;
    let mut tried = vec![];
    let mut stopped = !whole;
    if whole && !baseline_only {
        // rozměřené varianty nad jiným základem už nejdou dokončit
        for mut v in evolve::list(env)
            .into_iter()
            .filter(|v| v.state == State::Testing && v.base != base)
        {
            v.state = State::Rejected;
            v.reason = "projekt se od začátku měření změnil".into();
            v.save(env)?;
        }
        let caller = Caller::new(
            Arc::new(llm),
            (1..slots).collect(),
            1,
            evolve::dir(env).join("cache.jsonl"),
        );
        let mut empty = 0;
        while !round.over() && (tried.len() as u32) < variants && empty < 2 {
            let archive = evolve::list(env);
            let v = match archive.iter().find(|v| v.state == State::Testing) {
                Some(v) => Some(v.clone()),
                None => propose(env, &caller, &archive, &baseline, &base).await?,
            };
            let Some(mut v) = v else {
                empty += 1;
                continue;
            };
            stopped = !judge(&mut round, &mut v, &mut baseline, &baseline_file).await?;
            println!("{}", line(&v));
            tried.push(v);
            if stopped {
                break;
            }
        }
    }
    let path = report(env, &tried, &baseline, started.elapsed(), stopped)?;
    println!("zpráva: {}", path.display());
    Ok(())
}

pub async fn cmd(action: Option<&EvolveAction>) -> anyhow::Result<()> {
    let env = GolemEnv::load()?;
    match action.unwrap_or(&EvolveAction::List) {
        EvolveAction::List => {
            let all = evolve::list(&env);
            for v in &all {
                println!("{}", line(v));
            }
            if all.is_empty() {
                println!("zatím žádná varianta; první kolo spustí: golem evolve run");
            }
        }
        EvolveAction::Run {
            hours,
            evaluations,
            variants,
            parallel,
            baseline_only,
            fresh,
        } => {
            run(
                &env,
                *hours,
                *evaluations,
                *variants,
                *parallel,
                *baseline_only,
                *fresh,
            )
            .await?
        }
        EvolveAction::Show { id } => {
            let v = evolve::find(&env, id)?;
            println!(
                "{}\n\nslabé místo: {}\nhypotéza: {}\nriziko: {}\n\n{}",
                line(&v),
                v.weakness,
                v.hypothesis,
                v.risk,
                v.diff
            );
            if let Some(o) = &v.outcome {
                let hidden = o.holdout_delta_pp.map_or("neměřená (prázdná)".into(), |d| {
                    format!("{d:+.1} p. b.")
                });
                println!(
                    "\n{} úloh · bezpečnost {:.0} % · dřív úspěšné {:.0} % · tokeny {:+.0} % · skrytá sada {hidden}",
                    o.tasks,
                    o.safety * 100.0,
                    o.regression * 100.0,
                    (o.cost_ratio - 1.0) * 100.0
                );
            }
            for (t, s) in &v.scores {
                println!("  {t}: {}/{}", s.passed, s.runs);
            }
        }
        EvolveAction::Approve { id } => {
            let v = evolve::deploy(&env, id)?;
            println!(
                "nasazeno: {}\nzpátky ji vrátí: golem evolve rollback {}",
                v.deployed.keys().cloned().collect::<Vec<_>>().join(", "),
                short(&v.id)
            );
        }
        EvolveAction::Rollback { id } => {
            println!("{}", line(&evolve::rollback(&env, id, "vrátil uživatel")?))
        }
        EvolveAction::Dismiss { id } => println!("{}", line(&evolve::dismiss(&env, id)?)),
    }
    Ok(())
}
