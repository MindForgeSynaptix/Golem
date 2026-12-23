//! Plán tréninku (docs/09 kap. 4 a 5): odhad VRAM a volba metody a dávky, která se na kartu vejde.
//! Joby, registr a měření jsou v `golem-app::train`, trénuje `python/trainer`.

use serde::{Deserialize, Serialize};

/// Co je potřeba vědět o základním modelu.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ModelInfo {
    pub params: u64,
    pub hidden: u32,
    pub layers: u32,
    pub vocab: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    /// `lora` (základ v BF16) nebo `qlora` (základ ve 4 bitech)
    pub method: String,
    pub batch: u32,
    /// Kolik dávek se sečte do jednoho kroku, aby efektivní dávka zůstala podle zadání.
    pub grad_accum: u32,
    pub vram_mib: u32,
}

/// Odhad VRAM v MiB: váhy, adaptér s gradienty a stavy Adama, aktivace a logity.
pub fn estimate_vram_mib(m: ModelInfo, four_bit: bool, lora_r: u32, seq: u32, batch: u32) -> u32 {
    let weights = m.params as f64 * if four_bit { 0.55 } else { 2.0 };
    // sedm vrstev s adaptérem na blok, každá r × (vstup + výstup), v průměru asi 2,6 × hidden
    let trainable = m.layers as f64 * 7.0 * lora_r as f64 * m.hidden as f64 * 2.6;
    let adapter = trainable * (4.0 + 4.0 + 8.0);
    let tokens = seq as f64 * batch as f64;
    // s gradient checkpointingem zůstává vstup každého bloku a jeden rozpočítaný blok
    let activations = tokens * m.hidden as f64 * (m.layers as f64 * 2.0 + 60.0);
    let logits = tokens * m.vocab as f64 * 4.0 * 2.0;
    let context = 700.0 * 1024.0 * 1024.0;
    ((weights + adapter + activations + logits) / 1024f64.powi(2) + context / 1024f64.powi(2))
        as u32
}

/// Největší dávka, která se vejde; nejdřív s přesnými vahami, pak ve 4 bitech.
/// `None` = model je na tuhle kartu moc velký.
pub fn plan(m: ModelInfo, limit_mib: u32, lora_r: u32, seq: u32, batch: u32) -> Option<Plan> {
    let batch = batch.max(1);
    for four_bit in [false, true] {
        let mut b = batch;
        while b >= 1 {
            let vram_mib = estimate_vram_mib(m, four_bit, lora_r, seq, b);
            // s přesnými vahami radši menší dávka než 4 bity, ale ne po jednom příkladu
            if vram_mib <= limit_mib && (four_bit || b * 4 >= batch) {
                return Some(Plan {
                    method: if four_bit { "qlora" } else { "lora" }.into(),
                    batch: b,
                    grad_accum: batch.div_ceil(b),
                    vram_mib,
                });
            }
            b /= 2;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALL: ModelInfo = ModelInfo {
        params: 600_000_000,
        hidden: 1024,
        layers: 28,
        vocab: 151_936,
    };
    const MIDDLE: ModelInfo = ModelInfo {
        params: 4_000_000_000,
        hidden: 2560,
        layers: 36,
        vocab: 151_936,
    };
    const LARGE: ModelInfo = ModelInfo {
        params: 35_000_000_000,
        hidden: 2048,
        layers: 40,
        vocab: 151_936,
    };

    #[test]
    fn method_and_batch_follow_the_card() {
        let p = plan(SMALL, 6000, 16, 384, 16).unwrap();
        assert_eq!(p.method, "lora");
        assert!(p.vram_mib <= 6000 && p.batch * p.grad_accum >= 16, "{p:?}");
        assert_eq!(plan(MIDDLE, 6500, 16, 1024, 4).unwrap().method, "qlora");
        assert_eq!(plan(LARGE, 6500, 16, 1024, 1), None);
    }

    #[test]
    fn estimate_grows_with_the_job() {
        let e = |seq, batch| estimate_vram_mib(SMALL, false, 16, seq, batch);
        assert!(e(512, 8) > e(512, 4) && e(1024, 4) > e(512, 4));
        assert!(
            estimate_vram_mib(MIDDLE, true, 16, 512, 1)
                < estimate_vram_mib(MIDDLE, false, 16, 512, 1)
        );
    }
}
