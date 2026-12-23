//! `golem gpu`: kdo drží GPU a spuštění programu s půjčenou GPU (docs/03 kap. 9). Modely GOLEMu
//! se na tu dobu odloží a po skončení programu vrátí i s rozpracovaným kontextem.

use std::time::Duration;

use anyhow::Context;
use clap::Subcommand;
use golem_app::GolemEnv;
use golem_app::gpu::{LeaseKind, Priority};
use golem_app::gpulease::{GpuClient, TTL_S};
use serde_json::Value;

#[derive(Subcommand)]
pub enum GpuAction {
    /// Kdo GPU má, kdo na ni čeká a které modely jsou odložené (výchozí)
    Status,
    /// Spustí program s GPU jen pro sebe: `golem gpu run --kind diffusion -- sd-cli …`
    Run {
        /// diffusion, music, sfx, stt_gpu, train_local
        #[arg(long, default_value = "diffusion")]
        kind: String,
        /// Kolik MiB VRAM program potřebuje (jinak odhad podle druhu)
        #[arg(long)]
        vram: Option<u32>,
        /// Pustit před sebe úlohy, na které někdo čeká
        #[arg(long)]
        background: bool,
        /// Program a jeho argumenty
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        command: Vec<String>,
    },
}

/// Přehled stavu arbitra (i pro `golem monitor`).
pub fn render(s: &Value) -> String {
    let text = |v: &Value| v.as_str().unwrap_or("?").to_string();
    let kind =
        |v: &Value| serde_json::from_value::<LeaseKind>(v.clone()).map_or("?", |k| k.label());
    let mut out = match &s["lease"] {
        Value::Null => "GPU nikdo nemá půjčenou".to_string(),
        l => format!(
            "{}: {} ({} MiB), {} {} s",
            text(&l["owner"]),
            kind(&l["kind"]),
            l["vram_mib"],
            if l["ready"] == true {
                "drží"
            } else {
                "uvolňuje se"
            },
            l["held_s"]
        ),
    };
    let list =
        |v: &Value| -> Vec<String> { v.as_array().into_iter().flatten().map(text).collect() };
    let evicted = list(&s["evicted"]);
    if !evicted.is_empty() {
        out += &format!(" · odložené modely: {}", evicted.join(", "));
    }
    if s["restoring"] == true {
        out += " · modely se vracejí";
    }
    for w in s["queue"].as_array().into_iter().flatten() {
        out += &format!("\n  čeká {}: {}", text(&w["owner"]), kind(&w["kind"]));
    }
    out
}

/// Vrací návratový kód programu.
pub async fn cmd(action: Option<&GpuAction>) -> anyhow::Result<i32> {
    let env = GolemEnv::load()?;
    let api = GpuClient::from_env(&env)?;
    let Some(GpuAction::Run {
        kind,
        vram,
        background,
        command,
    }) = action
    else {
        println!("{}", render(&api.status().await?));
        return Ok(0);
    };
    let program = &command[0];
    let owner = std::path::Path::new(program)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| program.clone());
    let kind: LeaseKind = serde_json::from_value(serde_json::json!(kind)).map_err(|_| {
        anyhow::anyhow!("neznámý druh {kind}: diffusion, music, sfx, stt_gpu, train_local")
    })?;
    eprintln!("Čekám na GPU…");
    let t = std::time::Instant::now();
    let priority = background.then_some(Priority::Background);
    let lease = api.acquire(kind, *vram, priority, &owner).await?;
    eprintln!(
        "GPU půjčená po {:.1} s, spouštím {program}",
        t.elapsed().as_secs_f32()
    );
    let code = run_child(command).await;
    // vrátit i po chybě spuštění
    match lease.release().await {
        Err(e) => eprintln!("GPU se nepodařilo vrátit ({e}); propadne nejpozději za {TTL_S} s"),
        Ok(()) => eprintln!("GPU vrácená, modely se načítají na pozadí"),
    }
    code
}

async fn run_child(command: &[String]) -> anyhow::Result<i32> {
    let mut child = tokio::process::Command::new(&command[0])
        .args(&command[1..])
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("nejde spustit {}", command[0]))?;
    tokio::select! {
        st = child.wait() => Ok(st?.code().unwrap_or(1)),
        // Ctrl+C dostane i program; počkáme, až skončí, ať GPU nevracíme pod ním
        _ = tokio::signal::ctrl_c() => {
            if tokio::time::timeout(Duration::from_secs(10), child.wait()).await.is_err() {
                let _ = child.kill().await;
            }
            Ok(130)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn status_text() {
        let idle = json!({"lease": null, "queue": [], "evicted": [], "restoring": false});
        assert_eq!(render(&idle), "GPU nikdo nemá půjčenou");
        let busy = json!({
            "lease": {"owner": "sd-cli", "kind": "diffusion", "vram_mib": 6000, "ready": true, "held_s": 12},
            "queue": [{"owner": "trainer", "kind": "train_local"}],
            "evicted": ["llama-main"], "restoring": false,
        });
        assert_eq!(
            render(&busy),
            "sd-cli: generování obrázku (6000 MiB), drží 12 s · odložené modely: llama-main\n  čeká trainer: trénink"
        );
    }
}
