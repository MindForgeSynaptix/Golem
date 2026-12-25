//! OpenAI-kompatibilní klient se streamingem (llama-server, Strata, cloud) – docs/03 kap. 4 a 8,
//! docs/13 kap. 4a.
//!
//! - `build_body`: požadavek + profil → JSON pro `POST /v1/chat/completions`.
//! - `SseDecoder`: čistý (bez sítě) dekodér SSE streamu na `Delta` – testovatelný na nahraných datech.
//! - `OpenAiClient`: HTTP klient (`reqwest`), implementuje `LlmBackend`.
//!
//! Zrušení generování = zahození streamu: spojení se zavře a llama-server generování ukončí.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use golem_types::{ContentPart, Message, Role, ToolCall};
use serde_json::{Value, json};

use crate::scripts::ForeignTokens;
use crate::{
    ChatRequest, Delta, Gate, GateWait, LlmBackend, LlmError, SamplingProfile, Usage, repair_json,
};

/// Načte `[llm.profiles.*]` a společný `[llm] block_foreign_script` z textu `config/golem.toml`.
pub fn profiles_from_toml(config_text: &str) -> Result<HashMap<String, SamplingProfile>, LlmError> {
    #[derive(serde::Deserialize)]
    struct Root {
        llm: Llm,
    }
    #[derive(serde::Deserialize)]
    struct Llm {
        block_foreign_script: Option<bool>,
        #[serde(default)]
        profiles: HashMap<String, SamplingProfile>,
    }
    let mut root: Root =
        toml::from_str(config_text).map_err(|e| LlmError::Config(format!("profily: {e}")))?;
    for p in root.llm.profiles.values_mut() {
        p.block_foreign_script = root.llm.block_foreign_script.unwrap_or(false);
    }
    Ok(root.llm.profiles)
}

fn role_str(role: Role) -> &'static str {
    match role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    }
}

pub(crate) fn part_to_text(part: &ContentPart) -> Option<String> {
    match part {
        ContentPart::Text { text } => Some(text.clone()),
        ContentPart::BlobRef { blob, preview } => Some(format!("[{blob}] {preview}")),
        ContentPart::Image { .. } => None,
    }
}

/// Obsah zprávy: čistý text jako řetězec (nejlepší pro prefix cache), jinak pole částí.
fn content_value(content: &[ContentPart]) -> Result<Value, LlmError> {
    if content
        .iter()
        .all(|p| !matches!(p, ContentPart::Image { .. }))
    {
        let text: Vec<String> = content.iter().filter_map(part_to_text).collect();
        return Ok(Value::String(text.join("\n")));
    }
    let mut parts = Vec::new();
    for part in content {
        match part {
            ContentPart::Image { blob, mime } => {
                // bloby předem nahradí `inline_images`
                let url = if blob.starts_with("data:") || blob.starts_with("http") {
                    blob.clone()
                } else {
                    return Err(LlmError::Config(format!(
                        "obrázek {blob} ({mime}): klient nemá úložiště blobů, použij data: URL"
                    )));
                };
                parts.push(json!({"type": "image_url", "image_url": {"url": url}}));
            }
            other => {
                if let Some(text) = part_to_text(other) {
                    parts.push(json!({"type": "text", "text": text}));
                }
            }
        }
    }
    Ok(Value::Array(parts))
}

/// Obrázky `b3:…` z úložiště blobů → data URL. Smazaný blob nahradí poznámka, historie jde dál.
pub(crate) fn inline_images(messages: &mut [Message], root: &std::path::Path) {
    use base64::Engine;
    for part in messages.iter_mut().flat_map(|m| m.content.iter_mut()) {
        let ContentPart::Image { blob, mime } = part else {
            continue;
        };
        let Some(hex) = blob.strip_prefix("b3:") else {
            continue;
        };
        let valid = hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit());
        let data = valid
            .then(|| std::fs::read(root.join(&hex[..2]).join(&hex[2..4]).join(hex)).ok())
            .flatten();
        *part = match data {
            Some(d) => {
                let b64 = base64::engine::general_purpose::STANDARD.encode(d);
                ContentPart::Image {
                    blob: format!("data:{mime};base64,{b64}"),
                    mime: mime.clone(),
                }
            }
            None => ContentPart::Text {
                text: "[obrázek už není uložený]".into(),
            },
        };
    }
}

pub fn messages_to_openai(messages: &[Message]) -> Result<Vec<Value>, LlmError> {
    messages
        .iter()
        .map(|m| {
            let mut obj = json!({
                "role": role_str(m.role),
                "content": content_value(&m.content)?,
            });
            if let Some(reasoning) = &m.reasoning {
                // Qwen4 `preserve_thinking`: šablona vloží uvažování zpět do historie.
                obj["reasoning_content"] = Value::String(reasoning.clone());
            }
            if !m.tool_calls.is_empty() {
                obj["tool_calls"] = m
                    .tool_calls
                    .iter()
                    .map(|c| {
                        json!({
                            "id": c.id,
                            "type": "function",
                            "function": {"name": c.name, "arguments": c.arguments.to_string()},
                        })
                    })
                    .collect();
            }
            if let Some(id) = &m.tool_call_id {
                obj["tool_call_id"] = Value::String(id.clone());
            }
            Ok(obj)
        })
        .collect()
}

/// Tělo `POST /v1/chat/completions`. Profil se posílá celý v každém požadavku
/// (přepnutí profilu nic nenačítá a nemění prefix promptu).
pub fn build_body(
    req: &ChatRequest,
    profile: &SamplingProfile,
    model: Option<&str>,
) -> Result<Value, LlmError> {
    let mut body = json!({
        "messages": messages_to_openai(&req.messages)?,
        "stream": true,
        "stream_options": {"include_usage": true},
        "cache_prompt": true,
        "temperature": profile.temperature,
        "top_p": profile.top_p,
        "top_k": profile.top_k,
        "min_p": profile.min_p,
        "presence_penalty": profile.presence_penalty,
    });
    if let Some(model) = model {
        body["model"] = Value::String(model.to_string());
    }
    if let Some(max) = profile.max_tokens {
        body["max_tokens"] = json!(max);
    }
    if let Some(n) = profile.thinking_budget {
        body["thinking_budget_tokens"] = json!(n);
    }
    if !profile.stop.is_empty() {
        body["stop"] = json!(profile.stop);
    }
    if !profile.chat_template_kwargs.is_empty() {
        body["chat_template_kwargs"] = Value::Object(profile.chat_template_kwargs.clone());
    }
    if !req.tools.is_empty() {
        body["tools"] = Value::Array(req.tools.clone());
    }
    if let Some(slot) = req.slot {
        body["id_slot"] = json!(slot);
    }
    if let Some(schema) = &req.json_schema {
        body["response_format"] = json!({
            "type": "json_schema",
            "json_schema": {"name": "output", "schema": schema},
        });
    }
    Ok(body)
}

#[derive(Default)]
struct PartialCall {
    id: Option<String>,
    name: String,
    arguments: String,
}

/// Dekodér SSE streamu `chat/completions` na `Delta`.
/// Bajty mohou přijít rozsekané kdekoli (i uprostřed UTF-8 znaku nebo řádku).
#[derive(Default)]
pub struct SseDecoder {
    buf: Vec<u8>,
    calls: BTreeMap<u64, PartialCall>,
    usage: Option<Usage>,
    finish_reason: Option<String>,
    done: bool,
    progress: Option<(u32, u32)>,
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    /// Poslední nevyzvednutý postup čtení promptu: (přečteno, celkem) bez toho, co už bylo v cache.
    pub fn take_progress(&mut self) -> Option<(u32, u32)> {
        self.progress.take()
    }

    /// Zpracuje další kus bajtů, vrátí hotové delty.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Result<Delta, LlmError>> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            self.line(line.trim_end_matches(['\r', '\n']), &mut out);
        }
        out
    }

    /// Konec spojení. Bez `[DONE]` i bez `finish_reason` jde o přerušený stream.
    pub fn end(&mut self) -> Vec<Result<Delta, LlmError>> {
        let mut out = Vec::new();
        if !self.buf.is_empty() {
            let rest = std::mem::take(&mut self.buf);
            let line = String::from_utf8_lossy(&rest).to_string();
            self.line(line.trim_end(), &mut out);
        }
        if !self.done {
            if self.finish_reason.is_some() {
                self.finish(&mut out);
            } else {
                self.done = true;
                out.push(Err(LlmError::Connection("stream skončil předčasně".into())));
            }
        }
        out
    }

    fn line(&mut self, line: &str, out: &mut Vec<Result<Delta, LlmError>>) {
        if self.done || line.is_empty() || line.starts_with(':') {
            return;
        }
        let Some(data) = line
            .strip_prefix("data:")
            .or_else(|| line.strip_prefix("error:"))
        else {
            return; // event:, id:, retry: – nepoužíváme
        };
        let data = data.trim();
        if data == "[DONE]" {
            self.finish(out);
            return;
        }
        let chunk: Value = match serde_json::from_str(data) {
            Ok(v) => v,
            Err(e) => {
                out.push(Err(LlmError::Protocol(format!("nevalidní SSE JSON: {e}"))));
                return;
            }
        };
        if let Some(err) = chunk.get("error") {
            let status = err.get("code").and_then(Value::as_u64).unwrap_or(500) as u16;
            let body = err
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| err.to_string());
            self.done = true;
            out.push(Err(LlmError::Http { status, body }));
            return;
        }
        self.read_usage(&chunk);
        if let Some(p) = chunk.get("prompt_progress") {
            let n = |k: &str| p.get(k).and_then(Value::as_u64).unwrap_or(0);
            let (total, cached, done) = (n("total"), n("cache"), n("processed"));
            self.progress = Some((done.saturating_sub(cached) as u32, total.saturating_sub(cached) as u32));
        }
        let Some(choice) = chunk.get("choices").and_then(|c| c.get(0)) else {
            return;
        };
        if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
            self.finish_reason = Some(reason.to_string());
        }
        let Some(delta) = choice.get("delta") else {
            return;
        };
        if let Some(r) = delta.get("reasoning_content").and_then(Value::as_str)
            && !r.is_empty()
        {
            out.push(Ok(Delta::Reasoning(r.to_string())));
        }
        if let Some(t) = delta.get("content").and_then(Value::as_str)
            && !t.is_empty()
        {
            out.push(Ok(Delta::Text(t.to_string())));
        }
        if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for (pos, call) in calls.iter().enumerate() {
                let index = call
                    .get("index")
                    .and_then(Value::as_u64)
                    .unwrap_or(pos as u64);
                let entry = self.calls.entry(index).or_default();
                if let Some(id) = call.get("id").and_then(Value::as_str) {
                    entry.id = Some(id.to_string());
                }
                if let Some(f) = call.get("function") {
                    if let Some(name) = f.get("name").and_then(Value::as_str) {
                        entry.name.push_str(name);
                    }
                    if let Some(args) = f.get("arguments").and_then(Value::as_str) {
                        entry.arguments.push_str(args);
                    }
                }
            }
        }
    }

    /// llama-server posílá `timings` (rychlost, cache), OpenAI `usage`; slučujeme obojí.
    fn read_usage(&mut self, chunk: &Value) {
        let usage = chunk.get("usage").filter(|u| u.is_object());
        let timings = chunk.get("timings").filter(|t| t.is_object());
        if usage.is_none() && timings.is_none() {
            return;
        }
        let u = self.usage.get_or_insert_with(Usage::default);
        let num = |v: Option<&Value>| v.and_then(Value::as_f64);
        if let Some(usage) = usage {
            if let Some(n) = num(usage.get("prompt_tokens")) {
                u.prompt_tokens = n as u32;
            }
            if let Some(n) = num(usage.get("completion_tokens")) {
                u.completion_tokens = n as u32;
            }
            if let Some(n) = num(usage.pointer("/prompt_tokens_details/cached_tokens")) {
                u.cached_tokens = n as u32;
            }
        }
        if let Some(t) = timings {
            if let Some(n) = num(t.get("cache_n")) {
                u.cached_tokens = n as u32;
            }
            if let Some(n) = num(t.get("prompt_per_second")) {
                u.prefill_tok_s = n as f32;
            }
            if let Some(n) = num(t.get("predicted_per_second")) {
                u.gen_tok_s = n as f32;
            }
            if u.completion_tokens == 0
                && let Some(n) = num(t.get("predicted_n"))
            {
                u.completion_tokens = n as u32;
            }
        }
    }

    fn finish(&mut self, out: &mut Vec<Result<Delta, LlmError>>) {
        if self.done {
            return;
        }
        self.done = true;
        for (index, call) in std::mem::take(&mut self.calls) {
            let raw = call.arguments.trim();
            let parsed = if raw.is_empty() {
                Some(json!({}))
            } else {
                repair_json(raw)
            };
            match parsed {
                Some(arguments) if arguments.is_object() => {
                    out.push(Ok(Delta::ToolCall(ToolCall {
                        id: call.id.unwrap_or_else(|| format!("call_{index}")),
                        name: call.name,
                        arguments,
                    })))
                }
                _ => out.push(Err(LlmError::InvalidToolCall(format!(
                    "{}: {}",
                    call.name, call.arguments
                )))),
            }
        }
        if let Some(usage) = self.usage.take() {
            out.push(Ok(Delta::Usage(usage)));
        }
        if let Some(reason) = self.finish_reason.take() {
            out.push(Ok(Delta::Finish(reason)));
        }
        out.push(Ok(Delta::Done));
    }
}

/// Komu hlásit postup čtení promptu: (přečteno, celkem) tokenů.
pub type OnProgress = Arc<dyn Fn(u32, u32) + Send + Sync>;

/// Klient OpenAI-kompatibilního serveru (`base_url` bez `/v1`, např. `http://127.0.0.1:7701`).
pub struct OpenAiClient {
    name: String,
    base_url: String,
    model: Option<String>,
    api_key: Option<String>,
    profiles: HashMap<String, SamplingProfile>,
    http: reqwest::Client,
    /// Úložiště blobů s obrázky ze zpráv.
    blobs: Option<std::path::PathBuf>,
    gate: Option<Arc<dyn Gate>>,
    progress: Option<OnProgress>,
    /// Cizí tokeny načteného modelu a soubor, ze kterého jsou.
    foreign: std::sync::Mutex<Option<(String, Arc<ForeignTokens>)>>,
}

impl OpenAiClient {
    pub fn new(
        name: impl Into<String>,
        base_url: impl Into<String>,
        profiles: HashMap<String, SamplingProfile>,
    ) -> Result<Self, LlmError> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| LlmError::Connection(e.to_string()))?;
        Ok(Self {
            name: name.into(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            model: None,
            api_key: None,
            profiles,
            http,
            blobs: None,
            gate: None,
            progress: None,
            foreign: std::sync::Mutex::default(),
        })
    }

    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    pub fn with_api_key(mut self, key: impl Into<String>) -> Self {
        self.api_key = Some(key.into());
        self
    }

    pub fn with_blobs(mut self, root: impl Into<std::path::PathBuf>) -> Self {
        self.blobs = Some(root.into());
        self
    }

    /// Když server neodpovídá, počká na model odložený GPU arbitrem.
    pub fn with_gate(mut self, gate: Arc<dyn Gate>) -> Self {
        self.gate = Some(gate);
        self
    }

    /// Hlásí postup čtení promptu ve slotu 0 (rozhovor s uživatelem).
    pub fn with_progress(mut self, progress: OnProgress) -> Self {
        self.progress = Some(progress);
        self
    }

    /// Čekání na odložený model; `true` = je zpátky.
    pub async fn wait_ready(&self) -> Result<bool, LlmError> {
        match &self.gate {
            None => Ok(false),
            Some(g) => match g.wait().await {
                GateWait::Ready => Ok(true),
                GateWait::NotPaused => Ok(false),
                GateWait::GaveUp(why) => Err(LlmError::Busy(why)),
            },
        }
    }

    /// Odešle požadavek; nedostupný server zkusí jednou znovu, když byl model odložený.
    async fn send(&self, path: &str, body: &Value) -> Result<reqwest::Response, LlmError> {
        let mut retried = false;
        loop {
            let r = self.post(path).json(body).send().await;
            let down = match &r {
                Ok(r) => r.status().as_u16() == 503,
                Err(e) => e.is_connect(),
            };
            if down && !retried && self.wait_ready().await? {
                retried = true;
                continue;
            }
            return r.map_err(|e| LlmError::Connection(e.to_string()));
        }
    }

    pub fn profile(&self, name: &str) -> Option<&SamplingProfile> {
        self.profiles.get(name)
    }

    fn post(&self, path: &str) -> reqwest::RequestBuilder {
        let rb = self.http.post(format!("{}{path}", self.base_url));
        match &self.api_key {
            Some(key) => rb.bearer_auth(key),
            None => rb,
        }
    }

    /// `GET /health` – supervisor démona a čekání na načtení modelu.
    pub async fn health(&self) -> Result<bool, LlmError> {
        let resp = self
            .http
            .get(format!("{}/health", self.base_url))
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .map_err(|e| LlmError::Connection(e.to_string()))?;
        Ok(resp.status().is_success())
    }

    /// Soubor načteného modelu bez cesty (`GET /props`). `None` = server ho neuvádí.
    pub async fn model_name(&self) -> Option<String> {
        let path = self.model_path().await?;
        path.rsplit(['/', '\\']).next().map(String::from)
    }

    async fn model_path(&self) -> Option<String> {
        let resp = self
            .http
            .get(format!("{}/props", self.base_url))
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .ok()?;
        let v: Value = resp.json().await.ok()?;
        v.get("model_path")?.as_str().map(String::from)
    }

    /// Cizí tokeny modelu, který server právě má. `None` = server neběží tady nebo soubor nejde
    /// přečíst; odpověď se pak generuje bez zákazu.
    async fn foreign_tokens(&self) -> Option<Arc<ForeignTokens>> {
        let path = self.model_path().await?;
        if let Some((p, t)) = &*self.foreign.lock().ok()?
            && *p == path
        {
            return Some(t.clone());
        }
        let file = std::path::PathBuf::from(&path);
        let tokens = tokio::task::spawn_blocking(move || ForeignTokens::from_gguf(&file).ok())
            .await
            .ok()??;
        let tokens = Arc::new(tokens);
        *self.foreign.lock().ok()? = Some((path, tokens.clone()));
        Some(tokens)
    }

    /// `GET /props` (llama-server): skutečné okno slotu a počet slotů. `None` = server to neuvádí.
    pub async fn slot_info(&self) -> Result<(Option<u32>, Option<u32>), LlmError> {
        let resp = self
            .http
            .get(format!("{}/props", self.base_url))
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .map_err(|e| LlmError::Connection(e.to_string()))?;
        if !resp.status().is_success() {
            return Ok((None, None));
        }
        let v: Value = resp
            .json()
            .await
            .map_err(|e| LlmError::Protocol(e.to_string()))?;
        let n_ctx = v
            .pointer("/default_generation_settings/n_ctx")
            .or_else(|| v.get("n_ctx"))
            .and_then(Value::as_u64)
            .map(|n| n as u32);
        let slots = v
            .get("total_slots")
            .and_then(Value::as_u64)
            .map(|n| n as u32);
        Ok((n_ctx, slots))
    }

    /// Model si do slotu přečte prompt požadavku, ale nic nenapíše; skutečný požadavek pak čte
    /// jen zbytek. Skončí za posledním výskytem `upto` (zpráva, která se teprve říká).
    /// Vrací počet nově přečtených tokenů; `None` = `upto` v promptu není.
    pub async fn prefill(&self, req: &ChatRequest, upto: &str) -> Result<Option<u64>, LlmError> {
        let profile = self
            .profiles
            .get(&req.profile.0)
            .ok_or_else(|| LlmError::Config(format!("neznámý profil {}", req.profile.0)))?;
        let body = build_body(req, profile, self.model.as_deref())?;
        let v = self.post_json("/apply-template", body).await?;
        let prompt = v["prompt"]
            .as_str()
            .ok_or_else(|| LlmError::Protocol("odpověď /apply-template bez pole prompt".into()))?;
        let Some(at) = prompt.rfind(upto) else {
            return Ok(None);
        };
        let prompt = &prompt[..at + upto.len()];
        let mut body = json!({"prompt": prompt, "n_predict": 0, "cache_prompt": true});
        if let Some(slot) = req.slot {
            body["id_slot"] = json!(slot);
        }
        let v = self.post_json("/completion", body).await?;
        Ok(Some(v["timings"]["prompt_n"].as_u64().unwrap_or(0)))
    }

    async fn post_json(&self, path: &str, body: Value) -> Result<Value, LlmError> {
        let resp = self.send(path, &body).await?;
        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|e| LlmError::Connection(e.to_string()))?;
        if !status.is_success() {
            return Err(LlmError::Http {
                status: status.as_u16(),
                body: text,
            });
        }
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|e| LlmError::Protocol(e.to_string()))
    }
}

#[async_trait]
impl LlmBackend for OpenAiClient {
    fn name(&self) -> &str {
        &self.name
    }

    async fn chat_stream(
        &self,
        mut req: ChatRequest,
    ) -> Result<BoxStream<'static, Result<Delta, LlmError>>, LlmError> {
        if let Some(root) = &self.blobs {
            inline_images(&mut req.messages, root);
        }
        let profile = self
            .profiles
            .get(&req.profile.0)
            .ok_or_else(|| LlmError::Config(format!("neznámý profil {}", req.profile.0)))?;
        let mut body = build_body(&req, profile, self.model.as_deref())?;
        if profile.block_foreign_script
            && let Some(tokens) = self.foreign_tokens().await
        {
            let ban = tokens.banned(&req.messages);
            if !ban.is_empty() {
                body["logit_bias"] = ban.into_iter().map(|id| json!([id, false])).collect();
            }
        }
        let progress = self.progress.clone().filter(|_| req.slot == Some(0));
        if progress.is_some() {
            body["return_progress"] = json!(true);
        }
        let resp = self.send("/v1/chat/completions", &body).await?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(LlmError::Http {
                status: status.as_u16(),
                body,
            });
        }

        struct State {
            bytes: BoxStream<'static, reqwest::Result<bytes::Bytes>>,
            decoder: SseDecoder,
            queue: VecDeque<Result<Delta, LlmError>>,
            ended: bool,
            progress: Option<OnProgress>,
        }
        let state = State {
            bytes: resp.bytes_stream().boxed(),
            decoder: SseDecoder::new(),
            queue: VecDeque::new(),
            ended: false,
            progress,
        };
        let stream = futures::stream::unfold(state, |mut st| async move {
            loop {
                if let Some(item) = st.queue.pop_front() {
                    return Some((item, st));
                }
                if st.ended {
                    return None;
                }
                match st.bytes.next().await {
                    Some(Ok(chunk)) => {
                        st.queue.extend(st.decoder.feed(&chunk));
                        if let (Some((done, total)), Some(tell)) = (st.decoder.take_progress(), &st.progress) {
                            tell(done, total);
                        }
                        // Po [DONE] už nic nečteme – stream skončí, i když server drží spojení.
                        st.ended = st.decoder.is_done();
                    }
                    Some(Err(e)) => {
                        st.queue.push_back(Err(LlmError::Connection(e.to_string())));
                        st.ended = true;
                    }
                    None => {
                        st.queue.extend(st.decoder.end());
                        st.ended = true;
                    }
                }
            }
        });
        Ok(stream.boxed())
    }

    async fn slot_save(&self, slot: u32, file: &str) -> Result<(), LlmError> {
        self.post_json(
            &format!("/slots/{slot}?action=save"),
            json!({"filename": file}),
        )
        .await
        .map(|_| ())
    }

    async fn slot_restore(&self, slot: u32, file: &str) -> Result<(), LlmError> {
        self.post_json(
            &format!("/slots/{slot}?action=restore"),
            json!({"filename": file}),
        )
        .await
        .map(|_| ())
    }

    async fn tokenize_count(&self, text: &str) -> Result<usize, LlmError> {
        let v = self
            .post_json("/tokenize", json!({"content": text}))
            .await?;
        v.get("tokens")
            .and_then(Value::as_array)
            .map(Vec::len)
            .ok_or_else(|| LlmError::Protocol("odpověď /tokenize bez pole tokens".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use golem_types::ProfileName;

    fn collect(dec: &mut SseDecoder, input: &[u8], split_every: usize) -> Vec<Delta> {
        let mut out = Vec::new();
        for chunk in input.chunks(split_every) {
            out.extend(dec.feed(chunk));
        }
        out.extend(dec.end());
        out.into_iter().map(|r| r.unwrap()).collect()
    }

    const TEXT_STREAM: &str = concat!(
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":null}}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"Hmm\"}}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hlavní město je \"}}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Praha – čeština ✓\"}}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"finish_reason\":\"stop\",\"delta\":{}}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":20,\"completion_tokens\":7},",
        "\"timings\":{\"cache_n\":12,\"prompt_per_second\":250.5,\"predicted_per_second\":14.0}}\n\n",
        "data: [DONE]\n\n",
    );

    #[test]
    fn blob_images_become_data_urls() {
        let root = std::env::temp_dir().join(format!("golem-llm-bloby-{}", std::process::id()));
        let hex = format!("{:064x}", 0xabcdu32);
        let dir = root.join(&hex[..2]).join(&hex[2..4]);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(&hex), b"png").unwrap();
        let image = |blob: String| ContentPart::Image {
            blob,
            mime: "image/png".into(),
        };
        let mut m = vec![Message {
            role: Role::User,
            content: vec![
                image(format!("b3:{hex}")),
                image("b3:../../tajne".into()),
                image(format!("b3:{:064x}", 1)),
            ],
            tool_calls: vec![],
            tool_call_id: None,
            reasoning: None,
        }];
        inline_images(&mut m, &root);
        let v = messages_to_openai(&m).unwrap();
        assert_eq!(
            v[0]["content"][0]["image_url"]["url"],
            "data:image/png;base64,cG5n"
        );
        assert_eq!(v[0]["content"][1]["text"], "[obrázek už není uložený]");
        assert_eq!(v[0]["content"][2]["text"], "[obrázek už není uložený]");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn decodes_text_reasoning_usage_even_when_split_mid_utf8() {
        // Dělení po 7 bajtech rozsekne i vícebajtové znaky (č, –, ✓).
        for split in [1, 7, 4096] {
            let mut dec = SseDecoder::new();
            let deltas = collect(&mut dec, TEXT_STREAM.as_bytes(), split);
            let text: String = deltas
                .iter()
                .filter_map(|d| match d {
                    Delta::Text(t) => Some(t.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(text, "Hlavní město je Praha – čeština ✓");
            assert!(matches!(&deltas[0], Delta::Reasoning(r) if r == "Hmm"));
            let usage = deltas
                .iter()
                .find_map(|d| match d {
                    Delta::Usage(u) => Some(u.clone()),
                    _ => None,
                })
                .unwrap();
            assert_eq!(
                (
                    usage.prompt_tokens,
                    usage.cached_tokens,
                    usage.completion_tokens
                ),
                (20, 12, 7)
            );
            assert!((usage.prefill_tok_s - 250.5).abs() < 0.01);
            assert!(matches!(deltas[deltas.len() - 2], Delta::Finish(ref r) if r == "stop"));
            assert!(matches!(deltas.last(), Some(Delta::Done)));
        }
    }

    #[test]
    fn reading_progress_leaves_out_cached_tokens() {
        let mut dec = SseDecoder::new();
        let line = "data: {\"choices\":[{\"delta\":{}}],\"prompt_progress\":{\"total\":13000,\"cache\":1000,\"processed\":3048,\"time_ms\":9}}\n\n";
        assert!(dec.feed(line.as_bytes()).is_empty());
        assert_eq!(dec.take_progress(), Some((2048, 12000)));
        assert_eq!(dec.take_progress(), None);
    }

    #[test]
    fn assembles_streamed_tool_calls_and_repairs_arguments() {
        let stream = concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"get_weather\",\"arguments\":\"\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"city\\\": \"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"Brno\\\",}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"c2\",\"function\":{\"name\":\"now\",\"arguments\":\"\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"finish_reason\":\"tool_calls\",\"delta\":{}}]}\n\n",
            "data: [DONE]\n\n",
        );
        let mut dec = SseDecoder::new();
        let deltas = collect(&mut dec, stream.as_bytes(), 13);
        let calls: Vec<&ToolCall> = deltas
            .iter()
            .filter_map(|d| match d {
                Delta::ToolCall(c) => Some(c),
                _ => None,
            })
            .collect();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].id, "c1");
        assert_eq!(calls[0].name, "get_weather");
        assert_eq!(calls[0].arguments, json!({"city": "Brno"})); // čárka navíc opravena
        assert_eq!(calls[1].arguments, json!({}));
    }

    #[test]
    fn server_error_and_truncated_stream_are_errors() {
        let mut dec = SseDecoder::new();
        let out = dec.feed(
            b"data: {\"error\":{\"code\":500,\"message\":\"Conflicting thinking settings\"}}\n\n",
        );
        assert!(
            matches!(&out[0], Err(LlmError::Http { status: 500, body }) if body.contains("thinking"))
        );

        let mut dec = SseDecoder::new();
        let mut out = dec.feed(b"data: {\"choices\":[{\"delta\":{\"content\":\"nedoko\"}}]}\n\n");
        out.extend(dec.end());
        assert!(matches!(out.last(), Some(Err(LlmError::Connection(_)))));
    }

    #[test]
    fn one_switch_covers_all_profiles() {
        let repo = include_str!("../../../config/golem.toml");
        assert!(profiles_from_toml(repo).unwrap().values().all(|p| !p.block_foreign_script));
        let profile = "[llm.profiles.a]\ntemperature=1.0\ntop_p=1.0\ntop_k=1\n";
        for (text, on) in [("[llm]\nblock_foreign_script=true\n", true), ("", false)] {
            let p = profiles_from_toml(&format!("{text}{profile}")).unwrap();
            assert_eq!(p["a"].block_foreign_script, on);
        }
    }

    #[test]
    fn body_carries_profile_slot_tools_and_history() {
        let profiles = profiles_from_toml(include_str!("../../../config/golem.toml")).unwrap();
        let fast = &profiles["fast"];
        let req = ChatRequest {
            messages: vec![
                Message {
                    role: Role::User,
                    content: vec![ContentPart::Text {
                        text: "Počasí v Brně?".into(),
                    }],
                    tool_calls: vec![],
                    tool_call_id: None,
                    reasoning: None,
                },
                Message {
                    role: Role::Assistant,
                    content: vec![],
                    tool_calls: vec![ToolCall {
                        id: "c1".into(),
                        name: "get_weather".into(),
                        arguments: json!({"city": "Brno"}),
                    }],
                    tool_call_id: None,
                    reasoning: Some("zavolám nástroj".into()),
                },
                Message {
                    role: Role::Tool,
                    content: vec![ContentPart::Text {
                        text: "3 °C".into(),
                    }],
                    tool_calls: vec![],
                    tool_call_id: Some("c1".into()),
                    reasoning: None,
                },
            ],
            tools: vec![json!({"type": "function", "function": {"name": "get_weather"}})],
            profile: ProfileName("fast".into()),
            slot: Some(1),
            json_schema: None,
        };
        let body = build_body(&req, fast, None).unwrap();
        // F0: oba přepínače vždy spolu, jinak llama-server vrátí chybu šablony.
        assert_eq!(
            body["chat_template_kwargs"],
            json!({"enable_thinking": false, "reasoning_effort": "off"})
        );
        assert_eq!(body["id_slot"], json!(1));
        assert_eq!(body["messages"][0]["content"], json!("Počasí v Brně?"));
        assert_eq!(
            body["messages"][1]["tool_calls"][0]["function"]["arguments"],
            json!("{\"city\":\"Brno\"}")
        );
        assert_eq!(
            body["messages"][1]["reasoning_content"],
            json!("zavolám nástroj")
        );
        assert_eq!(body["messages"][2]["tool_call_id"], json!("c1"));
        assert_eq!(body["tools"].as_array().unwrap().len(), 1);
        assert!(body.get("max_tokens").is_none());
        // hlas nepřemýšlí, ale začátek promptu má stejný jako psaný chat (sdílí KV cache)
        let voice = build_body(&req, &profiles["voice"], None).unwrap();
        assert_eq!(voice["thinking_budget_tokens"], json!(0));
        assert_eq!(
            voice["chat_template_kwargs"],
            build_body(&req, &profiles["think"], None).unwrap()["chat_template_kwargs"]
        );
        for name in ["think", "think-deep", "fast", "precise", "summary", "voice"] {
            assert!(profiles.contains_key(name), "chybí profil {name}");
        }
        // shrnutí: stop na začátku volání nástroje; běžný profil stop neposílá
        let summary = build_body(&req, &profiles["summary"], None).unwrap();
        assert_eq!(summary["stop"], json!(["<tool_call>", "<function="]));
        assert_eq!(
            summary["chat_template_kwargs"]["enable_thinking"],
            json!(false)
        );
        let think = build_body(&req, &profiles["think"], None).unwrap();
        assert!(think.get("stop").is_none());
        assert!((think["min_p"].as_f64().unwrap() - 0.05).abs() < 1e-6);
    }
}
