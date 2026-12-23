---
name: llama-cpp-ops
description: Use when starting, tuning or debugging llama-server for GOLEM on the RTX 4060 laptop (speed, memory, flags). CZ: llama.cpp provoz, rychlost.
version: 1
origin: human
---
# Provoz llama-serveru pro GOLEM

## Start / stop / test
- `python scripts/start_llm.py` (popředí) nebo `--detach` + `--stop`; konfigurace `config/golem.toml` → `[llm.main]`.
- `python scripts/smoke_test.py --bench` – funkční testy + rychlost. Logy: `data/logs/llama-main-*.log`.
- Neběží-li současně Hermes Local AI (port 8080) – dva velké modely se do 16 GB RAM nevejdou.

## Rychlost – co platí na tomto notebooku (měřeno)
1. **Volná RAM je největší páka.** Při ~1 GB volné RAM 7–11 tok/s, při volnější paměti 19–24 tok/s
   (experti MoE se jinak čtou z NVMe). Před měřením zavřít náročné aplikace.
2. Prefill je drahý (~140–260 tok/s) → neměnit začátek kontextu; Qwen4 obnovuje prefix po blocích ~ubatch.
3. MTP (`--spec-type draft-mtp`) i LoRA adaptér zpomalují (experti v RAM). Neměnit bez měření.
4. MoE: `--ubatch-size 1024` (prefill rychlejší než 256/512). DRY nechat vypnuté (kazí opisování cest).
5. `--parallel 2` generování nezpomaluje – druhý slot pro subagenta/pomocné úlohy.

## Přemýšlení (Qwen4 šablona)
Posílej OBA přepínače: vypnuto `{"enable_thinking": false, "reasoning_effort": "off"}`,
zapnuto `{"enable_thinking": true, "reasoning_effort": "high"}`. Samotné `reasoning_effort: "off"`
→ HTTP 500 (server s `--reasoning auto` doplní `enable_thinking=true`).

## Chyby
- `unknown pre-tokenizer type: 'qwen4'` → starý llama.cpp; aktualizace přes
  `golem update` (stáhne nový build vedle), pak změna `[paths] llamacpp_dir`.
- Pomalé první požadavky po startu = studená page cache (mmap); druhý běh je rychlejší.
- Nový GGUF jen z oficiálního repozitáře a s ověřeným SHA-256.
