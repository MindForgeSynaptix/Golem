//! Monitoring (docs/12 kap. 3, docs/05 „Monitoring“, docs/13 `/metrics`): jeden snímek stavu
//! – stroj (GPU, VRAM, teplota, RAM, CPU), model (`/metrics` llama-serveru) a agent (tokeny,
//! rychlost, latence, chyby nástrojů za poslední hodinu a den, z event logu). Sdílí ho démon
//! (`/api/monitor`, WS `monitor`, Prometheus `/metrics`) i `golem monitor` bez démona.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use golem_gpu::telemetry::{self, SystemMeter};
use golem_store::SqliteStore;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::GolemEnv;

/// Druhy eventů, ze kterých se počítá statistika agenta.
const AGENT_KINDS: &[&str] = &[
    "model.usage",
    "model.error",
    "model.retry",
    "agent.finished",
    "tool.call.requested",
    "tool.call.finished",
    "tool.call.failed",
    "tool.call.denied",
    "api.chat",
    "api.connect",
    "api.passthrough",
];
const MAX_EVENTS: usize = 50_000;
/// Snímek se drží krátce: víc klientů (UI, Prometheus, CLI) nespouští nvidia-smi pořád dokola.
const CACHE_FOR: Duration = Duration::from_millis(1500);

pub struct Monitor {
    store: Arc<SqliteStore>,
    backup: std::sync::Mutex<crate::backup::BackupConfig>,
    kv_slots: crate::kvslots::KvSlotsConfig,
    update: crate::update::UpdateConfig,
    llm_url: String,
    http: reqwest::Client,
    meter: Mutex<SystemMeter>,
    cache: Mutex<Option<(Instant, Value)>>,
}

impl Monitor {
    pub fn new(env: &GolemEnv, store: Arc<SqliteStore>) -> Self {
        Self {
            store,
            backup: std::sync::Mutex::new(crate::backup::BackupConfig::from_env(env)),
            kv_slots: crate::kvslots::KvSlotsConfig::from_env(env),
            update: crate::update::UpdateConfig::from_env(env),
            llm_url: env.llm_url(None),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(3))
                .build()
                .unwrap_or_default(),
            // první vzorek hned, ať má už první snímek vytížení CPU
            meter: Mutex::new({
                let mut m = SystemMeter::default();
                m.sample();
                m
            }),
            cache: Mutex::new(None),
        }
    }

    /// První vzorek CPU (vytížení se počítá z rozdílu dvou vzorků).
    pub async fn prime(&self) {
        self.meter.lock().await.sample();
    }

    /// Změněné zálohování platí od dalšího snímku.
    pub async fn set_backup(&self, cfg: crate::backup::BackupConfig) {
        *self.backup.lock().unwrap_or_else(|e| e.into_inner()) = cfg;
        *self.cache.lock().await = None;
    }

    /// Aktuální snímek (nejvýš 1,5 s starý).
    pub async fn snapshot(&self) -> Value {
        let mut cache = self.cache.lock().await;
        if let Some((at, v)) = cache.as_ref()
            && at.elapsed() < CACHE_FOR
        {
            return v.clone();
        }
        let v = self.collect().await;
        *cache = Some((Instant::now(), v.clone()));
        v
    }

    async fn collect(&self) -> Value {
        let now = Utc::now();
        let system = self.meter.lock().await.sample();
        let (gpus, procs, llm, events) = tokio::join!(
            telemetry::gpus(),
            telemetry::gpu_processes(),
            self.llm(),
            self.store.events_since(AGENT_KINDS, now - chrono::Duration::hours(24), MAX_EVENTS),
        );
        let events = events.unwrap_or_default();
        let hour_ago = now - chrono::Duration::hours(1);
        let last_hour: Vec<_> = events.iter().filter(|(_, ts, _)| *ts >= hour_ago).cloned().collect();
        json!({
            "ts": now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            "system": system,
            "gpus": gpus,
            "gpu_processes": procs,
            "llm": llm,
            "agent": {"1h": agent_stats(&last_hour), "24h": agent_stats(&events)},
            "backup": self.backup_state(),
            "kv_slots": crate::kvslots::usage(&self.kv_slots),
            "update": crate::update::load_state(&self.update).map(|(s, _)| json!({
                "checked_at": s.checked_at,
                "summary": s.summary(),
                "golem_behind": s.golem.as_ref().map(|g| g.behind),
                "llama": s.llama.as_ref().map(|l| json!({"installed": l.installed, "latest": l.latest, "behind": l.behind()})),
            })),
        })
    }

    /// Zálohy: poslední, počet, další termín.
    fn backup_state(&self) -> Value {
        let cfg = self.backup.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let all = crate::backup::list(&cfg.dir);
        let next = all
            .first()
            .map(|b| b.created_at.with_timezone(&chrono::Local))
            .map_or(Ok(Utc::now()), |t| golem_store::tasks::next_after(&cfg.cron, t))
            .ok();
        json!({
            "enabled": cfg.enabled,
            "dir": cfg.dir,
            "own_dir": cfg.dir != cfg.data_dir.join("backups"),
            "reachable": cfg.reachable(),
            "count": all.len(),
            "bytes": all.iter().map(|b| b.bytes).sum::<u64>(),
            "last": all.first(),
            "next": if cfg.enabled { next } else { None },
        })
    }

    /// Stav llama-serveru: `/health` a vybrané metriky z `/metrics` (spouští se s `--metrics`).
    async fn llm(&self) -> Value {
        let base = self.llm_url.trim_end_matches('/');
        let up = matches!(self.http.get(format!("{base}/health")).send().await, Ok(r) if r.status().is_success());
        let metrics = if up {
            match self.http.get(format!("{base}/metrics")).send().await {
                Ok(r) if r.status().is_success() => parse_prometheus(&r.text().await.unwrap_or_default()),
                _ => BTreeMap::new(),
            }
        } else {
            BTreeMap::new()
        };
        json!({"url": base, "up": up, "gen_tok_s": rate(&metrics, "tokens_predicted_total", "tokens_predicted_seconds_total"),
               "prefill_tok_s": rate(&metrics, "prompt_tokens_total", "prompt_seconds_total"), "metrics": metrics})
    }
}

/// Průměrná rychlost od startu llama-serveru z čítačů (`*_tokens_seconds` v `/metrics` platí
/// jen pro interval od minulého dotazu, takže každý další dotaz by ho vynuloval).
fn rate(m: &BTreeMap<String, f64>, tokens: &str, seconds: &str) -> Option<f64> {
    let (t, s) = (m.get(tokens)?, m.get(seconds)?);
    (*s > 0.0).then(|| (t / s * 10.0).round() / 10.0)
}


/// Prometheus text → { jméno bez `llamacpp:`: hodnota } (štítky se ignorují, poslední vyhrává).
pub fn parse_prometheus(text: &str) -> BTreeMap<String, f64> {
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let (name, value) = l.trim().rsplit_once(' ')?;
            let name = name.split('{').next()?.trim();
            let v: f64 = value.parse().ok().filter(|v: &f64| v.is_finite())?;
            Some((name.strip_prefix("llamacpp:").unwrap_or(name).to_string(), v))
        })
        .collect()
}

fn pctl(values: &mut [f64], p: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    let i = ((values.len() - 1) as f64 * p).round() as usize;
    Some(values[i])
}

/// p50/p95/průměr řady (prázdná řada = null).
fn summary(mut v: Vec<f64>) -> Value {
    if v.is_empty() {
        return Value::Null;
    }
    let avg = v.iter().sum::<f64>() / v.len() as f64;
    let round = |x: f64| (x * 10.0).round() / 10.0;
    json!({
        "n": v.len(),
        "avg": round(avg),
        "p50": pctl(&mut v, 0.5).map(round),
        "p95": pctl(&mut v, 0.95).map(round),
    })
}

#[derive(Default)]
struct ToolStat {
    calls: u64,
    failed: u64,
    denied: u64,
    ms: Vec<f64>,
}

/// Statistika agenta z eventů (pořadí nehraje roli).
pub fn agent_stats(events: &[(String, DateTime<Utc>, Value)]) -> Value {
    let num = |v: &Value, k: &str| v.get(k).and_then(Value::as_f64);
    let mut calls = 0u64;
    let (mut prompt, mut cached, mut completion) = (0f64, 0f64, 0f64);
    let (mut gen_ts, mut prefill, mut first, mut call_ms, mut run_s) = (vec![], vec![], vec![], vec![], vec![]);
    let (mut runs, mut model_errors, mut model_retries) = (0u64, 0u64, 0u64);
    let mut api: BTreeMap<String, u64> = BTreeMap::new();
    let mut requested: HashMap<String, String> = HashMap::new();
    let mut tools: BTreeMap<String, ToolStat> = BTreeMap::new();
    for (kind, _, p) in events {
        if kind == "tool.call.requested"
            && let (Some(id), Some(tool)) = (p["id"].as_str(), p["tool"].as_str())
        {
            requested.insert(id.to_string(), tool.to_string());
        }
    }
    for (kind, _, p) in events {
        match kind.as_str() {
            "model.usage" => {
                calls += 1;
                prompt += num(p, "prompt_tokens").unwrap_or(0.0);
                cached += num(p, "cached_tokens").unwrap_or(0.0);
                completion += num(p, "completion_tokens").unwrap_or(0.0);
                // 0 = llama-server rychlost neposlal (např. jen cache)
                gen_ts.extend(num(p, "gen_tok_s").filter(|v| *v > 0.0));
                prefill.extend(num(p, "prefill_tok_s").filter(|v| *v > 0.0));
                first.extend(num(p, "first_token_ms"));
                call_ms.extend(num(p, "elapsed_ms"));
            }
            "model.error" => model_errors += 1,
            "model.retry" => model_retries += 1,
            "agent.finished" => {
                runs += 1;
                run_s.extend(num(p, "elapsed_s"));
            }
            "tool.call.finished" | "tool.call.failed" => {
                let t = tools.entry(p["tool"].as_str().unwrap_or("?").to_string()).or_default();
                t.calls += 1;
                if kind == "tool.call.failed" || p["ok"] == false {
                    t.failed += 1;
                }
                t.ms.extend(num(p, "duration_ms"));
            }
            "tool.call.denied" => {
                let name = p["id"].as_str().and_then(|id| requested.get(id)).map_or("?", String::as_str);
                tools.entry(name.to_string()).or_default().denied += 1;
            }
            k if k.starts_with("api.") => *api.entry(k["api.".len()..].to_string()).or_default() += 1,
            _ => {}
        }
    }
    let tool_list: Vec<Value> = tools
        .into_iter()
        .map(|(name, mut t)| {
            json!({"tool": name, "calls": t.calls, "failed": t.failed, "denied": t.denied,
                   "p95_ms": pctl(&mut t.ms, 0.95)})
        })
        .collect();
    let sum = |f: &dyn Fn(&Value) -> u64| tool_list.iter().map(f).sum::<u64>();
    json!({
        "model_calls": calls,
        "model_errors": model_errors,
        "model_retries": model_retries,
        "prompt_tokens": prompt as u64,
        "cached_tokens": cached as u64,
        "completion_tokens": completion as u64,
        "gen_tok_s": summary(gen_ts),
        "prefill_tok_s": summary(prefill),
        "first_token_ms": summary(first),
        "call_ms": summary(call_ms),
        "runs": runs,
        "run_s": summary(run_s),
        "tool_calls": sum(&|t| t["calls"].as_u64().unwrap_or(0)),
        "tool_failed": sum(&|t| t["failed"].as_u64().unwrap_or(0)),
        "tool_denied": sum(&|t| t["denied"].as_u64().unwrap_or(0)),
        "tools": tool_list,
        "api": api,
    })
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Snímek jako Prometheus text (gauge; okna 1h/24h jako štítek `window`).
pub fn prometheus_text(s: &Value, extra: &[(&str, f64)]) -> String {
    let mut out = String::new();
    let mut put = |name: &str, help: &str, rows: Vec<(String, f64)>| {
        if rows.is_empty() {
            return;
        }
        out.push_str(&format!("# HELP golem_{name} {help}\n# TYPE golem_{name} gauge\n"));
        for (labels, v) in rows {
            out.push_str(&format!("golem_{name}{labels} {v}\n"));
        }
    };
    let f = |v: &Value| v.as_f64();
    for (name, help, v) in [
        ("ram_used_mib", "Použitá RAM (MiB)", &s["system"]["ram_used_mib"]),
        ("ram_total_mib", "Celková RAM (MiB)", &s["system"]["ram_total_mib"]),
        ("cpu_percent", "Vytížení CPU (%)", &s["system"]["cpu_pct"]),
    ] {
        put(name, help, f(v).map(|v| vec![(String::new(), v)]).unwrap_or_default());
    }
    let gpus = s["gpus"].as_array().cloned().unwrap_or_default();
    for (name, help, key) in [
        ("gpu_vram_used_mib", "Použitá VRAM (MiB)", "vram_used_mib"),
        ("gpu_vram_total_mib", "Celková VRAM (MiB)", "vram_total_mib"),
        ("gpu_util_percent", "Vytížení GPU (%)", "util_pct"),
        ("gpu_temp_celsius", "Teplota GPU (°C)", "temp_c"),
        ("gpu_power_watts", "Příkon GPU (W)", "power_w"),
    ] {
        let rows = gpus
            .iter()
            .filter_map(|g| {
                let labels = format!("{{gpu=\"{}\",name=\"{}\"}}", g["index"], esc(g["name"].as_str().unwrap_or("")));
                f(&g[key]).map(|v| (labels, v))
            })
            .collect();
        put(name, help, rows);
    }
    put("llm_up", "llama-server odpovídá", vec![(String::new(), if s["llm"]["up"] == true { 1.0 } else { 0.0 })]);
    put("llm_gen_tok_s_avg", "Průměrná rychlost generování od startu modelu (tok/s)", f(&s["llm"]["gen_tok_s"]).map(|v| vec![(String::new(), v)]).unwrap_or_default());
    put("llm_prefill_tok_s_avg", "Průměrná rychlost prefillu od startu modelu (tok/s)", f(&s["llm"]["prefill_tok_s"]).map(|v| vec![(String::new(), v)]).unwrap_or_default());
    if let Some(m) = s["llm"]["metrics"].as_object() {
        for (k, v) in m {
            let name: String = k.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
            put(&format!("llm_{name}"), "metrika llama-serveru", f(v).map(|v| vec![(String::new(), v)]).unwrap_or_default());
        }
    }
    for (name, help, path) in [
        ("agent_model_calls", "Volání modelu agentem", "/model_calls"),
        ("agent_model_errors", "Chyby volání modelu", "/model_errors"),
        ("agent_model_retries", "Opakovaná volání modelu po chybě spojení", "/model_retries"),
        ("agent_prompt_tokens", "Tokeny promptu", "/prompt_tokens"),
        ("agent_cached_tokens", "Tokeny promptu z cache", "/cached_tokens"),
        ("agent_completion_tokens", "Vygenerované tokeny", "/completion_tokens"),
        ("agent_gen_tok_s_p50", "Rychlost generování p50 (tok/s)", "/gen_tok_s/p50"),
        ("agent_prefill_tok_s_p50", "Rychlost prefillu p50 (tok/s)", "/prefill_tok_s/p50"),
        ("agent_first_token_ms_p95", "Latence prvního tokenu p95 (ms)", "/first_token_ms/p95"),
        ("agent_runs", "Dokončené běhy agenta", "/runs"),
        ("agent_tool_calls", "Volání nástrojů", "/tool_calls"),
        ("agent_tool_failed", "Selhaná volání nástrojů", "/tool_failed"),
        ("agent_tool_denied", "Zamítnutá volání nástrojů", "/tool_denied"),
    ] {
        let rows = ["1h", "24h"]
            .iter()
            .filter_map(|w| f(s["agent"][*w].pointer(path)?).map(|v| (format!("{{window=\"{w}\"}}"), v)))
            .collect();
        put(name, help, rows);
    }
    for (name, v) in extra {
        put(name, name, vec![(String::new(), *v)]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(kind: &str, p: Value) -> (String, DateTime<Utc>, Value) {
        (kind.to_string(), Utc::now(), p)
    }

    #[test]
    fn agent_stats_from_events() {
        let events = vec![
            ev("model.usage", json!({"prompt_tokens": 1000, "cached_tokens": 900, "completion_tokens": 50,
                                    "gen_tok_s": 25.0, "prefill_tok_s": 110.0, "first_token_ms": 800, "elapsed_ms": 3000})),
            ev("model.usage", json!({"prompt_tokens": 500, "cached_tokens": 0, "completion_tokens": 10,
                                    "gen_tok_s": 0.0, "prefill_tok_s": 90.0})),
            ev("model.error", json!({"error": "x"})),
            ev("model.retry", json!({"attempt": 1})),
            ev("agent.finished", json!({"elapsed_s": 12.5})),
            ev("tool.call.requested", json!({"id": "a", "tool": "shell"})),
            ev("tool.call.denied", json!({"id": "a", "by": "user"})),
            ev("tool.call.finished", json!({"id": "b", "tool": "read", "ok": true, "duration_ms": 5})),
            ev("tool.call.finished", json!({"id": "c", "tool": "read", "ok": false, "duration_ms": 7})),
            ev("tool.call.failed", json!({"id": "d", "tool": "edit", "duration_ms": 2})),
            ev("api.connect", json!({})),
            ev("api.connect", json!({})),
        ];
        let s = agent_stats(&events);
        assert_eq!(s["model_calls"], 2);
        assert_eq!(s["model_errors"], 1);
        assert_eq!(s["model_retries"], 1);
        assert_eq!(s["prompt_tokens"], 1500);
        assert_eq!(s["cached_tokens"], 900);
        assert_eq!(s["completion_tokens"], 60);
        assert_eq!(s["gen_tok_s"]["n"], 1, "nulová rychlost se nepočítá");
        assert_eq!(s["prefill_tok_s"]["avg"], 100.0);
        assert_eq!(s["first_token_ms"]["p50"], 800.0);
        assert_eq!(s["runs"], 1);
        assert_eq!(s["tool_calls"], 3);
        assert_eq!(s["tool_failed"], 2);
        assert_eq!(s["tool_denied"], 1);
        let tools = s["tools"].as_array().unwrap();
        let shell = tools.iter().find(|t| t["tool"] == "shell").unwrap();
        assert_eq!((shell["calls"].as_u64(), shell["denied"].as_u64()), (Some(0), Some(1)));
        assert_eq!(s["api"]["connect"], 2);
        let empty = agent_stats(&[]);
        assert_eq!(empty["model_calls"], 0);
        assert!(empty["gen_tok_s"].is_null());
    }

    #[test]
    fn prometheus_roundtrip() {
        let m = parse_prometheus(
            "# HELP llamacpp:prompt_tokens_total x\n# TYPE llamacpp:prompt_tokens_total counter\n\
             llamacpp:prompt_tokens_total 4037\nllamacpp:kv_cache_usage_ratio 0.25\nllamacpp:x{a=\"b\"} 1\nbad\n",
        );
        assert_eq!(m["prompt_tokens_total"], 4037.0);
        assert_eq!(m["kv_cache_usage_ratio"], 0.25);
        assert_eq!(m["x"], 1.0);
        let c = parse_prometheus("llamacpp:tokens_predicted_total 120\nllamacpp:tokens_predicted_seconds_total 5\nllamacpp:prompt_seconds_total 0\n");
        assert_eq!(rate(&c, "tokens_predicted_total", "tokens_predicted_seconds_total"), Some(24.0));
        assert_eq!(rate(&c, "prompt_tokens_total", "prompt_seconds_total"), None);
        let snap = json!({
            "system": {"ram_used_mib": 9000, "ram_total_mib": 16000, "cpu_pct": null},
            "gpus": [{"index": 0, "name": "RTX \"4060\"", "vram_used_mib": 6500, "vram_total_mib": 8188, "util_pct": 90.0, "temp_c": 70.0, "power_w": null}],
            "llm": {"up": true, "metrics": m},
            "agent": {"1h": agent_stats(&[]), "24h": {"model_calls": 7, "gen_tok_s": {"p50": 24.5}}},
        });
        let text = prometheus_text(&snap, &[("uptime_seconds", 12.0)]);
        assert!(text.contains("golem_ram_used_mib 9000\n"));
        assert!(!text.contains("golem_cpu_percent"), "null se nevypisuje");
        assert!(text.contains("golem_gpu_vram_used_mib{gpu=\"0\",name=\"RTX \\\"4060\\\"\"} 6500\n"));
        assert!(text.contains("golem_llm_up 1\n"));
        assert!(text.contains("golem_llm_kv_cache_usage_ratio 0.25\n"));
        assert!(text.contains("golem_agent_model_calls{window=\"1h\"} 0\n"));
        assert!(text.contains("golem_agent_model_calls{window=\"24h\"} 7\n"));
        assert!(text.contains("golem_agent_gen_tok_s_p50{window=\"24h\"} 24.5\n"));
        assert!(text.contains("golem_uptime_seconds 12\n"));
        assert!(!text.contains("golem_gpu_power_watts"));
    }
}
