//! `golem backup`: zálohy `data/` (docs/11 kap. 6) – vytvoření, přehled, ověření, obnova.
//! Plánované zálohy dělá démon podle `[backup] cron`; tohle je ruční ovládání.

use std::io::Write;
use std::time::Duration;

use clap::Subcommand;
use golem_app::GolemEnv;
use golem_app::backup::{self, BackupConfig, BackupInfo};

#[derive(Subcommand)]
pub enum BackupAction {
    /// Přehled záloh a nastavení (výchozí)
    List,
    /// Zálohuje teď (jde i s běžícím démonem)
    Now,
    /// Ověří zálohu: hashe souborů, integritu databází, řetěz eventů
    Verify {
        /// Id zálohy, `latest` nebo cesta (výchozí latest)
        #[arg(default_value = "latest")]
        id: String,
    },
    /// Obnoví zálohu do data/ (démon musí být zastavený; současná data se jen odsunou)
    Restore {
        /// Id zálohy, `latest` nebo cesta
        id: String,
        /// Nepřipojovat eventy novější než záloha (replay audit logu)
        #[arg(long)]
        no_replay: bool,
        /// Bez potvrzovací otázky
        #[arg(long)]
        yes: bool,
    },
}

fn size(b: u64) -> String {
    match b {
        0..1024 => format!("{b} B"),
        1024..1_048_576 => format!("{:.1} KB", b as f64 / 1024.0),
        1_048_576..1_073_741_824 => format!("{:.1} MB", b as f64 / 1_048_576.0),
        _ => format!("{:.2} GB", b as f64 / 1_073_741_824.0),
    }
}

fn line(b: &BackupInfo) -> String {
    format!(
        "  {}  {}  {} souborů, {}{}{}",
        b.id,
        b.created_at.with_timezone(&chrono::Local).format("%d. %m. %Y %H:%M"),
        b.files,
        size(b.bytes),
        if b.linked > 0 { format!(" ({} blobů sdíleno s předchozí)", b.linked) } else { String::new() },
        if b.chain_ok { "" } else { "  ⚠ porušený řetěz eventů" }
    )
}

/// Běží démon nad stejnými daty? (obnova pod ním nejde)
async fn daemon_running(env: &GolemEnv) -> bool {
    let gw = crate::connect::gateway(env);
    reqwest::Client::new()
        .get(format!("{}/health", gw.base))
        .timeout(Duration::from_secs(2))
        .send()
        .await
        .is_ok()
}

pub async fn cmd(action: Option<&BackupAction>) -> anyhow::Result<bool> {
    let env = GolemEnv::load()?;
    let cfg = BackupConfig::from_env(&env);
    match action.unwrap_or(&BackupAction::List) {
        BackupAction::List => {
            let all = backup::list(&cfg.dir);
            println!(
                "Zálohy: {}  ({}; drží se {} dní, nejméně {} posledních)",
                cfg.dir.display(),
                if cfg.enabled { format!("automaticky „{}“", cfg.cron) } else { "automatické vypnuté".into() },
                cfg.keep_days,
                cfg.keep_min
            );
            if let Some(s) = &cfg.sync_dir {
                println!("Kopie navíc do: {}", s.display());
            }
            if all.is_empty() {
                println!("\nZatím žádná záloha. Vytvoř ji: golem backup now");
            } else {
                println!();
                for b in &all {
                    println!("{}", line(b));
                }
                let next = golem_store::tasks::next_after(&cfg.cron, all[0].created_at.with_timezone(&chrono::Local));
                if cfg.enabled && let Ok(n) = next {
                    let n = n.with_timezone(&chrono::Local);
                    if n <= chrono::Local::now() {
                        println!("\nDalší záloha: hned, jak poběží démon (termín {} minul)", n.format("%d. %m. %H:%M"));
                    } else {
                        println!("\nDalší záloha: {} (když poběží démon)", n.format("%d. %m. %Y %H:%M"));
                    }
                }
            }
            if cfg.dir.starts_with(&cfg.data_dir) && cfg.sync_dir.is_none() {
                println!("Tip: zálohy jsou na stejném disku jako data. Pro ochranu před ztrátou disku nastav [backup] sync_dir (jiný disk, OneDrive…).");
            }
            Ok(true)
        }
        BackupAction::Now => {
            println!("Zálohuji {} …", cfg.data_dir.display());
            let r = backup::create(&cfg).await?;
            println!(
                "✓ {}: {} souborů, {} za {:.1} s{}",
                r.info.id,
                r.info.files,
                size(r.info.bytes),
                r.elapsed_s,
                r.info.events_seq.map(|s| format!(", eventy do #{s}")).unwrap_or_default()
            );
            if let Some(s) = &r.synced {
                println!("  kopie: {}", s.display());
            }
            if !r.removed.is_empty() {
                println!("  rotace smazala: {}", r.removed.join(", "));
            }
            for w in &r.warnings {
                println!("  ⚠ {w}");
            }
            Ok(true)
        }
        BackupAction::Verify { id } => {
            let b = backup::find(&cfg, id)?;
            let v = backup::verify(&b.path).await?;
            if v.ok {
                println!(
                    "✓ {}: {} souborů v pořádku{}",
                    v.id,
                    v.files,
                    v.events_seq.map(|s| format!(", řetěz eventů do #{s} neporušený")).unwrap_or_default()
                );
            } else {
                println!("✗ {}: {} problémů", v.id, v.problems.len());
                for p in &v.problems {
                    println!("  {p}");
                }
            }
            Ok(v.ok)
        }
        BackupAction::Restore { id, no_replay, yes } => {
            let b = backup::find(&cfg, id)?;
            if daemon_running(&env).await {
                anyhow::bail!("démon běží – nejdřív ho zastav (Ctrl+C v jeho okně), pak obnovu zopakuj");
            }
            println!(
                "Obnova zálohy {} ({}) do {}.\nSoučasná data se nesmažou: přesunou se do {}\\.pre-restore-<čas>.{}",
                b.id,
                b.created_at.with_timezone(&chrono::Local).format("%d. %m. %Y %H:%M"),
                cfg.data_dir.display(),
                cfg.data_dir.display(),
                if *no_replay { "" } else { "\nEventy novější než záloha se připojí do audit logu (replay)." }
            );
            if !yes {
                print!("Pokračovat? [a/N] ");
                std::io::stdout().flush()?;
                let mut answer = String::new();
                std::io::stdin().read_line(&mut answer)?;
                if !matches!(answer.trim().to_lowercase().as_str(), "a" | "ano" | "y" | "yes") {
                    println!("Zrušeno, nic se nezměnilo.");
                    return Ok(false);
                }
            }
            let r = backup::restore(&cfg, &b.path, !no_replay).await?;
            println!(
                "✓ Obnoveno {} souborů ze zálohy {}{}",
                r.files,
                r.id,
                r.events_seq.map(|s| format!(", řetěz eventů do #{s} v pořádku")).unwrap_or_default()
            );
            if r.replayed > 0 {
                println!("  replay: připojené novější eventy: {}", r.replayed);
            }
            for n in &r.notes {
                println!("  {n}");
            }
            println!("  původní data: {}", r.moved_aside.display());
            Ok(true)
        }
    }
}
