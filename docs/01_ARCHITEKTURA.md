# 01 – Architektura

Výchozí struktura je poznámka **„Moderní AI program STRUKTURA“** (UI → Rust jádro → Python →
C++/CUDA → HW). Tento dokument ji zachovává a rozšiřuje o to, co poznámka nepokrývá: řízení
kontextu, GPU arbitráž, event sourcing, paměť, učení, eval a bezpečnostní jádro.

## 1. Vrstvy (vylepšená struktura)

```
┌──────────────────────────────────────────────────────────────────────────────────────┐
│ 1. ROZHRANÍ                                                                          │
│   Desktop (Tauri 2 + React 19 + TS) · TUI/CLI (ratatui) · Web UI · Hlas · Telegram    │
│   · OpenAI-kompatibilní API · MCP server · headless SDK (golem -p "…" --json)         │
├──────────────────────────────────────────────────────────────────────────────────────┤
│ 2. BRÁNA  (golem-server: axum – HTTP, WebSocket, SSE; auth; rate-limit)              │
├──────────────────────────────────────────────────────────────────────────────────────┤
│ 3. RUST JÁDRO  (golem-daemon, Tokio)                                                 │
│  ┌ ŘÍZENÍ ─────────────┐ ┌ KOGNICE ───────────────┐ ┌ UČENÍ (L2/L3) ──────────────┐   │
│  │ Session/Project mgr │ │ Agent runtime + smyčka │ │ Skill engine                 │   │
│  │ Scheduler, cron     │ │ Planner (hierarch.)    │ │  ├ Ctx2Skill  ├ Trace2Skill  │   │
│  │ Event bus + store   │ │ Subagenti, týmy        │ │ RSI engine (evolve)          │   │
│  │ Process supervisor  │ │ Context engine         │ │ Eval harness (golem-bench)   │   │
│  │ GPU/VRAM arbiter    │ │ Model router           │ │ Trainer orchestrátor         │   │
│  └─────────────────────┘ │ Metakognice/reflexe    │ └──────────────────────────────┘   │
│  ┌ NÁSTROJE ───────────┐ └────────────────────────┘ ┌ PAMĚŤ ───────────────────────┐   │
│  │ fs/edit/grep/glob   │ ┌ BEZPEČNOSTNÍ JÁDRO ────┐ │ NCM: epizodická, sémantická, │   │
│  │ shell/PTY, git, LSP │ │ Policy engine          │ │ procedurální, pracovní;      │   │
│  │ web, browser (CDP)  │ │ Permission manager     │ │ asociativní graf, aktivace,  │   │
│  │ computer use        │ │ Sandbox (Job/AppCont.) │ │ konsolidace, rozklad         │   │
│  │ MCP klient (rmcp)   │ │ Audit (hash řetěz)     │ │ Knowledge base (RAG/Graph)   │   │
│  │ WASM pluginy + hooky│ │ Secrets, taint         │ └──────────────────────────────┘   │
│  └─────────────────────┘ └────────────────────────┘                                    │
├──────────────────────────────────────────────────────────────────────────────────────┤
│ 4. PYTHON WORKERY (uv, MCP přes stdio/HTTP)                                          │
│   trainer (Transformers/PEFT/TRL)                                                   │
│   · ctx2skill-ref (oficiální implementace pro srovnání)                              │
├──────────────────────────────────────────────────────────────────────────────────────┤
│ 5. INFERENČNÍ ENGINY (C++/CUDA, samostatné procesy)                                  │
│   Strata nebo llama-server: Qwen4 (chat+vision) · llama-server: embeddings, reranker │
│   sd-cli (obrázky) · audiocpp_cli (hudba, zvuky) · golem-voice (sherpa-onnx) · ffmpeg │
├──────────────────────────────────────────────────────────────────────────────────────┤
│ 6. ÚLOŽIŠTĚ: SQLite (WAL, FTS5 + vektory) · blob store (BLAKE3) · git                 │
├──────────────────────────────────────────────────────────────────────────────────────┤
│ 7. HARDWARE: RTX 4060 8 GB (CUDA) · i5-12450H · 16 GB DDR5 · NVMe · mikrofon/repro    │
│   (+ volitelně vzdálený GPU worker pro trénink 35B)                                   │
└──────────────────────────────────────────────────────────────────────────────────────┘
```

## 2. Co je oproti poznámce vylepšeno a proč

| Vylepšení | Důvod |
|---|---|
| **Context engine** jako samostatný modul | Prefill 43K tokenů = 4 min. Stabilní prefix, KV sloty na disku a rozpočty tokenů jsou hlavní zdroj rychlosti. |
| **GPU/VRAM arbiter** | 8 GB nestačí na LLM + obrázky + hudbu naráz. Bez arbitra by se procesy navzájem shazovaly (OOM). |
| **Event sourcing** | Jeden zdroj pravdy pro UI, audit, replay, Trace2Skill, trénovací data a RSI. |
| **Eval harness v jádře** | RSI, Ctx2Skill i Trenažér potřebují ověřitelný signál. Bez něj „sebezlepšování“ jen optimalizuje dojem. |
| **Bezpečnostní jádro jako nezměnitelná vrstva** | Agent nesmí mít právo odstranit vlastní pojistky (poznámka bod 7). |
| **Python jako workery, ne hlavní backend** | Řeší rozpor obou poznámek: STRUKTURA chce Rust jádro, „do hloubky“ Python backend. Rust jádro = latence, paralelismus, bezpečnost; Python = ML ekosystém. |
| **Embedded úložiště** místo Postgres/Neo4j/Redis/Temporal/Docker | 16 GB RAM a jeden uživatel. Servery by sežraly RAM modelu. Upgrade cesta v [ADR](ADR.md). |
| **MCP jako jednotný protokol nástrojů** (i pro Python workery) | Jeden kontrakt pro oprávnění, audit a objevování nástrojů. |
| **WASM pluginy** | Rozšíření bez rizika pro jádro (sandbox, limity paměti/CPU). |
| **Model router + volitelný cloud** | Lokální model jako výchozí, silnější model jako soudce/učitel/fallback. |
| **Procesová izolace inferencí** | Pád llama-serveru/sd-serveru neshodí agenta; upgrade llama.cpp = výměna binárky (jak už dělá `novy_model.py`). |

## 3. Procesová topologie a porty

GOLEM nekoliduje s Hermes Local AI (porty 8080–8083).

| Proces | Port | Spouští | Poznámka |
|---|---|---|---|
| `golem-daemon` (Rust) | 7700 | uživatel / autostart | HTTP + WS + SSE, OpenAI API na `/v1`, MCP server na `/mcp` |
| hlavní LLM: `llama-server` **nebo Strata** | 7701 | supervisor démona | chat + vision, KV sloty na disk; backend podle `[inference] backend` (docs/03 kap. 2a) |
| `llama-server` – embeddings | 7702 | supervisor | Qwen3-Embedding-0.6B; na 8GB kartě na procesoru, na větší na GPU (~1 GB VRAM); startuje před hlavním modelem |
| `llama-server` – reranker | 7703 | supervisor (na vyžádání) | `--rerank`, uspává se |
| `sd-cli`, `audiocpp_cli` | – | nástroj (jeden proces na výstup, GPU lease) | obrázky, hudba, zvuky |
| `golem-voice`, `golem-screen`, `golem-doc` | – (stdin/stdout) | démon / nástroj podle potřeby | hlas, okna Windows, PDF a Office |
| trainer worker (Python) | 7730 | supervisor / vzdáleně | lokální nebo cloud GPU |
| desktop (Tauri) | – | uživatel | připojí se k démonu přes WS (nebo spustí démona) |

Supervisor démona hlídá zdraví (`/health`), restartuje s backoffem, uspává nečinné procesy
(`--sleep-idle-seconds`) a vše hlásí do event busu.

## 4. Hlavní toky

### 4.1 Zpráva uživatele → odpověď s nástroji
```
UI ──WS──► Gateway ──► Session ──► Agent runtime
                                    │ 1. Context engine: stabilní prefix + historie + vzpomínky (NCM)
                                    │ 2. Model router → llama-server (slot relace, cache_prompt)
                                    │ 3. stream tokenů ──► UI (event: token/delta)
                                    │ 4. tool_call → validace (JSON Schema) → Policy engine
                                    │      allow / ask (UI dialog) / deny
                                    │ 5. Tool executor (sandbox) → výsledek → event → smyčka
                                    │ 6. Konec tahu: uložit KV slot, eventy, kandidáty do paměti
                                    ▼
                         Event store (SQLite) ──► NCM encoder (na pozadí, nízká priorita)
```

### 4.2 Generování obrázku (GPU lease)
```
Agent: image_generate ─► GPU arbiter: požádá o lease "diffusion" (potřeba ~5 GB)
   arbiter: hlavní LLM je nečinný → llama-server sleep/unload GPU vrstev
   ─► spustí sd-cli ─► generuje ─► blob store ─► event ─► UI náhled
   ─► uvolní lease ─► LLM se probudí (KV slot z disku, žádný re-prefill)
```

### 4.3 Hlas (full-duplex)
```
Mikrofon ─► VAD (Silero) ─► [wake word / push-to-talk] ─► STT (CzechSpeech / Parakeet)
  ─► Agent (voice mode: reasoning off, krátké odpovědi) ─► věty ─► TTS stream ─► reproduktor
  ◄─ barge-in: VAD během řeči ⇒ zastav TTS + zruš generování
```

### 4.4 Učení na pozadí (když je PC nečinné / v noci)
```
Scheduler ─► NCM konsolidace ("spánek") ─► Trace2Skill z dnešních běhů ─► Ctx2Skill fronta
  ─► RSI kolo (varianty → golem-bench dev → holdout gate → návrh/promote) ─► report ráno
```

## 5. Modulový strom (crates a jejich odpovědnosti)

```
GOLEM
├─ 01 CORE            golem-types, golem-bus, golem-daemon (supervisor, scheduler)
├─ 02 COGNITION       golem-agent (smyčka, planner, subagenti, reflexe), golem-context, golem-llm (router)
├─ 03 MEMORY          golem-memory (NCM), knowledge base (RAG, GraphRAG)
├─ 04 LEARNING        golem-skills (registry, Ctx2Skill, Trace2Skill), golem-evolve (RSI + eval)
├─ 05 TRAINING        golem-trainer (orchestrace, registry modelů) + python/trainer
├─ 06 TOOLS           golem-tools (fs, edit, grep, shell, git, web, browser, LSP, computer use), golem-mcp
├─ 07 MEDIA           golem-media (hlas, obrázky, audio, hudba) 
├─ 08 SECURITY        golem-policy (oprávnění, sandbox, audit, secrets)
├─ 09 RESOURCES       golem-gpu (arbiter, NVML monitoring), golem-store (SQLite, LanceDB, bloby)
├─ 10 EXTENSIBILITY   golem-plugins (WASM host, hooky)
└─ 11 INTERFACES      golem-server (axum), golem-cli (CLI + TUI), apps/desktop (Tauri)
```

Závislosti tečou jen dolů: `golem-types` nezávisí na ničem, `golem-daemon` skládá vše.
Bezpečnostní jádro (`golem-policy`) je volané **každým** executorem nástrojů – nástroj bez
průchodu policy nelze zaregistrovat (vynuceno typem `PolicyCheckedTool`).

## 6. Mapování na poznámku „programy a struktura do hloubky“

| Sekce poznámky | Kde v GOLEMu | Fáze |
|---|---|---|
| 1 Kognitivní architektura | golem-agent (planner, reflexe, metakognice), world model v paměti | 1–3, 8 |
| 2 Pokročilá paměť | golem-memory (NCM) | 3 |
| 3 Autonomní učení | golem-skills + golem-evolve | 5–6 |
| 4 AI Trainer | golem-trainer + python/trainer | 7 |
| 5 Multi-agent | golem-agent (subagenti, týmy, debata, konsenzus) | 2 |
| 6 Práce s počítačem | golem-tools + golem-mcp | 1–4 |
| 7 Bezpečnost | golem-policy | 1 (základ), průběžně |
| 8 Znalosti a výzkum | knowledge base v golem-memory + research agent | 3 |
| 9 Modely a multimodalita | golem-llm (router), golem-media | 1, 4 |
| 10 Monitoring | golem-gpu, tracing/OpenTelemetry, dashboard | 1–2 |
| 14 Výzkumné směry | [14_ROADMAPA.md](14_ROADMAPA.md) fáze 8 | 8 |
