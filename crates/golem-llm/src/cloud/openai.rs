//! OpenAI přes Responses API. GPT-6 Astra volá nástroje jen tudy, `chat/completions` nestačí.
//!
//! `store: false`: konverzace na serveru nezůstává. Přemýšlení se vrací zašifrované a posílá se
//! zpět v původní podobě (`Replay`).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use golem_types::{ContentPart, Message, Role, ToolCall};
use serde_json::{Value, json};

use super::{CloudModel, Meter, Provider, Replay, Tokens, text_of};
use crate::{ChatRequest, Delta, LlmBackend, LlmError, repair_json};

pub const BASE_URL: &str = "https://api.openai.com";

pub struct ResponsesClient {
    http: reqwest::Client,
    base_url: String,
    key: String,
    model: CloudModel,
    effort: String,
    blobs: Option<PathBuf>,
    meter: Option<Arc<dyn Meter>>,
    replay: Replay,
    /// Shrnutí přemýšlení chce ověřenou organizaci; po odmítnutí se o něj přestane žádat.
    summary: Arc<AtomicBool>,
}

fn http() -> Result<reqwest::Client, LlmError> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        // mezi událostmi streamu; dlouhé přemýšlení posílá průběžné události
        .read_timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| LlmError::Connection(e.to_string()))
}

async fn failure(resp: reqwest::Response) -> LlmError {
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    let body = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v.pointer("/error/message").and_then(Value::as_str).map(String::from))
        .unwrap_or(text);
    LlmError::Http { status, body }
}

impl ResponsesClient {
    pub fn new(key: &str, model: CloudModel) -> Result<Self, LlmError> {
        Ok(Self {
            http: http()?,
            base_url: BASE_URL.into(),
            key: key.into(),
            model,
            effort: "medium".into(),
            blobs: None,
            meter: None,
            replay: Replay::default(),
            summary: Arc::new(AtomicBool::new(true)),
        })
    }

    pub fn with_base_url(mut self, url: &str) -> Self {
        self.base_url = url.trim_end_matches('/').into();
        self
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

    /// ID modelů, na které klíč dosáhne. Okno ani cenu API neuvádí, doplní je volající.
    pub async fn models(key: &str, base_url: Option<&str>) -> Result<Vec<String>, LlmError> {
        let resp = http()?
            .get(format!("{}/v1/models", base_url.unwrap_or(BASE_URL).trim_end_matches('/')))
            .bearer_auth(key)
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(|e| LlmError::Connection(e.without_url().to_string()))?;
        if !resp.status().is_success() {
            return Err(failure(resp).await);
        }
        let v: Value = resp.json().await.map_err(|e| LlmError::Protocol(e.to_string()))?;
        Ok(v["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m["id"].as_str().map(String::from))
            .collect())
    }

    fn body(&self, req: &ChatRequest) -> Value {
        let mut body = json!({
            "model": self.model.id,
            "input": input(&req.messages, &self.replay),
            "stream": true,
            "store": false,
            "max_output_tokens": self.model.max_output.min(64_000),
        });
        if self.model.thinking {
            body["include"] = json!(["reasoning.encrypted_content"]);
            body["reasoning"] = json!({"effort": super::effort(&req.profile.0, &self.effort)});
            if self.summary.load(Ordering::Relaxed) {
                body["reasoning"]["summary"] = json!("auto");
            }
        }
        let tools: Vec<Value> = req
            .tools
            .iter()
            .filter_map(super::tool_parts)
            .map(|(name, description, schema)| {
                json!({"type": "function", "name": name, "description": description, "parameters": schema, "strict": false})
            })
            .collect();
        if !tools.is_empty() {
            body["tools"] = Value::Array(tools);
        }
        if let Some(s) = &req.json_schema {
            body["text"] = json!({"format": {
                "type": "json_schema", "name": "output", "schema": super::strict_schema(s), "strict": false,
            }});
        }
        body
    }

    async fn send(&self, body: &Value) -> Result<reqwest::Response, LlmError> {
        let resp = self
            .http
            .post(format!("{}/v1/responses", self.base_url))
            .bearer_auth(&self.key)
            .json(body)
            .send()
            .await
            .map_err(|e| LlmError::Connection(e.without_url().to_string()))?;
        if resp.status().is_success() {
            Ok(resp)
        } else {
            Err(failure(resp).await)
        }
    }
}

fn input(history: &[Message], replay: &Replay) -> Vec<Value> {
    let mut out = Vec::new();
    for m in history {
        match m.role {
            // „developer“ je systémová role modelů, které přemýšlí
            Role::System => out.push(json!({"role": "developer", "content": text_of(m)})),
            Role::User => out.push(json!({"role": "user", "content": parts(&m.content)})),
            Role::Assistant => match replay.get(m) {
                Some(Value::Array(raw)) => out.extend(raw),
                _ => {
                    let text = text_of(m);
                    if !text.trim().is_empty() {
                        out.push(json!({"role": "assistant", "content": text}));
                    }
                    out.extend(m.tool_calls.iter().map(|c| {
                        json!({"type": "function_call", "call_id": c.id, "name": c.name, "arguments": c.arguments.to_string()})
                    }));
                }
            },
            Role::Tool => {
                let images = m.content.iter().any(|p| matches!(p, ContentPart::Image { .. }));
                out.push(json!({
                    "type": "function_call_output",
                    "call_id": m.tool_call_id,
                    "output": if images { parts(&m.content) } else { json!(text_of(m)) },
                }));
            }
        }
    }
    out
}

fn parts(content: &[ContentPart]) -> Value {
    content
        .iter()
        .filter_map(|p| match p {
            ContentPart::Image { blob, .. } => Some(json!({"type": "input_image", "image_url": blob})),
            p => crate::openai::part_to_text(p).map(|t| json!({"type": "input_text", "text": t})),
        })
        .collect()
}

/// Skládá události streamu na `Delta`.
#[derive(Default)]
struct Decoder {
    buf: Vec<u8>,
    items: Vec<Value>,
    done: bool,
    used: Option<Tokens>,
}

impl Decoder {
    fn feed(&mut self, bytes: &[u8]) -> Vec<Result<Delta, LlmError>> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            if let Some(data) = line.trim_end().strip_prefix("data:")
                && !self.done
                && let Ok(v) = serde_json::from_str::<Value>(data.trim())
            {
                self.event(&v, &mut out);
            }
        }
        out
    }

    fn event(&mut self, v: &Value, out: &mut Vec<Result<Delta, LlmError>>) {
        let text = |k: &str| v[k].as_str().unwrap_or("").to_string();
        match v["type"].as_str().unwrap_or("") {
            "response.output_text.delta" | "response.refusal.delta" => {
                out.push(Ok(Delta::Text(text("delta"))));
            }
            "response.reasoning_summary_text.delta" => {
                out.push(Ok(Delta::Reasoning(text("delta"))));
            }
            // odstavce shrnutí přichází zvlášť
            "response.reasoning_summary_part.done" => out.push(Ok(Delta::Reasoning("\n\n".into()))),
            "response.output_item.done" => self.items.push(v["item"].clone()),
            "response.completed" | "response.incomplete" => {
                self.done = true;
                let r = &v["response"];
                let u = &r["usage"];
                let n = |p: &str| u.pointer(p).and_then(Value::as_u64).unwrap_or(0);
                let (cached, written) = (
                    n("/input_tokens_details/cached_tokens"),
                    n("/input_tokens_details/cache_write_tokens"),
                );
                self.used = Some(Tokens {
                    input: n("/input_tokens").saturating_sub(cached + written),
                    cache_read: cached,
                    cache_write: written,
                    output: n("/output_tokens"),
                });
                let cut = r["status"] == "incomplete";
                if cut && r.pointer("/incomplete_details/reason") == Some(&json!("content_filter")) {
                    out.push(Err(LlmError::Config("OpenAI odpověď zastavil filtr obsahu.".into())));
                    return;
                }
                let mut calls = false;
                if !cut {
                    for item in self.items.iter().filter(|i| i["type"] == "function_call") {
                        calls = true;
                        let (name, raw) = (
                            item["name"].as_str().unwrap_or(""),
                            item["arguments"].as_str().unwrap_or("{}"),
                        );
                        match repair_json(if raw.trim().is_empty() { "{}" } else { raw }) {
                            Some(a) if a.is_object() => out.push(Ok(Delta::ToolCall(ToolCall {
                                id: item["call_id"].as_str().unwrap_or("").into(),
                                name: name.into(),
                                arguments: a,
                            }))),
                            _ => out.push(Err(LlmError::InvalidToolCall(format!("{name}: {raw}")))),
                        }
                    }
                }
                out.push(Ok(Delta::Finish(
                    if cut {
                        "length"
                    } else if calls {
                        "tool_calls"
                    } else {
                        "stop"
                    }
                    .into(),
                )));
            }
            "response.failed" | "error" => {
                self.done = true;
                let e = if v["error"].is_object() { &v["error"] } else { &v["response"]["error"] };
                let e = if e.is_object() { e } else { v };
                let body = e["message"].as_str().unwrap_or("neznámá chyba").to_string();
                let status = match e["code"].as_str().unwrap_or("") {
                    "rate_limit_exceeded" => 429,
                    "server_error" => 503,
                    _ => 400,
                };
                out.push(Err(LlmError::Http { status, body }));
            }
            _ => {}
        }
    }

    /// Původní podoba odpovědi pro další kolo.
    fn remember(&self, replay: &Replay) {
        let text: String = self
            .items
            .iter()
            .filter(|i| i["type"] == "message")
            .flat_map(|i| i["content"].as_array().into_iter().flatten())
            .filter_map(|c| c["text"].as_str().or_else(|| c["refusal"].as_str()))
            .collect();
        let calls = self
            .items
            .iter()
            .filter(|i| i["type"] == "function_call")
            .filter_map(|i| i["call_id"].as_str());
        if !self.items.is_empty() {
            replay.put(&text, calls, Value::Array(self.items.clone()));
        }
    }
}

#[async_trait]
impl LlmBackend for ResponsesClient {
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
        let started = Instant::now();
        let mut resp = self.send(&self.body(&req)).await;
        if let Err(LlmError::Http { status: 400 | 403, body }) = &resp
            && body.contains("summar")
            && self.summary.swap(false, Ordering::Relaxed)
        {
            resp = self.send(&self.body(&req)).await;
        }
        let mut bytes = resp?.bytes_stream();

        let (tx, rx) = tokio::sync::mpsc::channel::<Result<Delta, LlmError>>(64);
        let (model, meter, replay) = (self.model.clone(), self.meter.clone(), self.replay.clone());
        // spotřeba přijde až na konci; u přerušené odpovědi se počítá odhadem ze znaků
        let sent = serde_json::to_string(&req.messages).map_or(0, |s| s.len() as u64 / 4);
        tokio::spawn(async move {
            let mut dec = Decoder::default();
            let mut chars = 0u64;
            let partial = |chars: u64| {
                if let Some(m) = &meter {
                    m.record(&model, Tokens { input: sent, output: chars / 3, ..Default::default() });
                }
            };
            while !dec.done {
                let chunk = tokio::select! {
                    _ = tx.closed() => return partial(chars),
                    c = bytes.next() => c,
                };
                let deltas = match chunk {
                    Some(Ok(b)) => dec.feed(&b),
                    Some(Err(e)) => vec![Err(LlmError::Connection(e.without_url().to_string()))],
                    None => vec![Err(LlmError::Connection("stream skončil předčasně".into()))],
                };
                for d in deltas {
                    if let Ok(Delta::Text(t) | Delta::Reasoning(t)) = &d {
                        chars += t.len() as u64;
                    }
                    let failed = d.is_err();
                    if let Ok(Delta::Finish(_)) = &d
                        && let Some(t) = dec.used
                    {
                        let _ = tx.send(Ok(Delta::Usage(t.usage(started.elapsed().as_secs_f32())))).await;
                    }
                    if tx.send(d).await.is_err() && !dec.done {
                        return partial(chars);
                    }
                    if failed && !dec.done {
                        return partial(chars);
                    }
                }
            }
            if let Some(t) = dec.used {
                if let Some(m) = &meter {
                    m.record(&model, t);
                }
                dec.remember(&replay);
            }
            let _ = tx.send(Ok(Delta::Done)).await;
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|d| (d, rx)) }).boxed())
    }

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
        Ok(text.chars().count().div_ceil(3))
    }
}

/// Model podle ID: konverzační řady GPT-5 a novější, bez obrazových, zvukových a hledacích variant.
pub fn is_chat_model(id: &str) -> bool {
    let major = id
        .strip_prefix("gpt-")
        .and_then(|r| r.split(['-', '.']).next())
        .and_then(|n| n.parse::<u32>().ok());
    let special = ["image", "audio", "realtime", "transcribe", "tts", "search", "live", "codex"];
    // snímky s datem (…-2026-04-30) jen opakují tutéž řadu
    let dated = id
        .rsplit('-')
        .take(3)
        .all(|p| p.len() >= 2 && p.bytes().all(|b| b.is_ascii_digit()));
    major.is_some_and(|m| m >= 5) && !dated && !special.iter().any(|s| id.contains(s))
}

/// Název do výběru: `gpt-6.3-astra` → „GPT-6.3 Astra“.
pub fn display_name(id: &str) -> String {
    let mut words = id.split('-');
    let head = words.next().unwrap_or("").to_uppercase();
    let version = words.next().unwrap_or("");
    let rest: Vec<String> = words
        .map(|w| {
            let mut c = w.chars();
            c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
        })
        .collect();
    format!("{head}-{version} {}", rest.join(" ")).trim().to_string()
}

pub fn unknown_model(id: &str) -> CloudModel {
    CloudModel {
        provider: Provider::Openai,
        id: id.into(),
        name: display_name(id),
        context: 272_000,
        max_output: 64_000,
        thinking: true,
        price: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(events: &[Value]) -> (Vec<Result<Delta, LlmError>>, Decoder) {
        let mut d = Decoder::default();
        let sse: String = events.iter().map(|e| format!("event: x\ndata: {e}\n\n")).collect();
        let mut out = Vec::new();
        for chunk in sse.as_bytes().chunks(7) {
            out.extend(d.feed(chunk));
        }
        (out, d)
    }

    #[test]
    fn stream_gives_text_calls_and_raw_items_for_replay() {
        let items = [
            json!({"type": "reasoning", "id": "rs", "encrypted_content": "tajné", "summary": []}),
            json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Čtu."}]}),
            json!({"type": "function_call", "id": "fc", "call_id": "c1", "name": "fs_read", "arguments": "{\"path\":\"a\"}"}),
        ];
        let mut ev = vec![json!({"type": "response.output_text.delta", "delta": "Čtu."})];
        ev.extend(items.iter().map(|i| json!({"type": "response.output_item.done", "item": i})));
        ev.push(json!({"type": "response.completed", "response": {"status": "completed", "usage": {
            "input_tokens": 100, "input_tokens_details": {"cached_tokens": 60}, "output_tokens": 9}}}));
        let (out, dec) = run(&ev);
        assert!(matches!(&out[0], Ok(Delta::Text(t)) if t == "Čtu."));
        assert!(matches!(&out[1], Ok(Delta::ToolCall(c)) if c.id == "c1" && c.arguments["path"] == "a"));
        assert!(matches!(&out[2], Ok(Delta::Finish(f)) if f == "tool_calls"));
        assert_eq!(dec.used, Some(Tokens { input: 40, cache_read: 60, cache_write: 0, output: 9 }));
        let replay = Replay::default();
        dec.remember(&replay);
        let m = Message {
            role: Role::Assistant,
            content: vec![ContentPart::Text { text: "Čtu.".into() }],
            tool_calls: vec![ToolCall { id: "c1".into(), name: "fs_read".into(), arguments: json!({"path": "a"}) }],
            tool_call_id: None,
            reasoning: None,
        };
        assert_eq!(input(&[m], &replay), items);
    }

    #[test]
    fn cut_answer_runs_nothing_and_failure_is_reported() {
        let (out, _) = run(&[
            json!({"type": "response.output_item.done", "item": {"type": "function_call", "call_id": "c", "name": "x", "arguments": "{"}}),
            json!({"type": "response.incomplete", "response": {"status": "incomplete", "incomplete_details": {"reason": "max_output_tokens"}}}),
        ]);
        assert!(out.len() == 1 && matches!(&out[0], Ok(Delta::Finish(f)) if f == "length"));
        let (out, _) = run(&[json!({"type": "response.failed", "response": {"error": {"code": "rate_limit_exceeded", "message": "pomalu"}}})]);
        assert!(out[0].as_ref().is_err_and(|e| e.is_transient()));
    }

    #[test]
    fn only_chat_models_are_offered() {
        for yes in ["gpt-6-astra", "gpt-6.3-astra", "gpt-5.5", "gpt-6-luna"] {
            assert!(is_chat_model(yes), "{yes}");
        }
        for no in ["gpt-4o", "gpt-image-2", "gpt-5-search-api", "gpt-6-astra-2026-04-30", "text-embedding-3", "gpt-5-codex"] {
            assert!(!is_chat_model(no), "{no}");
        }
        assert_eq!(display_name("gpt-6.3-astra"), "GPT-6.3 Astra");
        assert_eq!(display_name("gpt-5.5"), "GPT-5.5");
    }
}
