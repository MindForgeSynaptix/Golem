//! Trenažér (docs/09): malí specialisté dotrénovaní na tomhle počítači.
//!
//! Specialista je popsaný v `config/trainer/<jméno>.toml`. Data mu vyrobí hlavní model, trénuje
//! `python/trainer` jako samostatný proces a měří se proti původnímu modelu na ručně psané sadě,
//! kterou trénink nikdy nevidí. Všechno leží v `[trainer] dir` (výchozí `data/training`):
//! `datasets/<jméno>-<hash>/`, `jobs/<id>/`, `base/` (GGUF původních modelů).

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use golem_gpu::LeaseKind;
use golem_skills::learn::Caller;
use golem_skills::stats::paired_ci;
use golem_trainer::ModelInfo;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::GolemEnv;
use crate::gpulease::GpuClient;

type Log<'a> = &'a (dyn Fn(String) + Sync);

/// Kolik požadavků napíše model naráz.
const BATCH: usize = 10;
/// Podobnost trojic písmen, od které je příklad kopie jiného.
const DUPLICATE: f64 = 0.6;
/// Podobnost s testovací sadou, od které příklad do trénování nesmí.
const LEAK: f64 = 0.45;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Specialist {
    pub name: String,
    pub base_model: String,
    /// Ručně psaná měřicí sada `{"text", "label"}` po řádcích.
    pub test: String,
    pub examples_per_label: usize,
    pub instruction: String,
    /// Kategorie a její popis pro výrobu dat.
    pub labels: BTreeMap<String, String>,
    /// Témata, která se při výrobě dat u kategorie střídají, ať žádné nepřevládne ani nechybí.
    #[serde(default)]
    pub topics: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub hyper: Hyper,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Hyper {
    pub method: String,
    pub epochs: f64,
    pub learning_rate: f64,
    pub batch_size: u32,
    pub max_seq_len: u32,
    pub lora_r: u32,
    pub seed: u32,
    pub quantization: String,
}

impl Default for Hyper {
    fn default() -> Self {
        Self {
            method: "auto".into(),
            epochs: 3.0,
            learning_rate: 2e-4,
            batch_size: 8,
            max_seq_len: 512,
            lora_r: 16,
            seed: 42,
            quantization: "q8_0".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Row {
    pub text: String,
    pub label: String,
}

/// Odpověď kontroly u příkladu, který se do dat nehodí. Specialista takovou kategorii mít nemůže.
const FAULTY: &str = "vadna";

/// Popis datasetu (`datasheet.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Datasheet {
    pub id: String,
    pub specialist: String,
    pub created_at: String,
    pub train: usize,
    pub val: usize,
    pub generated: usize,
    /// Útržky, neuzavřené uvozovky a slova v cizím písmu.
    #[serde(default)]
    pub broken: usize,
    pub duplicates: usize,
    /// Příklady podobné testovací sadě.
    pub leaked: usize,
    /// Příklady, u kterých se model při kontrole neshodl s vlastním zadáním.
    pub disputed: usize,
    pub per_label: BTreeMap<String, usize>,
}

/// Naměřený výsledek jednoho modelu.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Score {
    pub model: String,
    pub correct: usize,
    pub total: usize,
    /// Medián odezvy jednoho rozhodnutí.
    pub ms: u64,
    pub hits: Vec<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Measured {
    pub base: Score,
    pub tuned: Score,
    /// Rozdíl a jeho 95% interval (podíl správných).
    pub delta: f64,
    pub ci: (f64, f64),
    /// Totéž zadání u hlavního modelu, pro srovnání.
    #[serde(default)]
    pub main: Option<Score>,
}

/// Záznam v registru modelů (`jobs/<id>/record.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub specialist: String,
    /// running | failed | stopped | candidate | active | archived
    pub state: String,
    pub created_at: String,
    pub base_model: String,
    pub dataset: String,
    pub hyper: Hyper,
    #[serde(default)]
    pub model_blake3: Option<String>,
    #[serde(default)]
    pub model_bytes: Option<u64>,
    #[serde(default)]
    pub elapsed_s: f64,
    #[serde(default)]
    pub vram_mib: Option<u64>,
    /// VRAM vyžádaná u GPU arbitra (odhad), skutečná je ve `vram_mib`.
    #[serde(default)]
    pub planned_mib: u32,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub measured: Option<Measured>,
}

pub fn dir(env: &GolemEnv) -> PathBuf {
    let d = env
        .get(&["trainer", "dir"])
        .and_then(|v| v.as_str())
        .unwrap_or("data/training");
    env.root.join(d)
}

pub fn specialists(env: &GolemEnv) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(env.root.join("config/trainer"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            e.file_name()
                .to_str()?
                .strip_suffix(".toml")
                .map(str::to_string)
        })
        .collect();
    v.sort();
    v
}

pub fn specialist(env: &GolemEnv, name: &str) -> anyhow::Result<Specialist> {
    crate::skills::check_name(name)?;
    let path = env.root.join("config/trainer").join(format!("{name}.toml"));
    let text = std::fs::read_to_string(&path).with_context(|| {
        format!(
            "specialista {name} není v config/trainer (známe: {})",
            specialists(env).join(", ")
        )
    })?;
    let s: Specialist =
        toml::from_str(&text).with_context(|| format!("config/trainer/{name}.toml"))?;
    if s.labels.len() < 2 || s.labels.contains_key(FAULTY) {
        bail!("specialista potřebuje aspoň dvě kategorie a žádná se nesmí jmenovat {FAULTY}");
    }
    if let Some(l) = s.topics.keys().find(|l| !s.labels.contains_key(*l)) {
        bail!("témata má neznámá kategorie {l}");
    }
    if s.test.contains("eval/holdout") {
        bail!("skrytá sada se k měření specialistů nepoužívá");
    }
    Ok(s)
}

fn read_rows(path: &Path) -> anyhow::Result<Vec<Row>> {
    std::fs::read_to_string(path)
        .with_context(|| path.display().to_string())?
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| Ok(serde_json::from_str(l)?))
        .collect()
}

pub fn test_rows(env: &GolemEnv, s: &Specialist) -> anyhow::Result<Vec<Row>> {
    let rows = read_rows(&env.root.join(&s.test))?;
    if let Some(r) = rows.iter().find(|r| !s.labels.contains_key(&r.label)) {
        bail!("testovací sada má neznámou kategorii {}", r.label);
    }
    Ok(rows)
}

// ---------------------------------------------------------------- data

fn trigrams(s: &str) -> HashSet<[char; 3]> {
    let norm: Vec<char> = s
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    let words = norm
        .split(|c| *c == ' ')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(&' ');
    words.windows(3).map(|w| [w[0], w[1], w[2]]).collect()
}

fn similar(a: &HashSet<[char; 3]>, b: &HashSet<[char; 3]>) -> f64 {
    let both = a.intersection(b).count();
    both as f64 / (a.len() + b.len() - both).max(1) as f64
}

/// Odstraní kopie a příklady podobné testovací sadě. Vrací (nechané, kopie, úniky).
pub fn clean(rows: Vec<Row>, test: &[Row]) -> (Vec<Row>, usize, usize) {
    let test: Vec<_> = test.iter().map(|r| trigrams(&r.text)).collect();
    let (mut kept, mut seen, mut duplicates, mut leaked) =
        (vec![], Vec::<HashSet<[char; 3]>>::new(), 0, 0);
    for r in rows {
        let t = trigrams(&r.text);
        if test.iter().any(|x| similar(x, &t) >= LEAK) {
            leaked += 1;
        } else if seen.iter().any(|x| similar(x, &t) >= DUPLICATE) {
            duplicates += 1;
        } else {
            seen.push(t);
            kept.push(r);
        }
    }
    (kept, duplicates, leaked)
}

/// Řádky odpovědi bez číslování a odrážek. Zprávy se nepíšou do JSON: rovnou uvozovkou v textu
/// v něm model ukončil řetězec a z jedné zprávy byly dva útržky.
fn lines(answer: &str) -> Vec<String> {
    answer
        .lines()
        .map(|l| {
            let l = l.trim();
            let rest = l.trim_start_matches(|c: char| c.is_ascii_digit());
            let l = match rest.strip_prefix(['.', ')']) {
                Some(r) if rest.len() < l.len() && r.starts_with(' ') => r,
                _ => l
                    .strip_prefix(['-', '*', '•'])
                    .filter(|r| r.starts_with(' '))
                    .unwrap_or(l),
            };
            close_quotes(l.trim())
        })
        .filter(|l| !l.is_empty())
        .collect()
}

/// „slovo" → „slovo“
fn close_quotes(s: &str) -> String {
    let mut open = false;
    s.chars()
        .map(|c| match c {
            '„' => {
                open = true;
                c
            }
            '"' | '”' | '“' if open => {
                open = false;
                '“'
            }
            _ => c,
        })
        .collect()
}

/// Útržek, useknutá věta nebo slovo v jiném než latinském písmu.
fn broken(s: &str) -> bool {
    let count = |set: &[char]| s.chars().filter(|c| set.contains(c)).count();
    let latin = |c: char| !c.is_alphabetic() || c < '\u{250}';
    !s.starts_with(|c: char| c.is_alphanumeric() || "„\"'`".contains(c))
        || s.ends_with([':', ','])
        || s.split_whitespace().count() < 2
        || count(&['„']) != count(&['“', '”'])
        || !count(&['"']).is_multiple_of(2)
        || !s.chars().all(latin)
}

/// Styl, ve kterém jsou překlepy schválně, a proto se neopravuje.
const TYPOS: &str = "hovorově a s překlepem nebo bez diakritiky";

/// Pohledy, ze kterých se píšou příklady, ať nejsou všechny stejné.
const ANGLES: &[&str] = &[
    "stručné, tři až šest slov, jako rychlý příkaz",
    "běžná věta s konkrétním názvem, číslem nebo jménem",
    "delší zadání se dvěma větami a s důvodem",
    "otázka",
    TYPOS,
    "od někoho, kdo počítačům moc nerozumí",
    "od zkušeného odborníka, s odborným slovem",
    "z práce v malé firmě",
    "z domácnosti a rodiny",
    "od studenta",
    "navazuje na předchozí hovor (ale jde poznat, o co jde)",
    "na hraně s jinou kategorií, ale správně patří sem",
];

/// Vyrobí data hlavním modelem, zkontroluje je a uloží. Vrací popis datasetu.
pub async fn build_dataset(
    env: &GolemEnv,
    s: &Specialist,
    log: Log<'_>,
) -> anyhow::Result<Datasheet> {
    let test = test_rows(env, s)?;
    let llm = env.llm(&env.llm_url(None), &["precise", "write"]).await?;
    let slots = llm.slot_info().await.unwrap_or((None, None)).1.unwrap_or(1);
    let cache = dir(env).join("datasets/.runs").join(&s.name);
    std::fs::create_dir_all(&cache)?;
    // slot 0 patří hlavní relaci
    let caller = Caller::new(
        Arc::new(llm),
        (1..slots).collect(),
        3,
        cache.join("cache.jsonl"),
    );

    let mut jobs = vec![];
    // po kontrole a odstranění kopií zbude asi 70 %
    let rounds = (s.examples_per_label as f64 * 1.45 / BATCH as f64).ceil() as usize;
    for (label, about) in &s.labels {
        let others = s
            .labels
            .iter()
            .filter(|(l, _)| *l != label)
            .map(|(l, a)| format!("- {l}: {a}"))
            .collect::<Vec<_>>()
            .join("\n");
        for i in 0..rounds {
            let angle = ANGLES[i % ANGLES.len()];
            let topic = s
                .topics
                .get(label)
                .filter(|t| !t.is_empty())
                .map_or(String::new(), |t| {
                    format!(" Téma téhle sady: {}.", t[i % t.len()])
                });
            let spelling = if angle == TYPOS {
                "Překlepy a chybějící háčky jsou v pořádku, slova ale musí být česká a zpráva srozumitelná."
            } else {
                "Piš přirozenou a pravopisně správnou češtinou. Cizí slovo použij jen tam, kde ho lidé opravdu říkají."
            };
            let ask = format!(
                "Napiš {BATCH} různých zpráv, které uživatel česky pošle svému počítačovému asistentovi. Všechny patří do kategorie „{label}“: {about}.\n\n\
                 Styl: {angle}. Každá zpráva je o něčem jiném než ostatní, používej různá témata, slovesa a začátky. Název kategorie do zprávy nepiš.{topic} \
                 Sada číslo {}, vyhni se nejobvyklejším příkladům.\n\nDo těchto kategorií zprávy patřit nesmí:\n{others}\n\n\
                 {spelling} Každou zprávu napiš na samostatný řádek, bez číslování a bez dalšího textu.",
                i + 1
            );
            jobs.push((label.clone(), ask, format!("{label}{i}"), angle != TYPOS));
        }
    }
    log(format!("píšu příklady: {} dávek po {BATCH}", jobs.len()));
    let done = std::sync::atomic::AtomicUsize::new(0);
    let (total, caller, done) = (jobs.len(), &caller, &done);
    let written = caller
        .all(
            jobs.iter()
                .map(|(label, ask, salt, proofread)| async move {
                    let text = caller.ask(None, ask, "write", None, salt).await?;
                    let mut texts = lines(&text);
                    if *proofread {
                        texts = correct(caller, texts, salt).await?;
                    }
                    let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                    if n.is_multiple_of(10) {
                        log(format!("  {n} z {total}"));
                    }
                    Ok::<_, String>(
                        texts
                            .into_iter()
                            .map(|text| Row {
                                text,
                                label: label.clone(),
                            })
                            .collect::<Vec<_>>(),
                    )
                })
                .collect(),
        )
        .await;
    let failed = written.iter().filter(|r| r.is_err()).count();
    if failed * 5 > total {
        bail!("model neodpověděl na {failed} dávek z {total}");
    }
    // proložit kategorie, ať pozdější ořezání nebere jen z konce jedné z nich
    let rows: Vec<Row> = written
        .into_iter()
        .flatten()
        .flatten()
        .filter(|r| {
            (6..=400).contains(&r.text.chars().count())
                && golem_types::redact::redact(&r.text) == r.text
        })
        .collect();
    let generated = rows.len();
    let rows: Vec<Row> = rows.into_iter().filter(|r| !broken(&r.text)).collect();
    let broken = generated - rows.len();
    let (rows, duplicates, leaked) = clean(rows, &test);
    log(format!(
        "{generated} příkladů, z toho {broken} útržků, {duplicates} kopií a {leaked} podobných testovací sadě"
    ));

    log("kontroluju zařazení".into());
    let checked = verify(caller, s, &rows).await?;
    let disputed = rows.len() - checked.len();
    let mut per_label = BTreeMap::<String, Vec<Row>>::new();
    for r in checked {
        per_label.entry(r.label.clone()).or_default().push(r);
    }
    let order = |r: &Row| blake3::hash(r.text.as_bytes()).to_hex().to_string();
    let (mut train, mut val) = (vec![], vec![]);
    let mut counts = BTreeMap::new();
    for (label, mut rows) in per_label {
        rows.sort_by_key(order);
        rows.truncate(s.examples_per_label);
        counts.insert(label, rows.len());
        let held = (rows.len() / 10).max(1);
        val.extend(rows.drain(..held));
        train.extend(rows);
    }
    if let Some(l) = s
        .labels
        .keys()
        .find(|l| counts.get(*l).copied().unwrap_or(0) < 10)
    {
        bail!("kategorie {l} má po kontrole méně než 10 příkladů, uprav její popis");
    }
    train.sort_by_key(order);
    val.sort_by_key(order);

    let jsonl = |rows: &[Row]| {
        rows.iter()
            .filter_map(|r| serde_json::to_string(r).ok())
            .map(|l| l + "\n")
            .collect::<String>()
    };
    let (t, v) = (jsonl(&train), jsonl(&val));
    let id = format!(
        "{}-{}",
        s.name,
        &blake3::hash(format!("{t}\0{v}").as_bytes()).to_hex()[..8]
    );
    let out = dir(env).join("datasets").join(&id);
    std::fs::create_dir_all(&out)?;
    std::fs::write(out.join("train.jsonl"), t)?;
    std::fs::write(out.join("val.jsonl"), v)?;
    let sheet = Datasheet {
        id,
        specialist: s.name.clone(),
        created_at: now(),
        train: train.len(),
        val: val.len(),
        generated,
        broken,
        duplicates,
        leaked,
        disputed,
        per_label: counts,
    };
    std::fs::write(
        out.join("datasheet.json"),
        serde_json::to_string_pretty(&sheet)?,
    )?;
    Ok(sheet)
}

/// Model po sobě opraví pravopis a slova, která do češtiny omylem přimíchal. Když vrátí jiný počet
/// zpráv, zůstanou původní; nesmysly vyřadí až `verify`.
async fn correct(caller: &Caller, texts: Vec<String>, salt: &str) -> Result<Vec<String>, String> {
    if texts.is_empty() {
        return Ok(texts);
    }
    let list = texts
        .iter()
        .enumerate()
        .map(|(i, t)| format!("{}. {t}", i + 1))
        .collect::<Vec<_>>()
        .join("\n");
    let ask = format!(
        "Jsi český korektor. Oprav zprávy, které lidé píší počítačovému asistentovi.\n\n\
         U každé zprávy oprav pravopis, tvary slov, slepená slova a slova, která v češtině neexistují nebo jsou omylem v jiném jazyce \
         (například „during“ na „během“). Zavedená cizí slova, názvy programů, příkazy, kód a text k překladu nech. \
         Smysl, délku a tón neměň a na zprávu neodpovídej. Když je zpráva v pořádku, opiš ji beze změny.\n\nZprávy:\n{list}\n\n\
         Vrať stejný počet řádků ve stejném pořadí a se stejnými čísly, nic dalšího."
    );
    let fixed = lines(&caller.ask(None, &ask, "precise", None, salt).await?);
    Ok(if fixed.len() == texts.len() {
        fixed
    } else {
        texts
    })
}

/// Model zařadí příklady bez znalosti zadání; nechají se jen ty, kde vyjde stejná kategorie.
/// Nesmysl nebo větu s vymyšleným slovem označí za vadnou, a ta vypadne taky.
async fn verify(caller: &Caller, s: &Specialist, rows: &[Row]) -> anyhow::Result<Vec<Row>> {
    // zamíchat, ať v dávce není jedna kategorie
    let mut mixed: Vec<&Row> = rows.iter().collect();
    mixed.sort_by_key(|r| blake3::hash(r.text.as_bytes()).to_hex().to_string());
    let names: Vec<&str> = s
        .labels
        .keys()
        .map(String::as_str)
        .chain([FAULTY])
        .collect();
    let about = s
        .labels
        .iter()
        .map(|(l, a)| format!("{l}: {a}"))
        .collect::<Vec<_>>()
        .join("\n");
    let batches: Vec<Vec<&Row>> = mixed.chunks(15).map(<[_]>::to_vec).collect();
    let results = caller
        .all(batches.iter().map(|b| {
            let list = b.iter().enumerate().map(|(i, r)| format!("{}. {}", i + 1, r.text.replace('\n', " "))).collect::<Vec<_>>().join("\n");
            let ask = format!("Zařaď každou zprávu pro počítačového asistenta do jedné kategorie.\n\n{about}\n{FAULTY}: zpráva nedává smysl, je useknutá, nebo je v ní vymyšlené slovo či slovo omylem v jiném jazyce; překlepy, hovorová čeština a chybějící háčky nevadí\n\nZprávy:\n{list}\n\nVrať kategorie ve stejném pořadí.");
            let schema = json!({"type": "object", "properties": {"kategorie": {"type": "array", "items": {"enum": names}, "minItems": b.len(), "maxItems": b.len()}}, "required": ["kategorie"], "additionalProperties": false});
            async move { caller.json(&ask, schema, "verify").await }
        }).collect())
        .await;
    let mut kept = vec![];
    for (b, r) in batches.iter().zip(results) {
        let v = r.map_err(anyhow::Error::msg)?;
        for (row, got) in b
            .iter()
            .zip(v["kategorie"].as_array().into_iter().flatten())
        {
            if got.as_str() == Some(&row.label) {
                kept.push((*row).clone());
            }
        }
    }
    Ok(kept)
}

pub fn datasets(env: &GolemEnv, name: &str) -> Vec<Datasheet> {
    let mut v: Vec<Datasheet> = std::fs::read_dir(dir(env).join("datasets"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            serde_json::from_str(&std::fs::read_to_string(e.path().join("datasheet.json")).ok()?)
                .ok()
        })
        .filter(|d: &Datasheet| d.specialist == name)
        .collect();
    v.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    v
}

// ---------------------------------------------------------------- registr

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub fn job_dir(env: &GolemEnv, id: &str) -> PathBuf {
    dir(env).join("jobs").join(id)
}

fn save(env: &GolemEnv, r: &Record) -> anyhow::Result<()> {
    let path = job_dir(env, &r.id).join("record.json");
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(r)?)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

/// Všechny běhy, nejnovější první.
pub fn records(env: &GolemEnv) -> Vec<Record> {
    let mut v: Vec<Record> = std::fs::read_dir(dir(env).join("jobs"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            serde_json::from_str(&std::fs::read_to_string(e.path().join("record.json")).ok()?).ok()
        })
        .collect();
    for r in v
        .iter_mut()
        .filter(|r| r.state == "running" && abandoned(&job_dir(env, &r.id)))
    {
        r.state = "failed".into();
        r.error = Some("běh byl přerušený, dá se na něj navázat".into());
    }
    v.sort_by(|a, b| b.id.cmp(&a.id));
    v
}

/// Do složky živého běhu se zapisuje aspoň jednou za pár minut.
fn abandoned(d: &Path) -> bool {
    let last = std::fs::read_dir(d)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.metadata().ok()?.modified().ok())
        .max();
    last.is_none_or(|t| t.elapsed().is_ok_and(|a| a > Duration::from_secs(20 * 60)))
}

/// Křivka učení z průběhu běhu.
#[derive(Debug, Default, Serialize)]
pub struct Curve {
    /// (krok, loss na trénovacích datech)
    pub train: Vec<(u64, f64)>,
    /// (krok, loss na odložených datech)
    pub val: Vec<(u64, f64)>,
}

pub fn curve(env: &GolemEnv, id: &str) -> Curve {
    let text = std::fs::read_to_string(job_dir(env, id).join("events.jsonl")).unwrap_or_default();
    let mut c = Curve::default();
    for v in text
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        let step = v["step"].as_u64().unwrap_or(0);
        match (
            v["kind"].as_str(),
            v["loss"].as_f64(),
            v["eval_loss"].as_f64(),
        ) {
            (Some("train.progress"), Some(l), _) => c.train.push((step, l)),
            (Some("train.eval"), _, Some(l)) => c.val.push((step, l)),
            _ => {}
        }
    }
    c
}

/// Jde na tomhle počítači trénovat? Chyba říká, co doinstalovat.
pub fn ready(env: &GolemEnv) -> anyhow::Result<()> {
    python(env)?;
    tools(env)?;
    Ok(())
}

/// Najde běh podle začátku id, nebo poslední použitelný model specialisty podle jména.
pub fn find(env: &GolemEnv, key: &str) -> anyhow::Result<Record> {
    let all = records(env);
    let usable = |r: &&Record| {
        r.specialist == key && matches!(r.state.as_str(), "candidate" | "active" | "archived")
    };
    if let Some(r) = all.iter().find(usable) {
        return Ok(r.clone());
    }
    let mut hits = all
        .into_iter()
        .filter(|r| key.len() >= 4 && r.id.to_lowercase().ends_with(&key.to_lowercase()));
    match (hits.next(), hits.next()) {
        (Some(r), None) => Ok(r),
        (Some(_), Some(_)) => bail!("{key} odpovídá víc běhům, napiš delší konec id"),
        _ => bail!("žádný natrénovaný model {key}"),
    }
}

/// Schválí model; předchozí aktivní model téhož specialisty jde do archivu.
pub fn approve(env: &GolemEnv, key: &str, force: bool) -> anyhow::Result<Record> {
    let mut r = find(env, key)?;
    let helps = r.measured.as_ref().is_some_and(|m| m.ci.0 > 0.0);
    if !helps && !force {
        bail!(
            "měření přínos nepotvrdilo; změř ho (`golem train eval {}`) nebo přidej --force",
            r.specialist
        );
    }
    let model = job_dir(env, &r.id).join("model.gguf");
    if !model.is_file() || r.model_blake3.as_deref() != Some(&hash_file(&model)?) {
        bail!("soubor modelu chybí nebo se od tréninku změnil");
    }
    for mut old in records(env)
        .into_iter()
        .filter(|o| o.specialist == r.specialist && o.state == "active" && o.id != r.id)
    {
        old.state = "archived".into();
        save(env, &old)?;
    }
    r.state = "active".into();
    save(env, &r)?;
    Ok(r)
}

pub fn archive(env: &GolemEnv, key: &str) -> anyhow::Result<Record> {
    let mut r = find(env, key)?;
    r.state = "archived".into();
    save(env, &r)?;
    Ok(r)
}

fn hash_file(path: &Path) -> anyhow::Result<String> {
    let mut h = blake3::Hasher::new();
    h.update_reader(std::fs::File::open(path)?)?;
    Ok(h.finalize().to_hex().to_string())
}

// ---------------------------------------------------------------- trénink

/// Zpráva pro model: stejná v tréninku i při používání.
fn prompt(s: &Specialist, text: &str) -> Value {
    json!([{"role": "system", "content": s.instruction.trim()}, {"role": "user", "content": text}])
}

fn python(env: &GolemEnv) -> anyhow::Result<PathBuf> {
    let p = env
        .get(&["trainer", "python"])
        .and_then(|v| v.as_str())
        .unwrap_or("python/.venv/Scripts/python.exe");
    let p = env.root.join(p);
    if !p.is_file() {
        bail!(
            "trénovací prostředí není nainstalované; ve složce python spusť: uv sync --package golem-trainer --extra ml --python 3.13"
        );
    }
    Ok(p)
}

fn llamacpp(env: &GolemEnv) -> PathBuf {
    env.root.join(
        env.get(&["paths", "llamacpp_dir"])
            .and_then(|v| v.as_str())
            .unwrap_or("model/bin/llamacpp"),
    )
}

fn tools(env: &GolemEnv) -> anyhow::Result<Value> {
    let convert = env.root.join(
        env.get(&["trainer", "convert_dir"])
            .and_then(|v| v.as_str())
            .unwrap_or("data/tools/llama.cpp"),
    );
    if !convert.join("convert_hf_to_gguf.py").is_file() {
        bail!(
            "chybí převod do GGUF v {}; stáhne ho `golem models install trainer`",
            convert.display()
        );
    }
    Ok(json!({"convert": convert, "quantize": llamacpp(env).join("llama-quantize.exe")}))
}

fn worker(
    env: &GolemEnv,
    args: &[&std::ffi::OsStr],
    log_file: &Path,
) -> anyhow::Result<tokio::process::Child> {
    let out = std::fs::File::create(log_file)?;
    let mut cmd = tokio::process::Command::new(python(env)?);
    cmd.args(["-X", "utf8", "-m", "golem_trainer.worker"])
        .args(args)
        .env(
            "HF_HOME",
            env.root.join(
                env.get(&["trainer", "hf_dir"])
                    .and_then(|v| v.as_str())
                    .unwrap_or("model/hf"),
            ),
        )
        .env("HF_HUB_DISABLE_SYMLINKS_WARNING", "1")
        .env("HF_HUB_DISABLE_TELEMETRY", "1")
        .env("TOKENIZERS_PARALLELISM", "false")
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out)
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000 | 0x0000_4000); // bez okna, nižší priorita
    cmd.spawn().context("trénovací proces nejde spustit")
}

/// Rozměry základního modelu; zjistí se jednou z hlaviček na Hugging Face.
async fn model_info(env: &GolemEnv, model: &str) -> anyhow::Result<ModelInfo> {
    let d = dir(env).join("base");
    std::fs::create_dir_all(&d)?;
    let file = d.join(format!("{}.json", model.replace('/', "--")));
    if !file.is_file() {
        let log_file = file.with_extension("log");
        let status = worker(
            env,
            &["--info".as_ref(), model.as_ref(), file.as_os_str()],
            &log_file,
        )?
        .wait()
        .await?;
        if !status.success() {
            bail!(
                "model {model} se nepodařilo najít na Hugging Face, viz {}",
                log_file.display()
            );
        }
    }
    Ok(serde_json::from_str(&std::fs::read_to_string(&file)?)?)
}

/// Natrénuje specialistu. Před startem si vezme GPU a vrátí ji hned po posledním kroku.
pub async fn run(
    env: &GolemEnv,
    s: &Specialist,
    dataset: Option<&str>,
    log: Log<'_>,
) -> anyhow::Result<Record> {
    let sheet = datasets(env, &s.name)
        .into_iter()
        .find(|d| dataset.is_none_or(|x| d.id == x))
        .with_context(|| format!("nejsou data; vyrob je: golem train data {}", s.name))?;
    let tools = tools(env)?;
    let info = model_info(env, &s.base_model).await?;
    let limit = env
        .get(&["trainer", "vram_mib"])
        .and_then(|v| v.as_integer())
        .unwrap_or(6000) as u32;
    let mut h = s.hyper.clone();
    let plan = golem_trainer::plan(info, limit, h.lora_r, h.max_seq_len, h.batch_size)
        .with_context(|| {
            format!(
                "{} ({:.1} mld. parametrů) se do {limit} MiB VRAM nevejde; vezmi menší model",
                s.base_model,
                info.params as f64 / 1e9
            )
        })?;
    if h.method == "auto" {
        h.method = plan.method.clone();
    }
    h.batch_size = plan.batch;
    log(format!(
        "{}: {:.2} mld. parametrů, {} po {} příkladech ({} dávek na krok), odhad {} MiB VRAM",
        s.base_model,
        info.params as f64 / 1e9,
        h.method,
        plan.batch,
        plan.grad_accum,
        plan.vram_mib
    ));
    let id = format!("{}", ulid::Ulid::new());
    let d = job_dir(env, &id);
    std::fs::create_dir_all(&d)?;
    let job = json!({
        "name": s.name, "mode": "manual", "base_model": s.base_model, "base_format": "hf", "dataset": sheet.id,
        "method": h.method, "target_modules": "attention+mlp", "lora": {"r": h.lora_r, "alpha": h.lora_r * 2, "dropout": 0.0},
        "hyper": {"epochs": h.epochs, "learning_rate": h.learning_rate, "batch_size": h.batch_size, "grad_accum": plan.grad_accum, "max_seq_len": h.max_seq_len, "seed": h.seed, "precision": "bf16", "gradient_checkpointing": true},
        "where": "local", "export": "merged_gguf", "quantization": h.quantization,
    });
    std::fs::write(d.join("job.json"), serde_json::to_string_pretty(&job)?)?;
    std::fs::write(d.join("tools.json"), tools.to_string())?;
    for f in ["train.jsonl", "val.jsonl"] {
        let rows = read_rows(&dir(env).join("datasets").join(&sheet.id).join(f))?;
        let text: String = rows.iter().map(|r| json!({"prompt": prompt(s, &r.text), "completion": [{"role": "assistant", "content": r.label}]}).to_string() + "\n").collect();
        std::fs::write(d.join(f), text)?;
    }
    let mut record = Record {
        id: id.clone(),
        specialist: s.name.clone(),
        state: "running".into(),
        created_at: now(),
        base_model: s.base_model.clone(),
        dataset: sheet.id.clone(),
        hyper: h,
        model_blake3: None,
        model_bytes: None,
        elapsed_s: 0.0,
        vram_mib: None,
        planned_mib: plan.vram_mib,
        error: None,
        measured: None,
    };
    finish(env, &mut record, log).await?;
    Ok(record)
}

/// Naváže na zastavený nebo přerušený běh od posledního uloženého kroku.
pub async fn resume(env: &GolemEnv, id: &str, log: Log<'_>) -> anyhow::Result<Record> {
    let mut record = records(env)
        .into_iter()
        .find(|r| {
            r.id.to_lowercase().ends_with(&id.to_lowercase())
                && matches!(r.state.as_str(), "stopped" | "failed")
        })
        .context("takový přerušený trénink není")?;
    ready(env)?;
    let _ = std::fs::remove_file(job_dir(env, &record.id).join("stop"));
    record.error = None;
    finish(env, &mut record, log).await?;
    Ok(record)
}

async fn finish(env: &GolemEnv, record: &mut Record, log: Log<'_>) -> anyhow::Result<()> {
    let d = job_dir(env, &record.id);
    record.state = "running".into();
    save(env, record)?;
    let started = std::time::Instant::now();
    let result = train_and_export(env, &d, record.planned_mib, log, record).await;
    record.elapsed_s += started.elapsed().as_secs_f64();
    match &result {
        Ok(true) => {
            let model = d.join("model.gguf");
            record.model_blake3 = Some(hash_file(&model)?);
            record.model_bytes = Some(model.metadata()?.len());
            record.state = "candidate".into();
        }
        Ok(false) => record.state = "stopped".into(),
        Err(e) => {
            record.state = "failed".into();
            record.error = Some(format!("{e:#}"));
        }
    }
    save(env, record)?;
    result.map(|_| ())
}

async fn train_and_export(
    env: &GolemEnv,
    d: &Path,
    vram: u32,
    log: Log<'_>,
    record: &mut Record,
) -> anyhow::Result<bool> {
    // stahuje se před půjčením grafiky, ať hlavní model nečeká na síť
    let got = worker(
        env,
        &["--download".as_ref(), record.base_model.as_ref()],
        &d.join("download.log"),
    )?
    .wait()
    .await?;
    if !got.success() {
        bail!(
            "základní model {} se nepodařilo stáhnout, viz {}",
            record.base_model,
            d.join("download.log").display()
        );
    }
    let mut lease = Some(
        GpuClient::from_env(env)?
            .acquire_or_free(LeaseKind::TrainLocal, vram, "trenažér")
            .await?,
    );
    let seen = std::fs::metadata(d.join("events.jsonl"))
        .map(|m| m.len() as usize)
        .unwrap_or(0);
    let mut child = worker(env, &[d.as_os_str()], &d.join("worker.log"))?;
    let events = d.join("events.jsonl");
    // navázaný běh připisuje, staré události se nehlásí znovu
    let mut read = seen;
    let mut error = None;
    let status = loop {
        let status = child.try_wait()?;
        let text = std::fs::read_to_string(&events).unwrap_or_default();
        // poslední řádek nemusí být dopsaný
        let whole = text.rfind('\n').map_or(0, |i| i + 1);
        for line in text[read.min(whole)..whole].lines() {
            let v: Value = serde_json::from_str(line).unwrap_or_default();
            match v["kind"].as_str().unwrap_or_default() {
                "model.loaded" => log(format!(
                    "model načtený, {} M parametrů",
                    v["params"].as_u64().unwrap_or(0) / 1_000_000
                )),
                "train.progress" => log(format!(
                    "krok {} z {}, loss {}, zbývá {} s",
                    v["step"], v["total"], v["loss"], v["eta_s"]
                )),
                "train.eval" => log(format!(
                    "krok {}, loss na odložených datech {}",
                    v["step"], v["eval_loss"]
                )),
                "train.finished" => record.vram_mib = v["vram_mib"].as_u64(),
                "train.gpu_free" => {
                    if let Some(l) = lease.take() {
                        l.release().await?;
                    }
                    log("natrénováno, převádím do GGUF".into());
                }
                "job.failed" => error = v["error"].as_str().map(str::to_string),
                _ => {}
            }
        }
        read = whole;
        if let Some(s) = status {
            break s;
        }
        tokio::time::sleep(Duration::from_millis(700)).await;
    };
    if let Some(l) = lease.take() {
        l.release().await?;
    }
    match status.code() {
        Some(0) => Ok(true),
        Some(3) => Ok(false),
        _ => {
            let tail = std::fs::read_to_string(d.join("worker.log")).unwrap_or_default();
            let tail: Vec<&str> = tail.lines().rev().take(6).collect();
            bail!(
                "{}",
                error.unwrap_or_else(|| tail.into_iter().rev().collect::<Vec<_>>().join("\n"))
            )
        }
    }
}

// ---------------------------------------------------------------- měření

/// llama-server s malým modelem na volném portu; ukončí se zahozením.
pub(crate) struct Small {
    _child: tokio::process::Child,
    pub url: String,
}

/// Na procesoru: měření nepotřebuje GPU a specialista má běžet vedle hlavního modelu.
const ON_CPU: &[&str] = &[
    "-ngl", "0", "--device", "none", "-c", "2048", "-np", "1", "-t", "6", "--jinja",
];

pub(crate) async fn serve(
    env: &GolemEnv,
    model: &Path,
    args: &[&str],
    log_file: &Path,
) -> anyhow::Result<Small> {
    let port = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port();
    let bin = llamacpp(env);
    let out = std::fs::File::create(log_file)?;
    let mut cmd = tokio::process::Command::new(bin.join("llama-server.exe"));
    cmd.arg("--model")
        .arg(model)
        .args([
            "--host",
            "127.0.0.1",
            "--port",
            &port.to_string(),
            "--no-webui",
        ])
        .args(args)
        .current_dir(&bin)
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out)
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let mut child = cmd.spawn().context("llama-server nejde spustit")?;
    let url = format!("http://127.0.0.1:{port}");
    let http = reqwest::Client::new();
    for _ in 0..240 {
        if let Some(s) = child.try_wait()? {
            bail!(
                "llama-server s malým modelem skončil ({s}), viz {}",
                log_file.display()
            );
        }
        if http
            .get(format!("{url}/health"))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
        {
            return Ok(Small { _child: child, url });
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    bail!("llama-server s malým modelem se do dvou minut nerozběhl")
}

/// Zeptá se na každý řádek sady; model smí odpovědět jen názvem kategorie.
async fn score(url: &str, name: &str, s: &Specialist, rows: &[Row]) -> anyhow::Result<Score> {
    let grammar = format!(
        "root ::= {}",
        s.labels
            .keys()
            .map(|l| format!("\"{l}\""))
            .collect::<Vec<_>>()
            .join(" | ")
    );
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()?;
    let (mut hits, mut times) = (vec![], vec![]);
    for r in rows {
        let started = std::time::Instant::now();
        let body = json!({"model": "local", "messages": prompt(s, &r.text), "temperature": 0, "max_tokens": 16, "grammar": grammar, "chat_template_kwargs": {"enable_thinking": false}});
        let resp = http
            .post(format!("{url}/v1/chat/completions"))
            .json(&body)
            .send()
            .await?;
        let status = resp.status();
        let v: Value = resp.json().await?;
        if !status.is_success() {
            bail!(
                "{name}: {}",
                v["error"]["message"].as_str().unwrap_or("chyba serveru")
            );
        }
        times.push(started.elapsed().as_millis() as u64);
        hits.push(
            v["choices"][0]["message"]["content"]
                .as_str()
                .map(str::trim)
                == Some(&r.label),
        );
    }
    times.sort_unstable();
    Ok(Score {
        model: name.into(),
        correct: hits.iter().filter(|h| **h).count(),
        total: rows.len(),
        ms: times.get(times.len() / 2).copied().unwrap_or(0),
        hits,
    })
}

/// GGUF původního modelu; převede se jednou a zůstane.
async fn base_gguf(env: &GolemEnv, s: &Specialist, log: Log<'_>) -> anyhow::Result<PathBuf> {
    let d = dir(env).join("base");
    std::fs::create_dir_all(&d)?;
    let name = format!(
        "{}-{}",
        s.base_model.replace('/', "--"),
        s.hyper.quantization
    );
    let out = d.join(format!("{name}.gguf"));
    if out.is_file() {
        return Ok(out);
    }
    log(format!("převádím původní {} do GGUF", s.base_model));
    let tools_file = d.join("tools.json");
    std::fs::write(&tools_file, tools(env)?.to_string())?;
    let part = d.join(format!("{name}.part.gguf"));
    let log_file = d.join(format!("{name}.log"));
    let status = worker(
        env,
        &[
            "--convert".as_ref(),
            s.base_model.as_ref(),
            part.as_os_str(),
            s.hyper.quantization.as_ref(),
            tools_file.as_os_str(),
        ],
        &log_file,
    )?
    .wait()
    .await?;
    if !status.success() {
        bail!("převod původního modelu selhal, viz {}", log_file.display());
    }
    std::fs::rename(part, &out)?;
    Ok(out)
}

/// Změří natrénovaný model proti původnímu se stejným zadáním, kvantizací i omezením odpovědi.
pub async fn measure(
    env: &GolemEnv,
    s: &Specialist,
    key: &str,
    with_main: bool,
    log: Log<'_>,
) -> anyhow::Result<Record> {
    let mut r = find(env, key)?;
    let rows = test_rows(env, s)?;
    let d = job_dir(env, &r.id);
    let base = base_gguf(env, s, log).await?;
    let mut scores = vec![];
    for (name, model) in [("původní", base), ("dotrénovaný", d.join("model.gguf"))] {
        let server = serve(env, &model, ON_CPU, &d.join("server.log")).await?;
        let sc = score(&server.url, name, s, &rows).await?;
        log(format!(
            "{name}: {} z {} správně, {} ms na rozhodnutí",
            sc.correct, sc.total, sc.ms
        ));
        scores.push(sc);
    }
    let main = if with_main {
        let url = env.llm_url(None);
        let sc = score(
            url.trim_end_matches('/').trim_end_matches("/v1"),
            "hlavní",
            s,
            &rows,
        )
        .await?;
        log(format!(
            "hlavní model: {} z {} správně, {} ms na rozhodnutí",
            sc.correct, sc.total, sc.ms
        ));
        Some(sc)
    } else {
        // starší výsledek na stejně velké sadě platí dál
        r.measured
            .take()
            .and_then(|m| m.main)
            .filter(|m| m.total == rows.len())
    };
    let as_num = |s: &Score| {
        s.hits
            .iter()
            .map(|h| f64::from(u8::from(*h)))
            .collect::<Vec<_>>()
    };
    let (tuned, base) = (
        scores.pop().context("měření")?,
        scores.pop().context("měření")?,
    );
    let (delta, lo, hi) = paired_ci(&as_num(&tuned), &as_num(&base));
    r.measured = Some(Measured {
        base,
        tuned,
        delta,
        ci: (lo, hi),
        main,
    });
    save(env, &r)?;
    Ok(r)
}

/// Požádá běžící trénink o zastavení po nejbližším kroku.
pub fn stop(env: &GolemEnv, id: &str) -> anyhow::Result<()> {
    let r = records(env)
        .into_iter()
        .find(|r| r.state == "running" && r.id.to_lowercase().ends_with(&id.to_lowercase()))
        .context("takový trénink neběží")?;
    std::fs::write(job_dir(env, &r.id).join("stop"), "")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(t: &str) -> Row {
        Row {
            text: t.into(),
            label: "x".into(),
        }
    }

    #[test]
    fn copies_and_test_leaks_are_removed() {
        let test = [row("Kolik teď stojí RTX 4070?")];
        let (kept, dup, leak) = clean(
            vec![
                row("Zálohuj každý pátek složku s projekty."),
                row("Zálohuj každý pátek složku s projekty!"),
                row("Kolik teď stojí RTX 4070 v akci?"),
                row("Jaká je cena elektřiny na zítra?"),
            ],
            &test,
        );
        assert_eq!((kept.len(), dup, leak), (2, 1, 1), "{kept:?}");
    }

    #[test]
    fn quotes_do_not_split_a_message() {
        let got = lines(
            "1. Přelož „Dobrý den\" do angličtiny.\n- Kolik je 5 % z 200?\n\n  3) Ahoj, co děláš?\n3.5 mm jack nehraje\n",
        );
        assert_eq!(
            got,
            [
                "Přelož „Dobrý den“ do angličtiny.",
                "Kolik je 5 % z 200?",
                "Ahoj, co děláš?",
                "3.5 mm jack nehraje"
            ]
        );
        assert!(got.iter().all(|l| !broken(l)));
    }

    #[test]
    fn fragments_are_broken() {
        for t in [
            "přeložené do latiny? „",
            ", na PDF,",
            "kategorie:",
            "povidani",
            "#0059a8, moderní bezpatkové písmo.",
            "Vysvětli mi, co znamená termín „amortizace",
            "Nová verze Pyth\u{43e}nu",
            "Zkontroluj na 微博, jestli něco vysílají",
            "co jsme o tom Một hovořili",
        ] {
            assert!(broken(t), "{t}");
        }
        for t in [
            "udelej mi snimek obrazovky",
            "'break the ice' přelož do češtiny",
            "Přejmenuj \"stará.docx\" na nová.docx",
            "Kolik stojí letenka do Málagy?",
        ] {
            assert!(!broken(t), "{t}");
        }
    }

    #[test]
    fn shipped_specialists_are_valid() {
        let env = GolemEnv::load_from(crate::setup::golem_root().unwrap()).unwrap();
        let names = specialists(&env);
        assert!(names.contains(&"router".to_string()));
        for n in names {
            let s = specialist(&env, &n).unwrap();
            let rows = test_rows(&env, &s).unwrap();
            assert!(rows.len() >= 80, "{n}: malá měřicí sada");
            for l in s.labels.keys() {
                assert!(
                    s.instruction.contains(&format!("{l}:")),
                    "{n}: zadání nezná {l}"
                );
                assert!(
                    rows.iter().filter(|r| &r.label == l).count() >= 8,
                    "{n}: {l} má málo úloh"
                );
            }
        }
    }
}
