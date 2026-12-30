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
    pub ram_free_mib: u64,
}

/// Volná paměť karty, která zůstane jako rezerva, i pro uspaný reranker (93 MiB). S menší začne ovladač
/// odkládat do RAM a čtení promptu zpomalí na polovinu.
const VRAM_RESERVE_MIB: f64 = 400.0;
/// Embedding model paměti na kartě (`[llm.embed]`, naměřeno 1 056 MiB).
const EMBED_MIB: f64 = 1060.0;
/// Přesnější přepis češtiny (`[voice] czech`), stejná hodnota jako `golem_media::voice::CZECH_MIB`.
const CZECH_MIB: f64 = 950.0;
/// Menší cache nestojí za vypnutí `--fit`.
const MIN_CACHE_MIB: f64 = 500.0;
/// S menší je rychlejší vynechat předvídání a dát jeho místo cache: 1 100 MiB o 8 % pomalejší, 1 700 o 15 % rychlejší.
const MIN_FAST_MIB: f64 = 1400.0;
/// Volná paměť karty, od které se embedding vejde vedle hlavního modelu i jeho cache.
const EMBED_ON_CARD_MIB: u64 = 11_000;
/// RAM navíc k souboru modelu, aby se experti nečetli z disku.
const RAM_EXTRA_MIB: f64 = 6000.0;
/// Volná RAM navíc k souboru modelu, aby šel celý načíst a zbylo i na ostatní programy.
const RAM_LOAD_EXTRA_MIB: f64 = 4000.0;
/// Tuhle volbu zná llama.cpp od verze, která hledá experty rovnou na kartě (b13710). Se starší platí původní nastavení.
const NEW_LLAMA: &str = "--moe-cache-fit";

/// Velikost cache expertů podle počítače; `None` = zůstat u `--fit`. Stejný výpočet má `scripts/start_llm.py`.
/// `others_mib` = co na kartě poběží vedle.
fn auto_moe_cache(hw: Hardware, need_mib: f64, others_mib: f64, model_mib: f64, min_mib: f64) -> Option<i64> {
    let room = hw.vram_free_mib as f64 - others_mib;
    // celý model se vejde na kartu: nejrychlejší je bez cache
    if (model_mib > 0.0 && room >= need_mib + model_mib) || (hw.ram_total_mib as f64) < model_mib + RAM_EXTRA_MIB {
        return None;
    }
    let cache = room - need_mib - VRAM_RESERVE_MIB;
    (cache >= min_mib).then(|| (cache / 100.0).floor() as i64 * 100)
}

/// Bude hlas přepisovat češtinu na kartě? Místo se nechává jen se staženým modelem.
pub fn czech_on_card(cfg: &Value, root: &Path) -> bool {
    let Some(v) = cfg.get("voice") else { return false };
    let on = |k: &str| get(v, k).and_then(Value::as_bool) == Some(true);
    let czech = cfg.get("app").and_then(|a| a.get("language")).and_then(Value::as_str).is_none_or(|l| l == "cs");
    let there = get(v, "czech_model").and_then(Value::as_str).is_some_and(|m| !m.is_empty() && resolve(root, m).is_file());
    on("enabled") && on("czech") && czech && there
}

/// Poběží embedding (`[llm.embed]`) na grafické kartě? `device` = `auto` | `gpu` | `cpu`; vlastní volby v `args`
/// mají přednost. Na 8GB kartě je rychlejší dát jeho místo hlavnímu modelu.
pub fn embed_on_card(cfg: &Value, hw: Option<Hardware>) -> bool {
    let Some(e) = cfg.get("llm").and_then(|l| l.get("embed")) else { return false };
    if get(e, "enabled").and_then(Value::as_bool) != Some(true) {
        return false;
    }
    let args: Vec<&str> = get(e, "args").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    if args.iter().any(|a| matches!(*a, "--device" | "-dev" | "--n-gpu-layers" | "--gpu-layers" | "-ngl")) {
        return !args.contains(&"none");
    }
    match get(e, "device").and_then(Value::as_str) {
        Some("gpu") => true,
        Some("cpu") => false,
        _ => hw.is_none_or(|h| h.vram_free_mib >= EMBED_ON_CARD_MIB),
    }
}

/// Kde má embedding běžet a s kolika vlákny; na procesoru jen na výkonných jádrech, dotaz je pak o třetinu rychlejší.
fn embed_place(on_card: bool) -> Vec<String> {
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    if on_card {
        return v(&["--n-gpu-layers", "99", "--threads", "4"]);
    }
    let mut out = v(&["--device", "none"]);
    match golem_gpu::telemetry::fast_cpus() {
        Some(mask) => out.extend(["--threads".into(), mask.count_ones().min(8).to_string(), "--cpu-mask".into(), format!("{mask:X}")]),
        None => {
            let n = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
            out.extend(["--threads".into(), n.to_string()]);
        }
    }
    out
}

/// Sestavený příkaz.
#[derive(Debug, Clone)]
pub struct LlamaCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Proměnné prostředí navíc (`[llm.main] env`).
    pub env: Vec<(String, String)>,
    /// Volby, které build nezná (přeskočené).
    pub skipped: Vec<String>,
    pub warnings: Vec<String>,
    /// Co Golem zvolil sám (do logu).
    pub notes: Vec<String>,
    pub host: String,
    pub port: u16,
    /// Kolik karty zabere, když je to změřené.
    pub vram_mib: Option<u32>,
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
    opt("--flash-attn", &[val("flash_attn", "on")]);
    opt("--cache-type-k", &[val("cache_type_k", "q8_0")]);
    opt("--cache-type-v", &[val("cache_type_v", "q8_0")]);
    // cache expertů: jen u modelů se změřenou spotřebou karty (`moe_cache`, rychlejší sestava s MTP `moe_fast`,
    // F8-nova-llamacpp.md), a jen když ji llama-server zná
    let knows = |flag| help.is_none_or(|h| h.trim().is_empty() || supports(h, flag));
    let float = |v: Option<&Value>| v.and_then(|v| v.as_float().or(v.as_integer().map(|i| i as f64)));
    let new_llama = knows(NEW_LLAMA);
    let model_mib = std::fs::metadata(&model).map_or(0.0, |f| f.len() as f64 / 1_048_576.0);
    let ctx_k = ctx.parse::<f64>().unwrap_or(131_072.0) / 1024.0;
    let embed = if embed_on_card(cfg, ov.hardware) { EMBED_MIB } else { 0.0 };
    let need = |t: &Value| Some(float(t.get("base_mib"))? + float(t.get("per_1k_ctx_mib"))? * ctx_k);
    let plain = get(m, "moe_cache");
    let fast = get(m, "moe_fast").filter(|_| plain.is_some() && new_llama && flag("mtp", true));
    let wanted = get(m, "moe_cache_mib").and_then(Value::as_integer).unwrap_or(-1);
    let beside = |t: &Value, min: f64, others: f64| auto_moe_cache(ov.hardware?, need(t)?, others, model_mib, min);
    // když by kvůli hlasu nezbylo na žádnou cache (Q4 na 8 GB), má přednost hlavní model a hlas přepisuje na procesoru
    let wants_czech = czech_on_card(cfg, root);
    let least = if wanted > 0 { wanted as f64 } else { MIN_CACHE_MIB };
    let czech = wants_czech
        && plain.is_none_or(|t| beside(t, least, embed + CZECH_MIB).is_some() || beside(t, least, embed).is_none());
    let others = embed + if czech { CZECH_MIB } else { 0.0 };
    let room = |t: &Value, min: f64| beside(t, min, others);
    let (moe_mib, tuned) = if wanted >= 0 {
        // ruční velikost: rychlejší sestava, jen když se vedle ní vejde
        let fits = |t: &&Value| ov.hardware.is_none() || room(t, wanted as f64).is_some();
        (plain.and((wanted > 0).then_some(wanted)), fast.filter(fits))
    } else if let Some(n) = fast.and_then(|t| room(t, MIN_FAST_MIB)) {
        (Some(n), fast)
    } else {
        (plain.and_then(|t| room(t, MIN_CACHE_MIB)), None)
    };
    if let (Some(hw), Some(_), true) = (ov.hardware, plain, wanted < 0) {
        notes.push(format!(
            "cache expertů: {}{}{} (volná paměť karty {} MiB, RAM {} z {} MiB)",
            moe_mib.map_or("vypnutá, na tomhle počítači by nepomohla".into(), |n| format!("{n} MiB")),
            if tuned.is_some() { ", s předvídáním" } else { "" },
            match (wants_czech, czech) {
                (true, true) => ", s místem pro přesnější češtinu hlasu",
                (true, false) => ", přesnější čeština hlasu se vedle modelu nevejde (pomůže kratší kontext)",
                _ => "",
            },
            hw.vram_free_mib,
            hw.ram_free_mib,
            hw.ram_total_mib
        ));
    }
    let known = knows("--moe-cache-mib");
    if moe_mib.is_some() && !known {
        opt("--moe-cache-mib", &[]); // jen zápis mezi přeskočené volby
    }
    let moe_mib = moe_mib.filter(|_| known);
    let tuned = tuned.filter(|_| moe_mib.is_some());
    let vram_mib = moe_mib.and_then(|n| Some((need(tuned.or(plain)?)? + n as f64) as u32));
    opt("--ubatch-size", &[tuned.and_then(|t| t.get("ubatch_size")).map(num).unwrap_or_else(|| val("ubatch_size", "1024"))]);
    let fit = if moe_mib.is_some() { "off".into() } else { val("fit", "on") };
    opt("--fit", &[fit]);
    opt("--fit-target", &[val("fit_target_mib", "1024")]);
    opt("--fit-ctx", &[ctx]);
    if let Some(n) = moe_mib {
        opt("--n-gpu-layers", &["99".into()]);
        opt("--cpu-moe", &[]);
        opt("--moe-cache-mib", &[n.to_string()]);
    }
    // MTP: model navrhuje pár tokenů dopředu a hned je ověří, odpověď zůstává stejná
    if let Some(n) = tuned.and_then(|t| t.get("mtp")) {
        opt("--spec-type", &["draft-mtp".into()]);
        opt("--spec-draft-n-max", &[num(n)]);
        opt("--spec-draft-n-ubatch", &["64".into()]);
    }
    opt("--load-mode", &[match val("load_mode", "auto").as_str() {
        // experty hledá na kartě jen s modelem celým v RAM (F8-nova-llamacpp.md); ten se tam musí vejít
        "auto" => {
            let fits = ov.hardware.is_some_and(|hw| hw.ram_free_mib as f64 >= model_mib + RAM_LOAD_EXTRA_MIB);
            if fits && moe_mib.is_some() && new_llama { "none" } else { "mmap" }.into()
        }
        chosen => chosen.to_string(),
    }]);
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
    // jen nastavení enginu, ne třeba PATH
    let mut env = vec![];
    for (k, v) in get(m, "env").and_then(Value::as_table).into_iter().flatten() {
        if k.starts_with("GGML_") || k.starts_with("LLAMA_") {
            env.push((k.clone(), num(v)));
        } else {
            warnings.push(format!("proměnná {k} v [llm.main] env se nepoužije, jde jen GGML_* a LLAMA_*"));
        }
    }
    Ok(LlamaCommand {
        program,
        args,
        env,
        skipped,
        warnings,
        notes,
        host,
        port,
        vram_mib,
    })
}

/// Pomocný server z `[llm.<section>]` (`embed`, `rerank`): `None` = vypnutý. Argumenty jdou
/// z `args` beze změny (malé modely, bez autodetekce voleb); model musí existovat.
pub fn build_aux(cfg: &Value, root: &Path, section: &str, hw: Option<Hardware>) -> Result<Option<LlamaCommand>, String> {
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
    let extra: Vec<String> = get(m, "args").and_then(Value::as_array).into_iter().flatten().map(num).collect();
    if get(m, "device").is_some() && !extra.iter().any(|a| matches!(a.as_str(), "--device" | "-dev" | "--n-gpu-layers" | "--gpu-layers" | "-ngl")) {
        args.extend(embed_place(embed_on_card(cfg, hw)));
    }
    args.extend(extra);
    Ok(Some(LlamaCommand {
        program: resolve(root, dir).join(exe),
        args,
        env: vec![],
        skipped: vec![],
        warnings: vec![],
        notes: vec![],
        host,
        port,
        vram_mib: None,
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
        let c = build_aux(&cfg, &dir, "embed", None).unwrap().unwrap();
        assert_eq!(c.health_url(), "http://127.0.0.1:7702/health");
        assert!(c.args.ends_with(&[
            "--pooling".into(),
            "last".into(),
            "--threads".into(),
            "4".into()
        ]));
        assert!(build_aux(&cfg, &dir, "rerank", None).unwrap().is_none());
        assert!(build_aux(&cfg, &dir, "chybi", None).unwrap().is_none());
        let mut bad = cfg.clone();
        bad["llm"]["embed"]["model"] = Value::String("model/neni.gguf".into());
        assert!(
            build_aux(&bad, &dir, "embed", None)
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

        // proměnné enginu ano, cizí ne
        let with_env = CFG.replace("webui = false", "webui = false\nenv = { GGML_OP_OFFLOAD_MIN_BATCH = 1, PATH = 'x' }");
        let c = build(&toml::from_str(&with_env).unwrap(), root, &Overrides { no_mmproj: true, ..Default::default() }, None).unwrap();
        assert_eq!(c.env, [("GGML_OP_OFFLOAD_MIN_BATCH".to_string(), "1".to_string())]);
        assert_eq!(c.warnings.len(), 1, "{:?}", c.warnings);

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
    fn measured_settings_need_the_cache_and_a_new_llama_server() {
        let mut cfg: Value = toml::from_str(CFG).unwrap();
        let main = cfg["llm"]["main"].as_table_mut().unwrap();
        main.remove("extra_args");
        main.insert("moe_cache".into(), toml::from_str("base_mib = 3750\nper_1k_ctx_mib = 16.8").unwrap());
        main.insert("moe_fast".into(), toml::from_str("base_mib = 4220\nper_1k_ctx_mib = 20.8\nubatch_size = 2048\nmtp = 2").unwrap());
        let command = |cfg: &Value, ram_free_mib, help: Option<&str>| {
            let hardware = Some(Hardware { vram_free_mib: 8800, ram_total_mib: 32_454, ram_free_mib });
            build(cfg, Path::new("C:/golem"), &Overrides { hardware, ..Default::default() }, help).unwrap()
        };
        let args = |cfg: &Value, ram_free_mib, help: Option<&str>| command(cfg, ram_free_mib, help).args.join(" ");
        let a = args(&cfg, 24_000, None);
        assert!(a.contains("--ubatch-size 2048") && a.contains("--load-mode none"), "{a}");
        assert!(a.contains("--moe-cache-mib 1500 --spec-type draft-mtp --spec-draft-n-max 2 --spec-draft-n-ubatch 64"), "{a}");
        assert_eq!(command(&cfg, 24_000, None).vram_mib, Some(8382));
        // o něco méně místa: předvídání by ubralo cache víc, než samo přidá
        let hardware = Some(Hardware { vram_free_mib: 8188, ram_total_mib: 32_454, ram_free_mib: 24_000 });
        let a = build(&cfg, Path::new("C:/golem"), &Overrides { hardware, ..Default::default() }, None).unwrap().args.join(" ");
        assert!(a.contains("--moe-cache-mib 1800 --load-mode none") && a.contains("--ubatch-size 1024"), "{a}");
        // plná RAM: model se čte ze souboru
        assert!(args(&cfg, 3_000, None).contains("--load-mode mmap"));

        // embedding na kartě: na předvídání nezbude místo, na cache ano
        let mut on_card = cfg.clone();
        on_card["llm"].as_table_mut().unwrap().insert("embed".into(), toml::from_str("enabled = true\ndevice = \"gpu\"").unwrap());
        let a = args(&on_card, 24_000, None);
        assert!(a.contains("--moe-cache-mib 1400 --load-mode none") && a.contains("--ubatch-size 1024"), "{a}");
        // ruční velikost má přednost před předvídáním
        let mut by_hand = cfg.clone();
        by_hand["llm"]["main"].as_table_mut().unwrap().insert("moe_cache_mib".into(), 1600.into());
        let a = args(&by_hand, 24_000, None);
        assert!(a.contains("--moe-cache-mib 1600 --load-mode none") && !a.contains("--spec-type"), "{a}");

        // starší llama-server: cache ano, zbytek jako dřív
        let old = "--cpu-moe\n--n-gpu-layers N\n--moe-cache-mib N\n--ubatch-size N\n--load-mode MODE\n--spec-type T\n--spec-draft-n-max N";
        let a = args(&cfg, 24_000, Some(old));
        assert!(a.contains("--moe-cache-mib 2400 --load-mode mmap") && a.contains("--ubatch-size 1024"), "{a}");
        assert!(!a.contains("--spec-type"), "{a}");

        // vypnuto uživatelem
        cfg["llm"]["main"].as_table_mut().unwrap().insert("mtp".into(), false.into());
        cfg["llm"]["main"].as_table_mut().unwrap().insert("load_mode".into(), "mlock".into());
        let a = args(&cfg, 24_000, None);
        assert!(!a.contains("--spec-type") && a.contains("--load-mode mlock"), "{a}");
        cfg["llm"]["main"].as_table_mut().unwrap().insert("moe_cache_mib".into(), 0.into());
        cfg["llm"]["main"].as_table_mut().unwrap().remove("mtp");
        let a = args(&cfg, 24_000, None);
        assert!(!a.contains("--spec-type") && a.contains("--ubatch-size 1024"), "bez cache nezměřeno: {a}");
    }

    #[test]
    fn auto_expert_cache_follows_the_computer() {
        let auto = |vram, ram, ctx_k: f64, embed| {
            let hw = Hardware { vram_free_mib: vram, ram_total_mib: ram, ram_free_mib: ram };
            auto_moe_cache(hw, 3750.0 + 16.8 * ctx_k, if embed { EMBED_MIB } else { 0.0 }, 15_413.0, MIN_CACHE_MIB)
        };
        // RTX 4060 8 GB a 32 GB RAM (F8-nova-llamacpp.md)
        assert_eq!(auto(8188, 32_454, 128.0, true), Some(800));
        assert_eq!(auto(8188, 32_454, 64.0, true), Some(1900));
        assert_eq!(auto(8188, 32_454, 128.0, false), Some(1800));
        assert_eq!(auto(6144, 32_454, 128.0, true), None, "6GB karta");
        assert_eq!(auto(7200, 32_454, 128.0, true), None, "na kartě běží něco jiného");
        assert_eq!(auto(8188, 16_100, 128.0, true), None, "experti by se četli z disku");
        assert_eq!(auto(24_564, 65_000, 128.0, true), None, "celý model se vejde na kartu");
        assert!(auto(12_282, 32_454, 128.0, true) > Some(4000));
    }

    #[test]
    fn czech_speech_gets_its_place_only_when_downloaded() {
        let root = std::env::temp_dir().join(format!("golem-czech-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let cfg = |more: &str| -> Value {
            toml::from_str(&format!("{more}\n[voice]\nenabled = true\nczech = true\nczech_model = \"cs.bin\"")).unwrap()
        };
        assert!(!czech_on_card(&cfg(""), &root), "nestažený model místo nezabírá");
        std::fs::write(root.join("cs.bin"), "x").unwrap();
        assert!(czech_on_card(&cfg(""), &root));
        assert!(!czech_on_card(&cfg("[app]\nlanguage = \"en\""), &root));
        let mut off = cfg("");
        off["voice"]["czech"] = false.into();
        assert!(!czech_on_card(&off, &root));
        // 8GB karta: s Q2 na cache expertů pořád zbude, s větším Q4 má přednost hlavní model
        let command = |base: u32, ctx: u32| {
            let mut c: Value = toml::from_str(CFG).unwrap();
            c.as_table_mut().unwrap().insert("voice".into(), cfg("")["voice"].clone());
            let main = c["llm"]["main"].as_table_mut().unwrap();
            main.insert("moe_cache".into(), toml::from_str(&format!("base_mib = {base}\nper_1k_ctx_mib = 16.8")).unwrap());
            let hardware = Some(Hardware { vram_free_mib: 8059, ram_total_mib: 32_454, ram_free_mib: 24_000 });
            let o = Overrides { hardware, ctx_size: Some(ctx), ..Default::default() };
            let c = build(&c, &root, &o, None).unwrap();
            (c.args.join(" "), c.notes.join(" "))
        };
        let (a, n) = command(3750, 131_072);
        assert!(a.contains("--moe-cache-mib 800") && n.contains("s místem pro přesnější češtinu"), "{a} {n}");
        let (a, n) = command(4180, 131_072);
        assert!(a.contains("--moe-cache-mib 1300") && n.contains("nevejde"), "{a} {n}");
        let (a, n) = command(4180, 65_536);
        assert!(a.contains("--moe-cache-mib 1400") && n.contains("s místem"), "{a} {n}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn embedding_leaves_a_small_card_to_the_main_model() {
        let on = |embed: &str, vram: Option<u64>| {
            let cfg: Value = toml::from_str(&format!("[llm.embed]\n{embed}")).unwrap();
            embed_on_card(&cfg, vram.map(|v| Hardware { vram_free_mib: v, ram_total_mib: 32_000, ram_free_mib: 24_000 }))
        };
        let auto = "enabled = true\ndevice = \"auto\"\nargs = [\"--embedding\"]";
        assert!(!on(auto, Some(8188)) && on(auto, Some(12_000)) && on(auto, None));
        assert!(on("enabled = true\ndevice = \"gpu\"", Some(8188)) && !on("enabled = true\ndevice = \"cpu\"", Some(24_000)));
        // vlastní volby v args rozhodují
        assert!(on("enabled = true\ndevice = \"cpu\"\nargs = [\"--n-gpu-layers\", \"99\"]", Some(8188)));
        assert!(!on("enabled = true\ndevice = \"gpu\"\nargs = [\"--device\", \"none\"]", Some(8188)));
        assert!(!on("enabled = false", Some(24_000)) && !embed_on_card(&toml::from_str("[llm.main]").unwrap(), None));
        assert!(embed_place(false).join(" ").starts_with("--device none --threads "));
    }
}
