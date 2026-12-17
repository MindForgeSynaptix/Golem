# 02 – Technologický stack

Verze jsou minimální známé k 12/2026. Před fází 1 je potvrď (`cargo add`, `uv add` vždy vezmou
aktuální); kde je verze kritická, je to uvedeno.

## 1. Jazyky a jejich role

| Jazyk | Role | Proč |
|---|---|---|
| **Rust** (stable, edition 2024) | jádro, nástroje, paměť, policy, server, CLI/TUI, Tauri backend | rychlost C++, bezpečnost paměti, `async` paralelismus, jedna binárka, malá RAM |
| **Python 3.13** (uv, samostatné venv) | trénink, hudba/SFX, referenční Ctx2Skill, experimenty | PyTorch/Unsloth/TRL ekosystém; 3.13 = verze, kterou doporučuje Unsloth (systémový 3.14 je na ML kola moc nový); worker, jehož knihovna 3.13 neumí, dostane vlastní venv s 3.12 |
| **TypeScript** (React 19) | desktop a web UI | nejbohatší UI ekosystém, sdílené typy z Rustu (`specta`/`ts-rs`) |
| **C++/CUDA** | inference (llama.cpp, stable-diffusion.cpp, whisper.cpp, sherpa-onnx) | používáme hotové enginy, vlastní kernely až ve fázi 8 |
| **WASM** (wasmtime, component model) | pluginy a uživatelské hooky | sandbox, limity, libovolný zdrojový jazyk |

## 2. Rust jádro – crates

| Oblast | Crate | Poznámka |
|---|---|---|
| Async runtime | `tokio` (multi-thread), `tokio-util`, `futures` | základ všeho |
| HTTP server | `axum` 0.8+, `tower`, `tower-http` | REST, WebSocket, SSE, CORS, komprese |
| HTTP klient | `reqwest` (rustls, stream) | llama-server, cloud API, web fetch |
| Serializace | `serde`, `serde_json`, `toml`, `schemars` | JSON Schema generované z typů → nástroje, kontrakty |
| Validace | `jsonschema` | validace tool calls a výstupů |
| Oprava JSON | vlastní modul + `llm_json`/`json5` styl parser | „self-healing“ tool calls z Q2 modelu |
| Databáze | `sqlx` (SQLite, WAL, migrace) | relační data, eventy, audit |
| Vektory + FTS | SQLite FTS5 + vektory (BLOB, přesné hledání v RAM) – dodatek ADR-002; `lancedb` až jako pozdější adaptér | hybridní vyhledávání, embedded |
| Graf v paměti | `petgraph` | šíření aktivace NCM |
| Hashování | `blake3` | content-addressed bloby, audit řetěz |
| MCP | `rmcp` 3.x (spec 2026-07-28, kompatibilní s 2025-11-25) | klient i server, stdio + streamable HTTP |
| Tracing | `tracing`, `tracing-subscriber`, `opentelemetry` (OTLP volitelně) | strukturované logy, spany na každý tah agenta |
| Metriky | `metrics` + Prometheus exporter | `/metrics` |
| Procesy | `tokio::process`, `portable-pty`, `windows` (Job Objects, AppContainer) | shell, sandbox |
| Soubory | `ignore`, `grep-searcher`/`grep-regex` (ripgrep jádro), `globset`, `notify` | grep/glob rychlostí ripgrepu, sledování změn |
| Diff/patch | `similar`, `diffy` | edit nástroj, náhledy, checkpointy |
| Git | `gix` (gitoxide) + fallback `git` CLI | status, diff, commit, worktree |
| Kód | `tree-sitter` (+ gramatiky), `async-lsp`/vlastní LSP klient | repo mapa, symboly, diagnostiky |
| Web | `dom_smoothie`/`readability`, `htmd` (HTML→MD), `chromiumoxide` (CDP) | fetch, extrakce, browser automation |
| Computer use | `xcap` (screenshot), `enigo` (vstup), `uiautomation` (Windows UIA strom) | GUI ovládání |
| Audio | `cpal` (I/O), `rubato` (resampling), `sherpa-onnx` (STT/TTS/VAD/KWS), `whisper-rs` (CUDA) | hlas |
| ONNX | `ort` | Silero VAD, reranker/embeddings in-process (volitelně) |
| ML in-process (volitelně) | `candle` | malé modely bez Pythonu (embeddings, klasifikátory) |
| Šablony | `minijinja` | prompty s proměnnými |
| Plánování | `tokio-cron-scheduler` | cron úlohy, noční učení |
| Secrets | `keyring` (Windows Credential Manager) | API klíče mimo soubory |
| Pluginy | `wasmtime` (component model, WASI p2) | sandbox, fuel/limity |
| CLI/TUI | `clap`, `ratatui`, `crossterm`, `tui-textarea` | terminálové rozhraní |
| Typy do TS | `specta` + `tauri-specta` (nebo `ts-rs`) | typově bezpečné UI |
| GPU monitoring | `nvml-wrapper` | VRAM, teplota, využití |
| Chyby | `thiserror` (knihovny), `anyhow` (binárky) | |
| Testy | `insta` (snapshoty), `proptest`, `wiremock`, `criterion` | včetně mock llama-serveru |

## 3. Desktop a web UI

| Vrstva | Technologie |
|---|---|
| Shell | **Tauri 2** (WebView2 na Windows) + pluginy: global-shortcut (push-to-talk), notification, tray, updater, fs, dialog, single-instance, autostart |
| Framework | **React 19** + TypeScript + Vite |
| Styl | Tailwind CSS 4 + shadcn/ui (Radix) |
| Stav/data | TanStack Query + TanStack Router, Zustand |
| Editor/terminál | Monaco Editor, xterm.js |
| Markdown | streamovaný Markdown renderer (react-markdown + remark-gfm + Shiki), KaTeX, Mermaid |
| Grafy/vizualizace | uPlot (metriky tréninku), Cytoscape.js / Sigma.js (graf paměti) |
| Audio v UI | Web Audio API (vizualizace), playback přes Rust (nižší latence) |
| Balíčky | pnpm (přes `corepack`) |

## 4. Inference a modely

| Úloha | Engine | Model (výchozí → upgrade) |
|---|---|---|
| Chat, agent, vision | llama.cpp `llama-server` b13141+ (CUDA 12.4) **nebo Strata 0.2.31+** (`strata-q4-lite` / `strata`, MIT) – rozhodne A/B benchmark F0 ([17](17_STRATA_A_UNSLOTH.md)) | **Qwen4-35B-A3B UD-Q2_K_XL** + `mmproj-F16` (llama.cpp); Strata Compact / GSQ-RCO-IQ2_S + naše PLE tabulka (Strata) |
| Embeddings | llama-server `--embedding --pooling last` (CPU, 4 vlákna) | **Qwen3-Embedding-0.6B Q8_0** (zvoleno v F3; e5-small GGUF měl rozbitý tokenizér) |
| Reranking | llama-server `--rerank` | bge-reranker-v2-m3 Q4_K_M |
| Obrázky | stable-diffusion.cpp `sd-server` | SDXL Turbo (už staženo) → Z-Image Turbo / FLUX.2 klein (GGUF) |
| STT | sherpa-onnx / whisper.cpp | Parakeet TDT 0.6B v3 (25 evropských jazyků) → Whisper large-v3-turbo jako fallback |
| VAD / wake word | sherpa-onnx | Silero VAD, KWS s vlastním slovem „Golem“ |
| TTS čeština | sherpa-onnx (Piper) / Pocket TTS Czech / XTTS-v2 | Piper cs_CZ (rychlé) → Pocket TTS Czech (klonování hlasu, CPU realtime) |
| TTS angličtina | sherpa-onnx | Kokoro-82M |
| Hudba | Python worker | ACE-Step 1.5 (MIT), 2B turbo pro 8 GB |
| Zvukové efekty | Python worker | Stable Audio Open Small (341M) → Stable Audio Open 1.0 |
| Video (volitelně) | stable-diffusion.cpp | Wan 2.x (pomalé na 8 GB, fáze 8) |

## 5. Python workery

| Balíček | Knihovny |
|---|---|
| `python/trainer` | `unsloth` – Unsloth Core, Apache-2.0 (Qwen4 + GGUF trénink, REAP, drafter, decision modely; na Windows nejdřív `torchao`, pak `unsloth --torch-backend=auto`), `transformers` ≥ 5.18, `trl` (SFT/DPO/ORPO/KTO/GRPO), `peft`, `datasets`, `bitsandbytes`, `optuna`, `accelerate`, `gguf` ≥ 0.17, `mergekit`, `lm-eval` (volitelně), `datasketch` (MinHash dedup) |
| `python/media` | `torch` (CUDA), ACE-Step 1.5, `stable-audio-tools`, `coqui-tts` (XTTS), `soundfile` |
| `python/ctx2skill_ref` | klon `S1s-Z/Ctx2Skill`, `openai` klient → náš llama-server |
| společné | `mcp` (oficiální Python SDK / FastMCP) – každý worker je MCP server |

## 6. Úložiště

| Data | Technologie | Soubor |
|---|---|---|
| Relace, zprávy, eventy, úlohy, audit, registry | SQLite (WAL, `sqlx`) | `data/golem.db` |
| Vektory, hybridní hledání | SQLite FTS5 + `memory_vectors` | `data/golem.db` |
| Velké artefakty (obrázky, audio, checkpointy, datasety) | blob store, BLAKE3 adresy | `data/blobs/ab/cd…` |
| KV cache relací | llama-server `--slot-save-path` | `data/kv-slots/` (úklid podle `[kv_slots]`) |
| Skilly, prompty, konfigurace, varianty RSI | git | repozitář + `data/evolve/` worktrees |

## 7. Vývoj a kvalita

| Nástroj | Účel |
|---|---|
| `cargo clippy`, `rustfmt`, `cargo nextest` | lint, formát, testy |
| `cargo deny`, `cargo audit` | licence a zranitelnosti závislostí |
| `uv lock`, `ruff`, `pytest`, `pip-audit` | Python |
| `biome` (nebo eslint+prettier), `vitest`, Playwright | UI |
| GitHub Actions / lokální `just` recepty | CI, opakovatelné úkoly |
| `cargo-dist` / Tauri bundler | instalátor (MSI/NSIS) |

## 8. Co jsme vědomě nevybrali

| Technologie | Proč ne (teď) |
|---|---|
| Electron | 3–5× víc RAM než Tauri; RAM patří modelu |
| PostgreSQL + pgvector, Neo4j, Redis, Temporal | servery navíc na 16 GB RAM; embedded pokryje 1 uživatele. Upgrade cesta: `golem-store` má traity, Postgres adaptér lze doplnit |
| Docker jako povinnost | na stroji není Docker ani WSL; sandbox řešíme Windows Job Objects/AppContainer, Docker/WSL2 volitelně |
| vLLM, SGLang | nativně Linux, celý model ve VRAM; na 8 GB s MoE offloadem jsou llama.cpp a Strata lepší |
| Unsloth Studio jako základ GOLEMu | AGPL-3.0 – kód nepřebíráme; používáme Unsloth Core (Apache-2.0) a Studio volitelně jako samostatnou aplikaci ([17](17_STRATA_A_UNSLOTH.md)) |
| Fork Straty do repozitáře | engine se vydává téměř denně; řídíme ho jako externí backend a aktualizuje se sám |
| Mojo, Zig | zajímavé, ale ekosystém pro tuto úlohu je v Rust/Python/C++ |
| LittleBit (sub-1-bit) | výzkum, bez inferenčního runtime pro llama.cpp (viz poznámka) – sledovat, fáze 8 |
