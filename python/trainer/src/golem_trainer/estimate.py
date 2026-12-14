"""Hrubý odhad VRAM pro trénink (stejný vzorec jako golem-trainer v Rustu; kalibrovat měřením)."""

from __future__ import annotations

BYTES_PER_PARAM = {"bf16": 2.0, "fp16": 2.0, "fp8": 1.0, "nf4": 0.55}


def estimate_vram_gib(total_params_b: float, precision: str, trainable_params_m: float,
                      seq: int, batch: int, hidden: int, layers: int) -> float:
    weights = total_params_b * 1e9 * BYTES_PER_PARAM[precision]
    lora_and_optim = trainable_params_m * 1e6 * (2 + 2 + 8)   # váhy + gradienty + Adam stavy
    activations = seq * batch * hidden * layers * 2 * 4         # s gradient checkpointingem, hrubě
    return (weights + lora_and_optim + activations) / 1024**3 * 1.15


def advise(vram_gib: float, gpu_vram_gib: float = 8.0) -> str:
    if vram_gib <= gpu_vram_gib * 0.9:
        return "vejde se lokálně"
    if vram_gib <= gpu_vram_gib * 1.6:
        return "lokálně jen s offloadem (pomalé) – zvaž kratší sekvenci / menší rank"
    return "nevejde se – vzdálený GPU worker (docs/09 kap. 8)"


if __name__ == "__main__":
    for name, args in {"QLoRA ~4B, seq 2048": (4, "nf4", 30, 2048, 1, 2560, 36),
                       "Qwen4-35B-A3B NF4, seq 1024": (35, "nf4", 30, 1024, 1, 2048, 40)}.items():
        v = estimate_vram_gib(*args)
        print(f"{name}: ~{v:.1f} GiB -> {advise(v)}")
