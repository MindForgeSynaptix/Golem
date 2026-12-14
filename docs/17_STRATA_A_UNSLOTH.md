# 17 – Strata a Unsloth: co přebíráme do GOLEMu

Analýza 14. 12. 2026: Strata **0.2.31** (vyšla týž den; `github.com/Niko1221/Strata`, commit `53f5815`)
a Unsloth (`github.com/unslothai/unsloth`, commit `58bf3f6`). Lokální klon `ProjectHermes/Strata` je
starý (0.2.10, 4. 11.) a Qwen4 ještě nezná. Čísla níže pochází z jejich repozitářů – **na našem
notebooku (8 GB VRAM, 16 GB RAM) nejsou změřená**, proto o nasazení rozhoduje benchmark F0
([kap. 5](#5-rozhodovací-benchmark-f0)).

## 1. Shrnutí rozhodnutí

| Otázka | Rozhodnutí | Proč |
|---|---|---|
| Zabudovat celou Stratu do GOLEMu? | **Ne kopírovat kód; řídit ji jako externí inferenční backend** (stejně jako to dělá Unsloth Studio: `strata launch` → server „adoptuje“, loguje a zastavuje) | C++/CUDA engine s vydáním skoro každý den (0.2.10 → 0.2.31 za 6 týdnů); vlastní fork bychom neudrželi. MIT licence dovoluje obojí, ale integrace přes API je levnější a aktualizuje se sama |
| Strata, nebo llama.cpp? | **Obojí za jedním rozhraním** (`golem-llm` backend). Strata = kandidát na hlavní engine pro Qwen4; llama.cpp = záloha, reference a pomocné modely (embeddings, rerank, LoRA, gramatika) | Strata je výrazně rychlejší na GPU s ≥ 11 GB, ale naše 16 GB RAM jsou pod jejími plánovacími čísly – musí rozhodnout měření |
| Unsloth Studio jako základ GOLEMu? | **Ne. Unsloth Core (Apache-2.0) v našem trenažéru; Studio (AGPL-3.0) jen jako zdroj nápadů a volitelná externí aplikace** | Kód Studia nesmíme převzít bez AGPL povinností. Knihovna Unsloth je Apache-2.0 a je to přesně to, co trenažér potřebuje |
| Jak dál s modelem? | Ponechat UD-Q2_K_XL pro llama.cpp; pro Stratu stáhnout **Compact** (v3: 15,3 GB + vlastní PLE tabulka – celkem ~27 GB). Naši PLE tabulku Strata znovu použije jen u GGUF buildů Unsloth (UD-IQ3_XXS: stáhnout jen 17,2 GB páteře) | Náš `…-00002-of-00002.gguf` má SHA-256 `419b9385…b808dc4b4` – **ověřeno 14. 12. 2026 plným hashem: bit po bitu ten soubor, který Strata i Studio pinují** jako `--ple-gguf` |

## 2. Strata – co to je

Lokální inferenční engine (C++/CUDA/HIP/SYCL/Metal) + Python server (OpenAI Chat Completions,
OpenAI Responses, Anthropic Messages) + terminál `strata` + desktop (Tauri). MIT. Pro Qwen4-35B-A3B má
od 0.2.26 vlastní engine `strata-q4-lite` (`.strata` buildy) a hlavní engine `strata` (GGUF buildy).

### Proč je rychlá (principy)

| Technika | Co dělá | Měřeno (jejich HW) |
|---|---|---|
| **Adaptivní expert cache ve VRAM** | GPU drží nejčastěji používané experty (profil + učí se během konverzace), zbytek počítá CPU **na místě v RAM současně** s GPU | RTX 2080 Ti 11 GB: jen 2 299 z 10 240 expertů ve VRAM, zásah cache 80–87 % |
| **Velké prefill bloky + streamování expertů po PCIe** | prompt se čte po 4–8K tokenech, experti další vrstvy se přenáší, zatímco běží attention aktuální | RTX 4070 12 GB: prompt 4 194–4 581 tok/s (náš llama.cpp: 137–256 tok/s) |
| **MTP / DFlash2 drafting** | vlastní MTP vrstva modelu navrhuje tokeny, model je ověří najednou; výstup je stejný | R9700: 92 → 154 tok/s (`--spec 3`); RTX 5090: 333–369 tok/s vs llama.cpp 163–168 (bez MTP) / 260–268 (s MTP) |
| **Prompt lookup** | při úpravách kódu kopíruje kandidáty z kontextu | úpravy kódu +6–11 % |
| **Konverzační cache** | checkpointy KV po blocích, kořen = systémový prompt, volitelně hranice zpráv a ocas promptu | agentní relace: zásah cache ~70 %, follow-up za sekundy |
| **KV int8** | jen 10 vrstev Qwen4 má KV; int8 = 10,5 KB/token, KL 0,007 vs fp16, nejrychlejší prefill | doporučený default |
| **PLE (engram) tabulka ze SSD** | 11,5 GB, čtou se jen potřebné řádky | – |
| **Vision na CPU** pod 24 GB VRAM | čtečka obrázků nezabírá VRAM (vše pro experty) | 1 s na obrázek na velkém CPU |

### Funkce, které GOLEM přímo využije

| Funkce Straty | K čemu v GOLEMu |
|---|---|
| `POST /v1/vram {"reserve_mib": N}` (opt-in `vram_elastic`) | **GPU arbiter**: místo vypnutí LLM uvolní jen část expert cache pro sd-server/hudbu a pak ji vrátí (dosud jsme plánovali uspat celý model) |
| `--slot-save-path`, `/slots/{id}?action=save\|restore` | stejné API jako llama.cpp → naše perzistence KV relací funguje s oběma |
| `--deterministic` | opakovatelné eval běhy (cena ~3 % rychlosti) – pro golem-bench a RSI |
| `reasoning_effort` / `chat_template_kwargs` | naše profily fungují beze změny |
| OpenAI Responses + Anthropic Messages | GOLEM může nabídnout totéž (Claude Code na lokálním modelu) |
| MCP server pro správu (`strata_mcp.py`: status, start, stop, logs, benchmark) | supervisor GOLEMu ji může řídit přes MCP i CLI (`strata launch --status/--stop --output json`) |
| STAT telemetrie (`spec_accept`, `tok_per_verify`, cache hit) | monitoring GOLEMu (status bar, golem-bench) |

### Co Strata neumí (proto llama.cpp zůstává)

| Chybí | Náhrada v GOLEMu |
|---|---|
| LoRA adaptéry za běhu | llama.cpp (`--lora … --lora-init-without-apply`), nebo sloučit LoRA do vah |
| Gramatikou vynucený JSON (Strata jen „prompt + validace“) | strukturované výstupy (judge, paměť) přes llama.cpp `json_schema`, nebo validace + retry |
| Embeddings, reranking | samostatné malé llama-servery (7702, 7703) – beze změny |
| Podpora souboru UD-Q2_K_XL | Strata pinuje UD-Q4_K_XL, UD-IQ4_XS, UD-IQ3_XXS, `.strata` buildy a ISTA GSQ-RCO; Q2_K_XL „not checked“ |

### Paměť na 8 GB VRAM + 16 GB RAM (riziko)

- Strata pinuje experty do RAM jen do `RAM − 10 GiB` (`ENGINE_RAM_RESERVE_GIB`) → u nás ~6 GB; zbytek
  čte z modelového souboru přes cache OS (SSD). Plánovací čísla Straty pro 35B-A3B jsou 32+ GB RAM.
- „Every pack starts on a 6 GiB graphics card“ – start ano, rychlost na 16 GB RAM nikdo nezveřejnil.
- MTP sidecar na kartě ≤ 12 GB Strata ve výchozím stavu **vypíná** (bere místo expertům) – stejné
  zjištění jako náš F0 s llama.cpp (MTP zpomaloval).
- Závěr: **výhoda Straty je reálná, ale na našem HW neověřená** → benchmark F0 rozhodne.

### Kandidátní soubory modelu

**Ověřeno při instalaci 14. 12.:** Strata náš UD-Q2_K_XL odmítne („not a model size Strata knows“).
Buildy `.strata` (Compact/Balanced/Ultra) mají **vlastní** PLE tabulku `Qwen4-35B-A3B-PLE-Q4.gguf`
(o 32 KB jinou); naši tabulku (shodný hash) použije jen u GGUF buildů Unsloth. Compact je ve verzi v3
veliký **15,3 GB** (README Straty uvádí ještě v2 = 11,49 GB).

| Soubor | Páteř | Engine | Poznámka |
|---|---:|---|---|
| UD-Q2_K_XL (máme) | 16,2 GB | llama.cpp | ve Stratě neověřený |
| **Strata Compact v3** (`strata-engine/Qwen4-35B-A3B-Strata`) | 15,3 GB (+ vlastní PLE 11,5 GB) | Strata | „pro 12 GiB kartu“, nejmenší → nejvíc se vejde do RAM/VRAM |
| ISTA **GSQ-RCO-IQ2_S** | 13,39 GB | Strata i llama.cpp | MTP vrstva `blk.40` v souboru; GSQ+RCO = lepší kvalita na bit než klasické kvanty (paper) |
| UD-IQ3_XXS | 17,2 GB | Strata i llama.cpp | pinovaný ve Stratě i ve Studiu |

## 3. Unsloth – co to je

- **Unsloth Core** (`unsloth/`, Apache-2.0): knihovna pro trénink (LoRA, QLoRA, full, pretraining,
  RL/GRPO, DPO, FP8), 2× rychlejší a –70 % VRAM, export do GGUF/NVFP4/FP8, trénink přímo z GGUF s offloadem.
- **Unsloth Studio / Desktop** (`studio/`, **AGPL-3.0**): kompletní lokální harness – Tauri + React +
  Python backend: chat, agenti a nástroje, MCP, computer use, browser use, sandbox, RAG, deep research,
  obrázky/video/audio, plánované úlohy, persony („characters“), **trénink v UI**, export, Data Recipes,
  LAN/Cloudflare přístup, `unsloth start claude|codex|hermes…` (napojení agentů na lokální model).
  Mimo jiné umí **Stratu jako inferenční engine** (`engine_strata.py`).

### Nápady ze Studia → GOLEM (přebíráme princip, ne kód)

| Studio | Princip | Kam v GOLEMu |
|---|---|---|
| `gpu_arbiter.py` + `chat_swap_kv.py` | před načtením obrázkového/video modelu uložit KV chatu na disk, po návratu obnovit | potvrzuje náš návrh (docs/03 kap. 9) – doplněno elastickou VRAM Straty |
| `llama_keepwarm.py` | volitelné uvolnění modelu po N s nečinnosti; běžící stream se nikdy neuvolní | supervisor (TTL keep-warm) |
| `passthrough_healing.py` | textová volání nástrojů → strukturovaná, **jen pro deklarované nástroje**, nikdy nesmaže nespárovaný výstup | oprava tool calls (docs/03 kap. 8) |
| `relaxed_json.py` | opravuje jen syntaxi, nikdy obsah; nejednoznačné/useknuté → None | `golem-llm::repair` (už tak navrženo) |
| `repetition_guard.py` | nepokračovat v useknuté odpovědi, která je hlavně doslovné opakování | záchrana useknutého `write` |
| `instruction_pin.py` | stálé instrukce uživatele přežijí rolling kontext | context engine („připnuté instrukce“) |
| `compaction_transcript.py` | při kompresi zapsat **celý přepis** do souboru a odkázat na něj v souhrnu | komprese (agent si může dočíst detail) |
| `tool_loop_controller.py`, `tool_budget.py` | evidence volání v rámci odpovědi, rozpočet nástrojů | StuckDetector + rozpočty |
| `SKILL_MENTIONS.md` | `@jméno-skillu` načte celý SKILL.md ještě před první generací | skill systém (docs/08) |
| `unsloth start … --lean` | kratší instrukce a méně nástrojů pro malý kontext | profil `lean` v GOLEMu |
| `os_sandbox.py`, `sandbox_windows_mxc.py` | Windows: Microsoft **MXC** process container (`@microsoft/mxc-sdk`); Linux Landlock/seccomp; macOS sandbox-exec | sandbox backend (docs/11) – MXC k ověření |
| `research/citations.py` | citace deep research přepsat na skutečně stažené zdroje, vymyšlené odstranit | research agent |
| `coding_traces/session_to_trace.py` | uložené vlákno → zprávy, jak by je chat přehrál modelu | Dataset Builder (trajektorie → SFT) |
| `training/drafter.py` | **po fine-tunu znovu natrénovat MTP drafter** (jinak klesne přijetí návrhů a zrychlení zmizí); jinak EAGLE-3 | trenažér (docs/09) |
| `training/early_stopping.py` | stop při stagnaci eval loss, ponechat váhy nejlepšího bodu | trenažér |
| `training/multi_lora_trainer.py` | víc LoRA jobů naráz na jednom základu (fúzované kernely) | trenažér (specialisté) |
| `export/reap.py` | **REAP prořezání expertů** MoE před exportem | trenažér: doménově prořezaný Qwen4 (menší → vejde se do 16 GB RAM) |
| `systemone/` | malé „decision“ modely (z LM, `POST /v1/systemone`) pro rychlá rozhodnutí | router/klasifikátor jako lokální specialista |
| `data_recipe/` | datasety z PDF, CSV, DOCX, GitHub repozitářů (Data Designer) | Dataset Builder |
| `integrations/blender` | oficiální Blender MCP (Blender Lab, Blender 5.1+, port 9876) | MCP integrace (máš Blender poznámky) |
| `studio_mcp/tools/training.py` | `start_training`, `list_training_runs` přes MCP | volitelný adaptér „trenažér přes Unsloth Studio“ |

## 4. Co se v blueprintu mění

| Dokument | Změna |
|---|---|
| [03 Model a inference](03_MODEL_A_INFERENCE.md) | backendy Strata + llama.cpp, kandidátní soubory, KV int8, elastická VRAM, deterministický režim, rozšířený F0 benchmark |
| [02 Tech stack](02_TECH_STACK.md) | Strata v inferenci; Unsloth Core (Python 3.13 dle Unsloth) |
| [04 Agentní runtime](04_AGENT_RUNTIME.md) | @skill zmínky, připnuté instrukce, přepis při kompresi, profil `lean`, `golem connect` |
| [09 Trenažér](09_TRENAZER.md) | retrain drafteru, early stopping, multi-LoRA, REAP, decision modely, Data Recipes, Studio adaptér |
| [10 Multimodalita](10_MULTIMODALITA.md) | elastická VRAM, Blender MCP, vision na CPU |
| [11 Bezpečnost](11_BEZPECNOST.md) | MXC sandbox, pinování instalátorů (SHA), AGPL hranice |
| [13 Data a API](13_DATA_A_API.md) | `/v1/messages`, `/v1/responses` v bráně GOLEMu |
| [14 Roadmapa](14_ROADMAPA.md), [16 Eval](16_EVAL_A_BENCHMARKY.md) | A/B Strata vs llama.cpp v F0, protokol měření podle Straty |
| [ADR](ADR.md) | ADR-015 až ADR-018 |
| `config/golem.toml` | `[inference] backend`, `[llm.strata]`, `[gpu] vram_elastic` |

## 5. Rozhodovací benchmark F0

**Proběhl 14. 12. 2026 → výchozím zůstává llama.cpp.** Výsledky a závěry: [eval/reports/F0-backend-ab.md](../eval/reports/F0-backend-ab.md).
Rameno C (GSQ-RCO-IQ2_S v obou enginech) zatím neměřeno.

Stejný model (Qwen4-35B-A3B), stejné úlohy, stejný den, střídavě (ABBA), zavřené ostatní aplikace:

| Rameno | Engine | Soubor |
|---|---|---|
| A | llama.cpp b13141+ | UD-Q2_K_XL (současný) |
| B | Strata 0.2.31+ | Strata Compact v3 (+ PLE tabulka Straty) |
| C (volitelně) | Strata a llama.cpp | ISTA GSQ-RCO-IQ2_S (stejný soubor v obou enginech → čisté srovnání enginů) |

Měřit: generování (chat i agentní tah), prefill 4K/16K/32K, TTFT navazující zprávy, zásah expert cache,
špička RAM/VRAM, stabilita (paměť pod tlakem), golem-bench seed (kvalita!) a `smoke_test.py`
(tool calling, JSON, vision). **Rozhodnutí:** Strata se stane výchozím backendem, pokud je rychlejší
v agentním tahu i prefillu, kvalita na golem-bench neklesne o víc než šum a projde smoke test.

## 6. Bezpečnost a licence

- Instalátory obou projektů se spouští `irm … | iex`. GOLEM je nespouští naslepo: stáhnout, přečíst,
  pinovat verzi a SHA-256 (jak to dělá `engine_strata.py`), teprve pak spustit. Alternativa pro Unsloth:
  `winget install --id UnslothAI.Unsloth -e`.
- **AGPL-3.0 (Unsloth Studio)**: do repozitáře GOLEMu se nekopíruje žádný kód ze `studio/`. Používání
  Studia jako samostatné aplikace přes jeho API/MCP je v pořádku.
- Strata (MIT) a Unsloth Core (Apache-2.0): lze použít i převzít s uvedením licence; modely mají vlastní
  licence (Qwen4 Apache-2.0, GSQ-RCO Apache-2.0, DFlash2 Apache-2.0).
- Abliterované buildy (SC117) Strata nabízí jen na výslovnou volbu; pro GOLEM platí totéž co
  u adaptéru hierophant: pojistky vynucuje kód, ne model.
