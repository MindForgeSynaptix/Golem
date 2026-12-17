//! `golem connect` (docs/04 kap. 13): jiné harnessy (Claude Code, Codex, OpenCode, Hermes) na
//! lokálním modelu přes bránu démona (`/v1/messages`, `/v1/responses`, `/v1/chat/completions`).
//!
//! `--check` pošle bráně jeden požadavek se streamem a nástrojem ve tvaru, jaký posílá daná
//! aplikace, a ověří, že model nástroj zavolal: vypsaná konfigurace není důkaz spojení.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use clap::{Args, ValueEnum};
use futures::StreamExt;
use golem_app::GolemEnv;
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum App {
    /// Anthropic Messages (/v1/messages)
    ClaudeCode,
    /// OpenAI Responses (/v1/responses)
    Codex,
    /// OpenAI Chat Completions
    Opencode,
    /// OpenAI Chat Completions (vlastní endpoint v `hermes model`)
    Hermes,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Output {
    Text,
    Json,
}

#[derive(Args)]
pub struct ConnectArgs {
    /// Aplikace (bez ní seznam podporovaných)
    pub app: Option<App>,
    /// Ověří spojení: 1 prompt + 1 volání nástroje stejně jako ta aplikace
    #[arg(long)]
    pub check: bool,
    /// Formát výstupu
    #[arg(long, value_enum, default_value_t = Output::Text)]
    pub output: Output,
}

pub(crate) struct Gateway {
    pub(crate) base: String,
    pub(crate) token_file: PathBuf,
    pub(crate) model: String,
}

impl App {
    fn id(self) -> &'static str {
        match self {
            App::ClaudeCode => "claude-code",
            App::Codex => "codex",
            App::Opencode => "opencode",
            App::Hermes => "hermes",
        }
    }
    fn protocol(self) -> &'static str {
        match self {
            App::ClaudeCode => "Anthropic Messages (/v1/messages)",
            App::Codex => "OpenAI Responses (/v1/responses)",
            App::Opencode | App::Hermes => "OpenAI Chat Completions (/v1/chat/completions)",
        }
    }
    fn binary(self) -> &'static str {
        match self {
            App::ClaudeCode => "claude",
            App::Codex => "codex",
            App::Opencode => "opencode",
            App::Hermes => "hermes",
        }
    }
    const ALL: [App; 4] = [App::ClaudeCode, App::Codex, App::Opencode, App::Hermes];
}

pub(crate) fn gateway(env: &GolemEnv) -> Gateway {
    let server = |k: &str| env.get(&["server", k]);
    let host = server("host").and_then(|v| v.as_str()).unwrap_or("127.0.0.1");
    let port = server("port").and_then(|v| v.as_integer()).unwrap_or(7700);
    // po složkách, ať je cesta na Windows celá s `\` (vkládá se do příkazu PowerShellu)
    let token_file = server("auth_token_file")
        .and_then(|v| v.as_str())
        .unwrap_or("data/auth.token")
        .split(['/', '\\'])
        .fold(env.root.clone(), |p, part| p.join(part));
    let model = env
        .get(&["llm", "main", "alias"])
        .and_then(|v| v.as_str())
        .unwrap_or("golem-main")
        .to_string();
    Gateway {
        base: format!("http://{host}:{port}"),
        token_file,
        model,
    }
}

/// Je program aplikace v PATH?
fn installed(bin: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat", ""] } else { &[""] };
    std::env::split_paths(&path).find_map(|dir| {
        exts.iter()
            .map(|e| dir.join(format!("{bin}{e}")))
            .find(|p| p.is_file())
    })
}

/// Nastavení pro aplikaci (PowerShell / konfigurační soubor). Token se nevypisuje – čte se
/// ze souboru, ať nezůstane v historii terminálu ani v logu.
fn settings(app: App, gw: &Gateway) -> String {
    let tok = format!("(Get-Content '{}')", gw.token_file.display());
    let (base, model) = (&gw.base, &gw.model);
    match app {
        App::ClaudeCode => format!(
            "# PowerShell (platí pro aktuální okno), pak spusť `claude`:\n\
             $env:ANTHROPIC_BASE_URL = \"{base}\"\n\
             $env:ANTHROPIC_AUTH_TOKEN = {tok}\n\
             $env:ANTHROPIC_MODEL = \"{model}\"\n\
             $env:ANTHROPIC_DEFAULT_SONNET_MODEL = \"{model}\"\n\
             $env:ANTHROPIC_DEFAULT_OPUS_MODEL = \"{model}\"\n\
             $env:ANTHROPIC_DEFAULT_HAIKU_MODEL = \"{model}\"\n\
             $env:ANTHROPIC_SMALL_FAST_MODEL = \"{model}\"\n\
             $env:CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC = \"1\"\n"
        ),
        App::Codex => format!(
            "# ~/.codex/config.toml:\n\
             model = \"{model}\"\n\
             model_provider = \"golem\"\n\n\
             [model_providers.golem]\n\
             name = \"GOLEM\"\n\
             base_url = \"{base}/v1\"\n\
             env_key = \"GOLEM_API_KEY\"\n\
             wire_api = \"responses\"\n\n\
             # PowerShell, pak spusť `codex`:\n\
             $env:GOLEM_API_KEY = {tok}\n"
        ),
        App::Opencode => format!(
            "# opencode.json (v projektu nebo ~/.config/opencode/opencode.json):\n{}\n\n\
             # PowerShell, pak spusť `opencode` a vyber model golem/{model}:\n\
             $env:GOLEM_API_KEY = {tok}\n",
            serde_json::to_string_pretty(&json!({
                "$schema": "https://opencode.ai/config.json",
                "provider": {"golem": {
                    "npm": "@ai-sdk/openai-compatible",
                    "name": "GOLEM",
                    "options": {"baseURL": format!("{base}/v1"), "apiKey": "{env:GOLEM_API_KEY}"},
                    "models": {model.clone(): {"name": "Qwen4 přes GOLEM", "tool_call": true}}
                }}
            }))
            .unwrap_or_default()
        ),
        App::Hermes => format!(
            "# `hermes model` → vlastní OpenAI-kompatibilní endpoint:\n\
             #   base URL: {base}/v1\n\
             #   model:    {model}\n\
             #   API klíč: obsah souboru {} (zobrazí: Get-Content '{}')\n",
            gw.token_file.display(),
            gw.token_file.display()
        ),
    }
}

/// Události SSE: (`event:`, data jako JSON). Bez `event:` je jméno prázdné.
fn sse_events(text: &str) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    for block in text.replace("\r\n", "\n").split("\n\n") {
        let mut name = String::new();
        let mut data = String::new();
        for line in block.lines() {
            if let Some(n) = line.strip_prefix("event:") {
                name = n.trim().to_string();
            } else if let Some(d) = line.strip_prefix("data:") {
                data.push_str(d.trim_start());
            }
        }
        if !data.is_empty()
            && let Ok(v) = serde_json::from_str(&data)
        {
            out.push((name, v));
        }
    }
    out
}

/// Najde v proudu událostí volání nástroje: (jméno, argumenty jako text).
fn tool_call_from_stream(app: App, text: &str) -> Option<(String, String)> {
    let events = sse_events(text);
    match app {
        App::ClaudeCode => {
            let mut name = None;
            let mut args = String::new();
            for (_, e) in &events {
                if e["type"] == "content_block_start" && e["content_block"]["type"] == "tool_use" {
                    name = e["content_block"]["name"].as_str().map(str::to_string);
                }
                if e["type"] == "content_block_delta" && e["delta"]["type"] == "input_json_delta" {
                    args.push_str(e["delta"]["partial_json"].as_str().unwrap_or_default());
                }
            }
            name.map(|n| (n, args))
        }
        App::Codex => events.iter().find_map(|(_, e)| {
            (e["type"] == "response.output_item.done" && e["item"]["type"] == "function_call").then(|| {
                (
                    e["item"]["name"].as_str().unwrap_or_default().to_string(),
                    e["item"]["arguments"].as_str().unwrap_or_default().to_string(),
                )
            })
        }),
        App::Opencode | App::Hermes => {
            let mut name = None;
            let mut args = String::new();
            for (_, e) in &events {
                for tc in e["choices"][0]["delta"]["tool_calls"].as_array().into_iter().flatten() {
                    if let Some(n) = tc["function"]["name"].as_str() {
                        name = Some(n.to_string());
                    }
                    args.push_str(tc["function"]["arguments"].as_str().unwrap_or_default());
                }
            }
            name.map(|n| (n, args))
        }
    }
}

/// Požadavek ve tvaru, jaký posílá aplikace: (cesta, hlavičky, tělo).
fn check_request(app: App, model: &str, token: &str) -> (String, Vec<(&'static str, String)>, Value) {
    let schema = json!({"type": "object", "properties": {"path": {"type": "string", "description": "Cesta k souboru"}},
                        "required": ["path"]});
    let task = "Přečti soubor README.md pomocí nástroje read_file. Nic jiného nedělej.";
    match app {
        App::ClaudeCode => (
            "/v1/messages?beta=true".into(),
            vec![
                ("authorization", format!("Bearer {token}")),
                ("anthropic-version", "2023-06-01".into()),
                ("anthropic-beta", "claude-code-20250219,interleaved-thinking-2025-05-14".into()),
            ],
            json!({
                "model": model, "max_tokens": 1024, "stream": true,
                "system": [{"type": "text", "text": "You are Claude Code, a CLI coding agent.",
                            "cache_control": {"type": "ephemeral"}}],
                "tools": [{"name": "read_file", "description": "Přečte soubor.", "input_schema": schema}],
                "messages": [{"role": "user", "content": [{"type": "text", "text": task}]}]
            }),
        ),
        App::Codex => (
            "/v1/responses".into(),
            vec![("authorization", format!("Bearer {token}"))],
            json!({
                "model": model, "stream": true, "store": false,
                "instructions": "You are Codex, a coding agent.",
                "input": [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": task}]}],
                "tools": [{"type": "function", "name": "read_file", "description": "Přečte soubor.",
                           "strict": false, "parameters": schema}],
                "tool_choice": "auto", "parallel_tool_calls": false
            }),
        ),
        App::Opencode | App::Hermes => (
            "/v1/chat/completions".into(),
            vec![("authorization", format!("Bearer {token}"))],
            json!({
                "model": model, "stream": true, "max_tokens": 1024,
                "messages": [{"role": "system", "content": "You are a coding agent."},
                             {"role": "user", "content": task}],
                "tools": [{"type": "function", "function": {"name": "read_file", "description": "Přečte soubor.",
                                                            "parameters": schema}}]
            }),
        ),
    }
}

async fn check(app: App, gw: &Gateway) -> Value {
    let started = Instant::now();
    let fail = |stage: &str, msg: String| {
        json!({"app": app.id(), "ok": false, "stage": stage, "error": msg,
               "elapsed_s": started.elapsed().as_secs_f64()})
    };
    let token = match std::fs::read_to_string(&gw.token_file) {
        Ok(t) => t.trim().to_string(),
        Err(e) => {
            return fail("token", format!("{}: {e} – spusť golem-daemon (vytvoří ho)", gw.token_file.display()));
        }
    };
    let http = reqwest::Client::new();
    if http
        .get(format!("{}/health", gw.base))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .is_err()
    {
        return fail("daemon", format!("démon na {} neodpovídá – spusť golem-daemon", gw.base));
    }
    let (path, headers, body) = check_request(app, &gw.model, &token);
    let mut req = http
        .post(format!("{}{path}", gw.base))
        .json(&body)
        .timeout(Duration::from_secs(600));
    for (k, v) in headers {
        req = req.header(k, v);
    }
    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => return fail("request", e.without_url().to_string()),
    };
    let status = resp.status().as_u16();
    let content_type = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let mut first_byte = None;
    let mut text = String::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(b) => {
                first_byte.get_or_insert(started.elapsed().as_secs_f64());
                text.push_str(&String::from_utf8_lossy(&b));
            }
            Err(e) => return fail("stream", e.without_url().to_string()),
        }
    }
    if status != 200 {
        return fail("http", format!("HTTP {status}: {}", text.chars().take(300).collect::<String>()));
    }
    if !content_type.starts_with("text/event-stream") {
        return fail("stream", format!("odpověď není stream (content-type {content_type})"));
    }
    match tool_call_from_stream(app, &text) {
        Some((name, args)) => {
            let args_ok = serde_json::from_str::<Value>(&args).is_ok_and(|a| a["path"].is_string());
            json!({
                "app": app.id(), "ok": name == "read_file" && args_ok, "protocol": app.protocol(),
                "endpoint": format!("{}{}", gw.base, path.split('?').next().unwrap_or(&path)),
                "model": gw.model, "tool_call": {"name": name, "arguments": args},
                "first_byte_s": first_byte, "elapsed_s": started.elapsed().as_secs_f64(),
                "installed": installed(app.binary()).map(|p| p.display().to_string()),
            })
        }
        None => fail("tool_call", "model v odpovědi nezavolal nástroj read_file".into()),
    }
}

pub async fn cmd(args: &ConnectArgs) -> anyhow::Result<bool> {
    let env = GolemEnv::load()?;
    let gw = gateway(&env);
    let json_out = args.output == Output::Json;
    let Some(app) = args.app else {
        let list: Vec<Value> = App::ALL
            .iter()
            .map(|a| json!({"app": a.id(), "protocol": a.protocol(),
                            "installed": installed(a.binary()).map(|p| p.display().to_string())}))
            .collect();
        if json_out {
            println!("{}", serde_json::to_string_pretty(&json!({"gateway": gw.base, "model": gw.model, "apps": list}))?);
        } else {
            println!("Brána GOLEMu: {} (model {}, klíč = {})\n", gw.base, gw.model, gw.token_file.display());
            for a in &list {
                println!(
                    "  {:<12} {}{}",
                    a["app"].as_str().unwrap_or(""),
                    a["protocol"].as_str().unwrap_or(""),
                    if a["installed"].is_null() { "" } else { "  · nainstalováno" }
                );
            }
            println!("\ngolem connect <aplikace>          nastavení\ngolem connect <aplikace> --check  ověření spojení (1 prompt + 1 volání nástroje)");
        }
        return Ok(true);
    };
    if !args.check {
        if json_out {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({"app": app.id(), "protocol": app.protocol(),
                    "base_url": gw.base, "model": gw.model, "token_file": gw.token_file,
                    "settings": settings(app, &gw)}))?
            );
        } else {
            println!("{} přes GOLEM – {}\n", app.id(), app.protocol());
            print!("{}", settings(app, &gw));
            println!("\nOvěření: golem connect {} --check", app.id());
        }
        return Ok(true);
    }
    let r = check(app, &gw).await;
    let ok = r["ok"].as_bool().unwrap_or(false);
    if json_out {
        println!("{}", serde_json::to_string_pretty(&r)?);
    } else if ok {
        println!(
            "✓ {}: {} odpovídá, model zavolal {}({}) – první bajt {:.1} s, celkem {:.1} s",
            app.id(),
            r["endpoint"].as_str().unwrap_or(""),
            r["tool_call"]["name"].as_str().unwrap_or(""),
            r["tool_call"]["arguments"].as_str().unwrap_or(""),
            r["first_byte_s"].as_f64().unwrap_or(0.0),
            r["elapsed_s"].as_f64().unwrap_or(0.0)
        );
        if r["installed"].is_null() {
            println!("  ({} není v PATH – nastavení: golem connect {})", app.binary(), app.id());
        }
    } else {
        println!(
            "✗ {}: {} – {}",
            app.id(),
            r["stage"].as_str().unwrap_or(""),
            r["error"].as_str().unwrap_or("")
        );
    }
    Ok(ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tool_calls_from_streams() {
        let anthropic = "event: message_start\ndata: {\"type\":\"message_start\"}\n\n\
            event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t\",\"name\":\"read_file\",\"input\":{}}}\n\n\
            event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"path\\\":\"}}\n\n\
            event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"README.md\\\"}\"}}\n\n";
        assert_eq!(
            tool_call_from_stream(App::ClaudeCode, anthropic),
            Some(("read_file".into(), "{\"path\":\"README.md\"}".into()))
        );
        let responses = "event: response.output_item.done\r\ndata: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"function_call\",\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"a\\\"}\"}}\r\n\r\n";
        assert_eq!(
            tool_call_from_stream(App::Codex, responses),
            Some(("read_file".into(), "{\"path\":\"a\"}".into()))
        );
        let chat = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"read_file\",\"arguments\":\"\"}}]}}]}\n\n\
            data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"path\\\":\\\"b\\\"}\"}}]}}]}\n\ndata: [DONE]\n\n";
        assert_eq!(
            tool_call_from_stream(App::Opencode, chat),
            Some(("read_file".into(), "{\"path\":\"b\"}".into()))
        );
        assert_eq!(tool_call_from_stream(App::Codex, "data: {\"type\":\"response.completed\"}\n\n"), None);
    }

    #[test]
    fn settings_never_contain_the_token() {
        let gw = Gateway {
            base: "http://127.0.0.1:7700".into(),
            token_file: PathBuf::from("C:/g/data/auth.token"),
            model: "golem-main".into(),
        };
        for app in App::ALL {
            let s = settings(app, &gw);
            assert!(s.contains("7700"), "{s}");
            assert!(s.contains("auth.token"), "{s}");
        }
        assert!(settings(App::ClaudeCode, &gw).contains("ANTHROPIC_BASE_URL = \"http://127.0.0.1:7700\""));
        assert!(settings(App::Codex, &gw).contains("wire_api = \"responses\""));
        let oc = settings(App::Opencode, &gw);
        let json_part: String = oc.lines().skip(1).take_while(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
        let v: Value = serde_json::from_str(&json_part).unwrap();
        assert_eq!(v["provider"]["golem"]["options"]["baseURL"], "http://127.0.0.1:7700/v1");
    }
}
