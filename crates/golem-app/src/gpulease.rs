//! Klient GPU arbitra démona (docs/03 kap. 9): půjčí GPU, drží ji obnovováním a po skončení
//! vrátí. Používají ho obrázky, zvuk a `golem gpu run` – ať běží v démonu, nebo mimo něj.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, bail};
use golem_gpu::{LeaseKind, Priority, VramProbe};
use reqwest::Method;
use serde_json::{Value, json};

use crate::GolemEnv;

/// Platnost leasu bez obnovy; obnovuje se třikrát častěji.
pub const TTL_S: u64 = 60;

#[derive(Clone)]
pub struct GpuClient {
    base: String,
    token_file: PathBuf,
    http: reqwest::Client,
}

/// Držená GPU. Dropnutím se vrátí.
pub struct HeldLease {
    client: Option<(GpuClient, u64)>,
    renew: Option<tokio::task::JoinHandle<()>>,
}

impl GpuClient {
    pub fn from_env(env: &GolemEnv) -> anyhow::Result<Self> {
        let server = |k: &str| env.get(&["server", k]);
        let host = server("host")
            .and_then(|v| v.as_str())
            .unwrap_or("127.0.0.1");
        let port = server("port").and_then(|v| v.as_integer()).unwrap_or(7700);
        let token = server("auth_token_file")
            .and_then(|v| v.as_str())
            .unwrap_or("data/auth.token");
        Ok(Self {
            base: format!("http://{host}:{port}/api/gpu"),
            token_file: env.root.join(token),
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(3))
                .build()?,
        })
    }

    pub async fn call(&self, method: Method, path: &str, body: Value) -> anyhow::Result<Value> {
        let token = std::fs::read_to_string(&self.token_file)
            .with_context(|| format!("token démona {}", self.token_file.display()))?;
        let r = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(token.trim())
            .json(&body)
            .send()
            .await
            .map_err(|e| anyhow::Error::new(e.without_url()).context("démon neběží"))?;
        let status = r.status();
        let text = r.text().await.unwrap_or_default();
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if !status.is_success() {
            bail!("{}", v["error"].as_str().unwrap_or(&text));
        }
        Ok(v)
    }

    pub async fn status(&self) -> anyhow::Result<Value> {
        self.call(Method::GET, "", Value::Null).await
    }

    /// Půjčí GPU a na pozadí ji obnovuje, dokud se `HeldLease` nezahodí.
    pub async fn acquire(
        &self,
        kind: LeaseKind,
        vram_mib: Option<u32>,
        priority: Option<Priority>,
        owner: &str,
    ) -> anyhow::Result<HeldLease> {
        let mut body = json!({"kind": kind, "owner": owner, "ttl_s": TTL_S});
        if let Some(v) = vram_mib {
            body["vram_mib"] = json!(v);
        }
        if let Some(p) = priority {
            body["priority"] = json!(p);
        }
        let v = self.call(Method::POST, "/leases", body).await?;
        let id = v["id"].as_u64().context("démon nevrátil id leasu")?;
        let me = self.clone();
        let renew = tokio::spawn(async move {
            let mut t = tokio::time::interval(Duration::from_secs(TTL_S / 3));
            t.tick().await;
            loop {
                t.tick().await;
                let path = format!("/leases/{id}/renew");
                if let Err(e) = me.call(Method::POST, &path, json!({"ttl_s": TTL_S})).await {
                    tracing::warn!("GPU se nepodařilo prodloužit: {e}");
                }
            }
        });
        Ok(HeldLease {
            client: Some((self.clone(), id)),
            renew: Some(renew),
        })
    }

    /// Jako `acquire`, ale bez démona se spokojí s tím, že je VRAM dost volná.
    pub async fn acquire_or_free(
        &self,
        kind: LeaseKind,
        vram_mib: u32,
        owner: &str,
    ) -> anyhow::Result<HeldLease> {
        if self.status().await.is_ok() {
            return self.acquire(kind, Some(vram_mib), None, owner).await;
        }
        let free = golem_gpu::NvidiaSmi.free_mib().await;
        match free {
            Some(f) if f >= vram_mib => Ok(HeldLease {
                client: None,
                renew: None,
            }),
            Some(f) => bail!(
                "na GPU je volných {f} MiB, potřeba {vram_mib}; spusť golem-daemon, ten modely na chvíli odloží"
            ),
            None => bail!("GPU nejde změřit (nvidia-smi) a démon neběží"),
        }
    }
}

impl HeldLease {
    /// Vrátí GPU a počká na potvrzení.
    pub async fn release(mut self) -> anyhow::Result<()> {
        if let Some(t) = self.renew.take() {
            t.abort();
        }
        match self.client.take() {
            Some((c, id)) => c
                .call(Method::DELETE, &format!("/leases/{id}"), Value::Null)
                .await
                .map(|_| ()),
            None => Ok(()),
        }
    }
}

impl Drop for HeldLease {
    fn drop(&mut self) {
        if let Some(t) = self.renew.take() {
            t.abort();
        }
        if let Some((c, id)) = self.client.take()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            // zrušený nástroj: vrátit na pozadí, jinak by GPU čekala na vypršení
            rt.spawn(async move {
                let _ = c
                    .call(Method::DELETE, &format!("/leases/{id}"), Value::Null)
                    .await;
            });
        }
    }
}
