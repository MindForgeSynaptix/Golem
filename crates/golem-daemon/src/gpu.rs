//! Modely démona jako residenti GPU arbitra (docs/03 kap. 9): odložit = nechat doběhnout, uložit
//! KV sloty a zastavit proces přes supervisor; vrátit = znovu spustit a sloty obnovit.
//!
//! llama-server neumí uspat na povel (jen po nečinnosti), proto se zastavuje celý proces.
//! Naměřeno (F4, 8 850 tokenů v KV): odložení 0,7 s, návrat 9,6 s, další dotaz 4,7 s místo 21 s.

use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use golem_gpu::Resident;
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::supervisor::{ProcControl, ProcState};

/// Co se zachová přes zastavení hlavního modelu.
pub struct KvKeeper {
    /// `--slot-save-path`: odsud se po obnově soubory smažou.
    pub dir: PathBuf,
    /// Ukládat KV (`[gpu] release_order` obsahuje `kv_save_sleep`).
    pub save: bool,
    /// Jak dlouho nejvýš čekat, až model dokončí rozdělanou odpověď.
    pub idle_wait: Duration,
}

pub struct ProcResident {
    name: String,
    vram_mib: u32,
    base_url: String,
    control: ProcControl,
    kv: Option<KvKeeper>,
    start_timeout: Duration,
    /// Sloty uložené při odložení.
    saved: tokio::sync::Mutex<Vec<u64>>,
    http: reqwest::Client,
}

impl ProcResident {
    /// Hlavní model má `kv`; pomocné (embedding, reranker) žádný stav nedrží.
    pub fn new(
        name: &str,
        vram_mib: u32,
        base_url: String,
        control: ProcControl,
        kv: Option<KvKeeper>,
        start_timeout: Duration,
    ) -> Self {
        if let Some(kv) = &kv {
            // zbytky po démonu, který skončil uprostřed půjčené GPU
            for slot in 0..16 {
                let _ = std::fs::remove_file(kv.dir.join(Self::file(slot)));
            }
        }
        Self {
            base_url,
            name: name.into(),
            vram_mib,
            control,
            kv,
            start_timeout,
            saved: Default::default(),
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(120))
                .build()
                .unwrap_or_default(),
        }
    }

    fn file(slot: u64) -> String {
        format!("gpu-lease-slot{slot}.bin")
    }

    /// `/props` spící server nebudí (na rozdíl od `/slots`).
    async fn is_sleeping(&self) -> bool {
        let get = self.http.get(format!("{}/props", self.base_url));
        let Ok(r) = get.timeout(Duration::from_secs(3)).send().await else {
            return false;
        };
        let v: Value = r.json().await.unwrap_or_default();
        v["is_sleeping"].as_bool().unwrap_or(false)
    }

    /// (id, pracuje) všech slotů; `None` = server neodpovídá.
    async fn slots(&self) -> Option<Vec<(u64, bool)>> {
        let r = self
            .http
            .get(format!("{}/slots", self.base_url))
            .send()
            .await;
        let v: Value = r.ok()?.error_for_status().ok()?.json().await.ok()?;
        Some(
            v.as_array()?
                .iter()
                .filter_map(|s| {
                    Some((
                        s["id"].as_u64()?,
                        s["is_processing"].as_bool().unwrap_or(false),
                    ))
                })
                .collect(),
        )
    }

    async fn slot_action(&self, slot: u64, action: &str) -> Result<u64, String> {
        let r = self
            .http
            .post(format!("{}/slots/{slot}?action={action}", self.base_url))
            .json(&json!({"filename": Self::file(slot)}))
            .send()
            .await
            .map_err(|e| e.without_url().to_string())?;
        if !r.status().is_success() {
            return Err(format!("HTTP {}", r.status().as_u16()));
        }
        let v: Value = r.json().await.map_err(|e| e.without_url().to_string())?;
        Ok(v["n_saved"].as_u64().unwrap_or(0))
    }

    /// Počká, až žádný slot nepracuje, a uloží neprázdné. Rozdělaná odpověď se nikdy neutne.
    async fn drain(&self, kv: &KvKeeper) -> Result<Vec<u64>, String> {
        // spící model nic nepočítá a KV už nemá
        if self.is_sleeping().await {
            return Ok(vec![]);
        }
        let deadline = Instant::now() + kv.idle_wait;
        loop {
            // server, který neodpovídá (načítá se, spadl), nemá co dokončit ani uložit
            let Some(slots) = self.slots().await else {
                return Ok(vec![]);
            };
            if slots.iter().any(|(_, busy)| *busy) {
                if Instant::now() >= deadline {
                    return Err(format!(
                        "{} pracuje i po {} s čekání",
                        self.name,
                        kv.idle_wait.as_secs()
                    ));
                }
                // krátce: mezi voláními modelu bývá jen malá mezera
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
            let mut saved = vec![];
            if kv.save {
                for (slot, _) in &slots {
                    match self.slot_action(*slot, "save").await {
                        Ok(0) => self.discard(kv, *slot),
                        Ok(_) => saved.push(*slot),
                        // bez uloženého KV se historie jen přepočítá
                        Err(e) => tracing::warn!("gpu: KV slot {slot} se neuložil: {e}"),
                    }
                }
            }
            // během ukládání mohl přijít další požadavek
            match self.slots().await {
                Some(s) if s.iter().any(|(_, busy)| *busy) => continue,
                _ => return Ok(saved),
            }
        }
    }

    fn discard(&self, kv: &KvKeeper, slot: u64) {
        let _ = std::fs::remove_file(kv.dir.join(Self::file(slot)));
    }

    async fn wait_state(&self, limit: Duration, ok: impl Fn(&ProcState) -> bool) -> ProcState {
        let mut rx = self.control.state();
        let _ = tokio::time::timeout(limit, async {
            let _ = rx.wait_for(|s| ok(s)).await;
        })
        .await;
        rx.borrow().clone()
    }
}

#[async_trait]
impl Resident for ProcResident {
    fn name(&self) -> &str {
        &self.name
    }

    fn vram_mib(&self) -> u32 {
        self.vram_mib
    }

    fn cheap(&self) -> bool {
        self.kv.is_none()
    }

    fn evictable(&self) -> bool {
        // `Stopped` = supervisor teprve čeká na start: i ten se musí zadržet
        !matches!(
            *self.control.state().borrow(),
            ProcState::External | ProcState::Failed { .. } | ProcState::Paused { .. }
        )
    }

    async fn asleep(&self) -> bool {
        self.is_sleeping().await
    }

    async fn evict(&self, reason: &str) -> Result<(), String> {
        if let Some(kv) = &self.kv {
            *self.saved.lock().await = self.drain(kv).await?;
        }
        self.control.pause(reason);
        let state = self
            .wait_state(Duration::from_secs(30), |s| {
                !matches!(
                    s,
                    ProcState::Ready { .. }
                        | ProcState::Starting { .. }
                        | ProcState::Restarting { .. }
                )
            })
            .await;
        match state {
            ProcState::Paused { .. } | ProcState::Stopped | ProcState::Failed { .. } => Ok(()),
            other => Err(format!("{} se nezastavil ({other:?})", self.name)),
        }
    }

    async fn restore(&self) -> Result<(), String> {
        self.control.resume();
        let state = self
            .wait_state(self.start_timeout, |s| {
                matches!(
                    s,
                    ProcState::Ready { .. } | ProcState::External | ProcState::Failed { .. }
                )
            })
            .await;
        let saved = std::mem::take(&mut *self.saved.lock().await);
        let Some(kv) = &self.kv else {
            return match state {
                ProcState::Ready { .. } | ProcState::External => Ok(()),
                other => Err(format!("{other:?}")),
            };
        };
        if matches!(state, ProcState::Ready { .. }) {
            for slot in &saved {
                if let Err(e) = self.slot_action(*slot, "restore").await {
                    tracing::warn!("gpu: KV slot {slot} se neobnovil: {e}");
                }
            }
        }
        for slot in saved {
            self.discard(kv, slot);
        }
        match state {
            ProcState::Ready { .. } | ProcState::External => Ok(()),
            other => Err(format!("{other:?}")),
        }
    }
}
