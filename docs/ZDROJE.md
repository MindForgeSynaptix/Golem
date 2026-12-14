# Zdroje

Dohledáno 12. 12. 2026. U zdrojů třetích stran (blogy, katalogy) ověřovat proti oficiálním
repozitářům; čísla výkonu na vlastním HW vždy přeměřit.

## Model a inference
- Unsloth – Qwen4-35B-A3B (architektura, sampling, MTP, engram): https://unsloth.ai/docs/models/Qwen4-35B-A3B
- Unsloth – trénink Qwen4 (LoRA, VRAM, export GGUF): https://unsloth.ai/docs/models/qwen4/train
- vLLM recept Qwen4 (sampling): https://recipes.vllm.ai/Qwen/Qwen4-35B-A3B
- llama.cpp: https://github.com/ggml-org/llama.cpp (lokálně b13141, `llama-server --help`)
- llama-server router mode: https://dev.to/rosgluk/llama-server-router-mode-dynamic-model-switching-without-restarts-1h0j
- stable-diffusion.cpp: https://github.com/leejet/stable-diffusion.cpp
- Interní podklady: `ProjectHermes/LocalAI/NOVY_MODEL_NAVOD.md`, `local_ai_hermes.py`, `logs/llama_*.log`, `benchmark_astra/SOUHRN.md`

## Strata a Unsloth (analýza 14. 12. 2026, docs/17)
- Strata: https://github.com/Niko1221/Strata (0.2.31; `docs/QWEN4_35B.md`, `docs/SETTINGS.md`, `docs/VRAM_ELASTIC.md`, `docs/DETERMINISTIC.md`, `docs/MESSAGE_BOUNDARY_CACHE.md`, `docs/bench-results/`)
- Strata buildy Qwen4: https://huggingface.co/strata-engine/Qwen4-35B-A3B-Strata
- ISTA-DASLab GSQ-RCO Qwen4: https://huggingface.co/ISTA-DASLab/Qwen4-35B-A3B-GSQ-RCO-GGUF
- Unsloth: https://github.com/unslothai/unsloth (Core Apache-2.0, `studio/` AGPL-3.0)
- Unsloth Studio dokumentace: https://unsloth.ai/docs/new/studio/
- Blender MCP: https://projects.blender.org/lab/blender_mcp

## Paměť, skilly, sebezlepšování
- Ctx2Skill paper: https://arxiv.org/abs/2604.27660 · kód: https://github.com/S1s-Z/Ctx2Skill
- Trace2Skill paper: https://arxiv.org/abs/2603.25158 · kód: https://github.com/Qwen-Applications/Trace2Skill
- BioCortex NCM (zprávy): https://www.lupa.cz/aktuality/cesi-odstranuji-limity-soucasne-ai-vytvorili-dlouhodobou-pamet-pro-chatgpt-claude-a-dalsi/ · https://dealroom.co/news/179362-czech-startup-biocortex-ai-launches-ai-memory-layer-with-100x-capacity/
- Agent Skills standard / harness engineering přehled: https://www.freecodecamp.org/news/what-is-an-agent-harness/ · https://addyosmani.com/blog/agent-harness-engineering/ · https://github.com/AutoJunjie/awesome-agent-harness
- Benchmark triků harnessů (cena subagentů): https://yage.ai/share/agent-harness-tricks-benchmark-en-20261109.html

## Rust ekosystém
- rmcp (oficiální Rust MCP SDK): https://docs.rs/crate/rmcp/3.12.1
- LanceDB vs SurrealDB pro agentní paměť: https://www.actian.com/blog/developer/comparing-embedded-vector-databases/ · https://surrealdb.com/blog/how-cobrainer-built-graph-based-agent-memory-on-one-engine

## Hlas
- Parakeet vs Whisper (2026): https://openwhispr.com/blog/parakeet-vs-whisper-vs-nemotron
- parakeet-rs: https://www.libhunt.com/r/parakeet-rs
- Pocket TTS Czech: https://huggingface.co/vvolhejn/pocket-tts-czech
- Lokální STT přehled: https://localaimaster.com/blog/best-local-speech-to-text-models

## Audio a hudba
- ACE-Step 1.5: https://github.com/ACE-Step/ACE-Step-1.5 · paper https://arxiv.org/abs/2602.00744
- Woosh (Sony, SFX): https://sonyresearch.github.io/Woosh
- Stable Audio Open Small: https://the-decoder.com/stability-ai-releases-a-compact-open-text-to-audio-model-that-runs-on-mobile-devices/

## Embeddings a reranking
- jina-embeddings-v5: https://jina.ai/news/jina-embeddings-v5-text-distilling-4b-quality-into-sub-1b-multilingual-embeddings
- bge-reranker-v2-m3 GGUF: https://huggingface.co/smarttasks/bge-reranker-v2-m3-GGUF
- multilingual-e5-small GGUF: https://huggingface.co/TwinSunsLLC/multilingual-e5-small-gguf

## Výzkumné směry (poznámky)
- LittleBit: https://github.com/SamsungLabs/LittleBit
