//! Claude přes oficiální Rust SDK (`anthropic`).
//!
//! Tělo požadavku skládáme jako JSON a SDK ho převezme do svých typů; o hlavičky, opakování
//! a stream se stará ono. Historii Golem občas krátí nebo doplňuje, proto se posílá
//! `prefix_mismatch_behavior: drop_block`: přemýšlení, které k upravené historii nesedí,
//! server zahodí, místo aby požadavek odmítl.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use ::anthropic::types::beta::messages::{
    BetaContentBlockDelta, BetaMessageParam, BetaMessageStreamEvent, MessageCreateParams,
};
use ::anthropic::types::models::ModelListParams;
use ::anthropic::{CallError, Client, error::StreamError};
use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use golem_types::{ContentPart, Message, Role, ToolCall};
use serde_json::{Value, json};

use super::{CloudModel, Meter, Provider, Replay, Tokens, data_url, text_of};
use crate::{ChatRequest, Delta, LlmBackend, LlmError};

const BETA_BINDING: &str = "thinking-binding-controls-2026-08-01";
const BETA_FALLBACK: &str = "server-side-fallback-2026-07-01";

pub struct ClaudeClient {
    client: Client,
    model: CloudModel,
    effort: String,
    blobs: Option<PathBuf>,
    meter: Option<Arc<dyn Meter>>,
    replay: Replay,
}

fn call_error(e: CallError) -> LlmError {
    match e {
        CallError::Api(e) => LlmError::Http {
            status: e.status().as_u16(),
            body: e.message().map_or_else(|| e.to_string(), String::from),
        },
        CallError::Timeout(e) => LlmError::Connection(e.to_string()),
        CallError::Connection(e) => LlmError::Connection(e.to_string()),
        e => LlmError::Protocol(e.to_string()),
    }
}

fn stream_error(e: StreamError) -> LlmError {
    match e {
        StreamError::Event(e) if e.is_retryable() => LlmError::Connection(e.to_string()),
        StreamError::Timeout(e) => LlmError::Connection(e.to_string()),
        StreamError::Connection(e) => LlmError::Connection(e.to_string()),
        e => LlmError::Protocol(e.to_string()),
    }
}

/// Modely, u kterých server po odmítnutí sám zkusí jiný model (`fallbacks: "default"`).
fn has_fallback(id: &str) -> bool {
    let version = |line: &str| -> Option<(u32, u32)> {
        let mut n = id.strip_prefix(line)?.split('-');
        Some((
            n.next()?.parse().ok()?,
            n.next().and_then(|v| v.parse().ok()).unwrap_or(0),
        ))
    };
    version("claude-opus-").is_some_and(|v| v >= (5, 0))
        || version("claude-fable-").is_some_and(|v| v >= (5, 0))
        || version("claude-sonnet-").is_some_and(|v| v >= (5, 5) && v.0 < 1000)
}

impl ClaudeClient {
    pub fn new(key: &str, model: CloudModel) -> Result<Self, LlmError> {
        Ok(Self {
            client: Client::new(key).map_err(|e| LlmError::Config(e.to_string()))?,
            model,
            effort: "medium".into(),
            blobs: None,
            meter: None,
            replay: Replay::default(),
        })
    }

    /// Jiná adresa (testy, firemní brána).
    pub fn with_base_url(mut self, key: &str, url: &str) -> Result<Self, LlmError> {
        self.client = Client::builder()
            .api_key(key)
            .base_url(url)
            .build()
            .map_err(|e| LlmError::Config(e.to_string()))?;
        Ok(self)
    }

    pub fn with_effort(mut self, effort: impl Into<String>) -> Self {
        self.effort = effort.into();
        self
    }

    pub fn with_blobs(mut self, root: impl Into<PathBuf>) -> Self {
        self.blobs = Some(root.into());
        self
    }

    pub fn with_meter(mut self, meter: Arc<dyn Meter>) -> Self {
        self.meter = Some(meter);
        self
    }

    /// Modely, na které klíč dosáhne. Zároveň nejlevnější ověření klíče (nic nestojí).
    pub async fn models(key: &str, base_url: Option<&str>) -> Result<Vec<CloudModel>, LlmError> {
        let mut b = Client::builder().api_key(key).max_retries(1);
        if let Some(u) = base_url {
            b = b.base_url(u);
        }
        let client = b.build().map_err(|e| LlmError::Config(e.to_string()))?;
        let mut pages = client.models().list(ModelListParams::new()).auto_pager();
        let mut out = Vec::new();
        while let Some(m) = pages.try_next().await.map_err(call_error)? {
            let v = serde_json::to_value(&m).unwrap_or_default();
            out.push(CloudModel {
                provider: Provider::Anthropic,
                id: m.id.clone(),
                name: m.display_name.clone(),
                context: m.max_input_tokens.unwrap_or(200_000).clamp(1, u32::MAX as i64) as u32,
                max_output: m.max_tokens.unwrap_or(32_000).clamp(1, u32::MAX as i64) as u32,
                thinking: v
                    .pointer("/capabilities/thinking/types/adaptive/supported")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                price: None,
            });
        }
        Ok(out)
    }

    fn body(&self, req: &ChatRequest) -> Value {
        let (system, messages) = messages(&req.messages, &self.replay);
        let mut body = json!({
            "model": self.model.id,
            "max_tokens": self.model.max_output.min(128_000),
            "messages": messages,
            "cache_control": {"type": "ephemeral"},
        });
        if !system.is_empty() {
            // vlastní značka: nástroje a pravidla se nemění, i když se historie zkrátí
            body["system"] = json!([{"type": "text", "text": system, "cache_control": {"type": "ephemeral"}}]);
        }
        let mut output = serde_json::Map::new();
        if self.model.thinking {
            body["thinking"] = json!({
                "type": "adaptive",
                "display": "summarized",
                "block_binding": {"prefix_mismatch_behavior": "drop_block"},
            });
            output.insert("effort".into(), json!(super::effort(&req.profile.0, &self.effort)));
        }
        if let Some(s) = &req.json_schema {
            output.insert("format".into(), json!({"type": "json_schema", "schema": super::strict_schema(s)}));
        }
        if !output.is_empty() {
            body["output_config"] = Value::Object(output);
        }
        let tools: Vec<Value> = req
            .tools
            .iter()
            .filter_map(super::tool_parts)
            .map(|(name, description, schema)| {
                json!({"name": name, "description": description, "input_schema": schema, "eager_input_streaming": true})
            })
            .collect();
        if !tools.is_empty() {
            body["tools"] = Value::Array(tools);
        }
        if has_fallback(&self.model.id) {
            body["fallbacks"] = json!("default");
        }
        body
    }
}

/// Zprávy Golema → (systémový prompt, `messages`).
fn messages(history: &[Message], replay: &Replay) -> (String, Vec<Value>) {
    let mut system = String::new();
    let mut out: Vec<Value> = Vec::new();
    // sousední zprávy uživatele patří do jedné; výsledky nástrojů musí být v ní první
    let mut push = |role: &str, blocks: Vec<Value>| {
        if blocks.is_empty() {
            return;
        }
        if role == "user"
            && let Some(last) = out.last_mut()
            && last["role"] == "user"
            && let Some(c) = last["content"].as_array_mut()
        {
            for b in blocks {
                if b["type"] == "tool_result" {
                    let at = c.iter().take_while(|b| b["type"] == "tool_result").count();
                    c.insert(at, b);
                } else {
                    c.push(b);
                }
            }
            return;
        }
        out.push(json!({"role": role, "content": blocks}));
    };
    for m in history {
        match m.role {
            Role::System if system.is_empty() => system = text_of(m),
            Role::System | Role::User => push("user", blocks(&m.content)),
            Role::Assistant => {
                let blocks = match replay.get(m) {
                    Some(Value::Array(raw)) => raw,
                    _ => {
                        let text = text_of(m);
                        let mut b = Vec::new();
                        if !text.trim().is_empty() {
                            b.push(json!({"type": "text", "text": text.trim_end()}));
                        }
                        b.extend(m.tool_calls.iter().map(|c| {
                            json!({"type": "tool_use", "id": tool_id(&c.id), "name": c.name, "input": c.arguments})
                        }));
                        b
                    }
                };
                push("assistant", blocks);
            }
            Role::Tool => {
                let id = tool_id(m.tool_call_id.as_deref().unwrap_or_default());
                push(
                    "user",
                    vec![json!({"type": "tool_result", "tool_use_id": id, "content": blocks(&m.content)})],
                );
            }
        }
    }
    (system, out)
}

/// ID volání smí mít jen písmena, číslice, `_` a `-`; lokální model si je vymýšlí po svém.
fn tool_id(id: &str) -> String {
    let id: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
        .collect();
    if id.is_empty() { "call_0".into() } else { id }
}

fn blocks(content: &[ContentPart]) -> Vec<Value> {
    content
        .iter()
        .filter_map(|p| match p {
            ContentPart::Image { blob, .. } => match data_url(blob) {
                Some((mime, data)) => Some(json!({
                    "type": "image",
                    "source": {"type": "base64", "media_type": mime, "data": data},
                })),
                None => Some(json!({"type": "text", "text": "[obrázek nejde přiložit]"})),
            },
            p => crate::openai::part_to_text(p)
                .filter(|t| !t.trim().is_empty())
                .map(|t| json!({"type": "text", "text": t})),
        })
        .collect()
}

/// Bloky odpovědi, které se smí poslat zpět a z nichž se čtou volání nástrojů. Po převzetí jiným
/// modelem (`fallback`) neplatí přemýšlení ani volání modelu, který odmítl.
fn usable(mut content: Vec<Value>) -> Vec<Value> {
    if let Some(at) = content.iter().rposition(|b| b["type"] == "fallback") {
        let mut i = 0;
        content.retain(|b| {
            let kind = b["type"].as_str().unwrap_or("");
            let keep = i >= at || !matches!(kind, "thinking" | "redacted_thinking" | "tool_use");
            i += 1;
            keep
        });
    }
    content.retain(|b| !(b["type"] == "text" && b["text"].as_str().is_none_or(str::is_empty)));
    content
}

#[async_trait]
impl LlmBackend for ClaudeClient {
    #[allow(clippy::misnamed_getters)] // jméno backendu = id modelu v API
    fn name(&self) -> &str {
        &self.model.id
    }

    async fn chat_stream(
        &self,
        mut req: ChatRequest,
    ) -> Result<BoxStream<'static, Result<Delta, LlmError>>, LlmError> {
        super::check(&self.meter, &self.model)?;
        if let Some(root) = &self.blobs {
            crate::openai::inline_images(&mut req.messages, root);
        }
        let mut params: MessageCreateParams = serde_json::from_value(self.body(&req))
            .map_err(|e| LlmError::Protocol(format!("požadavek na Claude: {e}")))?;
        if self.model.thinking {
            params = params.add_beta(BETA_BINDING);
        }
        if has_fallback(&self.model.id) {
            params = params.add_beta(BETA_FALLBACK);
        }
        let started = Instant::now();
        let mut stream = self
            .client
            .beta()
            .messages()
            .create_stream(params)
            .accumulate()
            .await
            .map_err(call_error)?;

        let (tx, rx) = tokio::sync::mpsc::channel::<Result<Delta, LlmError>>(64);
        let (model, meter, replay) = (self.model.clone(), self.meter.clone(), self.replay.clone());
        tokio::spawn(async move {
            // co server ohlásil před přerušením; i useknutá odpověď se platí
            let mut seen = Tokens::default();
            let mut chars = 0usize;
            let partial = |seen: Tokens, chars: usize| {
                if let Some(m) = &meter
                    && seen != Tokens::default()
                {
                    m.record(&model, Tokens { output: seen.output.max(chars as u64 / 3), ..seen });
                }
            };
            loop {
                let event = tokio::select! {
                    // zahozený příjemce = Stop v aplikaci; konec úlohy zavře i spojení
                    _ = tx.closed() => return partial(seen, chars),
                    e = stream.try_next() => e,
                };
                let event = match event {
                    Ok(Some(e)) => e,
                    Ok(None) => break,
                    Err(e) => {
                        partial(seen, chars);
                        let _ = tx.send(Err(stream_error(e))).await;
                        return;
                    }
                };
                let delta = match &event {
                    BetaMessageStreamEvent::MessageStart(s) => {
                        seen = tokens(&serde_json::to_value(&s.message).unwrap_or_default()["usage"]);
                        None
                    }
                    BetaMessageStreamEvent::ContentBlockDelta(d) => match &d.delta {
                        BetaContentBlockDelta::Text(t) => Some(Delta::Text(t.text.clone())),
                        BetaContentBlockDelta::Thinking(t) => Some(Delta::Reasoning(t.thinking.clone())),
                        BetaContentBlockDelta::InputJson(j) => {
                            chars += j.partial_json.len();
                            None
                        }
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(d) = delta {
                    if let Delta::Text(t) | Delta::Reasoning(t) = &d {
                        chars += t.len();
                        if t.is_empty() {
                            continue;
                        }
                    }
                    if tx.send(Ok(d)).await.is_err() {
                        return partial(seen, chars);
                    }
                }
            }
            let message = match stream.final_message().await {
                Ok(m) => m,
                Err(e) => {
                    partial(seen, chars);
                    let _ = tx.send(Err(stream_error(e))).await;
                    return;
                }
            };
            let v = serde_json::to_value(&message).unwrap_or_default();
            let used = tokens(&v["usage"]);
            if let Some(m) = &meter {
                m.record(&model, used);
            }
            let stop = v["stop_reason"].as_str().unwrap_or("").to_string();
            let param = serde_json::to_value(BetaMessageParam::from(message)).unwrap_or_default();
            for d in finish(&stop, &v, &param, &replay) {
                if tx.send(d).await.is_err() {
                    return;
                }
            }
            let _ = tx.send(Ok(Delta::Usage(used.usage(started.elapsed().as_secs_f32())))).await;
            let _ = tx.send(Ok(Delta::Finish(finish_reason(&stop).into()))).await;
            let _ = tx.send(Ok(Delta::Done)).await;
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|d| (d, rx)) }).boxed())
    }

    // KV sloty jsou věc llama-serveru; cloud si cache spravuje sám
    fn is_local(&self) -> bool {
        false
    }

    async fn slot_save(&self, _: u32, _: &str) -> Result<(), LlmError> {
        Ok(())
    }

    async fn slot_restore(&self, _: u32, _: &str) -> Result<(), LlmError> {
        Ok(())
    }

    async fn tokenize_count(&self, text: &str) -> Result<usize, LlmError> {
        // odhad; přesný počet by stál požadavek na každou zprávu
        Ok(text.chars().count().div_ceil(3))
    }
}

fn finish_reason(stop: &str) -> &'static str {
    match stop {
        "tool_use" => "tool_calls",
        "max_tokens" | "model_context_window_exceeded" => "length",
        _ => "stop",
    }
}

fn tokens(u: &Value) -> Tokens {
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    Tokens {
        input: n("input_tokens"),
        cache_read: n("cache_read_input_tokens"),
        cache_write: n("cache_creation_input_tokens"),
        output: n("output_tokens"),
    }
}

/// Konec odpovědi: volání nástrojů (jen při `tool_use`, jinak můžou být neúplná) a uložení
/// původní podoby pro další kolo.
fn finish(stop: &str, message: &Value, param: &Value, replay: &Replay) -> Vec<Result<Delta, LlmError>> {
    match stop {
        "refusal" => {
            let why = message
                .pointer("/stop_details/explanation")
                .and_then(Value::as_str)
                .unwrap_or("");
            return vec![Err(LlmError::Config(
                format!("Claude na tohle odmítl odpovědět. {why}").trim().to_string(),
            ))];
        }
        "schema_enforcement_failed" => {
            return vec![Err(LlmError::InvalidToolCall("výstup neodpovídá schématu".into()))];
        }
        _ => {}
    }
    let content = usable(param["content"].as_array().cloned().unwrap_or_default());
    let mut out = Vec::new();
    let mut ids = Vec::new();
    let mut inputs: HashMap<String, Value> = HashMap::new();
    if stop == "tool_use" {
        for b in content.iter().filter(|b| b["type"] == "tool_use") {
            let (id, name) = (b["id"].as_str().unwrap_or(""), b["name"].as_str().unwrap_or(""));
            if !b["input"].is_object() {
                return vec![Err(LlmError::InvalidToolCall(format!("{name}: {}", b["input"])))];
            }
            ids.push(id.to_string());
            inputs.insert(id.into(), b["input"].clone());
            out.push(Ok(Delta::ToolCall(ToolCall {
                id: id.into(),
                name: name.into(),
                arguments: b["input"].clone(),
            })));
        }
    }
    // neúplné volání se zpět poslat nesmí (nemá výsledek)
    let complete = ids.len() == content.iter().filter(|b| b["type"] == "tool_use").count();
    if complete && !content.is_empty() {
        let text: String = content.iter().filter_map(|b| b["text"].as_str()).collect();
        replay.put(&text, ids.iter().map(String::as_str), Value::Array(content));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use golem_types::ProfileName;

    fn model() -> CloudModel {
        CloudModel {
            provider: Provider::Anthropic,
            id: "claude-opus-5-6".into(),
            name: "Claude Opus 5.6".into(),
            context: 1_000_000,
            max_output: 128_000,
            thinking: true,
            price: None,
        }
    }

    fn msg(role: Role, text: &str) -> Message {
        Message {
            role,
            content: vec![ContentPart::Text { text: text.into() }],
            tool_calls: vec![],
            tool_call_id: None,
            reasoning: None,
        }
    }

    fn call(id: &str) -> ToolCall {
        ToolCall { id: id.into(), name: "fs_read".into(), arguments: json!({"path": "a"}) }
    }

    #[test]
    fn request_fits_the_sdk_types() {
        let c = ClaudeClient::new("test", model()).unwrap();
        let mut a = msg(Role::Assistant, "Podívám se.");
        a.tool_calls = vec![call("toolu.1"), call("toolu_2")];
        let mut r1 = msg(Role::Tool, "obsah");
        r1.tool_call_id = Some("toolu.1".into());
        let mut r2 = msg(Role::Tool, "obsah 2");
        r2.tool_call_id = Some("toolu_2".into());
        let body = c.body(&ChatRequest {
            messages: vec![
                msg(Role::System, "pravidla"),
                msg(Role::User, "ahoj"),
                a,
                r1,
                msg(Role::User, "připomínka"),
                r2,
            ],
            tools: vec![json!({"type": "function", "function": {"name": "fs_read", "description": "čte", "parameters": {"type": "object"}}})],
            profile: ProfileName("fast".into()),
            slot: Some(0),
            json_schema: None,
        });
        assert_eq!(body["system"][0]["text"], "pravidla");
        assert_eq!(body["output_config"]["effort"], "low");
        assert_eq!(body["fallbacks"], "default");
        let last = body["messages"][2]["content"].as_array().unwrap();
        let kinds: Vec<_> = last.iter().map(|b| b["type"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["tool_result", "tool_result", "text"]);
        assert_eq!(last[0]["tool_use_id"], body["messages"][1]["content"][1]["id"]);
        let p: MessageCreateParams = serde_json::from_value(body.clone()).unwrap();
        let back = serde_json::to_value(&p).unwrap();
        for k in ["system", "messages", "tools", "thinking", "output_config", "fallbacks"] {
            assert_eq!(back[k], body[k], "{k}");
        }
    }

    #[test]
    fn thinking_returns_unchanged_only_with_untouched_message() {
        let replay = Replay::default();
        let raw = json!([
            {"type": "thinking", "thinking": "", "signature": "podpis"},
            {"type": "text", "text": "Podívám se."},
            {"type": "tool_use", "id": "t1", "name": "fs_read", "input": {"path": "a"}},
        ]);
        let out = finish("tool_use", &json!({}), &json!({"content": raw}), &replay);
        assert!(matches!(&out[0], Ok(Delta::ToolCall(c)) if c.id == "t1"));
        let mut a = msg(Role::Assistant, "Podívám se.");
        a.tool_calls = vec![call("t1")];
        let (_, m) = messages(std::slice::from_ref(&a), &replay);
        assert_eq!(m[0]["content"], raw);
        a.content = vec![ContentPart::Text { text: "Zkráceno".into() }];
        let (_, m) = messages(&[a], &replay);
        assert_eq!(m[0]["content"][0]["type"], "text");
    }

    #[test]
    fn refused_and_cut_answers_run_nothing() {
        let r = Replay::default();
        let c = json!({"content": [{"type": "tool_use", "id": "t", "name": "x", "input": {}}]});
        assert!(finish("refusal", &json!({}), &c, &r)[0].is_err());
        assert!(finish("max_tokens", &json!({}), &c, &r).is_empty());
        assert!(r.0.lock().unwrap().raw.is_empty());
        let c = json!({"content": [
            {"type": "thinking", "thinking": "a", "signature": "s"},
            {"type": "tool_use", "id": "old", "name": "x", "input": {}},
            {"type": "fallback"},
            {"type": "tool_use", "id": "new", "name": "x", "input": {}},
        ]});
        let out = finish("tool_use", &json!({}), &c, &r);
        assert!(out.len() == 1 && matches!(&out[0], Ok(Delta::ToolCall(c)) if c.id == "new"));
    }

    #[test]
    fn fallback_only_where_it_exists() {
        for yes in ["claude-opus-5-6", "claude-opus-5", "claude-fable-5-2", "claude-sonnet-5-6"] {
            assert!(has_fallback(yes), "{yes}");
        }
        for no in ["claude-haiku-5-5", "claude-sonnet-5", "claude-opus-4-8", "claude-sonnet-4-6"] {
            assert!(!has_fallback(no), "{no}");
        }
    }
}
