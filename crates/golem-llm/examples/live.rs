//! Živý test klienta proti běžícímu modelu (`python scripts/start_llm.py --detach`).
//! Spuštění: `cargo run -p golem-llm --example live [-- http://127.0.0.1:7701]`
//! Ověřuje: health, stream textu, uvažování, tool call + výsledek nástroje, zrušení streamu,
//! tokenizaci a uložení/obnovu KV slotu. Návratový kód 0 = vše prošlo.

use std::time::Instant;

use futures::StreamExt;
use golem_llm::{ChatRequest, Delta, LlmBackend, OpenAiClient, Usage, profiles_from_toml};
use golem_types::{ContentPart, Message, ProfileName, Role, ToolCall};
use serde_json::json;

fn msg(role: Role, text: &str) -> Message {
    Message {
        role,
        content: vec![ContentPart::Text { text: text.into() }],
        tool_calls: vec![],
        tool_call_id: None,
        reasoning: None,
    }
}

fn request(messages: Vec<Message>, profile: &str) -> ChatRequest {
    ChatRequest {
        messages,
        tools: vec![],
        profile: ProfileName(profile.into()),
        slot: Some(0),
        json_schema: None,
    }
}

#[derive(Default)]
struct Turn {
    text: String,
    reasoning: String,
    calls: Vec<ToolCall>,
    usage: Usage,
    finish: String,
    first_token_s: f32,
}

async fn run(client: &OpenAiClient, req: ChatRequest) -> anyhow::Result<Turn> {
    let start = Instant::now();
    let mut stream = client.chat_stream(req).await?;
    let mut turn = Turn::default();
    while let Some(delta) = stream.next().await {
        let delta = delta?;
        if turn.first_token_s == 0.0 && matches!(delta, Delta::Text(_) | Delta::Reasoning(_)) {
            turn.first_token_s = start.elapsed().as_secs_f32();
        }
        match delta {
            Delta::Text(t) => turn.text.push_str(&t),
            Delta::Reasoning(r) => turn.reasoning.push_str(&r),
            Delta::ToolCall(c) => turn.calls.push(c),
            Delta::Usage(u) => turn.usage = u,
            Delta::Finish(f) => turn.finish = f,
            Delta::Done => break,
        }
    }
    Ok(turn)
}

fn report(name: &str, ok: bool, detail: String, failures: &mut u32) {
    println!("[{}] {name}: {detail}", if ok { "PASS" } else { "FAIL" });
    if !ok {
        *failures += 1;
    }
}

fn speed(u: &Usage) -> String {
    format!(
        "prompt {} (cache {}), gen {} tok, prefill {:.0} tok/s, gen {:.1} tok/s",
        u.prompt_tokens, u.cached_tokens, u.completion_tokens, u.prefill_tok_s, u.gen_tok_s
    )
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let base = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "http://127.0.0.1:7701".into());
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let profiles = profiles_from_toml(&std::fs::read_to_string(format!(
        "{root}/config/golem.toml"
    ))?)?;
    let client = OpenAiClient::new("llama-main", &base, profiles)?;
    let mut failures = 0u32;

    report(
        "health",
        client.health().await.unwrap_or(false),
        base.clone(),
        &mut failures,
    );

    // 1) Stream textu bez uvažování.
    let t = run(
        &client,
        request(
            vec![msg(
                Role::User,
                "Jaké je hlavní město České republiky? Odpověz jedním slovem.",
            )],
            "fast",
        ),
    )
    .await?;
    report(
        "text (fast)",
        t.text.contains("Praha") && t.reasoning.is_empty() && t.finish == "stop",
        format!(
            "{:?}, první token {:.1} s, {}",
            t.text.trim(),
            t.first_token_s,
            speed(&t.usage)
        ),
        &mut failures,
    );

    // 2) Uvažování (think) se streamuje odděleně od textu.
    let t = run(
        &client,
        request(
            vec![msg(
                Role::User,
                "Kolik je 17 * 23? Na konci napiš jen výsledek.",
            )],
            "think",
        ),
    )
    .await?;
    report(
        "reasoning (think)",
        !t.reasoning.is_empty() && t.text.contains("391"),
        format!(
            "uvažování {} znaků, odpověď {:?}, {}",
            t.reasoning.chars().count(),
            t.text.trim(),
            speed(&t.usage)
        ),
        &mut failures,
    );

    // 3) Tool call a návrat výsledku nástroje.
    let tools = vec![json!({
        "type": "function",
        "function": {
            "name": "get_weather",
            "description": "Aktuální počasí ve městě.",
            "parameters": {"type": "object", "properties": {"city": {"type": "string"}}, "required": ["city"]}
        }
    })];
    let mut history = vec![msg(
        Role::User,
        "Jaké je teď počasí v Brně? Použij nástroj.",
    )];
    let mut req = request(history.clone(), "fast");
    req.tools = tools.clone();
    let t = run(&client, req).await?;
    let call = t.calls.first().cloned();
    report(
        "tool call",
        matches!(&call, Some(c) if c.name == "get_weather" && c.arguments["city"].as_str().is_some_and(|c| c.contains("Brn")))
            && t.finish == "tool_calls",
        format!(
            "{:?}, finish {}",
            call.as_ref().map(|c| (&c.name, &c.arguments)),
            t.finish
        ),
        &mut failures,
    );
    if let Some(call) = call {
        history.push(Message {
            role: Role::Assistant,
            content: vec![],
            tool_calls: vec![call.clone()],
            tool_call_id: None,
            reasoning: None,
        });
        history.push(Message {
            tool_call_id: Some(call.id.clone()),
            ..msg(Role::Tool, "{\"teplota_c\": 3, \"stav\": \"zataženo\"}")
        });
        let mut req = request(history, "fast");
        req.tools = tools;
        let t = run(&client, req).await?;
        report(
            "tool result roundtrip",
            t.text.contains('3'),
            format!("{:?}", t.text.trim()),
            &mut failures,
        );
    }

    // 4) Zrušení: zahodíme stream po pár deltách, další požadavek musí normálně projít.
    {
        let mut stream = client
            .chat_stream(request(
                vec![msg(
                    Role::User,
                    "Napiš dlouhou báseň o horách, aspoň 40 veršů.",
                )],
                "fast",
            ))
            .await?;
        let mut seen = 0;
        while let Some(Ok(_)) = stream.next().await {
            seen += 1;
            if seen >= 5 {
                break;
            }
        }
    }
    let t = run(
        &client,
        request(vec![msg(Role::User, "Řekni jen slovo: hotovo")], "fast"),
    )
    .await?;
    report(
        "cancel + next request",
        t.text.to_lowercase().contains("hotovo"),
        format!("{:?}", t.text.trim()),
        &mut failures,
    );

    // 5) Tokenizace a KV slot na disk.
    let n = client
        .tokenize_count("Příliš žluťoučký kůň úpěl ďábelské ódy.")
        .await?;
    report(
        "tokenize",
        n > 3 && n < 40,
        format!("{n} tokenů"),
        &mut failures,
    );
    let saved = client.slot_save(0, "golem-live-test.bin").await;
    let restored = client.slot_restore(0, "golem-live-test.bin").await;
    report(
        "slot save/restore",
        saved.is_ok() && restored.is_ok(),
        format!("{saved:?} / {restored:?}"),
        &mut failures,
    );

    println!("\n{} selhání", failures);
    std::process::exit(if failures == 0 { 0 } else { 1 });
}
