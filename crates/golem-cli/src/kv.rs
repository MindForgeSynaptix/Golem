//! `golem kv`: uložené KV sloty relací (`data/kv-slots`) – přehled a úklid.
//! Démon uklízí sám podle `[kv_slots]`; tohle je ruční ovládání.

use std::io::Write;
use std::time::SystemTime;

use clap::Subcommand;
use golem_app::GolemEnv;
use golem_app::kvslots::{self, KvSlotsConfig};
use golem_store::SqliteStore;

#[derive(Subcommand)]
pub enum KvAction {
    /// Přehled slotů a limitů (výchozí)
    List,
    /// Smaže sloty podle pravidel [kv_slots] (relace pak jen přepočítají historii)
    Gc {
        /// Jen ukázat, co by se smazalo
        #[arg(long)]
        dry_run: bool,
        /// Bez potvrzovací otázky
        #[arg(long)]
        yes: bool,
    },
}

fn gb(b: u64) -> String {
    format!("{:.1} GB", b as f64 / 1_073_741_824.0)
}

/// „1 soubor“, „3 soubory“, „5 souborů“.
fn files_cz(n: usize) -> String {
    let w = match n {
        1 => "soubor",
        2..=4 => "soubory",
        _ => "souborů",
    };
    format!("{n} {w}")
}

fn age(t: chrono::DateTime<chrono::Utc>) -> String {
    let h = (chrono::Utc::now() - t).num_hours();
    match h {
        ..1 => "teď".into(),
        1..48 => format!("{h} h"),
        _ => format!("{} d", h / 24),
    }
}

fn row(f: &kvslots::SlotFile, note: &str) -> String {
    let who = match (&f.session, &f.title) {
        (Some(_), Some(t)) => t.chars().take(50).collect::<String>(),
        (Some(s), None) => s.clone(),
        (None, _) => "– bez relace –".into(),
    };
    format!("  {:>8}  {:>5}  {who}{note}", gb(f.bytes), age(f.modified))
}

pub async fn cmd(action: Option<&KvAction>) -> anyhow::Result<bool> {
    let env = GolemEnv::load()?;
    let cfg = KvSlotsConfig::from_env(&env);
    let store = SqliteStore::open(env.data_dir().join("golem.db")).await.ok();
    let files = kvslots::scan(&cfg, store.as_ref()).await;
    let total: u64 = files.iter().map(|f| f.bytes).sum();
    let header = format!(
        "KV sloty: {}  {}, {} (limit {}, starší než {} dní pryč, nejnovější {} se drží; automatický úklid {})",
        cfg.dir.display(),
        files_cz(files.len()),
        gb(total),
        gb(cfg.max_total_bytes),
        cfg.max_age_days,
        cfg.keep_recent,
        if cfg.gc { "zapnutý" } else { "vypnutý" }
    );
    let plan = kvslots::plan(&cfg, files.clone(), SystemTime::now());
    match action.unwrap_or(&KvAction::List) {
        KvAction::List => {
            println!("{header}\n");
            for f in &files {
                let note = plan
                    .delete
                    .iter()
                    .find(|(d, _)| d.name == f.name)
                    .map(|(_, r)| format!("   → smaže úklid ({})", r.label()))
                    .unwrap_or_default();
                println!("{}", row(f, &note));
            }
            if files.is_empty() {
                println!("  (žádné)");
            } else if !plan.delete.is_empty() {
                println!("\nÚklid uvolní {} ({}): golem kv gc", gb(plan.freed()), files_cz(plan.delete.len()));
            }
            Ok(true)
        }
        KvAction::Gc { dry_run, yes } => {
            println!("{header}");
            if plan.delete.is_empty() {
                println!("Není co uklízet.");
                return Ok(true);
            }
            println!("\nSmaže se {}, uvolní {} (zůstane {}):", files_cz(plan.delete.len()), gb(plan.freed()), gb(plan.remaining()));
            for (f, r) in &plan.delete {
                println!("{}", row(f, &format!("   ({})", r.label())));
            }
            println!("Sloty jsou jen cache: relace se dají dál obnovit, první tah po --resume jen přepočítá historii.");
            if *dry_run {
                return Ok(true);
            }
            if !yes {
                print!("Smazat? [a/N] ");
                std::io::stdout().flush()?;
                let mut answer = String::new();
                std::io::stdin().read_line(&mut answer)?;
                if !matches!(answer.trim().to_lowercase().as_str(), "a" | "ano" | "y" | "yes") {
                    println!("Zrušeno, nic se nesmazalo.");
                    return Ok(false);
                }
            }
            let r = kvslots::execute(&cfg, &plan, store.as_ref()).await;
            println!(
                "✓ Smazáno: {}, uvolněno {}, zůstává {}{}",
                files_cz(r.deleted),
                gb(r.freed),
                gb(r.remaining),
                if r.sessions_cleared > 0 { format!(" (odkaz zrušen u {} relací)", r.sessions_cleared) } else { String::new() }
            );
            for e in &r.errors {
                println!("  ⚠ {e}");
            }
            Ok(r.errors.is_empty())
        }
    }
}
