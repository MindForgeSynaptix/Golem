# 05 – Matice funkcí

Každá funkce ze `poznámky/Seznam funkcí.txt` (+ funkce dnešních harnessů ze zadání) je
přiřazena modulu a fázi roadmapy. Fáze: **F1** jádro, **F2** harness parita, **F3** paměť a
znalosti, **F4** multimodalita, **F5** skill learning, **F6** RSI, **F7** trenažér, **F8** výzkum.

## Konverzace a relace

| Funkce | Modul | Fáze |
|---|---|---|
| Konverzace, streaming odpovědí, přerušení generování, retry mechanismus | golem-agent, golem-llm | F1 |
| Historie konverzace, správa relací, vyhledávání v historii, mazání historie | golem-store, golem-server | F1 |
| Editace zpráv, větvení konverzace, regenerování odpovědí | golem-agent (větve v event store) | F2 |
| Shrnutí konverzace, automatické pokračování konverzace | golem-context | F1 |
| Export / import konverzace | golem-server | F2 |
| Systémová osobnost (persona), systémové instrukce | config/personas, golem-context | F1 |
| Vícejazyčná komunikace, detekce jazyka | golem-agent (prompt + `whatlang` detekce) | F1 |
| Uživatelské profily, preference | golem-memory (scope `user`, profil `data/user-profile.md`), config | F3 ✅ |
| Kontextové okno, krátkodobá paměť | golem-context (pracovní paměť) | F1 |
| Dlouhodobá paměť, správa paměti | golem-memory (NCM) | F3 |
| Chatboti (persony vystavené přes Telegram/web) | golem-server, connectors | F2 |

## Model a parametry

| Funkce | Modul | Fáze |
|---|---|---|
| Přepínání modelů, výběr modelu, model routing, load balancing | golem-llm (router) | F1/F2 |
| Konfigurace parametrů: temperature, top-P, top-K, min-P, repetition/frequency/presence penalty, seed, max tokens | golem-llm (profily) | F1 |
| Reasoning effort, thinking mode, chain-of-thought management | golem-llm + UI (zobrazení/skrytí přemýšlení) | F1 |
| Strukturované výstupy, JSON mode, markdown mode | golem-llm (`json_schema` gramatika) | F1 |
| Lokální inference, GPU/CPU akcelerace, kvantizace modelů | llama-server + supervisor | F1 |
| Cloudová inference, OpenRouter integrace, OpenAI API kompatibilita | golem-llm backendy, golem-server `/v1` | F2 |
| Ollama integrace, llama.cpp integrace | golem-llm (OpenAI-compat backend) | F1 |
| Caching, prompt caching | KV sloty, `cache_prompt`, `--slot-save-path` | F1 |
| Batch processing, continuous batching | llama-server `--parallel`, fronta úloh | F2 |
| Speculative decoding | llama-server (`draft-mtp`, `ngram-mod`), Strata (`--mtp auto`, prompt lookup, DFlash2) – podle benchmarku | F0/F2 |
| Adaptivní expert cache MoE ve VRAM | backend Strata | F0 (A/B) |
| Elastická VRAM (uvolnění pro média bez vypnutí LLM) | Strata `POST /v1/vram` + GPU arbiter | F4 |
| Deterministický režim (opakovatelné eval běhy) | Strata `--deterministic` / llama.cpp seed + temp 0 | F1 |
| `golem connect` (Claude Code, Codex, OpenCode, Hermes na lokálním modelu) | golem-server `/v1/messages`, `/v1/responses` | F2 ✅ |
| Streaming tool execution | golem-agent (paralelní read-only nástroje, stream výstupu) | F1 |
| Rate limiting, správa nákladů | golem-server, golem-llm (cloud rozpočty) | F2 |
| Model registry, správa verzí modelů | golem-trainer (registry) | F2/F7 |
| A/B testování | golem-evolve (shadow/canary) | F6 |
| Benchmarking | golem-evolve (golem-bench) | F0/F1 |
| Automatické aktualizace | kontrola GOLEMu (git, u instalátoru vydání na GitHubu) a buildů llama.cpp v démonu; aktualizace GOLEMu z Nastavení, `Update Golem.cmd` nebo `golem update install`; `golem update llama` (se SHA-256, pin ručně) | F2 ✅, F8 ✅ |

## Kód a soubory

| Funkce | Modul | Fáze |
|---|---|---|
| Generování, analýza, refaktoring kódu, debugging | golem-agent + agenti coder/debugger/reviewer | F1 |
| Code execution, terminál, shell execution | golem-tools `shell` (PTY, sandbox) | F1 |
| Správa / čtení / zápis / editace souborů, vyhledávání v souborech | golem-tools `read/write/edit/grep/glob` (F2: tolerantní `edit`, pojistky `write`, strop `read`) | F1/F2 |
| Indexace souborů | golem-tools (tree-sitter repo mapa) + embeddings | F2 |
| Git integrace, verzování | golem-tools `git_*` (gix) | F2 |
| Správa závislostí, instalace balíčků, správa prostředí | `shell` + policy (ask) + skilly | F2 |
| Automatické testování | hooky + tester agent | F2 |
| Checkpointy / rewind (harness parita) | golem-tools (snapshoty v blob store) | F2 |
| LSP diagnostiky (harness parita) | golem-tools `lsp_*` | F2 |

## Dokumenty, web, znalosti

| Funkce | Modul | Fáze |
|---|---|---|
| Práce s PDF, OCR | `golem-doc` (pdfium, Office) v nástroji `read`, skeny přes vidění | F4 ✅ |
| Webové vyhledávání, procházení webu, extrakce webového obsahu | golem-tools `web`, `browser_*` | F2 |
| Citace zdrojů, ověřování faktů, porovnávání zdrojů | research agent + knowledge base | F3 |
| Aktualizace znalostí | knowledge base (re-crawl, verze) | F3 |
| RAG, vektorová databáze, sémantické vyhledávání, fulltextové vyhledávání | golem-memory/kb (LanceDB + Tantivy) | F3 |
| Knowledge graph, správa znalostní báze | golem-memory (graf entit a vztahů) | F3 |
| Embeddingy, chunking, reranking | golem-memory + llama-server embed/rerank | F3 |

## Multimodalita

| Funkce | Modul | Fáze |
|---|---|---|
| Práce s obrázky, analýza obrázků, multimodální vstupy | Qwen4 + mmproj | F1/F4 |
| Generování obrázků (a editace) | golem-media + sd-cli | F4 ✅ |
| Generování audia, zvukové efekty, hudba | golem-media + audiocpp_cli (Stable Audio 3, ACE-Step 1.5) | F4 ✅ |
| Rozpoznávání řeči, převod textu na řeč, hlasová komunikace, ovládání hlasem | golem-media voice + golem-voice (sherpa-onnx) | F4 ✅ |
| Generování videa, analýza videa | sd.cpp Wan (generování); ffmpeg, vidění a přepis (analýza ✅, skládání ✅) | F8 / F4 |
| Multimodální výstupy | UI (obrázky, audio přehrávač, video) | F4 |
| Computer use (harness parita) | golem-tools `screen_*` | F4 |

## Nástroje, integrace, automatizace

| Funkce | Modul | Fáze |
|---|---|---|
| Tool calling, function calling | golem-agent + golem-tools | F1 |
| API integrace, konektory | MCP + vestavěné konektory (Telegram ✅, Discord ✅, GitHub, e-mail volitelně) | F2 |
| Kontrola pravopisu češtiny a angličtiny u textů pro veřejnost (modul Pravopis) | golem-tools `spell.rs`, golem-agent `spelling.rs` | F2 ✅ |
| Obchod s moduly (stažení, nastavení a zapojení programu jedním tlačítkem) | golem-app `modules.rs`, `config/modules.toml` | F2 ✅ |
| MCP integrace | golem-mcp (klient i server) | F2 |
| Plugin systém, rozšiřitelnost, modularita | golem-plugins (WASM) + MCP + skilly | F2 |
| Automatizace, řízení pracovních postupů | workflow engine (durable) | F2 |
| Plánování úloh, spouštění na pozadí, asynchronní úlohy | scheduler, background tasks (subagenti, `shell` na pozadí + `shell_job`) | F2 ✅ |
| Hooky (harness parita) | golem-plugins hooks | F2 |

## Agentnost

| Funkce | Modul | Fáze |
|---|---|---|
| Autonomní režim, agentní smyčka | golem-agent | F1 |
| Plánování kroků, rozklad úloh, tvorba plánů | planner (hierarchický) | F1/F2 |
| Delegování úloh, multi-agent systém, koordinace agentů, specializovaní agenti | subagenti + týmy | F2 |
| Samostatné rozhodování | golem-agent + policy (auto režim) | F2 |
| Sebehodnocení, sebekontrola, reflexe, ověřování výsledků | Reflection modul, reviewer agent | F2 |
| Iterativní řešení problémů, retry s opravou | smyčka + LoopGuard (varování → stop), pojistky konce tahu, oprava volání nástrojů (`guards.rs`, F2) | F1/F2 |
| Správa chyb, obnova po chybě | supervisor, checkpointy úloh | F1/F2 |
| Správa projektů, správa úkolů, projektová dokumentace, generování dokumentace | projekty + doc-writer agent | F2 |
| Automatická tvorba reportů | workflow + šablony | F2 |

## Učení a dovednosti

| Funkce | Modul | Fáze |
|---|---|---|
| Skill systém, knihovna dovedností, sdílení dovedností | golem-skills (Agent Skills standard, shared_skills) | F2 |
| Tvorba / aktualizace dovedností, automatická detekce dovedností | Ctx2Skill, Trace2Skill | F5 |
| Učení z předchozích úloh, adaptivní chování | NCM + Trace2Skill + RSI | F3/F5/F6 |
| Uživatelská zpětná vazba, hodnocení odpovědí | UI 👍/👎 + komentář → event → datasety | F2 |
| Rekurzivní sebezlepšování (RSI) | golem-evolve | F6 |
| Přetrénování MTP drafteru po fine-tunu, early stopping, multi-LoRA | trenažér | F7 |
| REAP prořezání expertů MoE, decision („System One“) modely | trenažér | F7 |
| Data Recipes (dataset z PDF/CSV/DOCX/repozitáře), relace → trace | Dataset Builder | F7 |
| `@jméno-skillu` explicitní načtení skillu | golem-context / golem-skills | F2 |
| Manuální a autonomní trenažér | golem-trainer + python/trainer | F7 |

## Uvažování a kvalita

| Funkce | Modul | Fáze |
|---|---|---|
| Logické, matematické, vědecké uvažování, kritické myšlení | model + profily + nástroje (python sandbox pro výpočty) | F1 |
| Kalibrace jistoty, detekce halucinací, detekce rozporů | judge/verifier, citace, NCM contradiction detection | F3/F5 |
| Predikce, simulace, rozhodovací analýza | skilly + sandbox (Python) + world model | F5/F8 |

## Bezpečnost, provoz, UI

| Funkce | Modul | Fáze |
|---|---|---|
| Bezpečnostní pravidla, řízení oprávnění, potvrzování akcí | golem-policy | F1 |
| Sandbox, izolace procesů | golem-policy (Job Objects, AppContainer, WASM) | F1/F2 |
| Správa tajných údajů | keyring + redakce | F1 |
| Auditní logy, historie akcí | event store + hash řetěz | F1 |
| Monitoring, diagnostika, metriky výkonu, tokenové statistiky, měření rychlosti generování, logování | tracing, `/metrics`, golem-gpu, UI status bar | F1/F2 ✅ |
| Správa konfigurace | `config/golem.toml` + UI nastavení | F1 |
| Uživatelské rozhraní, dashboard, notifikace | apps/desktop, TUI; notifikace v démonu (desktop, Windows, Telegram) | F2 ✅ |
| Autentizace, autorizace, uživatelské role, správa účtů | golem-server (lokální token; role pro web/Telegram) | F2 |
| Synchronizace dat, zálohování, obnova dat | zálohy `data/` (snapshot SQLite + LanceDB + bloby), volitelně sync složky; `golem backup`, démon, panel Monitoring | F2 ✅ |
| Offline režim | vše lokální kromě webu/cloudu | F1 |
| Optimalizace výkonu | context engine, KV sloty, benchmarky | F1+ |

## Pokročilé (poznámka „do hloubky“) – výzkumné moduly

| Funkce | Modul | Fáze |
|---|---|---|
| Hierarchical planning, goal management, multi-step reasoning | golem-agent planner | F2 |
| Metacognition engine, self-reflection, uncertainty estimation, adaptive reasoning | golem-agent (reflexe, volba effortu podle obtížnosti) | F3/F6 |
| Cognitive load management | golem-context (rozpočty, komprese) | F1 |
| World model | golem-memory (graf prostředí: projekty, soubory, služby, stav) | F8 |
| Theory of mind | uživatelský model v NCM (preference, znalosti) – ✅ F3 blok 7: profil uživatele ze scope `user` v systémovém promptu ([06 kap. 12](06_NCM_PAMET.md)); modely dalších agentů F8 | F3/F8 |
| Hypothesis generation, counterfactual a causal reasoning | skilly + research agent | F8 |
| Self-play, curriculum learning, active learning, meta-learning | golem-evolve + trainer | F6–F8 |
| Continual learning, test-time training, NAS, distillation | trainer | F7–F8 |
| Active inference, predictive processing, neuro-symbolic AI, liquid NN | výzkum | F8 |
