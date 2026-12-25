//! `golem models`: přehled, stažení a volba lokálních modelů a doplňků.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use clap::Subcommand;
use golem_app::{GolemEnv, catalog, hf};

#[derive(Clone, Subcommand)]
pub enum ModelsAction {
    /// Stáhne vybrané modely a doplňky (přerušené stahování naváže)
    Install {
        /// Názvy z `golem models`; llama.cpp se k modelům přidá sám
        #[arg(required = true)]
        ids: Vec<String>,
        /// Průběh zapisovat i do souboru INI (pro instalátor); soubor <cesta>.cancel stahování zruší
        #[arg(long)]
        progress: Option<PathBuf>,
    },
    /// Zvolí hlavní lokální model (platí po restartu Golema)
    Use { id: String },
    /// Smaže soubory modelu nebo doplňku
    Remove { id: String },
    /// Najde modely GGUF na Hugging Face; u jednoho (autor/název) vypíše kvantizace
    Search { query: String },
    /// Přidá model z Hugging Face do nabídky (stáhne ho `golem models install <id>`)
    Add {
        /// autor/název nebo odkaz
        repo: String,
        /// Kvantizace ze `search`; bez ní doporučená pro tenhle počítač
        quant: Option<String>,
    },
}

fn gb(b: u64) -> String {
    format!("{:.1} GB", b as f64 / 1e9).replace('.', ",")
}

pub async fn run(env: &GolemEnv, action: Option<ModelsAction>) -> anyhow::Result<i32> {
    let root = env.root.clone();
    let all = catalog::load(&root)?;
    match action {
        None => {
            let ram = golem_app::gpu::ram_gb();
            let main = env.get(&["llm", "main", "preset"]).and_then(|v| v.as_str()).unwrap_or("");
            for (id, g) in all.iter().filter(|(_, g)| !g.hidden) {
                let state = if g.installed(&root) { "staženo" } else { "chybí" };
                let mark = if id == main { "  ← zvolený" } else { "" };
                println!("{id:<10} {:>8}  {state:<8} {}: {}{mark}", gb(g.size()), g.name, g.about);
            }
            if let Some(r) = ram
                && let Some(m) = golem_app::tune::pick(&all, &root, r, 0)
            {
                println!("\nRAM {r} GB, doporučený model: {m}. Celé nastavení podle počítače: golem tune");
            }
            Ok(0)
        }
        Some(ModelsAction::Use { id }) => {
            let g = all.iter().find(|(g, m)| *g == id && m.is_model());
            let Some((_, g)) = g else {
                anyhow::bail!("neznámý model {id}, seznam ukáže golem models");
            };
            golem_app::settings::set(&root, "llm.main.preset", id.as_str().into())?;
            println!("Hlavní model: {}. Platí po restartu Golema.", g.name);
            if !g.installed(&root) {
                println!("Ještě není stažený: golem models install {id}");
            }
            Ok(0)
        }
        Some(ModelsAction::Remove { id }) => {
            println!("Uvolněno {}", gb(catalog::remove(&root, &id)?));
            Ok(0)
        }
        Some(ModelsAction::Search { query }) if query.contains('/') => {
            let d = hf::detail(hf::HOST, &root, &query).await?;
            for q in &d.quants {
                let fit = match q.fit {
                    "gpu" => "celý na grafice",
                    "mixed" => "zčásti v RAM, pomalejší",
                    _ => "na tenhle počítač moc velký",
                };
                let mark = if q.recommended { "  ← doporučená" } else { "" };
                println!("{:<14} {:>9}  {fit}{mark}", q.label, gb(q.bytes));
            }
            if !d.found.tools {
                println!("\nPozor: model neumí nástroje, se soubory a příkazy pracovat nebude.");
            }
            Ok(0)
        }
        Some(ModelsAction::Search { query }) => {
            for m in hf::search(hf::HOST, &query).await? {
                println!("{:<60} {:>10}× staženo{}", m.repo, m.downloads, if m.tools { "" } else { ", bez nástrojů" });
            }
            Ok(0)
        }
        Some(ModelsAction::Add { repo, quant }) => {
            let d = hf::detail(hf::HOST, &root, &repo).await?;
            let best = d.quants.iter().find(|q| q.recommended).map(|q| q.id.clone());
            let Some(quant) = quant.or(best) else {
                anyhow::bail!("žádná kvantizace se na tenhle počítač nevejde; vyber ji ručně");
            };
            let id = hf::add(hf::HOST, &root, &d, &quant)?;
            println!("Přidáno. Stažení: golem models install {id}\nZvolení: golem models use {id}");
            Ok(0)
        }
        Some(ModelsAction::Install { ids, progress }) => {
            install(&root, &catalog::with_required(&all, ids), progress).await
        }
    }
}

/// INI pro instalátor: NSIS ho umí číst rovnou (UTF-16, jinak by se ztratila diakritika).
fn write_ini(path: &Path, p: &catalog::Progress) {
    let pct = (p.done * 1000).checked_div(p.total).unwrap_or(0);
    let left = p.total.saturating_sub(p.done).checked_div(p.bytes_per_s).unwrap_or(0);
    let one_line = |s: &str| s.replace(['\r', '\n'], " ");
    let text = format!(
        "[p]\r\nstate={}\r\nstep={}\r\nitem={}\r\nfile={}\r\npermille={pct}\r\ndone={}\r\ntotal={}\r\nmbs={}\r\nminutes={}\r\nerror={}\r\n",
        p.state,
        p.step,
        one_line(&p.item),
        one_line(&p.file),
        gb(p.done),
        gb(p.total),
        p.bytes_per_s / 1_000_000,
        left.div_ceil(60),
        one_line(p.error.as_deref().unwrap_or("")),
    );
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    let tmp = path.with_extension("tmp");
    // instalátor může soubor zrovna číst; příští zápis to dožene
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

async fn install(root: &Path, ids: &[String], ini: Option<PathBuf>) -> anyhow::Result<i32> {
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_file = ini.as_ref().map(|p| PathBuf::from(format!("{}.cancel", p.display())));
    {
        let (cancel, file) = (cancel.clone(), cancel_file);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => break,
                    _ = tokio::time::sleep(Duration::from_millis(300)) => {
                        if file.as_ref().is_some_and(|f| f.exists()) {
                            break;
                        }
                    }
                }
            }
            cancel.store(true, Ordering::Relaxed);
        });
    }
    let last = std::sync::Mutex::new((Instant::now() - Duration::from_secs(60), String::new()));
    let state = std::sync::Mutex::new(catalog::Progress::default());
    let report = |p: &catalog::Progress| {
        if let Ok(mut s) = state.lock() {
            *s = p.clone();
        }
        if let Some(f) = &ini {
            write_ini(f, p);
        }
        let Ok(mut l) = last.lock() else { return };
        let key = format!("{}{}", p.file, p.step);
        if l.1 != key || l.0.elapsed() > Duration::from_secs(10) {
            *l = (Instant::now(), key);
            let step = match p.step.as_str() {
                "verify" => "kontroluju",
                "unpack" => "rozbaluju",
                _ => "stahuju",
            };
            println!("{} z {}  {} MB/s  {step} {} ({})", gb(p.done), gb(p.total), p.bytes_per_s / 1_000_000, p.file, p.item);
        }
    };
    let result = catalog::install(root, ids, &cancel, &report).await;
    let Err(e) = result else {
        println!("Hotovo.");
        return Ok(0);
    };
    let canceled = cancel.load(Ordering::Relaxed);
    let mut p = state.lock().map(|s| s.clone()).unwrap_or_default();
    p.state = if canceled { "canceled" } else { "error" }.into();
    p.error = Some(format!("{e:#}"));
    if let Some(f) = &ini {
        write_ini(f, &p);
    }
    if canceled {
        println!("Zrušeno. Stažená část zůstává a příště se naváže.");
        return Ok(2);
    }
    Err(e)
}
