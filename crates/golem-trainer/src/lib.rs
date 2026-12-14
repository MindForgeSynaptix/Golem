//! Orchestrace Trenažéru (docs/09). Rust řídí joby, GPU lease, registry a odhad VRAM;
//! trénink sám běží v `python/trainer` (Unsloth/TRL/PEFT) přes MCP – lokálně nebo na vzdálené GPU.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// Odpovídá `schemas/training-job.schema.json` (zkráceno).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrainingJob {
    pub name: String,
    pub base_model: String,
    pub dataset: String,
    pub method: String,
    pub target_modules: String,
    pub r#where: String,
    pub precision: String,
    pub max_seq_len: u32,
    pub batch_size: u32,
    pub lora_r: u32,
}

/// Hrubý odhad VRAM v GiB (kalibruje se naměřenými běhy; docs/09 kap. 4).
/// váhy (params × bajty) + LoRA a optimizer + aktivace (seq × batch × hidden × vrstvy × faktor).
pub fn estimate_vram_gib(
    total_params_b: f64,
    bytes_per_param: f64,
    trainable_params_m: f64,
    seq: u32,
    batch: u32,
    hidden: u32,
    layers: u32,
) -> f64 {
    let weights = total_params_b * 1e9 * bytes_per_param;
    let lora_and_optim = trainable_params_m * 1e6 * (2.0 + 2.0 + 8.0); // bf16 váhy + gradienty + Adam stavy (fp32)
    let activations = seq as f64 * batch as f64 * hidden as f64 * layers as f64 * 2.0 * 4.0; // s gradient checkpointingem hrubě
    (weights + lora_and_optim + activations) / 1024f64.powi(3) * 1.15 // +15 % režie (CUDA kontext, fragmentace)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Progress {
    pub step: u64,
    pub total_steps: u64,
    pub loss: f64,
    pub lr: f64,
    pub vram_mib: u64,
    pub eta_s: u64,
}

#[async_trait]
pub trait TrainerBackend: Send + Sync {
    async fn start(&self, job: &TrainingJob) -> Result<String, String>;
    async fn status(&self, job_id: &str) -> Result<Progress, String>;
    async fn stop(&self, job_id: &str) -> Result<(), String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_qlora_fits_8gb_but_35b_does_not() {
        // ~4B model v NF4 (0,55 B/param), LoRA 30M, seq 2048, batch 1
        let small = estimate_vram_gib(4.0, 0.55, 30.0, 2048, 1, 2560, 36);
        // 35B MoE v NF4 – i jen váhy přesahují 8 GB
        let big = estimate_vram_gib(35.0, 0.55, 30.0, 1024, 1, 2048, 40);
        assert!(small < 8.0, "small = {small}");
        assert!(big > 8.0, "big = {big}");
    }
}
