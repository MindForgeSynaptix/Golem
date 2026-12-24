//! Aktualizace (docs/05 „Automatické aktualizace“, docs/11 kap. 7):
//!
//! - **GOLEM:** kontrola nových commitů ve vzdáleném repozitáři (`git fetch` + počet commitů
//!   napřed). GOLEM se staví ze zdrojů, takže aktualizace je `git pull` + `cargo build`. Tauri
//!   updater potřebuje podepsaná vydání a ta zatím nejsou.
//! - **llama.cpp:** kontrola posledního buildu (`bNNNNN`, GitHub je od 12/2026 značí jako
//!   prerelease, vychází desítky denně; jen ty mají binárky) proti nainstalovanému; stabilní
//!   vydání (`v1.1.1`, bez binárek) se jen ukáže. Ohlásí se až odstup `notify_build_gap` buildů,
//!   jednou na nainstalovaný build. Instalace
//!   je ruční (`golem update llama`): stáhne zip pro tuto platformu, ověří SHA-256 z GitHubu,
//!   rozbalí do `data/llama.cpp/<tag>` vedle stávajícího a ověří `--version`. Přepnutí pinu
//!   (`[paths] llamacpp_dir`) je až po smoke testu a benchmarku – docs/11: „Aktualizace backendu
//!   = nový pin + benchmark + smoke test, ne automaticky.“
//!
//! Démon kontroluje jednou za `interval_h` a o novinkách dá vědět (`system.update.available`,
//! notifikace, monitoring). Sám nic nestahuje ani neinstaluje.

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::Digest;

use crate::GolemEnv;

const STATE_FILE: &str = "update.json";

#[derive(Debug, Clone)]
pub struct UpdateConfig {
    pub check: bool,
    pub interval_h: u64,
    pub llama_repo: String,
    /// Část názvu zipu pro tuto platformu, např. `win-cuda-12.4-x64`.
    pub llama_asset: String,
    pub api_base: String,
    /// Ohlásit nový llama.cpp až při tolika buildech odstupu.
    pub notify_build_gap: u64,
    pub git_remote: String,
    pub git_branch: String,
    pub root: PathBuf,
    pub data_dir: PathBuf,
    pub llama_dir: PathBuf,
}

impl UpdateConfig {
    pub fn from_env(env: &GolemEnv) -> Self {
        let get = |k: &str| env.get(&["update", k]).and_then(|v| v.as_str()).map(str::to_string);
        let llama_dir = env
            .get(&["paths", "llamacpp_dir"])
            .and_then(|v| v.as_str())
            .map(|p| {
                if Path::new(p).is_absolute() {
                    PathBuf::from(p)
                } else {
                    // po komponentách (i „..“), ať cesta nemá smíšená lomítka
                    let mut out = env.root.clone();
                    for c in p.split(['/', '\\']).filter(|c| !c.is_empty() && *c != ".") {
                        if c == ".." { out.pop(); } else { out.push(c); }
                    }
                    out
                }
            })
            .unwrap_or_default();
        Self {
            check: env.get(&["update", "check"]).and_then(|v| v.as_bool()).unwrap_or(true),
            interval_h: env.get(&["update", "interval_h"]).and_then(|v| v.as_integer()).unwrap_or(24).max(1) as u64,
            llama_repo: get("llama_repo").unwrap_or_else(|| "ggml-org/llama.cpp".into()),
            llama_asset: get("llama_asset").unwrap_or_else(|| "win-cuda-12.4-x64".into()),
            api_base: get("api_base").unwrap_or_else(|| "https://api.github.com".into()),
            notify_build_gap: env.get(&["update", "notify_build_gap"]).and_then(|v| v.as_integer()).unwrap_or(300).max(1) as u64,
            git_remote: get("git_remote").unwrap_or_else(|| "origin".into()),
            git_branch: get("git_branch").unwrap_or_else(|| "main".into()),
            root: env.root.clone(),
            data_dir: env.data_dir(),
            llama_dir,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct GitStatus {
    pub branch: String,
    pub head: String,
    /// Commitů ve vzdálené větvi, které tu nejsou.
    pub behind: u32,
    /// Místních commitů, které nejsou ve vzdálené větvi.
    pub ahead: u32,
    pub dirty: bool,
    /// Nové commity (nejnovější první, nejvýš 10): „hash zpráva“.
    pub commits: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Asset {
    pub name: String,
    #[serde(rename = "browser_download_url")]
    pub url: String,
    pub size: u64,
    /// `sha256:<hex>` (GitHub ho uvádí u nových vydání).
    #[serde(default)]
    pub digest: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub published_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub assets: Vec<Asset>,
    #[serde(default)]
    pub prerelease: bool,
}

impl Release {
    /// Číslo buildu z tagu `b13141`.
    pub fn build(&self) -> Option<u64> {
        self.tag_name.strip_prefix('b')?.parse().ok()
    }

    /// Zipy pro platformu: hlavní (`llama-<tag>-bin-<asset>.zip`) a CUDA runtime
    /// (`cudart-llama-bin-<asset>.zip`, jen u CUDA buildů).
    pub fn platform_assets(&self, asset: &str) -> Vec<&Asset> {
        let main = format!("llama-{}-bin-{asset}.zip", self.tag_name);
        let cudart = format!("cudart-llama-bin-{asset}.zip");
        self.assets.iter().filter(|a| a.name == main || a.name == cudart).collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct LlamaStatus {
    pub installed: Option<u64>,
    pub latest: Option<u64>,
    pub tag: Option<String>,
    pub url: Option<String>,
    pub published_at: Option<DateTime<Utc>>,
    /// Vydání má zip pro tuto platformu.
    pub platform_ok: bool,
    /// Poslední stabilní vydání (bez binárek) – jen pro informaci.
    #[serde(default)]
    pub stable_tag: Option<String>,
    #[serde(default)]
    pub stable_url: Option<String>,
    #[serde(default)]
    pub gap: u64,
}

impl LlamaStatus {
    pub fn newer(&self) -> bool {
        matches!((self.installed, self.latest), (Some(i), Some(l)) if l > i)
    }

    /// Kolik buildů je nainstalovaný pozadu.
    pub fn behind(&self) -> u64 {
        match (self.installed, self.latest) {
            (Some(i), Some(l)) if l > i => l - i,
            _ => 0,
        }
    }

    /// Stojí za ohlášení (odstup aspoň `gap` buildů).
    pub fn worth_notice(&self) -> bool {
        self.newer() && self.behind() >= self.gap.max(1)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UpdateStatus {
    pub checked_at: Option<DateTime<Utc>>,
    pub golem: Option<GitStatus>,
    pub llama: Option<LlamaStatus>,
    pub errors: Vec<String>,
}

impl UpdateStatus {
    /// Klíč novinek – mění se, jen když je k dispozici něco nového (notifikace jednou).
    pub fn news_key(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(g) = &self.golem
            && g.behind > 0
        {
            parts.push(format!("golem:{}", g.commits.first().cloned().unwrap_or_default()));
        }
        // jednou na nainstalovaný build (nové buildy vycházejí denně)
        if let Some(l) = &self.llama
            && l.worth_notice()
        {
            parts.push(format!("llama:{}", l.installed.unwrap_or(0)));
        }
        (!parts.is_empty()).then(|| parts.join(" "))
    }

    /// Jednořádkový popis novinek (notifikace, monitoring).
    pub fn summary(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(g) = &self.golem
            && g.behind > 0
        {
            parts.push(format!("GOLEM: {} nových commitů v {}", g.behind, g.branch));
        }
        if let Some(l) = &self.llama
            && l.worth_notice()
        {
            parts.push(format!(
                "llama.cpp: build {} (nainstalovaný {}, o {} buildů starší)",
                l.latest.unwrap_or(0),
                l.installed.unwrap_or(0),
                l.behind()
            ));
        }
        (!parts.is_empty()).then(|| parts.join("; "))
    }
}

pub fn load_state(cfg: &UpdateConfig) -> Option<(UpdateStatus, Option<String>)> {
    #[derive(Deserialize)]
    struct S {
        status: UpdateStatus,
        notified: Option<String>,
    }
    let s: S = serde_json::from_slice(&std::fs::read(cfg.data_dir.join(STATE_FILE)).ok()?).ok()?;
    Some((s.status, s.notified))
}

pub fn save_state(cfg: &UpdateConfig, status: &UpdateStatus, notified: Option<&str>) {
    let _ = std::fs::create_dir_all(&cfg.data_dir);
    let v = serde_json::json!({"status": status, "notified": notified});
    let _ = std::fs::write(cfg.data_dir.join(STATE_FILE), serde_json::to_vec_pretty(&v).unwrap_or_default());
}

fn no_window(cmd: &mut tokio::process::Command) {
    cmd.kill_on_drop(true).stdin(std::process::Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
}

async fn run(program: &Path, args: &[&str], cwd: &Path, timeout_s: u64) -> Result<String, String> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args).current_dir(cwd);
    no_window(&mut cmd);
    let out = tokio::time::timeout(Duration::from_secs(timeout_s), cmd.output())
        .await
        .map_err(|_| format!("{} {}: časový limit", program.display(), args.join(" ")))?
        .map_err(|e| format!("{}: {e}", program.display()))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        Err(format!(
            "{} {}: {}",
            program.display(),
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

async fn git(cfg: &UpdateConfig, args: &[&str], timeout_s: u64) -> Result<String, String> {
    run(Path::new("git"), args, &cfg.root, timeout_s).await.map(|s| s.trim().to_string())
}

/// Stav repozitáře GOLEMu vůči vzdálené větvi (`git fetch` mění jen vzdálené reference).
pub async fn golem_status(cfg: &UpdateConfig) -> Result<GitStatus, String> {
    let branch = git(cfg, &["rev-parse", "--abbrev-ref", "HEAD"], 10).await?;
    let head = git(cfg, &["rev-parse", "--short", "HEAD"], 10).await?;
    git(cfg, &["fetch", "--quiet", &cfg.git_remote, &cfg.git_branch], 60).await?;
    let upstream = format!("{}/{}", cfg.git_remote, cfg.git_branch);
    let counts = git(cfg, &["rev-list", "--left-right", "--count", &format!("HEAD...{upstream}")], 10).await?;
    let mut it = counts.split_whitespace().map(|n| n.parse::<u32>().unwrap_or(0));
    let (ahead, behind) = (it.next().unwrap_or(0), it.next().unwrap_or(0));
    let commits = if behind > 0 {
        git(cfg, &["log", "--format=%h %s", "-10", &format!("HEAD..{upstream}")], 10)
            .await?
            .lines()
            .map(str::to_string)
            .collect()
    } else {
        Vec::new()
    };
    let dirty = !git(cfg, &["status", "--porcelain", "--untracked-files=no"], 20).await?.is_empty();
    Ok(GitStatus { branch, head, behind, ahead, dirty, commits })
}

/// Číslo buildu z výstupu `llama-server --version` („version: … (build 13141, commit …)“).
pub fn parse_llama_version(text: &str) -> Option<u64> {
    let i = text.find("build ")? + 6;
    text[i..].chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok()
}

fn llama_server(dir: &Path) -> PathBuf {
    dir.join(if cfg!(windows) { "llama-server.exe" } else { "llama-server" })
}

/// Nainstalovaný build llama.cpp v adresáři.
pub async fn installed_llama(dir: &Path) -> Result<u64, String> {
    let exe = llama_server(dir);
    if !exe.exists() {
        return Err(format!("{} nenalezen", exe.display()));
    }
    let mut cmd = tokio::process::Command::new(&exe);
    cmd.arg("--version").current_dir(dir);
    no_window(&mut cmd);
    let out = tokio::time::timeout(Duration::from_secs(20), cmd.output())
        .await
        .map_err(|_| "llama-server --version: časový limit".to_string())?
        .map_err(|e| e.to_string())?;
    // verzi píše na stderr
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    parse_llama_version(&text).ok_or_else(|| format!("neznámý výstup --version: {}", text.trim()))
}

fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent("golem-update")
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap_or_default()
}

async fn github<T: serde::de::DeserializeOwned>(cfg: &UpdateConfig, path: &str) -> Result<T, String> {
    let url = format!("{}/repos/{}/{path}", cfg.api_base.trim_end_matches('/'), cfg.llama_repo);
    let r = http()
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("GitHub: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("GitHub {url}: HTTP {}", r.status()));
    }
    r.json().await.map_err(|e| format!("GitHub: {e}"))
}

/// Vydání llama.cpp: konkrétní tag, nebo nejnovější build (`bNNNNN`) se zipem pro platformu.
pub async fn fetch_release(cfg: &UpdateConfig, tag: Option<&str>) -> Result<Release, String> {
    if let Some(t) = tag {
        return github(cfg, &format!("releases/tags/{t}")).await;
    }
    let all: Vec<Release> = github(cfg, "releases?per_page=30").await?;
    newest_build(all, &cfg.llama_asset).ok_or_else(|| format!("mezi 30 posledními vydáními není build se zipem „{}“", cfg.llama_asset))
}

/// Nejnovější build (`bNNNNN`) se zipem pro platformu.
pub fn newest_build(all: Vec<Release>, asset: &str) -> Option<Release> {
    all.into_iter()
        .filter(|r| r.build().is_some() && !r.platform_assets(asset).is_empty())
        .max_by_key(|r| r.build())
}

/// Poslední stabilní vydání (`/releases/latest`).
pub async fn stable_release(cfg: &UpdateConfig) -> Result<Release, String> {
    github(cfg, "releases/latest").await
}

/// Úplná kontrola; chyby jednotlivých částí se sbírají, kontrola pokračuje.
pub async fn check(cfg: &UpdateConfig) -> UpdateStatus {
    let mut st = UpdateStatus { checked_at: Some(Utc::now()), ..Default::default() };
    match golem_status(cfg).await {
        Ok(g) => st.golem = Some(g),
        Err(e) => st.errors.push(format!("GOLEM: {e}")),
    }
    let installed = installed_llama(&cfg.llama_dir).await;
    if let Err(e) = &installed {
        st.errors.push(format!("llama.cpp: {e}"));
    }
    let mut l = LlamaStatus { installed: installed.ok(), gap: cfg.notify_build_gap, ..Default::default() };
    match fetch_release(cfg, None).await {
        Ok(r) => {
            l.latest = r.build();
            l.platform_ok = !r.platform_assets(&cfg.llama_asset).is_empty();
            l.tag = Some(r.tag_name);
            l.url = Some(r.html_url);
            l.published_at = r.published_at;
        }
        Err(e) => st.errors.push(format!("llama.cpp: {e}")),
    }
    if let Ok(r) = stable_release(cfg).await {
        l.stable_tag = Some(r.tag_name);
        l.stable_url = Some(r.html_url);
    }
    st.llama = Some(l);
    st
}

/// Kontrola s uložením stavu; vrací (stav, popis novinky, pokud je nová a ještě neohlášená).
pub async fn check_and_record(cfg: &UpdateConfig) -> (UpdateStatus, Option<String>) {
    let st = check(cfg).await;
    let prev = load_state(cfg).and_then(|(_, n)| n);
    let key = st.news_key();
    let fresh = key.is_some() && key != prev;
    save_state(cfg, &st, key.as_deref().or(prev.as_deref()));
    let news = if fresh { st.summary() } else { None };
    (st, news)
}

/// Je čas na kontrolu (poslední starší než `interval_h`)?
pub fn due(cfg: &UpdateConfig, now: DateTime<Utc>) -> bool {
    cfg.check
        && load_state(cfg)
            .and_then(|(s, _)| s.checked_at)
            .is_none_or(|t| now - t >= chrono::Duration::hours(cfg.interval_h as i64))
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallResult {
    pub tag: String,
    pub dir: PathBuf,
    pub build: u64,
    pub files: Vec<String>,
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn tar_exe() -> PathBuf {
    // systémový bsdtar (Windows 10+) rozbalí i zip; ne GNU tar z Git Bash
    match std::env::var_os("SystemRoot") {
        Some(r) if cfg!(windows) => PathBuf::from(r).join("System32").join("tar.exe"),
        _ => PathBuf::from("tar"),
    }
}

/// Stáhne a rozbalí vydání do `data/llama.cpp/<tag>` (vedle stávajícího; pin nemění).
/// Každý zip se ověří podle SHA-256 z GitHubu – bez něj se nic neinstaluje.
pub async fn install_llama(
    cfg: &UpdateConfig,
    release: &Release,
    progress: &(dyn Fn(String) + Send + Sync),
) -> Result<InstallResult, String> {
    let assets = release.platform_assets(&cfg.llama_asset);
    let main = format!("llama-{}-bin-{}.zip", release.tag_name, cfg.llama_asset);
    if !assets.iter().any(|a| a.name == main) {
        return Err(format!("vydání {} nemá {main}", release.tag_name));
    }
    if let Some(a) = assets.iter().find(|a| a.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).is_none()) {
        return Err(format!("{}: GitHub neuvádí SHA-256 – bez ověření neinstaluji", a.name));
    }
    let dest = cfg.data_dir.join("llama.cpp").join(&release.tag_name);
    if llama_server(&dest).exists() {
        return Err(format!("{} už je nainstalovaný v {}", release.tag_name, dest.display()));
    }
    let tmp = cfg.data_dir.join("llama.cpp").join(format!("{}.partial", release.tag_name));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let client = http();
    let mut files = Vec::new();
    for a in &assets {
        progress(format!("stahuji {} ({:.0} MB)…", a.name, a.size as f64 / 1_048_576.0));
        let zip = tmp.join(&a.name);
        let mut r = client
            .get(&a.url)
            .timeout(Duration::from_secs(1800))
            .send()
            .await
            .map_err(|e| format!("{}: {e}", a.name))?;
        if !r.status().is_success() {
            return Err(format!("{}: HTTP {}", a.name, r.status()));
        }
        let mut f = tokio::fs::File::create(&zip).await.map_err(|e| e.to_string())?;
        while let Some(chunk) = r.chunk().await.map_err(|e| format!("{}: {e}", a.name))? {
            tokio::io::AsyncWriteExt::write_all(&mut f, &chunk).await.map_err(|e| e.to_string())?;
        }
        drop(f);
        let want = a.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).unwrap_or_default().to_lowercase();
        let z = zip.clone();
        let got = tokio::task::spawn_blocking(move || sha256_file(&z)).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        if got != want {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(format!("{}: SHA-256 nesedí (čekáno {want}, staženo {got}) – nic se neinstaluje", a.name));
        }
        progress(format!("{}: SHA-256 v pořádku, rozbaluji…", a.name));
        let zs = zip.to_string_lossy().to_string();
        let ts = tmp.to_string_lossy().to_string();
        if let Err(e) = run(&tar_exe(), &["-xf", &zs, "-C", &ts], &tmp, 300).await {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(format!("rozbalení {}: {e}", a.name));
        }
        let _ = std::fs::remove_file(&zip);
        files.push(a.name.clone());
    }
    if let Some(root) = cfg.data_dir.parent() {
        crate::catalog::add_runtime(root, &tmp).map_err(|e| e.to_string())?;
    }
    let build = match installed_llama(&tmp).await {
        Ok(b) => b,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(format!("nový llama-server se nespustil: {e}"));
        }
    };
    std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
    Ok(InstallResult { tag: release.tag_name.clone(), dir: dest, build, files })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_and_assets() {
        assert_eq!(
            parse_llama_version("version: 1.1.1-dev (build 13141, commit 759d43c1e)\nbuilt with Clang"),
            Some(13141)
        );
        assert_eq!(parse_llama_version("nic"), None);
        let r: Release = serde_json::from_value(serde_json::json!({
            "tag_name": "b13200", "html_url": "https://example.invalid/r", "prerelease": true,
            "assets": [
                {"name": "llama-b13200-bin-win-cuda-12.4-x64.zip", "browser_download_url": "u1", "size": 10, "digest": "sha256:ab"},
                {"name": "cudart-llama-bin-win-cuda-12.4-x64.zip", "browser_download_url": "u2", "size": 5},
                {"name": "llama-b13200-bin-win-cpu-x64.zip", "browser_download_url": "u3", "size": 5}
            ]
        }))
        .unwrap();
        assert_eq!(r.build(), Some(13200));
        assert_eq!(r.platform_assets("win-cuda-12.4-x64").len(), 2);
        assert!(r.platform_assets("win-vulkan-x64").is_empty());
        let stable: Release = serde_json::from_value(serde_json::json!({"tag_name": "v1.1.1"})).unwrap();
        let older: Release = serde_json::from_value(serde_json::json!({"tag_name": "b13100", "assets": [
            {"name": "llama-b13100-bin-win-cuda-12.4-x64.zip", "browser_download_url": "u", "size": 1}]})).unwrap();
        let newest = newest_build(vec![stable, older, r.clone()], "win-cuda-12.4-x64").unwrap();
        assert_eq!(newest.tag_name, "b13200", "stabilní tag bez buildu se přeskočí");
        // malý odstup se neohlásí, velký ano – jednou na nainstalovaný build
        let small = LlamaStatus { installed: Some(13141), latest: Some(13200), gap: 300, ..Default::default() };
        assert!(small.newer() && !small.worth_notice());
        let st = UpdateStatus {
            llama: Some(LlamaStatus { installed: Some(13141), latest: Some(13500), tag: Some("b13500".into()), gap: 300, ..Default::default() }),
            golem: Some(GitStatus { behind: 0, ..Default::default() }),
            ..Default::default()
        };
        assert_eq!(st.news_key().as_deref(), Some("llama:13141"));
        assert!(st.summary().unwrap().contains("13500"));
        let none = UpdateStatus {
            llama: Some(LlamaStatus { installed: Some(13200), latest: Some(13200), ..Default::default() }),
            ..Default::default()
        };
        assert!(none.news_key().is_none() && none.summary().is_none());
    }

    /// Instalace z falešného GitHubu: ověření SHA-256, rozbalení, odmítnutí zipu bez/s chybným hashem.
    #[tokio::test]
    async fn install_verifies_checksum() {
        use axum::{Router, routing::get};
        let root = std::env::temp_dir().join(format!("golem-upd-{}", ulid::Ulid::new()));
        let src = root.join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("readme.txt"), "llama").unwrap();
        // zip přes systémový tar (bsdtar -a podle přípony)
        let zip = root.join("pkg.zip");
        run(&tar_exe(), &["-a", "-cf", &zip.to_string_lossy(), "-C", &src.to_string_lossy(), "readme.txt"], &root, 60)
            .await
            .unwrap();
        let bytes = std::fs::read(&zip).unwrap();
        let good = sha256_file(&zip).unwrap();
        let app = Router::new().route("/pkg.zip", get(move || {
            let b = bytes.clone();
            async move { b }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let cfg = UpdateConfig {
            check: true,
            interval_h: 24,
            llama_repo: "x/y".into(),
            llama_asset: "test".into(),
            api_base: format!("http://{addr}"),
            notify_build_gap: 300,
            git_remote: "origin".into(),
            git_branch: "main".into(),
            root: root.clone(),
            data_dir: root.join("data"),
            llama_dir: root.join("none"),
        };
        let rel = |digest: Option<String>| Release {
            tag_name: "b1".into(),
            html_url: String::new(),
            published_at: None,
            prerelease: true,
            assets: vec![Asset { name: "llama-b1-bin-test.zip".into(), url: format!("http://{addr}/pkg.zip"), size: 1, digest }],
        };
        let quiet = |_: String| {};
        let e = install_llama(&cfg, &rel(None), &quiet).await.unwrap_err();
        assert!(e.contains("SHA-256"), "{e}");
        let e = install_llama(&cfg, &rel(Some(format!("sha256:{}", "0".repeat(64)))), &quiet).await.unwrap_err();
        assert!(e.contains("nesedí"), "{e}");
        assert!(!cfg.data_dir.join("llama.cpp").join("b1.partial").exists(), "po chybě se uklidí");
        // správný hash: rozbalí se, ale balík nemá llama-server → instalace se nedokončí
        let e = install_llama(&cfg, &rel(Some(format!("sha256:{good}"))), &quiet).await.unwrap_err();
        assert!(e.contains("nespustil"), "{e}");
        assert!(!cfg.data_dir.join("llama.cpp").join("b1").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
