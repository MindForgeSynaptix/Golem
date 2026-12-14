//! Brána (docs/13 kap. 3): REST, WebSocket `/ws`, SSE, OpenAI-kompatibilní `/v1`, MCP `/mcp`.
//! F1: `/health` a `/status` (stav démona a supervisovaných procesů); zbytek ve F2.

use axum::{Json, Router, routing::get};
use tokio::sync::watch;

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

/// Spustí server se `/status`; skončí, když `shutdown` přejde na `true`.
pub async fn serve_with_status(
    addr: &str,
    status: watch::Receiver<serde_json::Value>,
    mut shutdown: watch::Receiver<bool>,
) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, router_with_status(status))
        .with_graceful_shutdown(async move {
            let _ = shutdown.wait_for(|s| *s).await;
        })
        .await
}
