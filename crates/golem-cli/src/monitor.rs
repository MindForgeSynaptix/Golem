//! `golem monitor`: přehled GPU, stroje, modelu a agenta (docs/12 kap. 3 „Monitoring“).
//! S běžícím démonem čte `/api/monitor` (i stav démona), bez něj změří totéž lokálně.

use std::sync::Arc;
use std::time::Duration;

use clap::Args;
use golem_app::GolemEnv;
use golem_app::monitor::Monitor;
use golem_store::SqliteStore;
use serde_json::Value;

#[derive(Args)]
pub struct MonitorArgs {
    /// Obnovovat každých N sekund (Ctrl+C ukončí)
    #[arg(long, value_name = "S")]
    pub watch: Option<u64>,
    /// Výstup jako JSON (jeden snímek)
    #[arg(long)]
    pub json: bool,
}

async fn from_daemon(env: &GolemEnv) -> Option<Value> {
    let gw = crate::connect::gateway(env);
    let token = std::fs::read_to_string(&gw.token_file).ok()?;
    let r = reqwest::Client::new()
        .get(format!("{}/api/monitor", gw.base))
        .bearer_auth(token.trim())
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .ok()?;
    if !r.status().is_success() {
        return None;
    }
    r.json().await.ok()
}

fn f(v: &Value) -> Option<f64> {
    v.as_f64()
}

fn n0(v: f64) -> String {
    // tisíce oddělené mezerou (česky)
    let s = format!("{:.0}", v);
    let (sign, digits) = s.strip_prefix('-').map_or(("", s.as_str()), |d| ("-", d));
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(' ');
        }
        out.push(c);
    }
    format!("{sign}{out}")
}

fn opt(v: &Value, fmt: impl Fn(f64) -> String) -> String {
    f(v).map(fmt).unwrap_or_else(|| "–".into())
}

fn duration(s: u64) -> String {
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min", s / 60),
        _ => format!("{} h {} min", s / 3600, s % 3600 / 60),
    }
}

/// Textový přehled snímku.
pub fn render(s: &Value) -> String {
    let mut out = String::new();
    let mut line = |l: String| {
        out.push_str(&l);
        out.push('\n');
    };
    let ts = s["ts"]
        .as_str()
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default();
    let source = match s["daemon"]["uptime_s"].as_u64() {
        Some(up) => {
            let run = if s["daemon"]["running_session"].is_null() { "" } else { ", agent pracuje" };
            format!("démon běží {}{run}", duration(up))
        }
        None => "bez démona – měřeno lokálně".into(),
    };
    line(format!("GOLEM monitor  {ts}  ({source})"));
    line(String::new());
    let gpus = s["gpus"].as_array().cloned().unwrap_or_default();
    if gpus.is_empty() {
        line("GPU    – (nvidia-smi nenalezen)".into());
    }
    for g in &gpus {
        let used = f(&g["vram_used_mib"]).unwrap_or(0.0);
        let total = f(&g["vram_total_mib"]).unwrap_or(0.0);
        let pct = if total > 0.0 { used * 100.0 / total } else { 0.0 };
        line(format!(
            "GPU    {}  VRAM {} / {} MiB ({pct:.0} %)  využití {}  {}  {}",
            g["name"].as_str().unwrap_or("?"),
            n0(used),
            n0(total),
            opt(&g["util_pct"], |v| format!("{v:.0} %")),
            opt(&g["temp_c"], |v| format!("{v:.0} °C")),
            opt(&g["power_w"], |v| format!("{v:.0} W")),
        ));
    }
    let procs: Vec<String> = s["gpu_processes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| format!("{} ({})", p["name"].as_str().unwrap_or("?"), p["pid"]))
        .collect();
    if !procs.is_empty() {
        line(format!("       na GPU: {}", procs.join(", ")));
    }
    if !s["gpu_lease"]["lease"].is_null() || s["gpu_lease"]["restoring"] == true {
        line(format!("       {}", crate::gpu::render(&s["gpu_lease"]).replace('\n', "\n     ")));
    }
    let sys = &s["system"];
    let (ru, rt) = (f(&sys["ram_used_mib"]).unwrap_or(0.0), f(&sys["ram_total_mib"]).unwrap_or(0.0));
    line(format!(
        "Stroj  RAM {:.1} / {:.1} GB ({:.0} %)  CPU {}",
        ru / 1024.0,
        rt / 1024.0,
        if rt > 0.0 { ru * 100.0 / rt } else { 0.0 },
        opt(&sys["cpu_pct"], |v| format!("{v:.0} %")),
    ));
    if let Some(n) = s["kv_slots"]["count"].as_u64() {
        let gb = |v: &Value| f(v).unwrap_or(0.0) / 1_073_741_824.0;
        line(format!(
            "Disk   KV sloty relací: {n} ks, {:.1} GB (limit {:.0} GB)",
            gb(&s["kv_slots"]["bytes"]),
            gb(&s["kv_slots"]["limit_bytes"]),
        ));
    }
    let llm = &s["llm"];
    let m = &llm["metrics"];
    if llm["up"] == true {
        let kv = f(&m["kv_cache_usage_ratio"]).map(|v| format!("  KV {:.0} %", v * 100.0)).unwrap_or_default();
        line(format!(
            "Model  ✓ {}  od startu: generování {}, prefill {}{kv}  zpracovává {}, čeká {}",
            llm["url"].as_str().unwrap_or(""),
            opt(&llm["gen_tok_s"], |v| format!("{v:.1} tok/s")),
            opt(&llm["prefill_tok_s"], |v| format!("{v:.0} tok/s")),
            opt(&m["requests_processing"], n0),
            opt(&m["requests_deferred"], n0),
        ));
    } else {
        line(format!("Model  ✗ {} neodpovídá", llm["url"].as_str().unwrap_or("")));
    }
    line(String::new());
    let (h, d) = (&s["agent"]["1h"], &s["agent"]["24h"]);
    line(format!("{:<26}{:>12}{:>12}", "Agent", "1 h", "24 h"));
    let row = |label: &str, get: &dyn Fn(&Value) -> String| format!("  {label:<24}{:>12}{:>12}", get(h), get(d));
    let int = |k: &'static str| move |a: &Value| opt(&a[k], n0);
    let stat = |k: &'static str, p: &'static str, dec: usize| {
        move |a: &Value| opt(&a[k][p], |v| if dec == 0 { n0(v) } else { format!("{v:.dec$}") })
    };
    for l in [
        row("volání modelu", &int("model_calls")),
        row("tokeny promptu", &int("prompt_tokens")),
        row("  z toho z cache", &int("cached_tokens")),
        row("vygenerované tokeny", &int("completion_tokens")),
        row("generování p50 (tok/s)", &stat("gen_tok_s", "p50", 1)),
        row("prefill p50 (tok/s)", &stat("prefill_tok_s", "p50", 0)),
        row("1. token p50 (ms)", &stat("first_token_ms", "p50", 0)),
        row("1. token p95 (ms)", &stat("first_token_ms", "p95", 0)),
        row("běhy agenta", &int("runs")),
        row("běh p50 (s)", &stat("run_s", "p50", 1)),
        row("volání nástrojů", &int("tool_calls")),
        row("  selhalo", &int("tool_failed")),
        row("  zamítnuto", &int("tool_denied")),
        row("chyby modelu", &int("model_errors")),
    ] {
        line(l);
    }
    let mut tools: Vec<&Value> = d["tools"].as_array().map(|t| t.iter().collect()).unwrap_or_default();
    tools.sort_by_key(|t| std::cmp::Reverse(t["calls"].as_u64().unwrap_or(0) + t["denied"].as_u64().unwrap_or(0)));
    if !tools.is_empty() {
        let list: Vec<String> = tools
            .iter()
            .take(8)
            .map(|t| {
                let mut extra = vec![];
                if let Some(x) = t["failed"].as_u64().filter(|x| *x > 0) {
                    extra.push(format!("{x}× chyba"));
                }
                if let Some(x) = t["denied"].as_u64().filter(|x| *x > 0) {
                    extra.push(format!("{x}× zamítnuto"));
                }
                let extra = if extra.is_empty() { String::new() } else { format!(" ({})", extra.join(", ")) };
                format!("{} {}{extra}", t["tool"].as_str().unwrap_or("?"), t["calls"])
            })
            .collect();
        line(format!("Nástroje (24 h): {}", list.join(" · ")));
    }
    if let Some(api) = d["api"].as_object().filter(|a| !a.is_empty()) {
        let list: Vec<String> = api.iter().map(|(k, v)| format!("{k} {v}")).collect();
        line(format!("API (24 h): {}", list.join(" · ")));
    }
    out
}

pub async fn cmd(args: &MonitorArgs) -> anyhow::Result<()> {
    let env = GolemEnv::load()?;
    let mut local: Option<Monitor> = None;
    loop {
        let snap = match from_daemon(&env).await {
            Some(s) => s,
            None => {
                if local.is_none() {
                    let store = Arc::new(SqliteStore::open(env.data_dir().join("golem.db")).await?);
                    let m = Monitor::new(&env, store);
                    m.prime().await;
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    local = Some(m);
                }
                local.as_ref().map(|m| m.snapshot()).expect("monitor").await
            }
        };
        if args.json {
            println!("{}", serde_json::to_string_pretty(&snap)?);
            return Ok(());
        }
        let text = render(&snap);
        match args.watch {
            Some(secs) => {
                // smazat obrazovku a kurzor domů
                print!("\x1b[2J\x1b[H{text}\n(obnova každých {secs} s, Ctrl+C ukončí)\n");
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(secs.max(1))) => {}
                    _ = tokio::signal::ctrl_c() => return Ok(()),
                }
            }
            None => {
                print!("{text}");
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn renders_snapshot() {
        let s = json!({
            "ts": "2026-12-15T23:10:05.123Z",
            "system": {"ram_used_mib": 11468, "ram_total_mib": 16077, "cpu_pct": 34.2},
            "gpus": [{"index": 0, "name": "RTX 4060", "vram_used_mib": 6512, "vram_total_mib": 8188,
                      "util_pct": 97.0, "temp_c": 71.0, "power_w": null}],
            "gpu_processes": [{"pid": 12340, "name": "llama-server.exe", "vram_mib": null}],
            "llm": {"url": "http://127.0.0.1:7701", "up": true, "gen_tok_s": 24.13, "prefill_tok_s": 180.0,
                    "metrics": {"kv_cache_usage_ratio": 0.23}},
            "agent": {
                "1h": {"model_calls": 3, "prompt_tokens": 12000, "gen_tok_s": {"p50": 24.5}, "tools": []},
                "24h": {"model_calls": 249, "prompt_tokens": 1234567, "tool_calls": 40, "tool_failed": 2,
                        "tools": [{"tool": "read", "calls": 30, "failed": 1, "denied": 0},
                                  {"tool": "shell", "calls": 2, "failed": 0, "denied": 5}],
                        "api": {"connect": 17}}
            },
            "daemon": {"uptime_s": 4380, "running_session": "01X"}
        });
        let t = render(&s);
        assert!(t.contains("  (démon běží 1 h 13 min, agent pracuje)"), "{t}");
        assert!(t.contains("VRAM 6 512 / 8 188 MiB (80 %)  využití 97 %  71 °C  –"), "{t}");
        assert!(t.contains("na GPU: llama-server.exe (12340)"));
        assert!(t.contains("RAM 11.2 / 15.7 GB (71 %)  CPU 34 %"), "{t}");
        assert!(t.contains("od startu: generování 24.1 tok/s, prefill 180 tok/s  KV 23 %"), "{t}");
        assert!(t.contains("1 234 567"), "{t}");
        assert!(t.contains("Nástroje (24 h): read 30 (1× chyba) · shell 2 (5× zamítnuto)"), "{t}");
        assert!(t.contains("API (24 h): connect 17"));
        let local = render(&json!({"ts": "x", "llm": {"url": "u", "up": false}, "agent": {}}));
        assert!(local.contains("bez démona") && local.contains("✗ u neodpovídá") && local.contains("nvidia-smi nenalezen"));
    }
}
