//! Hledání modelů na Hugging Face: seznam modelů ve formátu GGUF, jejich kvantizace a zápis zvolené
//! do vlastní nabídky (`config/models.local.toml`). Stahuje a maže je pak [`crate::catalog`] stejně
//! jako modely z `config/downloads.toml`: pevná verze repozitáře, velikost a SHA-256.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context, bail};
use serde::Serialize;
use serde_json::Value;

use crate::catalog;

pub const HOST: &str = "https://huggingface.co";
/// Delší kontext by u hustých modelů zabral víc paměti než model sám.
const CONTEXT: u64 = 65_536;
const LIMIT: usize = 20;
static WRITE: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize)]
pub struct Found {
    /// `autor/název`
    pub repo: String,
    pub downloads: u64,
    pub likes: u64,
    /// Den poslední změny (RRRR-MM-DD).
    pub updated: String,
    pub params: Option<u64>,
    pub context: Option<u64>,
    pub license: Option<String>,
    pub vision: bool,
    /// Zná šablona modelu nástroje? Bez nich agent nemůže pracovat se soubory ani příkazy.
    pub tools: bool,
    /// Autor pouští jen přihlášené, kteří přijali podmínky.
    pub gated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RemoteFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Quant {
    /// Cesta prvního souboru v repozitáři; jednoznačná i při stejném názvu kvantizace.
    pub id: String,
    pub label: String,
    /// I s obrázkovou částí.
    pub bytes: u64,
    /// `gpu` = celý na grafiku | `mixed` = zčásti v RAM | `big` = nevejde se
    pub fit: &'static str,
    pub recommended: bool,
    /// Pod tímhle jménem už je v nabídce.
    pub added: Option<String>,
    #[serde(skip)]
    pub files: Vec<RemoteFile>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Detail {
    #[serde(flatten)]
    pub found: Found,
    pub quants: Vec<Quant>,
    #[serde(skip)]
    pub revision: String,
    #[serde(skip)]
    pub mmproj: Option<RemoteFile>,
}

/// `autor/název` z textu nebo z odkazu na stránku modelu.
pub fn repo_id(text: &str) -> Option<String> {
    let t = text.trim();
    let link = t.strip_prefix("https://").or_else(|| t.strip_prefix("http://"));
    let site = |t: &'static str| link.unwrap_or(text.trim()).strip_prefix(t);
    let t = match site("huggingface.co/").or_else(|| site("hf.co/")) {
        Some(path) => path,
        None if link.is_some() => return None, // jiný web
        None => t,
    };
    let mut parts = t.split(['/', '?', '#']);
    let (owner, name) = (parts.next()?, parts.next()?);
    let ok = |s: &str| {
        !s.is_empty()
            && s.len() <= 96
            && !s.starts_with('.')
            && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    (ok(owner) && ok(name)).then(|| format!("{owner}/{name}"))
}

async fn get(url: reqwest::Url) -> anyhow::Result<Value> {
    let client = reqwest::Client::builder().user_agent("golem").timeout(Duration::from_secs(25)).build()?;
    let r = client.get(url).send().await.map_err(|e| anyhow::anyhow!("Hugging Face neodpovídá: {}", e.without_url()))?;
    match r.status().as_u16() {
        200 => Ok(r.json().await?),
        401 | 403 | 404 => bail!("model na Hugging Face není, nebo k němu není volný přístup"),
        429 => bail!("Hugging Face teď odmítá další dotazy; zkus to za pár minut"),
        s => bail!("Hugging Face vrátil chybu {s}"),
    }
}

/// Číslo; Hugging Face velká posílá i jako text.
fn number(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.parse().ok())
}

fn found(v: &Value) -> Option<Found> {
    let gguf = &v["gguf"];
    let tags: Vec<&str> = v["tags"].as_array().into_iter().flatten().filter_map(|t| t.as_str()).collect();
    Some(Found {
        repo: repo_id(v["id"].as_str()?)?,
        downloads: v["downloads"].as_u64().unwrap_or(0),
        likes: v["likes"].as_u64().unwrap_or(0),
        updated: v["lastModified"].as_str().unwrap_or("").chars().take(10).collect(),
        params: number(&gguf["total"]),
        context: number(&gguf["context_length"]),
        license: tags.iter().find_map(|t| t.strip_prefix("license:")).map(String::from),
        vision: matches!(v["pipeline_tag"].as_str(), Some("image-text-to-text" | "any-to-any")),
        tools: gguf["chat_template"].as_str().is_some_and(|t| t.contains("tools")),
        gated: !matches!(v["gated"], Value::Null | Value::Bool(false)),
    })
}

const FIELDS: [&str; 7] = ["gguf", "tags", "downloads", "likes", "lastModified", "pipeline_tag", "gated"];

/// Modely pro chat, nejstahovanější první. Odkaz nebo `autor/název` najde právě ten jeden.
pub async fn search(host: &str, query: &str) -> anyhow::Result<Vec<Found>> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(vec![]);
    }
    if query.contains('/') {
        let repo = repo_id(query).context("napiš název modelu, autor/název, nebo odkaz na jeho stránku")?;
        return Ok(vec![info(host, &repo).await?.0]);
    }
    let mut url = reqwest::Url::parse(&format!("{host}/api/models"))?;
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("search", query).append_pair("filter", "gguf");
        q.append_pair("sort", "downloads").append_pair("direction", "-1").append_pair("limit", "60");
        for f in FIELDS {
            q.append_pair("expand[]", f);
        }
    }
    let list = get(url).await?;
    Ok(list
        .as_array()
        .into_iter()
        .flatten()
        // bez šablony chatu jde o model na vektory, obrázky nebo zvuk
        .filter(|m| m["gguf"]["chat_template"].as_str().is_some_and(|t| !t.is_empty()))
        .filter_map(found)
        .take(LIMIT)
        .collect())
}

async fn info(host: &str, repo: &str) -> anyhow::Result<(Found, String)> {
    let mut url = reqwest::Url::parse(&format!("{host}/api/models/{repo}"))?;
    for f in FIELDS.iter().chain(&["sha"]) {
        url.query_pairs_mut().append_pair("expand[]", f);
    }
    let v = get(url).await?;
    let sha = v["sha"].as_str().filter(|s| s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit()));
    Ok((found(&v).context("Hugging Face poslal neznámou odpověď")?, sha.context("Hugging Face poslal neznámou odpověď")?.into()))
}

/// Název kvantizace ze jména souboru: `Model-UD-Q4_K_M` → `UD-Q4_K_M`.
fn label(stem: &str) -> Option<String> {
    let parts: Vec<&str> = stem.split(['-', '.']).collect();
    let quant = |s: &str| {
        let u = s.to_ascii_uppercase();
        matches!(u.as_str(), "BF16" | "F16" | "F32" | "FP16")
            || ["IQ", "TQ", "Q"].iter().any(|p| u.strip_prefix(p).is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit())))
    };
    let i = parts.iter().rposition(|p| quant(p))?;
    let q = parts[i].to_ascii_uppercase();
    Some(if i > 0 && parts[i - 1] == "UD" { format!("UD-{q}") } else { q })
}

/// `cesta-00001-of-00003.gguf` → (`cesta`, pořadí, počet); jednodílný soubor je 1 z 1.
fn part(path: &str) -> Option<(&str, usize, usize)> {
    let stem = path.strip_suffix(".gguf")?;
    let split = || {
        let (rest, of) = stem.rsplit_once("-of-")?;
        let (base, n) = rest.rsplit_once('-')?;
        (n.len() == 5 && of.len() == 5).then_some(())?;
        Some((base, n.parse().ok()?, of.parse().ok()?))
    };
    Some(split().unwrap_or((stem, 1, 1)))
}

/// Soubory repozitáře → kvantizace od nejmenší a obrázková část.
fn quants(files: Vec<RemoteFile>) -> (Vec<Quant>, Option<RemoteFile>) {
    let name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_ascii_lowercase();
    let mut eyes: Vec<RemoteFile> = Vec::new();
    let mut groups: BTreeMap<String, (usize, Vec<(usize, RemoteFile)>)> = BTreeMap::new();
    for f in files {
        let n = name(&f.path);
        if n.contains("mmproj") {
            eyes.push(f);
            continue;
        }
        // pomocné modely pro zrychlení a podklady pro kvantizaci samy chatovat neumějí
        if ["mtp-", "dflash", "draft", "eagle"].iter().any(|p| n.starts_with(p)) || n.contains("imatrix") {
            continue;
        }
        if let Some((base, i, of)) = part(&f.path) {
            let g = groups.entry(base.to_string()).or_insert((of, vec![]));
            g.1.push((i, f));
        }
    }
    eyes.sort_by_key(|f| {
        let n = name(&f.path);
        (if n.contains("bf16") { 1 } else if n.contains("f16") { 0 } else { 2 }, f.size)
    });
    let eyes = eyes.into_iter().next();
    let extra = eyes.as_ref().map_or(0, |f| f.size);
    let mut out: Vec<Quant> = groups
        .into_iter()
        .filter_map(|(base, (of, mut parts))| {
            parts.sort_by_key(|p| p.0);
            // chybějící díl = rozdělaný nebo poškozený repozitář
            if parts.len() != of || parts.iter().enumerate().any(|(k, p)| p.0 != k + 1) {
                return None;
            }
            let stem = base.rsplit('/').next().unwrap_or(&base).to_string();
            let files: Vec<RemoteFile> = parts.into_iter().map(|p| p.1).collect();
            Some(Quant {
                id: files.first()?.path.clone(),
                label: label(&stem).unwrap_or(stem),
                bytes: files.iter().map(|f| f.size).sum::<u64>() + extra,
                fit: "",
                recommended: false,
                added: None,
                files,
            })
        })
        .collect();
    // víc modelů v jednom repozitáři: u stejných názvů rozhodne jméno souboru
    let labels: Vec<String> = out.iter().map(|q| q.label.clone()).collect();
    for q in &mut out {
        if labels.iter().filter(|l| **l == q.label).count() > 1 {
            q.label = part(&q.id).map_or(q.id.clone(), |p| p.0.rsplit('/').next().unwrap_or(p.0).to_string());
        }
    }
    out.sort_by_key(|q| q.bytes);
    (out, eyes)
}

/// Vejde se na tenhle počítač? Vedle modelu potřebují místo kontext a Windows.
fn rate(quants: &mut [Quant], vram: u64, ram: u64) {
    const GB: u64 = 1_000_000_000;
    for q in quants.iter_mut() {
        q.fit = if q.bytes + 2 * GB <= vram {
            "gpu"
        } else if q.bytes + 3 * GB <= vram + ram {
            "mixed"
        } else {
            "big"
        };
    }
    // Q4_K_M je obvyklý poměr velikosti a kvality; když se nevejde, největší menší
    let fits = |q: &Quant| q.fit != "big";
    let best = quants
        .iter()
        .position(|q| fits(q) && q.label.ends_with("Q4_K_M"))
        .or_else(|| quants.iter().rposition(|q| fits(q) && !q.label.contains("F16") && !q.label.contains("F32")));
    if let Some(i) = best {
        quants[i].recommended = true;
    }
}

/// Kvantizace jednoho modelu i s tím, jak se vejdou na tenhle počítač.
pub async fn detail(host: &str, root: &Path, repo: &str) -> anyhow::Result<Detail> {
    let repo = repo_id(repo).context("neplatný název modelu")?;
    let (found, revision) = info(host, &repo).await?;
    if found.gated {
        bail!("autor tenhle model pouští jen přihlášeným na Hugging Face; zkus stejný model od jiného autora");
    }
    let tree = get(reqwest::Url::parse(&format!("{host}/api/models/{repo}/tree/{revision}?recursive=true"))?).await?;
    let files = tree
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let path = f["path"].as_str().filter(|p| p.ends_with(".gguf") && safe(p))?;
            let sha = f["lfs"]["oid"].as_str().filter(|s| s.len() == 64)?;
            Some(RemoteFile { path: path.into(), size: f["size"].as_u64()?, sha256: sha.into() })
        })
        .collect();
    let (mut quants, mmproj) = quants(files);
    if quants.is_empty() {
        bail!("v repozitáři není žádný soubor GGUF, který by šel spustit");
    }
    let vram = golem_gpu::telemetry::gpus().await.iter().map(|g| g.vram_total_mib << 20).max().unwrap_or(0);
    rate(&mut quants, vram, golem_gpu::ram_gb().unwrap_or(0) << 30);
    let known = catalog::load(root)?;
    for q in &mut quants {
        let sha = &q.files[0].sha256;
        q.added = known.iter().find(|(_, g)| g.is_model() && g.files().any(|f| f.sha256 == *sha)).map(|(_, g)| g.name.clone());
    }
    Ok(Detail { found, quants, revision, mmproj })
}

/// Jen obyčejná relativní cesta: jde do adresy i do jména souboru na disku.
fn safe(path: &str) -> bool {
    path.split('/').all(|p| {
        !p.is_empty() && !p.starts_with('.') && p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+' | ' '))
    })
}

/// Id skupiny: `hf-<model>-<kvantizace>`.
fn group_id(d: &Detail, q: &Quant) -> String {
    let short = d.found.repo.replace('/', "-");
    let mut id = String::from("hf");
    for c in format!("-{short}-{}", q.label).to_ascii_lowercase().chars() {
        let c = if c.is_ascii_alphanumeric() { c } else { '-' };
        if !(c == '-' && id.ends_with('-')) {
            id.push(c);
        }
    }
    id.trim_end_matches('-').into()
}

/// Zapíše kvantizaci do vlastní nabídky modelů a vrátí její id.
pub fn add(host: &str, root: &Path, d: &Detail, quant: &str) -> anyhow::Result<String> {
    let q = d.quants.iter().find(|q| q.id == quant || q.label == quant).with_context(|| format!("model nemá kvantizaci {quant}"))?;
    let id = group_id(d, q);
    let dir = format!("model/hf/{}", d.found.repo.replace('/', "--"));
    let local = |f: &RemoteFile| format!("{dir}/{}", f.path);
    let mut launch = toml::Table::new();
    launch.insert("model".into(), local(&q.files[0]).into());
    // prázdné = bez obrázků; jinak by zůstala obrázková část výchozího modelu
    launch.insert("mmproj".into(), d.mmproj.as_ref().map(local).unwrap_or_default().into());
    let ctx = d.found.context.unwrap_or(CONTEXT).clamp(2048, CONTEXT);
    launch.insert("ctx_size".into(), (ctx as i64).into());
    let files: Vec<toml::Value> = q
        .files
        .iter()
        .chain(&d.mmproj)
        .map(|f| {
            let mut t = toml::Table::new();
            let path = f.path.replace(' ', "%20").replace('+', "%2B");
            t.insert("url".into(), format!("{host}/{}/resolve/{}/{path}", d.found.repo, d.revision).into());
            t.insert("size".into(), (f.size as i64).into());
            t.insert("sha256".into(), f.sha256.clone().into());
            t.insert("path".into(), local(f).into());
            t.insert("license".into(), d.found.license.clone().unwrap_or_else(|| "neuvedená".into()).into());
            t.into()
        })
        .collect();
    let name = d.found.repo.split_once('/').map_or(d.found.repo.as_str(), |r| r.1);
    let name = name.strip_suffix("-GGUF").or_else(|| name.strip_suffix("-gguf")).unwrap_or(name);
    let mut g = toml::Table::new();
    g.insert("kind".into(), "model".into());
    g.insert("name".into(), format!("{name} ({})", q.label).into());
    g.insert("about".into(), format!("Z Hugging Face od {}", d.found.repo.split('/').next().unwrap_or("")).into());
    g.insert("launch".into(), launch.into());
    g.insert("file".into(), files.into());
    edit(root, |t| {
        t.insert(id.clone(), g.into());
    })?;
    Ok(id)
}

/// Vyřadí model z vlastní nabídky; `false` = není v ní.
pub fn forget(root: &Path, id: &str) -> anyhow::Result<bool> {
    let mut was = false;
    edit(root, |t| was = t.remove(id).is_some())?;
    Ok(was)
}

fn edit(root: &Path, change: impl FnOnce(&mut toml::Table)) -> anyhow::Result<()> {
    let _g = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let file = root.join(catalog::LOCAL);
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };
    let mut t: toml::Table = toml::from_str(&text).with_context(|| file.display().to_string())?;
    let before = t.clone();
    change(&mut t);
    if t == before {
        return Ok(());
    }
    let tmp = file.with_extension("toml.tmp");
    std::fs::write(&tmp, format!("# Modely přidané z Hugging Face (Nastavení → Lokální modely). Píše aplikace.\n\n{}", toml::to_string(&t)?))?;
    std::fs::rename(&tmp, &file)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, routing::get};
    use serde_json::json;

    fn f(path: &str, size: u64) -> RemoteFile {
        RemoteFile { path: path.into(), size, sha256: format!("{:064x}", size) }
    }

    #[test]
    fn names_and_links() {
        assert_eq!(repo_id("https://huggingface.co/unsloth/gemma-4-12b-it-GGUF/tree/main").unwrap(), "unsloth/gemma-4-12b-it-GGUF");
        assert_eq!(repo_id(" a/b ").unwrap(), "a/b");
        for bad in ["a", "../b", "a/..", "a/b c", "", "https://evil.example/a"] {
            assert!(repo_id(bad).is_none(), "{bad}");
        }
        assert!(safe("UD-Q4/a-00001-of-00002.gguf"));
        for bad in ["../a.gguf", "/a.gguf", "a\\b.gguf", "C:/a.gguf", "a//b.gguf", "a?b.gguf"] {
            assert!(!safe(bad), "{bad}");
        }
        assert_eq!(label("Qwen4-35B-UD-Q4_K_M").as_deref(), Some("UD-Q4_K_M"));
        assert_eq!(label("gemma-4-it-qat-q4_0").as_deref(), Some("Q4_0"));
        assert_eq!(label("model.IQ3_XXS").as_deref(), Some("IQ3_XXS"));
        assert_eq!(label("Qwen4-35B"), None, "Q z názvu modelu není kvantizace");
    }

    #[test]
    fn files_become_quants() {
        let (mut q, eyes) = quants(vec![
            f("Q8_0/M-Q8_0-00002-of-00002.gguf", 5_000_000_000),
            f("Q8_0/M-Q8_0-00001-of-00002.gguf", 15_000_000_000),
            f("M-Q4_K_M.gguf", 10_000_000_000),
            f("M-Q2_K.gguf", 5_000_000_000),
            f("Q6/M-Q6_K-00001-of-00002.gguf", 1),
            f("MTP/mtp-M-Q4_K.gguf", 2),
            f("imatrix.gguf", 3),
            f("mmproj-BF16.gguf", 800_000_000),
            f("mmproj-F16.gguf", 900_000_000),
            f("mmproj-F32.gguf", 1_800_000_000),
        ]);
        assert_eq!(eyes.unwrap().path, "mmproj-F16.gguf");
        assert_eq!(q.iter().map(|q| q.label.as_str()).collect::<Vec<_>>(), ["Q2_K", "Q4_K_M", "Q8_0"], "neúplná Q6 chybí");
        assert_eq!(q[2].id, "Q8_0/M-Q8_0-00001-of-00002.gguf");
        assert_eq!(q[2].bytes, 20_900_000_000);
        rate(&mut q, 8 << 30, 8 << 30);
        assert_eq!(q.iter().map(|q| q.fit).collect::<Vec<_>>(), ["gpu", "mixed", "big"]);
        assert_eq!(q.iter().position(|q| q.recommended), Some(1));
        rate(&mut q, 0, 4 << 30);
        assert!(q.iter().all(|q| q.fit == "big"));

        let (two, _) = quants(vec![f("A-Q4_0.gguf", 1), f("B-Q4_0.gguf", 2)]);
        assert_eq!(two.iter().map(|q| q.label.as_str()).collect::<Vec<_>>(), ["A-Q4_0", "B-Q4_0"]);
    }

    #[tokio::test]
    async fn search_add_and_forget() {
        let model = |id: &str, template: &str| {
            json!({"id": id, "downloads": 5, "likes": 1, "gated": false, "lastModified": "2026-12-01T00:00:00Z", "sha": "a".repeat(40),
                   "pipeline_tag": "image-text-to-text", "tags": ["gguf", "license:mit"],
                   "gguf": {"total": "12000", "context_length": 8192, "chat_template": template}})
        };
        let (one, embed) = (model("me/M-GGUF", "{% if tools %}"), model("me/embed", ""));
        let single = one.clone();
        let sha = "b".repeat(64);
        let tree = json!([
            {"path": "README.md", "size": 1},
            {"path": "M-Q4_K_M.gguf", "size": 100, "lfs": {"oid": sha}},
            {"path": "../zle.gguf", "size": 100, "lfs": {"oid": sha}},
            {"path": "mmproj-F16.gguf", "size": 10, "lfs": {"oid": "c".repeat(64)}},
        ]);
        let app = Router::new()
            .route("/api/models", get(move || async move { Json(json!([one, embed])) }))
            .route("/api/models/me/M-GGUF", get(move || async move { Json(single) }))
            .route("/api/models/me/M-GGUF/tree/{rev}", get(move || async move { Json(tree) }));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });

        let r = search(&host, "m").await.unwrap();
        assert_eq!(r.len(), 1, "model bez šablony chatu se neukáže");
        assert!(r[0].tools && r[0].vision && !r[0].gated);
        assert_eq!(search(&host, "https://huggingface.co/me/M-GGUF").await.unwrap()[0].repo, "me/M-GGUF");
        assert!(search(&host, "neni/tady").await.is_err());
        assert!(search(&host, "  ").await.unwrap().is_empty());

        let root = std::env::temp_dir().join(format!("golem-hf-{}", golem_types::JobId::new()));
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::write(root.join("config/downloads.toml"), "[z]\nname='Z'\n").unwrap();
        let d = detail(&host, &root, "me/M-GGUF").await.unwrap();
        assert_eq!(d.quants.len(), 1);
        assert_eq!(d.quants[0].added, None);
        assert!(add(&host, &root, &d, "Q9").is_err());
        let id = add(&host, &root, &d, "Q4_K_M").unwrap();
        assert_eq!(id, "hf-me-m-gguf-q4-k-m");
        assert_eq!(add(&host, &root, &d, "M-Q4_K_M.gguf").unwrap(), id, "podruhé tatáž položka");

        let all = catalog::load(&root).unwrap();
        assert_eq!(all.iter().map(|g| g.0.as_str()).collect::<Vec<_>>(), ["z", id.as_str()]);
        let g = &all[1].1;
        assert!(g.custom && g.is_model());
        assert_eq!(g.name, "M (Q4_K_M)");
        assert_eq!(g.launch["model"].as_str(), Some("model/hf/me--M-GGUF/M-Q4_K_M.gguf"));
        assert_eq!(g.launch["mmproj"].as_str(), Some("model/hf/me--M-GGUF/mmproj-F16.gguf"));
        assert_eq!(g.launch["ctx_size"].as_integer(), Some(8192));
        assert!(g.file[0].url.ends_with(&format!("/me/M-GGUF/resolve/{}/M-Q4_K_M.gguf", "a".repeat(40))));
        assert_eq!(detail(&host, &root, "me/M-GGUF").await.unwrap().quants[0].added.as_deref(), Some("M (Q4_K_M)"));

        assert!(forget(&root, &id).unwrap() && !forget(&root, &id).unwrap());
        assert_eq!(catalog::load(&root).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }
}
