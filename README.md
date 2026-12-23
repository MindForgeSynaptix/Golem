# GOLEM – vlastní lokální autonomní AI harness

> *Golem: pražská legenda o umělé bytosti, kterou oživí kulička (šém). Náš golem ožívá promptem,
> pracuje sám, učí se z vlastní práce a nikdy nesmí odstranit vlastní pojistky.*
> Pracovní název: Golem

GOLEM je **rychlý, modulární, lokálně běžící agentní harness** postavený na Rust jádru
a C++/CUDA enginech (llama.cpp, stable-diffusion.cpp, audio.cpp, sherpa-onnx); Python je jen v trenažéru. Základní model je **Qwen4-35B-A3B UD-Q2_K_XL + vision projektor**
ze složky `model/`. Umí vše, co dnešní špičkové harnessy (Claude Code, Codex, OpenCode,
Hermes Agent) – a navíc **NCM paměť, Ctx2Skill/Trace2Skill, řízené RSI a manuální
i autonomní Trenažér modelů**.

GOLEM běží. Co je hotové a co ne, vede [roadmapa](docs/14_ROADMAPA.md); ke každé části je měření v `eval/reports/`.

---

## Rychlý start

```powershell
python scripts\fetch_models.py main memory    # jazykový model a llama.cpp, asi 30 GB
python scripts\check_env.py                  # kontrola nástrojů, GPU, modelu a llama.cpp
cargo build --release                        # golem, golem-daemon a pomocné programy
target\release\golem-daemon.exe              # spustí a hlídá model
target\release\golem.exe                     # agent v terminálu; -p "úloha" jednorázově
```

Okno aplikace: `cd apps\desktop`, `npm install`, `npx tauri build --no-bundle`, pak
`src-tauri\target\release\golem-desktop.exe`. Modely na obrázky, hlas a hudbu stáhne `scripts\fetch_models.py`.
Celý postup: [docs/15_INSTALACE.md](docs/15_INSTALACE.md).

## Co umí

| Oblast | Stav |
|---|---|
| Agent | terminál, okno, Telegram, OpenAI API; subagenti, týmy, plánované úlohy, prohlížeč, LSP, návrat změn |
| Bezpečnost | pravidla, schvalování, sandbox, audit s hash řetězem; agent nemůže změnit vlastní pojistky |
| Paměť a dokumenty | vzpomínky s původem, konsolidace, knowledge base s citacemi. Prostý vektorový RAG paměť [neporáží](eval/reports/F3-blok8.md) |
| Obrázky, zvuk, video | generování a úpravy obrázků, hudba, efekty, titulky a střih, čtení obrázků a dokumentů |
| Hlas | hovor česky i anglicky; odezva 3,8–5,5 s, [cíl 1,5 s nesplněný](eval/reports/F4-hlas.md) |
| Ovládání počítače | okna Windows přes jejich prvky, se schválením |
| Učení dovedností | z dokumentace i z vlastní práce, přínos se měří před schválením |
| Sebezlepšování | zkouší změny vlastních pokynů a nastavení; nasazuje je člověk |
| Trenažér | malý specialista od dat po GGUF; [třídič požadavků 21 → 89 %](eval/reports/F7-trenazer.md) |

---

## Mapa dokumentace

| # | Dokument | O čem |
|---|---|---|
| 00 | [Vize a principy](docs/00_VIZE_A_PRINCIPY.md) | Cíle, nefunkční požadavky, 12 principů návrhu |
| 01 | [Architektura](docs/01_ARCHITEKTURA.md) | **Vylepšená struktura** z poznámky „Moderní AI program STRUKTURA“, vrstvy, procesy, toky |
| 02 | [Technologický stack](docs/02_TECH_STACK.md) | Jazyky, knihovny, verze, proč právě ty |
| 03 | [Model a inference](docs/03_MODEL_A_INFERENCE.md) | Qwen4 na RTX 4060 8 GB, llama-server, rychlost, router modelů |
| 04 | [Agentní runtime](docs/04_AGENT_RUNTIME.md) | Agentní smyčka, nástroje, subagenti, hooky, kontext, projekty, coding |
| 05 | [Matice funkcí](docs/05_FUNKCE_MATICE.md) | Všech ~230 funkcí ze `Seznam funkcí.txt` → modul + fáze |
| 06 | [NCM paměť](docs/06_NCM_PAMET.md) | Neuromorfní kognitivní paměť: model dat, kódování, vybavování, konsolidace |
| 07 | [RSI](docs/07_RSI.md) | Řízené rekurzivní sebezlepšování s ověřitelným signálem |
| 08 | [Skilly, Ctx2Skill, Trace2Skill](docs/08_SKILLY_CTX2SKILL.md) | Skill systém a automatická tvorba dovedností |
| 09 | [Trenažér](docs/09_TRENAZER.md) | Manuální + autonomní trénink, fine-tuning, export do GGUF |
| 10 | [Multimodalita](docs/10_MULTIMODALITA.md) | Hlas, vidění, obrázky, zvuky, hudba, video, computer use |
| 11 | [Bezpečnost](docs/11_BEZPECNOST.md) | Oprávnění, sandbox, policy, audit, nezměnitelné jádro |
| 12 | [UI/UX](docs/12_UI_UX.md) | Desktop (Tauri), TUI, CLI, web, Telegram, hlasové rozhraní |
| 13 | [Data a API](docs/13_DATA_A_API.md) | Úložiště, eventy, protokoly, formáty souborů |
| 14 | [Roadmapa](docs/14_ROADMAPA.md) | Fáze 0–8, výstupy a akceptační kritéria |
| 15 | [Instalace](docs/15_INSTALACE.md) | Krok za krokem pro tento notebook |
| 16 | [Eval a benchmarky](docs/16_EVAL_A_BENCHMARKY.md) | golem-bench – signál pro RSI, skilly i trenažér |
| 17 | [Strata a Unsloth](docs/17_STRATA_A_UNSLOTH.md) | Co přebíráme: rychlý engine Strata, trénink Unsloth, nápady ze Unsloth Studia |
| ADR | [Rozhodnutí](docs/ADR.md) | Architektonická rozhodnutí s alternativami |
| ZDR | [Zdroje](docs/ZDROJE.md) | Odkazy na projekty, papery a dokumentaci |

## Struktura repozitáře

```
Golem/
├─ README.md                ← jsi tady
├─ CLAUDE.md                ← instrukce pro AI asistenty, kteří GOLEM staví
├─ GOLEM.md                 ← instrukce projektu pro samotného GOLEMa (dogfooding)
├─ Cargo.toml, justfile     ← Rust workspace, opakované úkoly (`just smoke`, `just check`…)
├─ docs/                    ← blueprint (viz mapa výše)
├─ config/                  ← golem.toml, policy, agenti, persony, presety llama.cpp, MCP
├─ prompts/                 ← systémové prompty, komprese, paměť, Ctx2Skill role, RSI, judge
├─ schemas/                 ← JSON Schema kontrakty (eventy, nástroje, paměť, skilly, joby)
├─ crates/                  ← Rust workspace (jádro)
├─ apps/desktop/            ← okno aplikace: Tauri 2 + React 19
├─ python/                  ← trénovací worker (uv)
├─ eval/                    ← golem-bench: úlohy, verifikátory, fixtures
├─ skills/                  ← vlastní skilly GOLEMa (+ externí: ProjectHermes/shared_skills)
├─ scripts/                 ← check_env, start_llm, smoke_test, setup
├─ model/                   ← Qwen4-35B-A3B UD-Q2_K_XL + mmproj (+ volitelný LoRA adaptér)
├─ poznámky/                ← původní podklady
└─ data/                    ← runtime data (DB, vektory, bloby, logy) – necommitovat
```

## Klíčová čísla (naměřeno na tomto notebooku)

| Co | Hodnota | Zdroj |
|---|---|---|
| GPU / CPU / RAM | RTX 4060 Laptop 8 GB / i5-12450H / 32 GB DDR5 (původně 16 GB) | `nvidia-smi`, LocalAI |
| llama.cpp | b13141 (umí `qwen4exp`, router, MCP, embeddings, rerank) | `llama-server --version` |
| Qwen4 Q2 generování | 19–24 tok/s (bez MTP, bez LoRA) | LocalAI logy 10.–12. 12. 2026 |
| Qwen4 Q2 prefill | s 16 GB RAM ~180 tok/s (42 875 tokenů = 236 s), s 32 GB RAM 894 tok/s (25 000 tokenů) | LocalAI log, [F0-backend-ab](eval/reports/F0-backend-ab.md) |
| S LoRA adaptérem | 11–13 tok/s | NOVY_MODEL_NAVOD.md |
| Obrázek 512² do vision | ~8 s | NOVY_MODEL_NAVOD.md |
| GOLEM F0 smoke test | **10/10** (chat, přemýšlení, tool calling, JSON, vision, prefix cache) | [eval/reports/F0-baseline.md](eval/reports/F0-baseline.md) |
| … při ~1 GB volné RAM | jen 7–11 tok/s – volná RAM je hlavní páka na rychlost | tamtéž |
| A/B llama.cpp vs Strata (32 GB RAM) | agentní tah TTFT 3,7 s vs 6,4 s, pět tahů 21 s vs 36 s → **llama.cpp** | [eval/reports/F0-backend-ab.md](eval/reports/F0-backend-ab.md) |

**Z toho plyne nejdůležitější návrhové pravidlo:** prefill je drahý (desítky sekund až minuty na velký kontext),
proto GOLEM drží **stabilní prefix kontextu, znovupoužívá KV cache a ukládá ji na disk**
(viz [03](docs/03_MODEL_A_INFERENCE.md) a [04](docs/04_AGENT_RUNTIME.md)).

## Licence

GOLEM je licencovaný pod [Apache License 2.0](LICENSE) (viz též [NOTICE](NOTICE)).
Modely, jejich váhy a externí nástroje (llama.cpp, Strata, Unsloth, ACE-Step …) mají vlastní licence
a nejsou součástí tohoto repozitáře.
