//! Příkaz llama-serveru z `[llm.main]` (docs/03 kap. 3) – stejná pravidla jako
//! `scripts/start_llm.py`: volby, které daný build nezná (podle `--help`), se přeskočí.

use std::path::{Path, PathBuf};

use toml::Value;

/// Přepsání hodnot z konfigurace (přepínače démona).
#[derive(Debug, Clone, Default)]
pub struct Overrides {
    pub ctx_size: Option<u32>,
    pub parallel: Option<u32>,
    pub port: Option<u16>,
    pub no_mmproj: bool,
    /// Změřený počítač pro `moe_cache_mib = -1`; `None` = automatika cache nezapne.
    pub hardware: Option<Hardware>,
}

/// Co je na počítači k dispozici těsně před startem modelů (jedna grafická karta).
#[derive(Debug, Clone, Copy)]
pub struct Hardware {
    pub vram_free_mib: u64,
    pub ram_total_mib: u64,
}

/// Volná paměť karty, která zůstane jako rezerva.
const VRAM_RESERVE_MIB: f64 = 250.0;
/// Embedding model paměti na kartě (`[llm.embed]`, naměřeno 1 056 MiB).
const EMBED_MIB: f64 = 1060.0;
/// Menší cache nestojí za vypnutí `--fit`.
const MIN_CACHE_MIB: f64 = 500.0;
/// RAM navíc k souboru modelu, aby se experti nečetli z disku.
const RAM_EXTRA_MIB: f64 = 6000.0;

/// Velikost cache expertů podle počítače; `None` = zůstat u `--fit`. Stejný výpočet má `scripts/start_llm.py`.
fn auto_moe_cache(hw: Hardware, need_mib: f64, embed: bool, model_mib: f64) -> Option<i64> {
    let room = hw.vram_free_mib as f64 - if embed { EMBED_MIB } else { 0.0 };
    // celý model se vejde na kartu: nejrychlejší je bez cache
    if room >= need_mib + model_mib || (hw.ram_total_mib as f64) < model_mib + RAM_EXTRA_MIB {
        return None;
    }
    let cache = room - need_mib - VRAM_RESERVE_MIB;
    (cache >= MIN_CACHE_MIB).then(|| (cache / 100.0).floor() as i64 * 100)
}

/// Sestavený příkaz.
#[derive(Debug, Clone)]
pub struct LlamaCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Volby, které build nezná (přeskočené).
    pub skipped: Vec<String>,
    pub warnings: Vec<String>,
    /// Co Golem zvolil sám (do logu).
    pub notes: Vec<String>,
    pub host: String,
    pub port: u16,
}

impl LlamaCommand {
    pub fn health_url(&self) -> String {
        format!("http://{}:{}/health", self.host, self.port)
    }

    /// Celý příkaz jako text (pro log a výpis).
    pub fn display(&self) -> String {
        std::iter::once(self.program.display().to_string())
            .chain(self.args.iter().cloned())
            .map(|a| {
                if a.contains(' ') {
                    format!("\"{a}\"")
                } else {
                    a
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Cesta z configu (relativní ke kořeni GOLEMu) → absolutní.
pub fn resolve(root: &Path, p: &str) -> PathBuf {
    let path = PathBuf::from(p);
    if path.is_absolute() {
        path
    } else {
        root.join(path)
    }
}

/// Zná build volbu? Hledá celé slovo (např. `--fit` nesmí chytit `--fit-target`).
pub fn supports(help: &str, flag: &str) -> bool {
    help.lines()
        .any(|l| l.replace(',', " ").split_whitespace().any(|t| t == flag))
}

fn get<'a>(m: &'a Value, k: &str) -> Option<&'a Value> {
    m.get(k)
}

fn num(v: &Value) -> String {
    match v {
        Value::Integer(i) => i.to_string(),
        Value::Float(f) => {
            if f.fract() == 0.0 {
                format!("{f:.1}")
            } else {
                f.to_string()
            }
        }
        Value::String(s) => s.clone(),
        Value::Boolean(b) => b.to_string(),
        other => other.to_string(),
    }
}

/// Sestaví příkaz. `help` = výstup `llama-server --help` (`None` = nekontrolovat volby).
pub fn build(
    cfg: &Value,
    root: &Path,
    ov: &Overrides,
    help: Option<&str>,
) -> Result<LlamaCommand, String> {
    let m = cfg
        .get("llm")
        .and_then(|l| l.get("main"))
        .ok_or("chybí [llm.main]")?;
    let dir = cfg
        .get("paths")
        .and_then(|p| p.get("llamacpp_dir"))
        .and_then(Value::as_str)
        .ok_or("chybí [paths] llamacpp_dir")?;
    let exe = if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    };
    let program = resolve(root, dir).join(exe);
    let model = resolve(
        root,
        get(m, "model")
            .and_then(Value::as_str)
            .ok_or("chybí model")?,
    );
    let host = get(m, "host")
        .and_then(Value::as_str)
        .unwrap_or("127.0.0.1")
        .to_string();
    let port = ov.port.unwrap_or(
        get(m, "port")
            .and_then(Value::as_integer)
            .ok_or("chybí port")? as u16,
    );

    let mut args: Vec<String> = vec![
        "--model".into(),
        model.display().to_string(),
        "--host".into(),
        host.clone(),
        "--port".into(),
        port.to_string(),
    ];
    let mut skipped = vec![];
    let mut warnings = vec![];
    let mut notes = vec![];
    let mut opt = |flag: &str, values: &[String]| {
        if help.is_none_or(|h| h.trim().is_empty() || supports(h, flag)) {
            args.push(flag.to_string());
            args.extend(values.iter().cloned());
        } else {
            skipped.push(flag.to_string());
        }
    };
    let val = |k: &str, default: &str| get(m, k).map(num).unwrap_or_else(|| default.to_string());
    let flag = |k: &str, default: bool| get(m, k).and_then(Value::as_bool).unwrap_or(default);

    let ctx = ov
        .ctx_size
        .map(|c| c.to_string())
        .unwrap_or_else(|| val("ctx_size", "131072"));
    opt("--alias", &[val("alias", "golem-main")]);
    opt("--ctx-size", std::slice::from_ref(&ctx));
    opt(
        "--parallel",
        &[ov.parallel
            .map(|p| p.to_string())
            .unwrap_or_else(|| val("parallel", "1"))],
    );
    if flag("kv_unified", false) {
        opt("--kv-unified", &[]);
    }
    let threads = val("threads", "8");
    opt("--threads", std::slice::from_ref(&threads));
    opt(
        "--threads-batch",
        &[get(m, "threads_batch").map(num).unwrap_or(threads)],
    );
    opt("--batch-size", &[val("batch_size", "2048")]);
    opt("--ubatch-size", &[val("ubatch_size", "1024")]);
    opt("--flash-attn", &[val("flash_attn", "on")]);
    opt("--cache-type-k", &[val("cache_type_k", "q8_0")]);
    opt("--cache-type-v", &[val("cache_type_v", "q8_0")]);
    // cache expertů (F8-enginy.md): jen u modelů s ověřenou volbou `moe_cache`, a jen když ji llama-server zná
    let known = help.is_none_or(|h| h.trim().is_empty() || supports(h, "--moe-cache-mib"));
    let float = |v: Option<&Value>| v.and_then(|v| v.as_float().or(v.as_integer().map(|i| i as f64)));
    let moe_mib = get(m, "moe_cache").and_then(|need| {
        let wanted = get(m, "moe_cache_mib").and_then(Value::as_integer).unwrap_or(-1);
        if wanted >= 0 {
            return (wanted > 0).then_some(wanted);
        }
        let ctx_k = ctx.parse::<f64>().ok()? / 1024.0;
        let need_mib = float(need.get("base_mib"))? + float(need.get("per_1k_ctx_mib"))? * ctx_k;
        let embed = cfg.get("llm").and_then(|l| l.get("embed"));
        // embedding na procesoru (`--device none`) kartu nebere
        let on_cpu = |e: &Value| e.get("args").is_some_and(|a| a.to_string().contains("\"none\""));
        let embed = embed.is_some_and(|e| e.get("enabled").and_then(Value::as_bool) == Some(true) && !on_cpu(e));
        let model_mib = std::fs::metadata(&model).ok()?.len() as f64 / 1_048_576.0;
        let hw = ov.hardware?;
        let n = auto_moe_cache(hw, need_mib, embed, model_mib);
        notes.push(format!(
            "cache expertů: {} (volná paměť karty {} MiB, RAM {} MiB)",
            n.map_or("vypnutá, na tomhle počítači by nepomohla".into(), |n| format!("{n} MiB")),
            hw.vram_free_mib,
            hw.ram_total_mib
        ));
        n
    });
    if moe_mib.is_some() && !known {
        opt("--moe-cache-mib", &[]); // jen zápis mezi přeskočené volby
    }
    let moe_mib = moe_mib.filter(|_| known);
    let fit = if moe_mib.is_some() { "off".into() } else { val("fit", "on") };
    opt("--fit", &[fit]);
    opt("--fit-target", &[val("fit_target_mib", "1024")]);
    opt("--fit-ctx", &[ctx]);
    if let Some(n) = moe_mib {
        opt("--n-gpu-layers", &["99".into()]);
        opt("--cpu-moe", &[]);
        opt("--moe-cache-mib", &[n.to_string()]);
    }
    opt("--load-mode", &[val("load_mode", "mmap")]);
    opt("--lazy-mode", &[val("lazy_mode", "auto")]);
    if flag("jinja", true) {
        opt("--jinja", &[]);
    }
    opt("--reasoning", &[val("reasoning", "auto")]);
    if let Some(b) = get(m, "reasoning_budget") {
        opt("--reasoning-budget", &[num(b)]);
    }
    opt("--cache-reuse", &[val("cache_reuse", "256")]);
    if let Some(dir) = get(m, "slot_save_path").and_then(Value::as_str) {
        let slot_dir = resolve(root, dir);
        let _ = std::fs::create_dir_all(&slot_dir);
        opt("--slot-save-path", &[slot_dir.display().to_string()]);
    }
    opt("--n-predict", &[val("n_predict", "24576")]);
    opt("--dry-multiplier", &[val("dry_multiplier", "0.0")]);
    if flag("metrics", true) {
        opt("--metrics", &[]);
    }
    if !flag("webui", false) {
        opt("--no-webui", &[]);
    }
    // [gpu] keep_warm_idle_s: po nečinnosti uvolnit VRAM, další požadavek model zase probudí
    let keep_warm = cfg
        .get("gpu")
        .and_then(|g| g.get("keep_warm_idle_s"))
        .and_then(Value::as_integer);
    if let Some(s) = [
        get(m, "sleep_idle_seconds").and_then(Value::as_integer),
        keep_warm,
    ]
    .into_iter()
    .flatten()
    .find(|s| *s > 0)
    {
        opt("--sleep-idle-seconds", &[s.to_string()]);
    }
    if let Some(mp) = get(m, "mmproj").and_then(Value::as_str).filter(|p| !p.is_empty())
        && !ov.no_mmproj
    {
        let mp = resolve(root, mp);
        if mp.exists() {
            opt("--mmproj", &[mp.display().to_string()]);
        } else {
            warnings.push(format!(
                "mmproj nenalezen ({}) – model poběží bez vidění",
                mp.display()
            ));
        }
    }
    let loras: Vec<PathBuf> = get(m, "lora")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.get("path").and_then(Value::as_str))
                .map(|p| resolve(root, p))
                .collect()
        })
        .unwrap_or_default();
    if !loras.is_empty() {
        if let Some(missing) = loras.iter().find(|p| !p.exists()) {
            return Err(format!("LoRA nenalezena: {}", missing.display()));
        }
        let joined = loras
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(",");
        opt("--lora", &[joined]);
        opt("--lora-init-without-apply", &[]);
    }
    if let Some(extra) = get(m, "extra_args").and_then(Value::as_array) {
        args.extend(extra.iter().map(num));
    }
    Ok(LlamaCommand {
        program,
        args,
        skipped,
        warnings,
        notes,
        host,
        port,
    })
}

/// Pomocný server z `[llm.<section>]` (`embed`, `rerank`): `None` = vypnutý. Argumenty jdou
/// z `args` beze změny (malé modely, bez autodetekce voleb); model musí existovat.
pub fn build_aux(cfg: &Value, root: &Path, section: &str) -> Result<Option<LlamaCommand>, String> {
    let Some(m) = cfg.get("llm").and_then(|l| l.get(section)) else {
        return Ok(None);
    };
    if !get(m, "enabled").and_then(Value::as_bool).unwrap_or(false) {
        return Ok(None);
    }
    let dir = cfg
        .get("paths")
        .and_then(|p| p.get("llamacpp_dir"))
        .and_then(Value::as_str)
        .ok_or("chybí [paths] llamacpp_dir")?;
    let exe = if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    };
    let model = resolve(
        root,
        get(m, "model")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("[llm.{section}] chybí model"))?,
    );
    if !model.exists() {
        return Err(format!(
            "[llm.{section}] model nenalezen: {}",
            model.display()
        ));
    }
    let host = get(m, "host")
        .and_then(Value::as_str)
        .unwrap_or("127.0.0.1")
        .to_string();
    let port = get(m, "port")
        .and_then(Value::as_integer)
        .ok_or_else(|| format!("[llm.{section}] chybí port"))? as u16;
    let mut args = vec![
        "--model".to_string(),
        model.display().to_string(),
        "--host".into(),
        host.clone(),
        "--port".into(),
        port.to_string(),
        "--no-webui".into(),
    ];
    if let Some(extra) = get(m, "args").and_then(Value::as_array) {
        args.extend(extra.iter().map(num));
    }
    Ok(Some(LlamaCommand {
        program: resolve(root, dir).join(exe),
        args,
        skipped: vec![],
        warnings: vec![],
        notes: vec![],
        host,
        port,
    }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn aux_server_from_config() {
        let dir = std::env::temp_dir().join(format!("golem-aux-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("model")).unwrap();
        std::fs::write(dir.join("model/e.gguf"), b"x").unwrap();
        let cfg: Value = toml::from_str(
            r#"
            [paths]
            llamacpp_dir = "bin"
            [llm.embed]
            enabled = true
            model = "model/e.gguf"
            port = 7702
            args = ["--embedding", "--pooling", "last", "--threads", 4]
            [llm.rerank]
            enabled = false
            model = "model/r.gguf"
            port = 7703
            "#,
        )
        .unwrap();
        let c = build_aux(&cfg, &dir, "embed").unwrap().unwrap();
        assert_eq!(c.health_url(), "http://127.0.0.1:7702/health");
        assert!(c.args.ends_with(&[
            "--pooling".into(),
            "last".into(),
            "--threads".into(),
            "4".into()
        ]));
        assert!(build_aux(&cfg, &dir, "rerank").unwrap().is_none());
        assert!(build_aux(&cfg, &dir, "chybi").unwrap().is_none());
        let mut bad = cfg.clone();
        bad["llm"]["embed"]["model"] = Value::String("model/neni.gguf".into());
        assert!(
            build_aux(&bad, &dir, "embed")
                .unwrap_err()
                .contains("nenalezen")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    const CFG: &str = r#"
[paths]
llamacpp_dir = "../llama"
[llm.main]
model = "model/m.gguf"
mmproj = "model/neni.gguf"
host = "127.0.0.1"
port = 7701
ctx_size = 131072
parallel = 2
kv_unified = true
threads = 8
fit_target_mib = 1024
reasoning_budget = 2048
dry_multiplier = 0.0
webui = false
sleep_idle_seconds = -1
extra_args = ["--spec-type", "ngram-mod"]
"#;

    #[test]
    fn builds_command_with_overrides_and_skips_unknown_flags() {
        let cfg: Value = toml::from_str(CFG).unwrap();
        let root = Path::new("C:/golem");
        let help = "--alias A\n--ctx-size N\n--parallel, -np N\n--kv-unified\n--fit-target MIB\n--no-webui";
        let c = build(
            &cfg,
            root,
            &Overrides {
                ctx_size: Some(32768),
                no_mmproj: true,
                ..Default::default()
            },
            Some(help),
        )
        .unwrap();
        assert!(c.program.ends_with(if cfg!(windows) {
            "llama-server.exe"
        } else {
            "llama-server"
        }));
        let a = c.args.join(" ");
        assert!(a.starts_with("--model C:/golem"), "{a}");
        assert!(
            a.contains("--port 7701 --alias golem-main --ctx-size 32768 --parallel 2 --kv-unified"),
            "{a}"
        );
        assert!(a.contains("--fit-target 1024") && a.contains("--no-webui"));
        assert!(a.ends_with("--spec-type ngram-mod"), "{a}");
        // build nezná --fit (jen --fit-target) → přeskočeno, stejně jako --mmproj se nepoužije
        assert!(c.skipped.contains(&"--fit".to_string()) && !a.contains("--fit on"));
        assert!(!a.contains("--mmproj") && c.warnings.is_empty());
        assert_eq!(c.health_url(), "http://127.0.0.1:7701/health");

        // bez kontroly voleb: vše, dry-multiplier jako 0.0 (jako Python)
        let c = build(&cfg, root, &Overrides::default(), None).unwrap();
        let a = c.args.join(" ");
        assert!(a.contains("--ctx-size 131072") && a.contains("--fit-ctx 131072"));
        assert!(a.contains("--dry-multiplier 0.0") && a.contains("--reasoning-budget 2048"));
        assert!(!a.contains("--sleep-idle-seconds"));
        assert_eq!(c.warnings.len(), 1, "chybějící mmproj → varování");
    }

    #[test]
    fn expert_cache_only_for_marked_models() {
        let mut cfg: Value = toml::from_str(CFG).unwrap();
        let args = |cfg: &Value, help| {
            let c = build(cfg, Path::new("C:/golem"), &Overrides::default(), help).unwrap();
            (c.args.join(" "), c.skipped)
        };
        cfg["llm"]["main"].as_table_mut().unwrap().insert("moe_cache_mib".into(), 1000.into());
        // model bez ověření (např. hustý Bonsai) jede dál přes fit
        let (a, _) = args(&cfg, None);
        assert!(a.contains("--fit on") && !a.contains("--moe-cache-mib"), "{a}");
        cfg["llm"]["main"].as_table_mut().unwrap().insert(
            "moe_cache".into(),
            toml::from_str("base_mib = 4650\nper_1k_ctx_mib = 9.2").unwrap(),
        );
        let (a, _) = args(&cfg, None);
        assert!(a.contains("--fit off") && a.contains("--n-gpu-layers 99 --cpu-moe --moe-cache-mib 1000"), "{a}");
        // starší llama-server cache nezná → zůstane fit
        let (a, skipped) = args(&cfg, Some("--fit [on|off]\n--cpu-moe\n--n-gpu-layers N"));
        assert!(a.contains("--fit on") && !a.contains("--cpu-moe"), "{a}");
        assert!(skipped.contains(&"--moe-cache-mib".to_string()));
        for off in [0, -1] {
            // -1 bez změřeného počítače cache nezapne
            cfg["llm"]["main"]["moe_cache_mib"] = off.into();
            assert!(args(&cfg, None).0.contains("--fit on"));
        }
    }

    #[test]
    fn auto_expert_cache_follows_the_computer() {
        let auto = |vram, ram, ctx_k: f64, embed| {
            let hw = Hardware { vram_free_mib: vram, ram_total_mib: ram };
            auto_moe_cache(hw, 4650.0 + 9.2 * ctx_k, embed, 15_413.0)
        };
        // RTX 4060 8 GB a 32 GB RAM: stejné hodnoty, jaké vyšly měřením (F8-enginy.md)
        assert_eq!(auto(8188, 32_454, 128.0, true), Some(1000));
        assert_eq!(auto(8188, 32_454, 64.0, true), Some(1600));
        assert_eq!(auto(6144, 32_454, 128.0, true), None, "6GB karta");
        assert_eq!(auto(7200, 32_454, 128.0, true), None, "na kartě běží něco jiného");
        assert_eq!(auto(8188, 16_100, 128.0, true), None, "experti by se četli z disku");
        assert_eq!(auto(24_564, 65_000, 128.0, true), None, "celý model se vejde na kartu");
        assert!(auto(12_282, 32_454, 128.0, true) > Some(4000));
    }
}
