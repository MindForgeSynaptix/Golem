//! GPU/VRAM arbiter (docs/03 kap. 9, ADR-010). 8 GB VRAM nestačí na LLM + obrázky + hudbu naráz:
//! velké úlohy si GPU půjčují ([`arbiter`]) a modely, které ji drží, se na tu dobu odloží.

pub mod arbiter;
pub mod telemetry;

/// RAM počítače zaokrouhlená na celé GB (16GB počítač hlásí o kousek méně).
pub fn ram_gb() -> Option<u64> {
    telemetry::ram_total_mib().map(|m| (m + 512) / 1024)
}

use serde::{Deserialize, Serialize};

pub use arbiter::{
    GpuArbiter, GpuError, Lease, LeaseRequest, NvidiaSmi, Priority, Resident, SavedLease,
    VramProbe,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaseKind {
    LlmMain,
    Diffusion,
    Music,
    Sfx,
    SttGpu,
    /// Vektory velkého importu dokumentů, když embedding jinak běží na procesoru.
    Embed,
    TrainLocal,
}

impl LeaseKind {
    /// Odhad VRAM v MiB, když ho žadatel neřekne (kalibrovat měřením).
    pub fn vram_mib(self) -> u32 {
        match self {
            Self::LlmMain => 6000, // bez cache expertů; s ní spotřebu počítá démon
            Self::Diffusion => 6000,
            Self::Music => 7000,
            Self::Sfx => 5000,
            Self::SttGpu => 1000,
            Self::Embed => 1100,
            Self::TrainLocal => 7500,
        }
    }

    /// Kvůli velkým úlohám se modely odkládají; malá se musí vejít vedle nich.
    pub fn exclusive(self) -> bool {
        !matches!(self, Self::SttGpu)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::LlmMain => "hlavní model",
            Self::Diffusion => "generování obrázku",
            Self::Music => "generování hudby",
            Self::Sfx => "generování zvuku",
            Self::SttGpu => "přepis řeči",
            Self::Embed => "zpracování dokumentů",
            Self::TrainLocal => "trénink",
        }
    }
}

/// Kroky uvolnění VRAM od nejlevnějšího (ADR-017, `[gpu] release_order` v configu).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseStep {
    /// Strata: `POST /v1/vram {"reserve_mib": N}` zmenší expert cache, model běží dál.
    VramElastic,
    /// Čtečka obrázků na CPU (uvolní ~0,9 GB). llama-server to za běhu neumí.
    VisionCpu,
    /// Uložit KV sloty na disk, zastavit LLM a po návratu sloty obnovit.
    KvSaveSleep,
    /// Zastavit LLM bez uložení KV.
    Stop,
}
