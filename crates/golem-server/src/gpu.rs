//! `/api/gpu` (docs/13 kap. 3): stav GPU arbitra a půjčování pro procesy mimo démona (media
//! worker, trenažér, `golem gpu run`). Lease drží žadatel obnovováním; když spadne, po `ttl_s` propadne.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use golem_app::gpu::{GpuArbiter, GpuError, LeaseKind, LeaseRequest, Priority};
use serde::Deserialize;
use serde_json::json;

use crate::{Hub, token_eq};

#[derive(Clone)]
struct GpuState {
    hub: Arc<Hub>,
    token: Arc<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LeaseBody {
    kind: LeaseKind,
    owner: String,
    vram_mib: Option<u32>,
    priority: Option<Priority>,
    ttl_s: Option<u64>,
    wait_s: Option<u64>,
}

#[derive(Deserialize, Default)]
struct RenewBody {
    ttl_s: Option<u64>,
}

const DEFAULT_TTL_S: u64 = 60;

fn ttl(s: Option<u64>) -> Duration {
    Duration::from_secs(s.unwrap_or(DEFAULT_TTL_S).clamp(5, 600))
}

pub fn router(hub: Arc<Hub>, token: Arc<String>) -> Router {
    Router::new()
        .route("/api/gpu", get(status))
        .route("/api/gpu/leases", post(acquire))
        .route("/api/gpu/leases/{id}", delete(release))
        .route("/api/gpu/leases/{id}/renew", post(renew))
        .with_state(GpuState { hub, token })
}

fn error(code: StatusCode, message: impl std::fmt::Display) -> Response {
    (code, Json(json!({"error": message.to_string()}))).into_response()
}

impl GpuState {
    fn arbiter(&self, headers: &HeaderMap) -> Result<GpuArbiter, Box<Response>> {
        let ok = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .is_some_and(|t| token_eq(t, &self.token));
        if !ok {
            return Err(Box::new(crate::unauthorized()));
        }
        self.hub.gpu().ok_or_else(|| {
            Box::new(error(
                StatusCode::NOT_FOUND,
                "GPU arbiter v tomhle démonu neběží",
            ))
        })
    }
}

async fn status(State(st): State<GpuState>, headers: HeaderMap) -> Response {
    match st.arbiter(&headers) {
        Ok(a) => Json(a.status()).into_response(),
        Err(r) => *r,
    }
}

async fn acquire(
    State(st): State<GpuState>,
    headers: HeaderMap,
    Json(b): Json<LeaseBody>,
) -> Response {
    let arbiter = match st.arbiter(&headers) {
        Ok(a) => a,
        Err(r) => return *r,
    };
    let training = b.kind == LeaseKind::TrainLocal;
    let req = LeaseRequest {
        kind: b.kind,
        vram_mib: b.vram_mib,
        priority: b.priority.unwrap_or(if training {
            Priority::Background
        } else {
            Priority::Interactive
        }),
        owner: b.owner.chars().take(80).collect(),
        wait: Duration::from_secs(b.wait_s.unwrap_or_else(|| st.hub.gpu_wait_s())),
        ttl: Some(ttl(b.ttl_s)),
    };
    match arbiter.acquire(req).await {
        Ok(l) => Json(json!({"id": l.detach(), "ttl_s": ttl(b.ttl_s).as_secs()})).into_response(),
        Err(e) => {
            let code = match e {
                GpuError::Timeout(_) => StatusCode::GATEWAY_TIMEOUT,
                GpuError::NoRoom { .. } | GpuError::Evict(_) => StatusCode::CONFLICT,
                GpuError::NotLeasable => StatusCode::BAD_REQUEST,
            };
            error(code, e)
        }
    }
}

async fn renew(
    State(st): State<GpuState>,
    headers: HeaderMap,
    Path(id): Path<u64>,
    body: Option<Json<RenewBody>>,
) -> Response {
    let ttl = ttl(body.and_then(|b| b.0.ttl_s));
    match st.arbiter(&headers) {
        Ok(a) if a.renew(id, ttl) => Json(json!({"id": id})).into_response(),
        Ok(_) => error(StatusCode::NOT_FOUND, "lease už neplatí"),
        Err(r) => *r,
    }
}

async fn release(State(st): State<GpuState>, headers: HeaderMap, Path(id): Path<u64>) -> Response {
    match st.arbiter(&headers) {
        Ok(a) if a.release(id) => StatusCode::NO_CONTENT.into_response(),
        Ok(_) => error(StatusCode::NOT_FOUND, "lease už neplatí"),
        Err(r) => *r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use golem_app::gpu::VramProbe;
    use serde_json::Value;

    struct Free(u32);

    #[async_trait::async_trait]
    impl VramProbe for Free {
        async fn free_mib(&self) -> Option<u32> {
            Some(self.0)
        }
        async fn holders(&self) -> Vec<String> {
            vec!["cizi.exe (PID 1)".into()]
        }
    }

    #[tokio::test]
    async fn lease_over_http() {
        let dir = std::env::temp_dir().join(format!("golem-gpuapi-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut env = golem_app::GolemEnv::load().unwrap();
        let t = env.config.as_table_mut().unwrap();
        let app = t
            .entry("app")
            .or_insert(toml::Value::Table(Default::default()));
        let data = toml::Value::String(dir.to_string_lossy().to_string());
        app.as_table_mut().unwrap().insert("data_dir".into(), data);
        let store = golem_store::SqliteStore::open(dir.join("golem.db"))
            .await
            .unwrap();
        let hub = Hub::new(env, Arc::new(store));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/api/gpu", l.local_addr().unwrap());
        let app = router(hub.clone(), Arc::new("tajny-token".into()));
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        let http = reqwest::Client::new();
        let call = |method: &str, path: &str, body: Value| {
            let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
            let r = http.request(method, format!("{base}{path}"));
            r.bearer_auth("tajny-token").json(&body).send()
        };
        assert_eq!(http.get(&base).send().await.unwrap().status(), 401);
        assert_eq!(call("GET", "", json!({})).await.unwrap().status(), 404);
        hub.set_gpu(GpuArbiter::new(vec![], Arc::new(Free(7000)), 512, None));

        let big = json!({"kind": "music", "owner": "t", "vram_mib": 9000});
        let r = call("POST", "/leases", big).await.unwrap();
        assert_eq!(r.status(), 409);
        let e: Value = r.json().await.unwrap();
        assert!(e["error"].as_str().unwrap().contains("cizi.exe"));
        let ok = json!({"kind": "diffusion", "owner": "t", "vram_mib": 5000});
        let r = call("POST", "/leases", ok).await.unwrap();
        let id = r.json::<Value>().await.unwrap()["id"].clone();
        let st: Value = call("GET", "", json!({}))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            (&st["lease"]["id"], &st["lease"]["ready"]),
            (&id, &json!(true))
        );
        let wait = json!({"kind": "sfx", "owner": "u", "vram_mib": 100, "wait_s": 0});
        assert_eq!(call("POST", "/leases", wait).await.unwrap().status(), 504);
        let lease = format!("/leases/{id}");
        let renew = call("POST", &format!("{lease}/renew"), json!({"ttl_s": 30}));
        assert_eq!(renew.await.unwrap().status(), 200);
        assert_eq!(
            call("DELETE", &lease, json!({})).await.unwrap().status(),
            204
        );
        assert_eq!(
            call("DELETE", &lease, json!({})).await.unwrap().status(),
            404
        );
        let main = json!({"kind": "llm_main", "owner": "t"});
        assert_eq!(call("POST", "/leases", main).await.unwrap().status(), 400);

        // vypnutí démona: jen s tokenem v hlavičce
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/shutdown", l.local_addr().unwrap());
        let app = crate::api_router(hub.clone(), "tajny-token".into());
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        let quit = || tokio::time::timeout(Duration::from_millis(300), hub.shutdown_requested());
        for u in [url.clone(), format!("{url}?token=tajny-token&force=true")] {
            assert_eq!(http.post(u).send().await.unwrap().status(), 401);
        }
        assert!(quit().await.is_err());
        let r = http.post(&url).bearer_auth("tajny-token").send();
        assert_eq!(r.await.unwrap().status(), 200);
        assert!(quit().await.is_ok());
    }
}
