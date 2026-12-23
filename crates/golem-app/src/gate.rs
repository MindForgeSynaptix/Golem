//! Čekání na model, který GPU arbiter démona na čas odložil (docs/03 kap. 9). Když model
//! neodpovídá, klient se zeptá démona na `/status`: odložený nebo startující model počká,
//! jinak se chyba vrátí hned jako dřív.

use std::time::Duration;

use async_trait::async_trait;
use golem_llm::{Gate, GateWait};
use tokio::time::Instant;

use crate::GolemEnv;

pub struct DaemonGate {
    status_url: String,
    http: reqwest::Client,
    limit: Duration,
    poll: Duration,
}

impl DaemonGate {
    pub fn from_env(env: &GolemEnv) -> Self {
        let server = |k: &str| env.get(&["server", k]);
        let host = server("host")
            .and_then(|v| v.as_str())
            .unwrap_or("127.0.0.1");
        let port = server("port").and_then(|v| v.as_integer()).unwrap_or(7700);
        let limit = env
            .get(&["gpu", "lease_timeout_s"])
            .and_then(|v| v.as_integer())
            .unwrap_or(900)
            .max(1) as u64;
        Self::new(
            format!("http://{host}:{port}/status"),
            Duration::from_secs(limit),
            Duration::from_secs(1),
        )
    }

    fn new(status_url: String, limit: Duration, poll: Duration) -> Self {
        Self {
            status_url,
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(3))
                .build()
                .unwrap_or_default(),
            limit,
            poll,
        }
    }

    /// (stav, důvod) hlavního modelu podle démona.
    async fn state(&self) -> Option<(String, String)> {
        let r = self.http.get(&self.status_url).send().await.ok()?;
        let v: serde_json::Value = r.json().await.ok()?;
        let text = |k: &str| v["llm"][k].as_str().unwrap_or_default().to_string();
        Some((text("state"), text("reason")))
    }
}

#[async_trait]
impl Gate for DaemonGate {
    async fn wait(&self) -> GateWait {
        let deadline = Instant::now() + self.limit;
        let mut waited = false;
        loop {
            let Some((state, reason)) = self.state().await else {
                return GateWait::NotPaused;
            };
            match state.as_str() {
                // `stopped` = démon ho teprve spustí (první vteřiny), při vypínání už neodpovídá
                "paused" | "starting" | "stopped" | "restarting" => {}
                // po čekání je model zpátky; bez čekání selhalo spojení z jiného důvodu
                "ready" | "external" if waited => return GateWait::Ready,
                _ => return GateWait::NotPaused,
            }
            waited = true;
            if Instant::now() >= deadline {
                return GateWait::GaveUp(format!(
                    "model není ani po {} s zpátky ({})",
                    self.limit.as_secs(),
                    if reason.is_empty() { &state } else { &reason }
                ));
            }
            tokio::time::sleep(self.poll).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, routing::get};
    use serde_json::json;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Falešný démon: postupně vrací zadané stavy, poslední opakuje.
    async fn daemon(states: &'static [&'static str]) -> String {
        let n = Arc::new(AtomicUsize::new(0));
        let app =
            Router::new().route(
                "/status",
                get(move || {
                    let i = n.fetch_add(1, Ordering::SeqCst).min(states.len() - 1);
                    async move {
                        Json(json!({"llm": {"state": states[i], "reason": "GPU má trénink"}}))
                    }
                }),
            );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/status", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        url
    }

    fn gate(url: String, limit_ms: u64) -> DaemonGate {
        let ms = Duration::from_millis;
        DaemonGate::new(url, ms(limit_ms), ms(10))
    }

    #[tokio::test]
    async fn waits_only_for_paused_or_starting_model() {
        let url = daemon(&["paused", "paused", "starting", "ready"]).await;
        assert_eq!(gate(url, 5000).wait().await, GateWait::Ready);
        let url = daemon(&["ready"]).await;
        assert_eq!(gate(url, 5000).wait().await, GateWait::NotPaused);
        let url = daemon(&["paused", "failed"]).await;
        assert_eq!(gate(url, 5000).wait().await, GateWait::NotPaused);
        let url = daemon(&["stopped", "starting", "ready"]).await;
        assert_eq!(gate(url, 5000).wait().await, GateWait::Ready);
        let url = daemon(&["restarting", "failed"]).await;
        assert_eq!(gate(url, 5000).wait().await, GateWait::NotPaused);
        let url = daemon(&["disabled"]).await;
        assert_eq!(gate(url, 5000).wait().await, GateWait::NotPaused);
        let GateWait::GaveUp(why) = gate(daemon(&["paused"]).await, 50).wait().await else {
            panic!("měl to vzdát")
        };
        assert!(why.contains("GPU má trénink"));
    }

    /// Model, který „naběhne“, až na něj klient začne čekat.
    struct Boots(u16, AtomicUsize);

    #[async_trait]
    impl Gate for Boots {
        async fn wait(&self) -> GateWait {
            self.1.fetch_add(1, Ordering::SeqCst);
            let app = Router::new().route(
                "/tokenize",
                axum::routing::post(|| async { Json(json!({"tokens": [1, 2, 3]})) }),
            );
            let l = tokio::net::TcpListener::bind(("127.0.0.1", self.0))
                .await
                .unwrap();
            tokio::spawn(async move { axum::serve(l, app).await });
            GateWait::Ready
        }
    }

    #[tokio::test]
    async fn client_repeats_request_after_model_returns() {
        use golem_llm::{LlmBackend, LlmError, OpenAiClient};
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let client = || {
            OpenAiClient::new("t", format!("http://127.0.0.1:{port}"), Default::default()).unwrap()
        };
        // bez brány i s bránou, která o odložení neví, chyba hned
        let e = client().tokenize_count("x").await;
        assert!(matches!(e, Err(LlmError::Connection(_))));
        let g = Arc::new(gate(daemon(&["ready"]).await, 100));
        let e = client().with_gate(g).tokenize_count("x").await;
        assert!(matches!(e, Err(LlmError::Connection(_))));
        let g = Arc::new(gate(daemon(&["paused"]).await, 50));
        let e = client().with_gate(g).tokenize_count("x").await.unwrap_err();
        assert!(matches!(&e, LlmError::Busy(_)) && !e.is_transient());
        let boots = Arc::new(Boots(port, AtomicUsize::new(0)));
        let c = client().with_gate(boots.clone());
        assert_eq!(c.tokenize_count("x").await.unwrap(), 3);
        assert_eq!(c.tokenize_count("x").await.unwrap(), 3);
        assert_eq!(
            boots.1.load(Ordering::SeqCst),
            1,
            "běžící model bránu nevolá"
        );
    }
}
