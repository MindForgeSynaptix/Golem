//! OpenAI-kompatibilní API (docs/13 kap. 3): `GET /v1/models`, `POST /v1/chat/completions`.
//!
//! - Model `golem` = celý agent GOLEMu: běží v projektu (`X-Golem-Project` nebo `[api] project`)
//!   s jeho nástroji, policy, hooky a schvalováním přes připojené UI (bez UI = zamítnuto),
//!   v režimu z `X-Golem-Mode` (jen z `[api] modes`). Klient posílá celou historii; když navazuje
//!   na předchozí odpověď, pokračuje se ve stejné relaci (teplá KV cache), jinak vznikne nová
//!   relace s historií klienta. Stream: text jako `content`, přemýšlení a kroky nástrojů jako
//!   `reasoning_content` (konvence llama.cpp/DeepSeek).
//! - Jiný model = průchod na llama-server (`[api] passthrough`), i s klientskými nástroji –
//!   GOLEM nic nespouští, jen předá požadavek a zapíše audit.
//!
//! Autentizace: `Authorization: Bearer <data/auth.token>` (jako API klíč klienta).

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use golem_bus::EventStore;
use golem_llm::GateWait;
use golem_types::{Event, Role};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::hub::{Hub, HubBusy, ServerMsg};

/// Jméno „modelu“ pro agenta GOLEMu.
pub const AGENT_MODEL: &str = "golem";

/// Model agenta: `golem` (výchozí persona) nebo `golem/<persona>`; jinak `None` (průchod).
pub fn agent_persona(model: &str) -> Option<Option<&str>> {
    if model == AGENT_MODEL {
        return Some(None);
    }
    model
        .strip_prefix("golem/")
        .filter(|p| golem_app::persona::valid_id(p))
        .map(Some)
}

#[derive(Clone)]
pub struct OpenAiState {
    hub: Arc<Hub>,
    token: Arc<String>,
    http: reqwest::Client,
    /// Otisk konverzace (bez poslední zprávy uživatele) → relace, která na ni navazuje.
    convs: Arc<Mutex<HashMap<u64, String>>>,
}

pub fn router(hub: Arc<Hub>, token: Arc<String>) -> Router {
    let http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .build()
        .unwrap_or_default();
    let state = OpenAiState {
        hub,
        token,
        http,
        convs: Arc::new(Mutex::new(HashMap::new())),
    };
    Router::new()
        .route("/v1/models", get(models))
        .route("/v1/chat/completions", post(chat))
        // `golem connect`: Claude Code (Anthropic Messages), Codex (OpenAI Responses) – průchod
        // na nativní endpointy llama-serveru s tokenem démona a auditem
        .route("/v1/messages", post(connect_messages))
        .route("/v1/messages/count_tokens", post(connect_messages))
        .route("/v1/responses", post(connect_responses))
        .route("/v1/responses/input_tokens", post(connect_responses))
        // dlouhé konverzace s obrázky (base64) – výchozí limit axum je 2 MB
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(state)
}

/// Chyba ve formátu OpenAI.
fn api_error(status: StatusCode, message: impl Into<String>, kind: &str) -> Response {
    (
        status,
        Json(json!({"error": {"message": message.into(), "type": kind, "code": Value::Null}})),
    )
        .into_response()
}

/// Klíč = token démona: `Authorization: Bearer …` (OpenAI, `ANTHROPIC_AUTH_TOKEN`) nebo
/// `x-api-key` (`ANTHROPIC_API_KEY`).
fn authorized(st: &OpenAiState, headers: &HeaderMap) -> bool {
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let api_key = headers.get("x-api-key").and_then(|v| v.to_str().ok());
    bearer
        .or(api_key)
        .is_some_and(|t| crate::token_eq(t.trim(), &st.token))
}

/// Chyba ve formátu Anthropic Messages API.
fn anthropic_error(status: StatusCode, message: impl Into<String>, kind: &str) -> Response {
    (
        status,
        Json(json!({"type": "error", "error": {"type": kind, "message": message.into()}})),
    )
        .into_response()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Flavor {
    OpenAi,
    Anthropic,
}

impl Flavor {
    fn error(self, status: StatusCode, message: String) -> Response {
        match self {
            Flavor::OpenAi => {
                let kind = match status {
                    StatusCode::UNAUTHORIZED => "invalid_api_key",
                    StatusCode::BAD_GATEWAY => "api_error",
                    _ => "invalid_request_error",
                };
                api_error(status, message, kind)
            }
            Flavor::Anthropic => {
                let kind = match status {
                    StatusCode::UNAUTHORIZED => "authentication_error",
                    StatusCode::NOT_FOUND => "not_found_error",
                    StatusCode::BAD_GATEWAY => "api_error",
                    _ => "invalid_request_error",
                };
                anthropic_error(status, message, kind)
            }
        }
    }
}

async fn connect_messages(
    State(st): State<OpenAiState>,
    uri: axum::http::Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    connect(st, uri, headers, body, Flavor::Anthropic).await
}

async fn connect_responses(
    State(st): State<OpenAiState>,
    uri: axum::http::Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    connect(st, uri, headers, body, Flavor::OpenAi).await
}

/// Průchod Messages/Responses na llama-server (tělo i stream beze změny). Agent `golem` tu
/// není – cizí harness má vlastní nástroje a smyčku.
async fn connect(st: OpenAiState, uri: axum::http::Uri, headers: HeaderMap, body: Bytes, flavor: Flavor) -> Response {
    if !authorized(&st, &headers) {
        return flavor.error(
            StatusCode::UNAUTHORIZED,
            "chybí nebo nesedí API klíč – použij token z data/auth.token (golem connect)".into(),
        );
    }
    if !passthrough_enabled(&st.hub) {
        return flavor.error(
            StatusCode::NOT_FOUND,
            "průchod na model je vypnutý ([api] passthrough = false)".into(),
        );
    }
    let req: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => return flavor.error(StatusCode::BAD_REQUEST, format!("neplatný JSON: {e}")),
    };
    if let Some(m) = req["model"].as_str()
        && agent_persona(m).is_some()
    {
        return flavor.error(
            StatusCode::BAD_REQUEST,
            format!("model {m} = agent GOLEMu, ten je jen na /v1/chat/completions; tady použij lokální model (golem connect)"),
        );
    }
    let path = uri.path_and_query().map(|p| p.as_str()).unwrap_or(uri.path());
    proxy(&st, path, body, &req, flavor).await
}

fn unauthorized() -> Response {
    api_error(
        StatusCode::UNAUTHORIZED,
        "chybí nebo nesedí API klíč – použij token z data/auth.token",
        "invalid_api_key",
    )
}

fn now_s() -> i64 {
    chrono::Utc::now().timestamp()
}

fn cfg_str(hub: &Hub, key: &str) -> Option<String> {
    hub.config(&["api", key])
        .and_then(|v| v.as_str().map(str::to_string))
}

fn passthrough_enabled(hub: &Hub) -> bool {
    hub.config(&["api", "passthrough"])
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

async fn audit(hub: &Hub, kind: &str, payload: Value) {
    let store = hub.store();
    let _ = store.append(Event::draft(kind, payload)).await;
}

async fn models(State(st): State<OpenAiState>, headers: HeaderMap) -> Response {
    if !authorized(&st, &headers) {
        return unauthorized();
    }
    let mut data = vec![json!({"id": AGENT_MODEL, "object": "model", "created": now_s(), "owned_by": "golem"})];
    for p in st.hub.personas() {
        if let Some(id) = p["id"].as_str() {
            data.push(json!({"id": format!("{AGENT_MODEL}/{id}"), "object": "model", "created": now_s(),
                             "owned_by": "golem", "description": p["description"]}));
        }
    }
    if passthrough_enabled(&st.hub) {
        let url = format!("{}/v1/models", st.hub.llm_url().trim_end_matches('/'));
        if let Ok(r) = st.http.get(url).timeout(Duration::from_secs(5)).send().await
            && let Ok(v) = r.json::<Value>().await
        {
            for m in v["data"].as_array().into_iter().flatten() {
                if let Some(id) = m["id"].as_str()
                    && id != AGENT_MODEL
                {
                    data.push(json!({"id": id, "object": "model", "created": now_s(), "owned_by": "llama.cpp"}));
                }
            }
        }
    }
    Json(json!({"object": "list", "data": data})).into_response()
}

async fn chat(State(st): State<OpenAiState>, headers: HeaderMap, body: Bytes) -> Response {
    if !authorized(&st, &headers) {
        return unauthorized();
    }
    let req: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            return api_error(StatusCode::BAD_REQUEST, format!("neplatný JSON: {e}"), "invalid_request_error");
        }
    };
    let model = req["model"].as_str().unwrap_or(AGENT_MODEL).to_string();
    if let Some(persona) = agent_persona(&model) {
        let persona = persona.map(str::to_string);
        return agent_chat(st, &headers, req, model, persona).await;
    }
    if !passthrough_enabled(&st.hub) {
        return api_error(
            StatusCode::NOT_FOUND,
            format!("model {model} neexistuje – použij \"{AGENT_MODEL}\" (průchod na llama-server je vypnutý v [api] passthrough)"),
            "invalid_request_error",
        );
    }
    proxy(&st, "/v1/chat/completions", body, &req, Flavor::OpenAi).await
}

/// Průchod na llama-server: tělo beze změny, odpověď (i SSE) zpět beze změny.
async fn proxy(st: &OpenAiState, path: &str, body: Bytes, req: &Value, flavor: Flavor) -> Response {
    let url = format!("{}{path}", st.hub.llm_url().trim_end_matches('/'));
    let stream = req["stream"].as_bool().unwrap_or(false);
    let send = || {
        st.http
            .post(&url)
            .header(header::CONTENT_TYPE, "application/json")
            .header("anthropic-version", "2023-06-01")
            .body(body.clone())
            .send()
    };
    let mut resp = send().await;
    // model odložený kvůli jiné úloze na GPU: počkat a zkusit znovu
    let down = match &resp {
        Ok(r) => r.status().as_u16() == 503,
        Err(e) => e.is_connect(),
    };
    if down {
        match st.hub.wait_model().await {
            GateWait::Ready => resp = send().await,
            GateWait::GaveUp(why) => return flavor.error(StatusCode::SERVICE_UNAVAILABLE, why),
            GateWait::NotPaused => {}
        }
    }
    let resp = match resp {
        Ok(r) => r,
        Err(e) => {
            return flavor.error(StatusCode::BAD_GATEWAY, format!("model neodpovídá: {}", e.without_url()));
        }
    };
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let endpoint = path.split('?').next().unwrap_or(path);
    let count = |k: &str| req[k].as_array().map(Vec::len);
    audit(
        &st.hub,
        if endpoint == "/v1/chat/completions" { "api.passthrough" } else { "api.connect" },
        json!({"endpoint": endpoint, "model": req["model"], "stream": stream, "status": status.as_u16(),
               "messages": count("messages").or(count("input")),
               "tools": count("tools")}),
    )
    .await;
    let content_type = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    let fix = matches!(endpoint, "/v1/responses" | "/v1/messages");
    let body = if fix && content_type.starts_with("text/event-stream") {
        let fixer = StreamFixer::new(endpoint == "/v1/messages", req["model"].clone());
        let events = futures::stream::unfold(
            (Box::pin(resp.bytes_stream()), fixer, false),
            |(mut inner, mut fx, done)| async move {
                if done {
                    return None;
                }
                match futures::StreamExt::next(&mut inner).await {
                    Some(Ok(b)) => Some((Ok(Bytes::from(fx.push(&b))), (inner, fx, false))),
                    Some(Err(e)) => Some((Err(e), (inner, fx, true))),
                    None => Some((Ok(Bytes::from(fx.finish())), (inner, fx, true))),
                }
            },
        );
        Body::from_stream(events)
    } else {
        Body::from_stream(resp.bytes_stream())
    };
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// Doplní pole, která llama-server ve streamu vynechává (nic nepřepisuje):
/// - `/v1/responses`: `response.created`/`response.in_progress` mají jen kostru odpovědi (bez
///   `output`, `model`, `created_at`) a události nemají `sequence_number` – OpenAI SDK pak
///   stream nesloží (`snapshot.output` je None);
/// - `/v1/messages`: `content_block_start` bez `input` (tool_use), `thinking`/`signature`, `text`.
struct StreamFixer {
    anthropic: bool,
    buf: Vec<u8>,
    seq: u64,
    model: Value,
    created_at: i64,
}

impl StreamFixer {
    fn new(anthropic: bool, model: Value) -> Self {
        Self {
            anthropic,
            buf: Vec::new(),
            seq: 0,
            model,
            created_at: now_s(),
        }
    }

    /// Přidá kus streamu, vrátí hotové (opravené) události; nedokončenou si nechá.
    fn push(&mut self, chunk: &[u8]) -> String {
        self.buf.extend_from_slice(chunk);
        let mut out = String::new();
        while let Some(end) = self.buf.windows(2).position(|w| w == b"\n\n") {
            let block: Vec<u8> = self.buf.drain(..end + 2).collect();
            out.push_str(&self.fix_block(&String::from_utf8_lossy(&block[..end])));
        }
        out
    }

    fn finish(&mut self) -> String {
        let rest = std::mem::take(&mut self.buf);
        let rest = String::from_utf8_lossy(&rest);
        if rest.trim().is_empty() { String::new() } else { self.fix_block(&rest) }
    }

    fn fix_block(&mut self, block: &str) -> String {
        let mut out = String::new();
        for line in block.lines() {
            if let Some(data) = line.strip_prefix("data:")
                && let Ok(mut v) = serde_json::from_str::<Value>(data.trim_start())
            {
                self.fix_event(&mut v);
                out.push_str("data: ");
                out.push_str(&v.to_string());
            } else {
                out.push_str(line);
            }
            out.push('\n');
        }
        out.push('\n');
        out
    }

    fn fix_event(&mut self, v: &mut Value) {
        let Some(obj) = v.as_object_mut() else { return };
        if self.anthropic {
            if obj.get("type").and_then(Value::as_str) == Some("content_block_start")
                && let Some(b) = obj.get_mut("content_block").and_then(Value::as_object_mut)
            {
                match b.get("type").and_then(Value::as_str).unwrap_or_default() {
                    "tool_use" => {
                        b.entry("input").or_insert(json!({}));
                    }
                    "thinking" => {
                        b.entry("thinking").or_insert(json!(""));
                        b.entry("signature").or_insert(json!(""));
                    }
                    "text" => {
                        b.entry("text").or_insert(json!(""));
                    }
                    _ => {}
                }
            }
            return;
        }
        obj.entry("sequence_number").or_insert(json!(self.seq));
        self.seq += 1;
        let kind = obj.get("type").and_then(Value::as_str).unwrap_or_default();
        if matches!(kind, "response.created" | "response.in_progress")
            && let Some(r) = obj.get_mut("response").and_then(Value::as_object_mut)
        {
            r.entry("object").or_insert(json!("response"));
            r.entry("created_at").or_insert(json!(self.created_at));
            r.entry("model").or_insert(self.model.clone());
            r.entry("output").or_insert(json!([]));
        }
    }
}

/// Text zprávy OpenAI (řetězec nebo pole částí `{type: text}`).
pub fn message_text(content: &Value) -> Result<String, String> {
    match content {
        Value::Null => Ok(String::new()),
        Value::String(s) => Ok(s.clone()),
        Value::Array(parts) => {
            let mut out = Vec::new();
            for p in parts {
                match p["type"].as_str() {
                    Some("text") | Some("input_text") => {
                        out.push(p["text"].as_str().unwrap_or_default().to_string());
                    }
                    Some(other) => {
                        return Err(format!("část zprávy typu {other} model golem zatím nepřijímá (jen text)"));
                    }
                    None => return Err("část zprávy bez `type`".into()),
                }
            }
            Ok(out.join("\n"))
        }
        _ => Err("`content` musí být řetězec nebo pole částí".into()),
    }
}

/// Konverzace klienta: pokyny (system/developer) a střídání user/assistant.
#[derive(Debug, PartialEq)]
pub struct Conversation {
    pub instructions: String,
    pub turns: Vec<(Role, String)>,
}

pub fn parse_conversation(messages: &Value) -> Result<Conversation, String> {
    let msgs = messages
        .as_array()
        .filter(|m| !m.is_empty())
        .ok_or("`messages` musí být neprázdné pole")?;
    let mut instructions = Vec::new();
    let mut turns = Vec::new();
    for m in msgs {
        let text = message_text(&m["content"])?;
        match m["role"].as_str() {
            Some("system") | Some("developer") => instructions.push(text),
            Some("user") => turns.push((Role::User, text)),
            Some("assistant") => {
                if m["tool_calls"].as_array().is_some_and(|t| !t.is_empty()) {
                    return Err("model golem volá vlastní nástroje – historie s klientskými tool_calls patří jinému modelu (průchod na llama-server)".into());
                }
                turns.push((Role::Assistant, text));
            }
            Some("tool") | Some("function") => {
                return Err("zprávy role tool patří ke klientským nástrojům – použij jiný model než golem".into());
            }
            other => return Err(format!("neznámá role {other:?}")),
        }
    }
    match turns.last() {
        Some((Role::User, t)) if !t.trim().is_empty() => {}
        _ => return Err("poslední zpráva musí být neprázdná zpráva uživatele".into()),
    }
    Ok(Conversation {
        instructions: instructions.join("\n\n"),
        turns,
    })
}

/// Otisk konverzace pro navázání na relaci (bílé znaky na okrajích se ignorují).
pub fn conversation_key(project: &str, instructions: &str, turns: &[(Role, String)]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    project.hash(&mut h);
    instructions.trim().hash(&mut h);
    for (role, text) in turns {
        (*role as u8).hash(&mut h);
        text.trim().hash(&mut h);
    }
    h.finish()
}

/// Pokyny klienta jako blok první zprávy uživatele (systémový prompt GOLEMu zůstává).
fn with_instructions(instructions: &str, text: &str) -> String {
    if instructions.trim().is_empty() {
        text.to_string()
    } else {
        format!("<pokyny_klienta>\n{}\n</pokyny_klienta>\n\n{text}", instructions.trim())
    }
}

enum Chunk {
    Content(String),
    Reasoning(String),
    Done(Value),
}

fn header_str(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

async fn agent_chat(
    st: OpenAiState,
    headers: &HeaderMap,
    req: Value,
    model: String,
    persona: Option<String>,
) -> Response {
    let hub = st.hub.clone();
    let bad = |m: String| api_error(StatusCode::BAD_REQUEST, m, "invalid_request_error");
    if req["tools"].as_array().is_some_and(|t| !t.is_empty()) {
        return bad(format!(
            "model {model} používá vlastní nástroje GOLEMu; klientské nástroje pošli s modelem z /v1/models (průchod na llama-server)"
        ));
    }
    let persona = match persona.as_deref().map(|p| hub.find_persona(Some(p))).transpose() {
        Ok(p) => p,
        Err(e) => return api_error(StatusCode::NOT_FOUND, format!("model {model}: {e}"), "invalid_request_error"),
    };
    // veřejná persona pracuje jen ve své složce (nikdy v projektu vlastníka)
    let public_dir = match persona.as_ref().filter(|p| p.is_public()) {
        Some(p) => match hub.persona_workspace(&p.id) {
            Ok(d) => Some(d.to_string_lossy().to_string()),
            Err(e) => return api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string(), "api_error"),
        },
        None => None,
    };
    let persona_id = persona.as_ref().map(|p| p.id.clone());
    let conv = match parse_conversation(&req["messages"]) {
        Ok(c) => c,
        Err(e) => return bad(e),
    };
    let Some(project) = public_dir
        .or_else(|| header_str(headers, "x-golem-project"))
        .or_else(|| cfg_str(&hub, "project"))
    else {
        return bad("chybí projekt: hlavička X-Golem-Project nebo [api] project v config/golem.toml".into());
    };
    let project = match golem_app::setup::clean_abs(Path::new(&project)) {
        Ok(p) => p.to_string_lossy().to_string(),
        Err(e) => return bad(format!("projekt: {e}")),
    };
    let mode = header_str(headers, "x-golem-mode")
        .or_else(|| cfg_str(&hub, "mode"))
        .unwrap_or_else(|| "ask".into());
    let allowed: Vec<String> = hub
        .config(&["api", "modes"])
        .and_then(|v| v.as_array().cloned())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_else(|| vec!["ask".into(), "plan".into(), "accept-edits".into()]);
    if !allowed.contains(&mode) {
        return api_error(
            StatusCode::FORBIDDEN,
            format!("režim {mode} není přes API povolený ([api] modes = {allowed:?})"),
            "permission_error",
        );
    }
    let stream = req["stream"].as_bool().unwrap_or(false);
    let include_usage = req["stream_options"]["include_usage"].as_bool().unwrap_or(false);
    let show_tools = hub
        .config(&["api", "show_tools"])
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    // navázání na předchozí odpověď (stejná historie) → stejná relace
    let (history, last) = conv.turns.split_at(conv.turns.len() - 1);
    let key_scope = format!("{model}|{project}");
    let prefix_key = conversation_key(&key_scope, &conv.instructions, history);
    let known = st.convs.lock().ok().and_then(|c| c.get(&prefix_key).cloned());
    let (session_id, reused) = match known {
        Some(id) if hub.open(&project, Some(&id), None).await.is_ok() => (id, true),
        _ => match hub.open(&project, None, persona_id.as_deref()).await {
            Ok(view) => (view["id"].as_str().unwrap_or_default().to_string(), false),
            Err(e) => return api_error(StatusCode::BAD_REQUEST, e.to_string(), "invalid_request_error"),
        },
    };
    let mut prompt = last[0].1.clone();
    if !reused {
        let mut seeded: Vec<(Role, String)> = history.to_vec();
        match seeded.iter_mut().find(|(r, _)| *r == Role::User) {
            Some(first) => first.1 = with_instructions(&conv.instructions, &first.1),
            None => prompt = with_instructions(&conv.instructions, &prompt),
        }
        if !seeded.is_empty()
            && let Err(e) = hub.seed(&session_id, seeded).await
        {
            return api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string(), "api_error");
        }
    }
    if let Err(e) = hub.set_mode(&session_id, &mode).await {
        return api_error(StatusCode::BAD_REQUEST, e.to_string(), "invalid_request_error");
    }
    audit(
        &hub,
        "api.chat",
        json!({"model": model, "project": project, "mode": mode, "session_id": session_id,
               "stream": stream, "messages": conv.turns.len(), "reused": reused}),
    )
    .await;

    // odběr eventů ještě před spuštěním, ať se nic neztratí
    let bus = hub.bus.subscribe();
    let out = hub.out.subscribe();
    let queue = hub
        .config(&["api", "queue_timeout_s"])
        .and_then(|v| v.as_integer())
        .unwrap_or(600) as u64;
    let started = std::time::Instant::now();
    loop {
        match hub.send(&session_id, &prompt).await {
            Ok(()) => break,
            Err(e) if e.downcast_ref::<HubBusy>().is_some() => {
                if started.elapsed() > Duration::from_secs(queue) {
                    return api_error(
                        StatusCode::SERVICE_UNAVAILABLE,
                        format!("{e} (čekáno {queue} s)"),
                        "server_busy",
                    );
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            Err(e) => return api_error(StatusCode::BAD_GATEWAY, e.to_string(), "api_error"),
        }
    }

    let (tx, mut rx) = mpsc::channel::<Chunk>(512);
    tokio::spawn(drive(hub.clone(), session_id.clone(), bus, out, tx, show_tools));

    let id = format!("chatcmpl-{}", ulid::Ulid::new());
    let created = now_s();
    let remember = {
        let convs = st.convs.clone();
        let project = key_scope.clone();
        let instructions = conv.instructions.clone();
        let turns = conv.turns.clone();
        let session_id = session_id.clone();
        move |content: &str| {
            let mut all = turns.clone();
            all.push((Role::Assistant, content.to_string()));
            let key = conversation_key(&project, &instructions, &all);
            if let Ok(mut c) = convs.lock() {
                if c.len() > 1000 {
                    c.clear();
                }
                c.insert(key, session_id.clone());
            }
        }
    };

    if stream {
        let session_hdr = session_id.clone();
        let events = async_stream(id, created, model, rx, include_usage, remember);
        let mut resp = Sse::new(events)
            .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
            .into_response();
        if let Ok(v) = session_hdr.parse() {
            resp.headers_mut().insert("x-golem-session", v);
        }
        return resp;
    }

    let (mut content, mut reasoning) = (String::new(), String::new());
    let mut outcome = Value::Null;
    while let Some(c) = rx.recv().await {
        match c {
            Chunk::Content(t) => content.push_str(&t),
            Chunk::Reasoning(t) => reasoning.push_str(&t),
            Chunk::Done(o) => {
                outcome = o;
                break;
            }
        }
    }
    let stop = outcome["stop"].as_str().unwrap_or("Error").to_string();
    if content.trim().is_empty() && stop.starts_with("Error") {
        return api_error(StatusCode::BAD_GATEWAY, format!("agent selhal: {stop}"), "api_error");
    }
    remember(&content);
    let mut message = json!({"role": "assistant", "content": content});
    if !reasoning.is_empty() {
        message["reasoning_content"] = json!(reasoning);
    }
    let mut resp = Json(json!({
        "id": id,
        "object": "chat.completion",
        "created": created,
        "model": model,
        "choices": [{"index": 0, "message": message, "finish_reason": finish_reason(&stop)}],
        "usage": usage(&outcome),
        "golem": golem_ext(&session_id, &outcome),
    }))
    .into_response();
    if let Ok(v) = session_id.parse() {
        resp.headers_mut().insert("x-golem-session", v);
    }
    resp
}

fn finish_reason(stop: &str) -> &'static str {
    if stop.starts_with("MaxTurns") || stop.starts_with("Budget") {
        "length"
    } else {
        "stop"
    }
}

fn usage(outcome: &Value) -> Value {
    let u = &outcome["usage"];
    let p = u["prompt_tokens"].as_u64().unwrap_or(0);
    let c = u["completion_tokens"].as_u64().unwrap_or(0);
    json!({"prompt_tokens": p, "completion_tokens": c, "total_tokens": p + c,
           "prompt_tokens_details": {"cached_tokens": u["cached_tokens"].as_u64().unwrap_or(0)}})
}

/// Rozšíření odpovědi (klienti neznámá pole ignorují).
fn golem_ext(session_id: &str, outcome: &Value) -> Value {
    json!({"session_id": session_id, "stop": outcome["stop"], "turns": outcome["turns"],
           "tool_calls": outcome["tool_calls"], "final_text": outcome["final_text"],
           "elapsed_s": outcome["elapsed_s"]})
}

/// SSE: chunky `chat.completion.chunk`, nakonec `[DONE]`.
fn async_stream(
    id: String,
    created: i64,
    model: String,
    rx: mpsc::Receiver<Chunk>,
    include_usage: bool,
    remember: impl Fn(&str) + Send + 'static,
) -> impl futures::Stream<Item = Result<SseEvent, std::convert::Infallible>> {
    struct St<F> {
        rx: mpsc::Receiver<Chunk>,
        first: bool,
        done: bool,
        content: String,
        pending: Vec<SseEvent>,
        remember: F,
    }
    let chunk = move |delta: Value, finish: Value, usage: Option<Value>| {
        let mut v = json!({"id": id, "object": "chat.completion.chunk", "created": created,
                           "model": model,
                           "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]});
        if let Some(u) = usage {
            v["usage"] = u;
        }
        SseEvent::default().data(v.to_string())
    };
    futures::stream::unfold(
        St {
            rx,
            first: true,
            done: false,
            content: String::new(),
            pending: Vec::new(),
            remember,
        },
        move |mut s| {
            let chunk = chunk.clone();
            async move {
                loop {
                    if let Some(e) = s.pending.pop() {
                        return Some((Ok(e), s));
                    }
                    if s.done {
                        return None;
                    }
                    let role = if s.first {
                        s.first = false;
                        Some("assistant")
                    } else {
                        None
                    };
                    let delta = |key: &str, t: String| {
                        let mut d = json!({ key: t });
                        if let Some(r) = role {
                            d["role"] = json!(r);
                        }
                        d
                    };
                    match s.rx.recv().await {
                        Some(Chunk::Content(t)) => {
                            s.content.push_str(&t);
                            return Some((Ok(chunk(delta("content", t), Value::Null, None)), s));
                        }
                        Some(Chunk::Reasoning(t)) => {
                            return Some((Ok(chunk(delta("reasoning_content", t), Value::Null, None)), s));
                        }
                        Some(Chunk::Done(outcome)) => {
                            s.done = true;
                            (s.remember)(&s.content);
                            let stop = outcome["stop"].as_str().unwrap_or("Error").to_string();
                            // pořadí: finish, (usage), [DONE] – `pending` je zásobník
                            s.pending.push(SseEvent::default().data("[DONE]"));
                            if include_usage {
                                let mut v = json!({"id": "", "object": "chat.completion.chunk",
                                                   "created": 0, "model": AGENT_MODEL, "choices": []});
                                v["usage"] = usage(&outcome);
                                s.pending.push(SseEvent::default().data(v.to_string()));
                            }
                            let mut fin = json!({});
                            if let Some(r) = role {
                                fin["role"] = json!(r);
                            }
                            s.pending.push(chunk(fin, json!(finish_reason(&stop)), None));
                        }
                        None => {
                            s.done = true;
                        }
                    }
                }
            }
        },
    )
}

/// Převádí eventy běhu na chunky; když klient odejde, běh zastaví.
async fn drive(
    hub: Arc<Hub>,
    session_id: String,
    mut bus: tokio::sync::broadcast::Receiver<Event>,
    mut out: tokio::sync::broadcast::Receiver<ServerMsg>,
    tx: mpsc::Sender<Chunk>,
    show_tools: bool,
) {
    use tokio::sync::broadcast::error::RecvError;
    let mut need_sep = false;
    let mut any_text = false;
    loop {
        let chunk = tokio::select! {
            biased;
            _ = tx.closed() => {
                tracing::info!("klient API odešel – zastavuji běh {session_id}");
                let _ = hub.cancel(&session_id).await;
                return;
            }
            ev = bus.recv() => match ev {
                Ok(ev) => {
                    if ev.session_id.as_ref().map(|s| s.0.as_str()) != Some(session_id.as_str()) {
                        continue;
                    }
                    let sub = ev.agent_id.as_ref().and_then(|a| a.0.strip_prefix("sub:").map(str::to_string));
                    let text = || ev.payload["text"].as_str().unwrap_or_default().to_string();
                    match (ev.kind.as_str(), &sub) {
                        ("message.assistant.delta", None) => {
                            let mut t = text();
                            if need_sep && any_text {
                                t = format!("\n\n{t}");
                            }
                            need_sep = false;
                            any_text = true;
                            Chunk::Content(t)
                        }
                        ("message.assistant.done", None) => {
                            need_sep = true;
                            continue;
                        }
                        ("message.reasoning.delta", None) => Chunk::Reasoning(text()),
                        ("tool.call.requested", _) if show_tools => {
                            let a = &ev.payload["args"];
                            let detail = ["command", "path", "pattern", "query", "url", "description"]
                                .iter()
                                .find_map(|k| a[*k].as_str())
                                .unwrap_or_default();
                            let who = sub.map(|s| format!("{s}: ")).unwrap_or_default();
                            let detail: String = detail.chars().take(200).collect();
                            Chunk::Reasoning(format!(
                                "\n[{who}{} {detail}]\n",
                                ev.payload["tool"].as_str().unwrap_or("?")
                            ))
                        }
                        ("tool.call.denied", _) if show_tools => Chunk::Reasoning(format!(
                            "[zamítnuto: {}]\n",
                            ev.payload["reason"].as_str().unwrap_or_default()
                        )),
                        _ => continue,
                    }
                }
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return,
            },
            m = out.recv() => match m {
                Ok(ServerMsg::RunFinished { session_id: s, outcome }) if s == session_id => {
                    let _ = tx.send(Chunk::Done(outcome)).await;
                    return;
                }
                Ok(_) | Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return,
            },
        };
        if tx.send(chunk).await.is_err() {
            let _ = hub.cancel(&session_id).await;
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversation_parsing() {
        let c = parse_conversation(&json!([
            {"role": "system", "content": "Odpovídej stručně."},
            {"role": "user", "content": "ahoj"},
            {"role": "assistant", "content": "Ahoj!"},
            {"role": "user", "content": [{"type": "text", "text": "co umíš?"}]}
        ]))
        .unwrap();
        assert_eq!(c.instructions, "Odpovídej stručně.");
        assert_eq!(c.turns.len(), 3);
        assert_eq!(c.turns[2], (Role::User, "co umíš?".into()));

        assert!(parse_conversation(&json!([])).is_err());
        assert!(parse_conversation(&json!([{"role": "assistant", "content": "x"}])).is_err(), "poslední musí být user");
        assert!(parse_conversation(&json!([{"role": "tool", "content": "x"}])).is_err());
        assert!(
            parse_conversation(&json!([{"role": "user", "content": [{"type": "image_url", "image_url": {"url": "x"}}]}]))
                .is_err()
        );
    }

    #[test]
    fn continuation_key_matches_previous_answer() {
        // po 1. odpovědi si API uloží otisk historie + odpovědi; 2. požadavek nese stejnou
        // historii jako předponu → stejný otisk (bílé znaky klienta nevadí)
        let turns1 = vec![(Role::User, "ahoj".to_string())];
        let mut after = turns1.clone();
        after.push((Role::Assistant, "Ahoj!\n".to_string()));
        assert_eq!(agent_persona("golem"), Some(None));
        assert_eq!(agent_persona("golem/vypravec"), Some(Some("vypravec")));
        assert_eq!(agent_persona("golem/../x"), None);
        assert_eq!(agent_persona("golem-main"), None);
        let k1 = conversation_key("C:/p", "", &after);
        let prefix2 = vec![(Role::User, " ahoj".to_string()), (Role::Assistant, "Ahoj!".to_string())];
        assert_eq!(k1, conversation_key("C:/p", "", &prefix2));
        assert_ne!(k1, conversation_key("C:/jiny", "", &prefix2));
        assert_ne!(k1, conversation_key("C:/p", "jiné pokyny", &prefix2));
    }

    #[test]
    fn instructions_block() {
        assert_eq!(with_instructions("", "x"), "x");
        assert!(with_instructions("Buď stručný.", "x").starts_with("<pokyny_klienta>\nBuď stručný."));
    }

    #[test]
    fn responses_stream_fixer() {
        let mut fx = StreamFixer::new(false, json!("golem-main"));
        let created = "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r\",\"status\":\"in_progress\"}}\n\n";
        // rozdělené uprostřed (i uprostřed UTF-8 znaku)
        let delta = "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"ž\"}\n\n".as_bytes();
        let cut = delta.len() - 8;
        let mut out = fx.push(created.as_bytes());
        out.push_str(&fx.push(&delta[..cut]));
        out.push_str(&fx.push(&delta[cut..]));
        out.push_str(&fx.finish());
        let events: Vec<Value> = out
            .lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .map(|d| serde_json::from_str(d).unwrap())
            .collect();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["response"]["output"], json!([]));
        assert_eq!(events[0]["response"]["model"], "golem-main");
        assert_eq!(events[0]["response"]["id"], "r");
        assert_eq!(events[0]["sequence_number"], 0);
        assert_eq!(events[1]["delta"], "ž");
        assert_eq!(events[1]["sequence_number"], 1);
        assert!(out.contains("event: response.output_text.delta\n"));
        // existující pole se nepřepisují
        let mut fx = StreamFixer::new(false, json!("x"));
        let o = fx.push(b"data: {\"type\":\"response.created\",\"sequence_number\":7,\"response\":{\"output\":[1],\"model\":\"m\"}}\n\n");
        assert!(o.contains("\"sequence_number\":7") && o.contains("\"output\":[1]") && o.contains("\"model\":\"m\""));
        // Anthropic: tool_use dostane input, bez sequence_number
        let mut fx = StreamFixer::new(true, json!("x"));
        let o = fx.push(b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t\",\"name\":\"Read\"}}\n\n");
        let v: Value = serde_json::from_str(o.lines().nth(1).unwrap().strip_prefix("data: ").unwrap()).unwrap();
        assert_eq!(v["content_block"]["input"], json!({}));
        assert!(v.get("sequence_number").is_none());
        let o = fx.push(b"data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"thinking\"}}\n\n");
        assert!(o.contains("\"signature\":\"\"") && o.contains("\"thinking\":\"\""));
    }

    /// Falešný llama-server: vrací cestu a hlavičku `anthropic-version`, `/v1/messages` se
    /// streamem jako SSE.
    async fn mock_llama() -> u16 {
        async fn echo(uri: axum::http::Uri, headers: HeaderMap, body: Bytes) -> Response {
            let req: Value = serde_json::from_slice(&body).unwrap_or_default();
            if req["stream"] == true {
                return Response::builder()
                    .header(header::CONTENT_TYPE, "text/event-stream")
                    .body(Body::from("event: message_start\ndata: {\"type\":\"message_start\"}\n\n"))
                    .unwrap();
            }
            Json(json!({"path": uri.path_and_query().map(|p| p.to_string()),
                        "anthropic_version": headers.get("anthropic-version").and_then(|v| v.to_str().ok()),
                        "model": req["model"]}))
            .into_response()
        }
        let app = Router::new().fallback(post(echo));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        port
    }

    #[tokio::test]
    async fn connect_endpoints_proxy_to_model() {
        let llama = mock_llama().await;
        let dir = std::env::temp_dir().join(format!("golem-connect-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut env = golem_app::GolemEnv::load().unwrap();
        let t = env.config.as_table_mut().unwrap();
        t.entry("app").or_insert(toml::Value::Table(Default::default())).as_table_mut().unwrap()
            .insert("data_dir".into(), toml::Value::String(dir.to_string_lossy().to_string()));
        let main = t.entry("llm").or_insert(toml::Value::Table(Default::default())).as_table_mut().unwrap()
            .entry("main").or_insert(toml::Value::Table(Default::default()));
        main.as_table_mut().unwrap().insert("port".into(), toml::Value::Integer(llama.into()));
        main.as_table_mut().unwrap().insert("host".into(), toml::Value::String("127.0.0.1".into()));
        let store = Arc::new(golem_store::SqliteStore::open(dir.join("golem.db")).await.unwrap());
        let hub = Hub::new(env, store.clone());
        let app = router(hub, Arc::new("tajny-token".into()));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        let http = reqwest::Client::new();
        let post = |path: &str, key: Option<(&'static str, &'static str)>, body: Value| {
            let mut r = http.post(format!("{base}{path}")).json(&body);
            if let Some((k, v)) = key {
                r = r.header(k, v);
            }
            r.send()
        };

        // bez klíče: chyba ve formátu Anthropicu
        let r = post("/v1/messages", None, json!({"model": "golem-main"})).await.unwrap();
        assert_eq!(r.status(), 401);
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["type"], "error");
        assert_eq!(v["error"]["type"], "authentication_error");
        // x-api-key (ANTHROPIC_API_KEY) i Bearer (ANTHROPIC_AUTH_TOKEN), dotaz v cestě zůstane
        let r = post("/v1/messages?beta=true", Some(("x-api-key", "tajny-token")), json!({"model": "golem-main"}))
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["path"], "/v1/messages?beta=true");
        assert_eq!(v["anthropic_version"], "2023-06-01");
        let r = post("/v1/messages/count_tokens", Some(("authorization", "Bearer tajny-token")), json!({"model": "x"}))
            .await
            .unwrap();
        assert_eq!(r.json::<Value>().await.unwrap()["path"], "/v1/messages/count_tokens");
        // stream projde beze změny
        let r = post("/v1/messages", Some(("x-api-key", "tajny-token")), json!({"model": "golem-main", "stream": true}))
            .await
            .unwrap();
        assert!(r.headers()["content-type"].to_str().unwrap().starts_with("text/event-stream"));
        assert!(r.text().await.unwrap().contains("message_start"));
        // Responses: chyba ve formátu OpenAI, model agenta odmítnut
        let r = post("/v1/responses", Some(("authorization", "Bearer spatny")), json!({"model": "x"})).await.unwrap();
        assert_eq!(r.status(), 401);
        assert_eq!(r.json::<Value>().await.unwrap()["error"]["type"], "invalid_api_key");
        let r = post("/v1/responses", Some(("authorization", "Bearer tajny-token")), json!({"model": "golem/koder"}))
            .await
            .unwrap();
        assert_eq!(r.status(), 400);
        let r = post("/v1/responses", Some(("authorization", "Bearer tajny-token")), json!({"model": "golem-main"}))
            .await
            .unwrap();
        assert_eq!(r.json::<Value>().await.unwrap()["path"], "/v1/responses");
        // neplatný JSON
        let r = http
            .post(format!("{base}/v1/messages"))
            .header("x-api-key", "tajny-token")
            .body("{")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 400);
        assert_eq!(r.json::<Value>().await.unwrap()["error"]["type"], "invalid_request_error");
        // audit: 4 požadavky došly na model (2× messages, count_tokens, responses)
        assert_eq!(store.count().await.unwrap(), 4);
    }
}
