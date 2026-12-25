//! `golem update`: kontrola a instalace nové verze GOLEMu, kontrola a instalace buildu llama.cpp
//! vedle stávajícího (pin se mění ručně až po smoke testu a benchmarku, docs/11 kap. 7).

use std::io::Write;

use clap::Subcommand;
use golem_app::GolemEnv;
use golem_app::update::{self, UpdateConfig};

#[derive(Subcommand)]
pub enum UpdateAction {
    /// Zkontroluje GOLEM (git) a llama.cpp (GitHub) – výchozí
    Check,
    /// Aktualizuje Golema na nejnovější verzi (Golem se zavře a znovu spustí)
    Install,
    /// Stáhne a ověří build llama.cpp do data/llama.cpp/<tag> (stávající nemění)
    Llama {
        /// Konkrétní vydání (např. b13200); výchozí poslední
        #[arg(long)]
        tag: Option<String>,
        /// Bez potvrzovací otázky
        #[arg(long)]
        yes: bool,
    },
}

fn print_status(st: &update::UpdateStatus, cfg: &UpdateConfig) {
    match &st.golem {
        Some(g) if g.behind > 0 => {
            println!(
                "GOLEM      {} nových commitů v {}/{} (máš {}{}{}):",
                g.behind,
                cfg.git_remote,
                cfg.git_branch,
                g.head,
                if g.ahead > 0 { format!(", {} místních napřed", g.ahead) } else { String::new() },
                if g.dirty { ", neuložené změny" } else { "" }
            );
            for c in &g.commits {
                println!("             {c}");
            }
            println!("           aktualizace: golem update install");
        }
        Some(g) => println!(
            "GOLEM      aktuální ({} {}{}{})",
            g.branch,
            g.head,
            if g.ahead > 0 { format!(", {} commitů neodeslaných", g.ahead) } else { String::new() },
            if g.dirty { ", neuložené změny" } else { "" }
        ),
        None => {}
    }
    if let Some(r) = &st.release {
        if r.newer() {
            println!("Golem      nová verze {} (máš {}): {}", r.latest.trim_start_matches('v'), r.installed, r.url);
            println!("           aktualizace: golem update install");
        } else {
            println!("Golem      aktuální ({})", r.installed);
        }
    }
    if let Some(l) = &st.llama {
        let inst = l.installed.map_or("?".to_string(), |b| b.to_string());
        match (l.newer(), l.latest) {
            (true, Some(latest)) => {
                println!(
                    "llama.cpp  nový build {latest} ({}), nainstalovaný {inst} – o {} buildů pozadu{}",
                    l.published_at.map(|t| t.with_timezone(&chrono::Local).format("%d. %m. %Y").to_string()).unwrap_or_default(),
                    l.behind(),
                    if l.worth_notice() { "" } else { " (démon ohlásí až od odstupu [update] notify_build_gap)" }
                );
                if let Some(u) = &l.url {
                    println!("           změny: {u}");
                }
                if l.platform_ok {
                    println!("           instalace vedle stávajícího: golem update llama");
                } else {
                    println!("           ⚠ vydání nemá zip „{}“ ([update] llama_asset)", cfg.llama_asset);
                }
            }
            (_, Some(latest)) => println!("llama.cpp  aktuální (build {inst}, poslední build {latest})"),
            _ => println!("llama.cpp  nainstalovaný build {inst}"),
        }
        if let Some(t) = &l.stable_tag {
            println!("           poslední stabilní vydání: {t}{}", l.stable_url.as_deref().map(|u| format!(" ({u})")).unwrap_or_default());
        }
    }
    for e in &st.errors {
        println!("⚠ {e}");
    }
}

pub async fn cmd(action: Option<&UpdateAction>) -> anyhow::Result<bool> {
    let env = GolemEnv::load()?;
    let cfg = UpdateConfig::from_env(&env);
    match action.unwrap_or(&UpdateAction::Check) {
        UpdateAction::Check => {
            println!("Kontroluji aktualizace…");
            let (st, _) = update::check_and_record(&cfg).await;
            print_status(&st, &cfg);
            Ok(st.errors.is_empty())
        }
        UpdateAction::Install => {
            update::install_golem(&cfg, &|m| println!("  {m}")).await.map_err(anyhow::Error::msg)?;
            println!("Aktualizace běží v jiném okně nebo na pozadí. Golem se zavře a po dokončení znovu spustí.");
            Ok(true)
        }
        UpdateAction::Llama { tag, yes } => {
            let release = update::fetch_release(&cfg, tag.as_deref()).await.map_err(anyhow::Error::msg)?;
            let installed = update::installed_llama(&cfg.llama_dir).await.ok();
            let assets = release.platform_assets(&cfg.llama_asset);
            if assets.is_empty() {
                anyhow::bail!("vydání {} nemá zip „{}“ ([update] llama_asset)", release.tag_name, cfg.llama_asset);
            }
            let mb: f64 = assets.iter().map(|a| a.size as f64).sum::<f64>() / 1_048_576.0;
            println!(
                "llama.cpp {} (nainstalovaný build {}).\nStáhne se z GitHubu ({}): {} – celkem {mb:.0} MB,\nověří se SHA-256 a rozbalí do {}.\nStávající llama.cpp ({}) zůstane beze změny.",
                release.tag_name,
                installed.map_or("?".into(), |b| b.to_string()),
                cfg.llama_repo,
                assets.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", "),
                cfg.data_dir.join("llama.cpp").join(&release.tag_name).display(),
                cfg.llama_dir.display()
            );
            if !yes {
                print!("Stáhnout? [a/N] ");
                std::io::stdout().flush()?;
                let mut answer = String::new();
                std::io::stdin().read_line(&mut answer)?;
                if !matches!(answer.trim().to_lowercase().as_str(), "a" | "ano" | "y" | "yes") {
                    println!("Zrušeno, nic se nestáhlo.");
                    return Ok(false);
                }
            }
            let r = update::install_llama(&cfg, &release, &|m| println!("  {m}")).await.map_err(anyhow::Error::msg)?;
            let rel = r.dir.strip_prefix(&cfg.root).unwrap_or(&r.dir).to_string_lossy().replace('\\', "/");
            println!(
                "✓ llama.cpp build {} je v {}\n\nPřepnutí (až po ověření):\n  1. python scripts/start_llm.py --stop\n  2. v config/golem.toml: [paths] llamacpp_dir = \"{rel}\"\n  3. python scripts/start_llm.py --detach a python scripts/smoke_test.py\n  4. python scripts/ab_bench.py – porovnat tok/s se starým buildem\nNávrat: vrátit llamacpp_dir na {}",
                r.build,
                r.dir.display(),
                cfg.llama_dir.display()
            );
            Ok(true)
        }
    }
}
