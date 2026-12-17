//! GPU/VRAM arbiter (docs/03 kap. 9, ADR-010). 8 GB VRAM nestačí na LLM + obrázky + hudbu naráz:
//! velké úlohy dostávají exkluzivní lease, interaktivní mají přednost, lease má timeout.
//! F4: uspání/obnova hlavního LLM (KV sloty), NVML telemetrie, priority ve frontě.

pub mod telemetry;

use std::sync::Arc;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LeaseKind {
    LlmMain,
    Diffusion,
    Music,
    Sfx,
    SttGpu,
    TrainLocal,
}

impl LeaseKind {
    /// Odhad VRAM v MiB (kalibrovat měřením).
    pub fn vram_mib(self) -> u32 {
        match self {
            Self::LlmMain => 6500,
            Self::Diffusion => 6000,
            Self::Music => 7000,
            Self::Sfx => 5000,
            Self::SttGpu => 1000,
            Self::TrainLocal => 7800,
        }
    }

    /// Velké úlohy potřebují GPU exkluzivně (hlavní LLM se musí uspat).
    pub fn exclusive(self) -> bool {
        !matches!(self, Self::SttGpu)
    }
}

/// Kroky uvolnění VRAM od nejlevnějšího (ADR-017, `[gpu] release_order` v configu).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseStep {
    /// Strata: `POST /v1/vram {"reserve_mib": N}` zmenší expert cache, model běží dál.
    VramElastic,
    /// Čtečka obrázků na CPU (uvolní ~0,9 GB).
    VisionCpu,
    /// Uložit KV sloty na disk a uspat LLM (llama.cpp i Strata: `/slots/{id}?action=save`).
    KvSaveSleep,
    /// Vypnout LLM úplně.
    Stop,
}

/// Plán uvolnění: projde kroky v pořadí, dokud odhad uvolněné VRAM nepokryje potřebu.
/// `gain_mib` vrací odhad uvolněné VRAM pro krok, nebo `None`, když ho backend neumí (VramElastic jen Strata).
pub fn release_plan(
    order: &[ReleaseStep],
    need_mib: u32,
    gain_mib: impl Fn(ReleaseStep) -> Option<u32>,
) -> Vec<ReleaseStep> {
    let mut plan = Vec::new();
    let mut freed = 0u32;
    for step in order {
        if freed >= need_mib {
            break;
        }
        if let Some(g) = gain_mib(*step) {
            plan.push(*step);
            freed = freed.saturating_add(g);
        }
    }
    plan
}

/// Držitel leasu; uvolní se dropnutím.
pub struct Lease {
    pub kind: LeaseKind,
    _permit: OwnedSemaphorePermit,
}

#[derive(Clone)]
pub struct GpuArbiter {
    exclusive: Arc<Semaphore>,
}

impl Default for GpuArbiter {
    fn default() -> Self {
        Self {
            exclusive: Arc::new(Semaphore::new(1)),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum GpuError {
    #[error("GPU obsazena déle než {0} s")]
    Timeout(u64),
    #[error("arbiter ukončen")]
    Closed,
}

impl GpuArbiter {
    /// Exkluzivní lease (čeká ve frontě). Před vydáním leasu pro média supervisor uspí LLM (F4).
    pub async fn acquire(&self, kind: LeaseKind, timeout_s: u64) -> Result<Lease, GpuError> {
        let fut = self.exclusive.clone().acquire_owned();
        match tokio::time::timeout(std::time::Duration::from_secs(timeout_s), fut).await {
            Ok(Ok(permit)) => Ok(Lease {
                kind,
                _permit: permit,
            }),
            Ok(Err(_)) => Err(GpuError::Closed),
            Err(_) => Err(GpuError::Timeout(timeout_s)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elastic_vram_first_then_sleep() {
        use ReleaseStep::*;
        let order = [VramElastic, VisionCpu, KvSaveSleep, Stop];
        // Strata: elastická cache uvolní až 4 GB → na 3 GB stačí první krok
        let strata = release_plan(&order, 3000, |s| match s {
            VramElastic => Some(4000),
            VisionCpu => Some(900),
            KvSaveSleep => Some(6500),
            Stop => Some(7000),
        });
        assert_eq!(strata, vec![VramElastic]);
        // llama.cpp: elastickou VRAM nemá → vision na CPU a pak uspání
        let llama = release_plan(&order, 3000, |s| match s {
            VramElastic => None,
            VisionCpu => Some(900),
            KvSaveSleep => Some(6500),
            Stop => Some(7000),
        });
        assert_eq!(llama, vec![VisionCpu, KvSaveSleep]);
    }

    #[tokio::test]
    async fn second_exclusive_lease_waits() {
        let gpu = GpuArbiter::default();
        let first = gpu.acquire(LeaseKind::Diffusion, 1).await.unwrap();
        assert!(gpu.acquire(LeaseKind::Music, 1).await.is_err());
        drop(first);
        assert!(gpu.acquire(LeaseKind::Music, 1).await.is_ok());
    }
}
