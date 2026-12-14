//! Brána (docs/13 kap. 3): REST, WebSocket `/ws`, SSE, OpenAI-kompatibilní `/v1`, MCP `/mcp`.
//! Kostra: jen `/health`; zbytek ve F1/F2.

use axum::{Router, routing::get};

pub fn router() -> Router {
    Router::new().route("/health", get(|| async { "ok" }))
}

/// Spustí server na adrese (např. `127.0.0.1:7700`).
pub async fn serve(addr: &str) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, router()).await
}
