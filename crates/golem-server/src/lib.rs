//! Brána (docs/13 kap. 3): `/health`, `/status`, WebSocket `/ws` pro desktop/web UI (relace
//! agenta, eventy, schvalování), REST `/api/projects` a `/api/sessions`. Vše kromě `/health`
//! a `/status` chrání lokální token (`data/auth.token`; UI ho čte ze souboru, WS ho posílá
//! v `?token=`, REST v `Authorization: Bearer`). OpenAI `/v1` (modul `openai`); později MCP `/mcp`.

pub mod gpu;
pub mod hub;
mod branches;
mod media;
mod prepare;
mod voice;
pub mod openai;
mod panels;
mod childjob;
mod evolve;
mod kb;
mod train;
mod settings;
mod skills;
pub mod chatbot;
pub mod discord;
pub mod link;
mod modules;
pub mod phone;
pub mod telegram;

use std::path::Path;
use std::sync::Arc;

use axum::extract::ws::{Message as WsMessage, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router, routing::get};
use futures::{Sink, SinkExt, Stream, StreamExt};
use serde::Deserialize;
use tokio::sync::watch;

pub use hub::{ClientMsg, Hub, ServerMsg};

pub fn router() -> Router {
    Router::new().route("/health", get(|| async { "ok" }))
}

/// Router se `/status`: aktuální JSON z `watch` kanálu (skládá démon).
pub fn router_with_status(status: watch::Receiver<serde_json::Value>) -> Router {
    router().route(
        "/status",
        get(move || {
            let v = status.borrow().clone();
            async move { Json(v) }
        }),
    )
}

/// Spustí server na adrese (např. `127.0.0.1:7700`).
pub async fn serve(addr: &str) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, router()).await
}

/// Spustí server se `/status` (a s hubem relací, je-li); skončí, když `shutdown` přejde na `true`.
pub async fn serve_with_status(
    listener: tokio::net::TcpListener,
    status: watch::Receiver<serde_json::Value>,
    hub: Option<(Arc<Hub>, String)>,
    mut shutdown: watch::Receiver<bool>,
) -> std::io::Result<()> {
    let mut app = router_with_status(status);
    if let Some((hub, token)) = hub {
        app = app.merge(api_router(hub, token));
    }
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = shutdown.wait_for(|s| *s).await;
        })
        .await
}

/// Token API: přečte `path`, nebo vytvoří nový (32 B z náhody OS, hex).
pub fn ensure_token(path: &Path) -> std::io::Result<String> {
    if let Ok(t) = std::fs::read_to_string(path) {
        let t = t.trim().to_string();
        if t.len() >= 32 {
            return Ok(t);
        }
    }
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| std::io::Error::other(e.to_string()))?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, &token)?;
    Ok(token)
}

/// Porovnání bez předčasného konce (délka tokenu je veřejná).
fn token_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[derive(Clone)]
struct ApiState {
    hub: Arc<Hub>,
    token: Arc<String>,
}

impl ApiState {
    fn authorized(&self, headers: &HeaderMap, query_token: Option<&str>) -> bool {
        let bearer = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "));
        bearer
            .or(query_token)
            .is_some_and(|t| token_eq(t, &self.token))
    }
}

#[derive(Deserialize)]
struct TokenQuery {
    token: Option<String>,
    project: Option<String>,
}

pub fn api_router(hub: Arc<Hub>, token: String) -> Router {
    let token = Arc::new(token);
    let state = ApiState {
        hub: hub.clone(),
        token: token.clone(),
    };
    Router::new()
        .route("/ws", get(ws_handler))
        .route("/api/projects", get(api_projects))
        .route("/api/sessions", get(api_sessions))
        .route("/api/monitor", get(api_monitor))
        .route("/metrics", get(metrics))
        .route("/api/shutdown", axum::routing::post(api_shutdown))
        .with_state(state.clone())
        .merge(media::router(state.clone()))
        .merge(voice::router(state))
        .merge(gpu::router(hub.clone(), token.clone()))
        .merge(openai::router(hub, token))
}

fn unauthorized() -> Response {
    (StatusCode::UNAUTHORIZED, "chybí nebo nesedí token (data/auth.token)").into_response()
}

async fn api_projects(
    State(st): State<ApiState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !st.authorized(&headers, q.token.as_deref()) {
        return unauthorized();
    }
    match st.hub.projects().await {
        Ok(p) => Json(p).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_sessions(
    State(st): State<ApiState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
) -> Response {
    if !st.authorized(&headers, q.token.as_deref()) {
        return unauthorized();
    }
    let Some(project) = q.project else {
        return (StatusCode::BAD_REQUEST, "chybí ?project=").into_response();
    };
    match st.hub.sessions(&project).await {
        Ok(s) => Json(s).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Snímek monitoringu (JSON) – `golem monitor`, desktop.
async fn api_monitor(State(st): State<ApiState>, headers: HeaderMap, Query(q): Query<TokenQuery>) -> Response {
    if !st.authorized(&headers, q.token.as_deref()) {
        return unauthorized();
    }
    Json(st.hub.monitor().await).into_response()
}

#[derive(Deserialize)]
struct ShutdownQuery {
    #[serde(default)]
    force: bool,
}

/// Ukončí démona i s modely. Když agent pracuje, odmítne (409), pokud není `?force=true`.
/// Token jen v hlavičce.
async fn api_shutdown(
    State(st): State<ApiState>,
    headers: HeaderMap,
    Query(q): Query<ShutdownQuery>,
) -> Response {
    if !st.authorized(&headers, None) {
        return unauthorized();
    }
    if !q.force && st.hub.running_session().await.is_some() {
        return (StatusCode::CONFLICT, "Golem právě pracuje").into_response();
    }
    st.hub.request_shutdown();
    Json(serde_json::json!({"pid": std::process::id()})).into_response()
}

/// Prometheus metriky. Bez tokenu (jako `/health` a `/status`): jen čísla, žádný obsah relací,
/// démon poslouchá na 127.0.0.1; `[server] metrics = false` je vypne.
async fn metrics(State(st): State<ApiState>) -> Response {
    if st.hub.config(&["server", "metrics"]).and_then(|v| v.as_bool()) == Some(false) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let snap = st.hub.monitor().await;
    let d = &snap["daemon"];
    let extra = [
        ("uptime_seconds", d["uptime_s"].as_f64().unwrap_or(0.0)),
        ("ui_clients", d["clients"].as_f64().unwrap_or(0.0)),
        ("agent_running", if d["running_session"].is_null() { 0.0 } else { 1.0 }),
        ("pending_approvals", d["pending_approvals"].as_f64().unwrap_or(0.0)),
    ];
    (
        [(axum::http::header::CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")],
        golem_app::monitor::prometheus_text(&snap, &extra),
    )
        .into_response()
}

async fn ws_handler(
    State(st): State<ApiState>,
    headers: HeaderMap,
    Query(q): Query<TokenQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    if !st.authorized(&headers, q.token.as_deref()) {
        return unauthorized();
    }
    ws.on_upgrade(move |socket| async move {
        let (sink, stream) = socket.split();
        let sink = sink.with(async |t: String| Ok::<_, axum::Error>(WsMessage::Text(t.into())));
        let texts = stream
            .take_while(|m| std::future::ready(!matches!(m, Err(_) | Ok(WsMessage::Close(_)))))
            .filter_map(async |m| match m {
                Ok(WsMessage::Text(t)) => Some(t.to_string()),
                _ => None,
            });
        talk(st.hub, Box::pin(sink), Box::pin(texts), None).await
    })
}

/// Prázdná zpráva pro telefon, ať je poznat přerušené spojení.
const BEAT: std::time::Duration = std::time::Duration::from_secs(40);

/// Jeden klient (okno, nebo `phone` = id telefonu): posílá mu eventy busu a zprávy hubu, čte jeho příkazy.
pub(crate) async fn talk<S, R>(hub: Arc<Hub>, mut sink: S, mut stream: R, phone: Option<String>)
where
    S: Sink<String> + Unpin + Send + 'static,
    R: Stream<Item = String> + Unpin,
{
    hub.client_connected();
    let (tx, mut rx) = tokio::sync::mpsc::channel::<ServerMsg>(256);
    let mut bus = hub.bus.subscribe();
    let mut out = hub.out.subscribe();
    let mut notes = hub.notifier().subscribe();
    greet(&hub, &tx).await;
    let is_phone = phone.is_some();
    let language = hub.clone();
    let writer = tokio::spawn(async move {
        let mut beat = tokio::time::interval(BEAT);
        loop {
            let mut msg = tokio::select! {
                _ = beat.tick(), if is_phone => {
                    if sink.send(String::new()).await.is_err() {
                        break;
                    }
                    continue;
                }
                m = rx.recv() => match m { Some(m) => m, None => break },
                e = bus.recv() => match e {
                    Ok(event) => ServerMsg::Event { event },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => ServerMsg::Error {
                        message: format!("UI nestíhá – vynecháno {n} eventů"),
                    },
                    Err(_) => break,
                },
                o = out.recv() => match o {
                    Ok(m) => m,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                },
                n = notes.recv() => match n {
                    Ok(notification) => ServerMsg::Notification { notification },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                },
            };
            if is_phone {
                phone::lighter(&mut msg, || language.language());
            }
            let Ok(text) = serde_json::to_string(&msg) else {
                continue;
            };
            if sink.send(text).await.is_err() {
                break;
            }
        }
    });
    let mut focused = false;
    while let Some(text) = stream.next().await {
        if text.is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<ClientMsg>(&text) {
            Ok(ClientMsg::Sync) => {
                greet(&hub, &tx).await;
                None
            }
            Ok(msg) if is_phone && !phone::allowed(&msg) => Some(refused(msg)),
            Ok(ClientMsg::OpenSession { project, .. }) if is_phone && !hub.knows_project(&project).await => Some(ServerMsg::Error {
                message: "z telefonu jde otevřít jen projekt, se kterým už Golem pracoval".into(),
            }),
            Ok(ClientMsg::UiFocus { focused: f }) => {
                if f != focused {
                    focused = f;
                    hub.notifier().focus(f);
                }
                None
            }
            Ok(msg) => {
                if let (Some(device), ClientMsg::Approve { request_id, answer }) = (&phone, &msg) {
                    hub.audit("phone.approved", serde_json::json!({"device": device, "request_id": request_id, "answer": answer})).await;
                }
                // dlouhé operace (otevření relace) neblokují čtení dalších zpráv
                let hub = hub.clone();
                let tx = tx.clone();
                tokio::spawn(async move {
                    if let Some(r) = hub.handle(msg).await {
                        let _ = tx.send(r).await;
                    }
                });
                None
            }
            Err(e) => Some(ServerMsg::Error {
                message: format!("neplatná zpráva: {e}"),
            }),
        };
        if let Some(r) = reply
            && tx.send(r).await.is_err()
        {
            break;
        }
    }
    writer.abort();
    if focused {
        hub.notifier().focus(false);
    }
    hub.client_disconnected();
}

/// Pozdrav nebo srovnání po návratu do aplikace: co běží a co čeká na povolení.
async fn greet(hub: &Hub, tx: &tokio::sync::mpsc::Sender<ServerMsg>) {
    let _ = tx
        .send(ServerMsg::Hello {
            version: env!("CARGO_PKG_VERSION").into(),
            running: hub.running_session().await,
            language: hub.language(),
            default_mode: hub.default_mode(),
        })
        .await;
    for m in hub.pending_approvals() {
        let _ = tx.send(m).await;
    }
}

/// Odpověď telefonu na to, co se dělá jen u počítače.
fn refused(msg: ClientMsg) -> ServerMsg {
    let message = "tohle z telefonu nejde, udělej to v Golemovi na počítači";
    match msg {
        ClientMsg::Panel { req, .. } => ServerMsg::Panel { req, result: serde_json::json!({"error": message}) },
        ClientMsg::Memory { req, .. } => ServerMsg::Memory { req, result: serde_json::json!({"error": message}) },
        _ => ServerMsg::Error { message: message.into() },
    }
}

/// Prostředí testů: kopie nastavení a promptů v dočasné složce `dir`. Propojení telefonu zapisuje do
/// `config/local.toml`, takže test nikdy nesmí běžet nad skutečnou složkou Golema.
#[cfg(test)]
pub(crate) fn test_env(dir: &std::path::Path) -> golem_app::GolemEnv {
    fn copy(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if e.path().is_dir() {
                copy(&e.path(), &to.join(&name));
            } else if name != "local.toml" && !name.contains(".local.") && !name.starts_with("mcp") {
                std::fs::copy(e.path(), to.join(&name)).unwrap();
            }
        }
    }
    let repo = golem_app::GolemEnv::load().unwrap().root;
    for d in ["config", "prompts"] {
        copy(&repo.join(d), &dir.join(d));
    }
    golem_app::GolemEnv::load_from(dir.to_path_buf()).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_file_and_compare() {
        let dir = std::env::temp_dir().join(format!("golem-token-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("auth.token");
        let t = ensure_token(&p).unwrap();
        assert_eq!(t.len(), 64);
        assert!(t.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(ensure_token(&p).unwrap(), t, "stejný token při dalším startu");
        assert!(token_eq(&t, &t.clone()));
        assert!(!token_eq(&t, &t[..63]));
        let mut other = t.clone();
        other.replace_range(0..1, if t.starts_with('a') { "b" } else { "a" });
        assert!(!token_eq(&t, &other));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
