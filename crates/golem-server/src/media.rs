//! `/api/media` (docs/13 kap. 3): knihovna hotových médií. Soubor si UI bere přes `<img>`, proto
//! smí token být i v dotazu (stejně jako u `/ws`); server poslouchá jen na 127.0.0.1.

use std::path::PathBuf;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use golem_app::media;
use serde::Deserialize;
use serde_json::json;

use crate::{ApiState, unauthorized};

const MAX_ITEMS: usize = 500;

#[derive(Deserialize)]
struct MediaQuery {
    token: Option<String>,
    limit: Option<usize>,
}

pub(crate) fn router(state: ApiState) -> Router {
    Router::new()
        .route("/api/media", get(list))
        .route("/api/media/{month}/{name}", get(file).delete(remove))
        .route("/api/image/{hash}", get(chat_image))
        .with_state(state)
}

fn dir(st: &ApiState) -> PathBuf {
    media::media_dir(st.hub.env())
}

async fn list(
    State(st): State<ApiState>,
    headers: HeaderMap,
    Query(q): Query<MediaQuery>,
) -> Response {
    if !st.authorized(&headers, q.token.as_deref()) {
        return unauthorized();
    }
    let limit = q.limit.unwrap_or(100).min(MAX_ITEMS);
    Json(json!({"items": media::library(&dir(&st), limit)})).into_response()
}

fn content_type(name: &str) -> &'static str {
    match name.rsplit('.').next() {
        Some("png") => "image/png",
        Some("wav") => "audio/wav",
        Some("mp3") => "audio/mpeg",
        Some("mp4") => "video/mp4",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    }
}

async fn file(
    State(st): State<ApiState>,
    headers: HeaderMap,
    Path((month, name)): Path<(String, String)>,
    Query(q): Query<MediaQuery>,
) -> Response {
    if !st.authorized(&headers, q.token.as_deref()) {
        return unauthorized();
    }
    let Some(path) = media::media_file(&dir(&st), &format!("{month}/{name}")) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    match part(&path, range).await {
        Ok((status, bytes, range)) => (
            status,
            [
                (header::CONTENT_TYPE, content_type(&name)),
                // jména jsou jedinečná, obsah se nemění
                (
                    header::CACHE_CONTROL,
                    "private, max-age=31536000, immutable",
                ),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                (header::ACCEPT_RANGES, "bytes"),
            ],
            range.map(|r| [(header::CONTENT_RANGE, r)]),
            bytes,
        )
            .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Celý soubor, nebo jeho kousek podle hlavičky `Range` (posouvání v nahrávce a videu).
async fn part(
    path: &std::path::Path,
    range: Option<&str>,
) -> std::io::Result<(StatusCode, Vec<u8>, Option<String>)> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let mut f = tokio::fs::File::open(path).await?;
    let size = f.metadata().await?.len();
    let mut bytes = vec![];
    let Some((from, to)) = range.and_then(|r| wanted(r, size)) else {
        f.read_to_end(&mut bytes).await?;
        return Ok((StatusCode::OK, bytes, None));
    };
    f.seek(std::io::SeekFrom::Start(from)).await?;
    f.take(to - from + 1).read_to_end(&mut bytes).await?;
    let range = format!("bytes {from}-{to}/{size}");
    Ok((StatusCode::PARTIAL_CONTENT, bytes, Some(range)))
}

/// Jeden rozsah `bytes=od-do`, `od-` nebo `-posledních`; čemu nerozumí, to pošle celé.
fn wanted(range: &str, size: u64) -> Option<(u64, u64)> {
    let (from, to) = range.strip_prefix("bytes=")?.split_once('-')?;
    let last = size.checked_sub(1)?;
    let (from, to) = match (from.trim(), to.trim()) {
        ("", n) => (size.saturating_sub(n.parse().ok()?), last),
        (a, "") => (a.parse().ok()?, last),
        (a, b) => (a.parse().ok()?, b.parse::<u64>().ok()?.min(last)),
    };
    (from <= to).then_some((from, to))
}

/// Obrázek z chatu (blob). Vydá jen PNG a JPG, ostatní bloby (verze souborů) ne.
async fn chat_image(
    State(st): State<ApiState>,
    headers: HeaderMap,
    Path(hash): Path<String>,
    Query(q): Query<MediaQuery>,
) -> Response {
    if !st.authorized(&headers, q.token.as_deref()) {
        return unauthorized();
    }
    // v odpovědi modelu bývá adresa zkrácená
    let bytes = media::chat_image(&st.hub.env().data_dir().join("blobs"), &hash)
        .and_then(|p| std::fs::read(p).ok())
        .unwrap_or_default();
    let Some(mime) = golem_tools::fs::image_mime(&bytes) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let cache = "private, max-age=31536000, immutable";
    (
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, cache),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        bytes,
    )
        .into_response()
}

/// Obrázek z chatu jako data URL (telefon na `/api/image` nedosáhne).
pub(crate) fn data_url(env: &golem_app::GolemEnv, hash: &str) -> Option<String> {
    use base64::Engine;
    let hash = hash.strip_prefix("b3:").unwrap_or(hash);
    let bytes = std::fs::read(media::chat_image(&env.data_dir().join("blobs"), hash)?).ok()?;
    let mime = golem_tools::fs::image_mime(&bytes)?;
    Some(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

async fn remove(
    State(st): State<ApiState>,
    headers: HeaderMap,
    Path((month, name)): Path<(String, String)>,
) -> Response {
    // mazání jen s hlavičkou, ne přes adresu
    if !st.authorized(&headers, None) {
        return unauthorized();
    }
    match media::remove(&dir(&st), &format!("{month}/{name}")) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::NOT_FOUND, Json(json!({"error": e.to_string()}))).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(wanted("bytes=0-", 10), Some((0, 9)));
        assert_eq!(wanted("bytes=2-5", 10), Some((2, 5)));
        assert_eq!(wanted("bytes=8-99", 10), Some((8, 9)));
        assert_eq!(wanted("bytes=-3", 10), Some((7, 9)));
        for whole in [
            "bytes=10-",
            "bytes=5-2",
            "bytes=0-1,4-5",
            "items=0-1",
            "bytes=-",
        ] {
            assert_eq!(wanted(whole, 10), None, "{whole}");
        }
        assert_eq!(wanted("bytes=0-", 0), None);
    }
}
