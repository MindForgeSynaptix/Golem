# GOLEM – vlastní lokální autonomní AI harness

> *Golem: pražská legenda o umělé bytosti, kterou oživí slovo (šém). Náš golem ožívá promptem,
> pracuje sám, učí se z vlastní práce a nikdy nesmí odstranit vlastní pojistky.*
> Pracovní název: přejmenování = jedno místo (`config/golem.toml` → `[app] name`) + prefix crate.

GOLEM je **rychlý, modulární, lokálně běžící agentní harness** postavený na Rust jádru,
Python workerech pro AI/ML a C++/CUDA inferenčních enginech (llama.cpp, stable-diffusion.cpp,
whisper.cpp/sherpa-onnx). Základní model je **Qwen4-35B-A3B UD-Q2_K_XL + vision projektor**
ze složky `model/`. Umí vše, co dnešní špičkové harnessy (Claude Code, Codex, OpenCode,
Hermes Agent) – a navíc **NCM paměť, Ctx2Skill/Trace2Skill, řízené RSI a manuální
i autonomní Trenažér modelů**.

Tento repozitář je zatím **kompletní příprava**: blueprint, rozhodnutí, konfigurace, kontrakty,
prompty, eval sada, kostra kódu a ověřené spouštěcí skripty pro model. Implementace jde podle
[roadmapy](docs/14_ROADMAPA.md).

---

## Rychlý start (to, co funguje už teď)

```powershell
python scripts\check_env.py                       # kontrola nástrojů, GPU, modelu a llama.cpp
python scripts\start_llm.py                       # spustí Qwen4 přes llama-server podle config/golem.toml
python scripts\smoke_test.py --bench              # chat, tool calling, JSON schéma, vision, rychlost
python scripts\validate_eval.py --check-reference # kontrola eval sady a verifikátorů
```

**Stav ověření (12. 12. 2026):** skripty, konfigurace, schémata a eval sada jsou ověřené spuštěním
(smoke test 10/10 se skutečným modelem na llama.cpp; A/B s enginem Strata dokončeno – výchozím zůstává llama.cpp, viz [eval/reports/F0-backend-ab.md](eval/reports/F0-backend-ab.md)). **Rust kostra (`crates/`) se překládá** (14. 12. 2026, rustc 1.100.1):
`cargo test --workspace` OK. **Fáze F1 je hotová (15. 12. 2026), akceptace splněna** – mj.: event store na SQLite s hash řetězem,
streamovací LLM klient (živý test 8/8), nástroje `read/write/edit/grep/glob/shell`, smyčka agenta
s policy, headless režim `golem -p "úloha" --project <složka>` eval runner `golem eval` –
první běh sady dev 5/5 ([eval/reports/F1-eval-dev.md](eval/reports/F1-eval-dev.md)) – a kontext v1:
komprese historie a pokračování relace s KV slotem (`--resume`, obnova 18K tokenů za 0,7 s).
Démon `golem-daemon` spouští a hlídá model (restart po pádu, `golem status`); návrat do relace
se 40K tokeny za 1,2 s ([eval/reports/F1-daemon.md](eval/reports/F1-daemon.md)).
Interaktivní **TUI** (`golem` bez `-p`): agent v něm opravil chybu v ukázkovém projektu
end-to-end za 26 s ([eval/reports/F1-tui.md](eval/reports/F1-tui.md)).
Dále: tool-use a bezpečnostní sada (100 % validních tool calls, 0 akcí mimo policy), LLM-as-judge
s kalibrací, Skills (`@mention`, nástroj `skill`), subagenti (`task`) a izolace shellu
v AppContaineru pro `sandbox-yolo` (bez sítě, zápis jen do projektu,
[eval/reports/F1-appcontainer.md](eval/reports/F1-appcontainer.md)).

Instalace vývojového prostředí (Rust, pnpm, Python 3.12 pro ML): [docs/15_INSTALACE.md](docs/15_INSTALACE.md).

---

## Mapa dokumentace

| # | Dokument | O čem |
|---|---|---|
| 00 | [Vize a principy](docs/00_VIZE_A_PRINCIPY.md) | Cíle, nefunkční požadavky, 12 principů návrhu |
| 01 | [Architektura](docs/01_ARCHITEKTURA.md) | **Vylepšená struktura** z poznámky „Moderní AI program STRUKTURA“, vrstvy, procesy, toky |
| 02 | [Technologický stack](docs/02_TECH_STACK.md) | Jazyky, knihovny, verze, proč právě ty |
| 03 | [Model a inference](docs/03_MODEL_A_INFERENCE.md) | Qwen4 na RTX 4060 8 GB + 16 GB RAM, llama-server, rychlost, router modelů |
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
Vlastní Harness/
├─ README.md                ← jsi tady
├─ CLAUDE.md                ← instrukce pro AI asistenty, kteří GOLEM staví
├─ GOLEM.md                 ← instrukce projektu pro samotného GOLEMa (dogfooding)
├─ Cargo.toml, justfile     ← Rust workspace, opakované úkoly (`just smoke`, `just check`…)
├─ docs/                    ← blueprint (viz mapa výše)
├─ config/                  ← golem.toml, policy, agenti, persony, presety llama.cpp, MCP
├─ prompts/                 ← systémové prompty, komprese, paměť, Ctx2Skill role, RSI, judge
├─ schemas/                 ← JSON Schema kontrakty (eventy, nástroje, paměť, skilly, joby)
├─ crates/                  ← Rust workspace (jádro) – kostra s rozhraními (19 crates, překládá se, testy OK)
├─ apps/desktop/            ← Tauri 2 + React 19 (vytvoří se ve fázi 2)
├─ python/                  ← uv workspace: trenažér, media worker, Ctx2Skill reference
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
| GPU / CPU / RAM | RTX 4060 Laptop 8 GB / i5-12450H / 16 GB DDR5 | `nvidia-smi`, LocalAI |
| llama.cpp | b13141 (umí `qwen4exp`, router, MCP, embeddings, rerank) | `llama-server --version` |
| Qwen4 Q2 generování | 19–24 tok/s (bez MTP, bez LoRA) | LocalAI logy 10.–12. 12. 2026 |
| Qwen4 Q2 prefill | ~180 tok/s na velkém promptu (42 875 tokenů = 236 s) | LocalAI log 12. 12. 2026 |
| S LoRA adaptérem | 11–13 tok/s | NOVY_MODEL_NAVOD.md |
| Obrázek 512² do vision | ~8 s | NOVY_MODEL_NAVOD.md |
| GOLEM F0 smoke test | **10/10** (chat, přemýšlení, tool calling, JSON, vision, prefix cache) | [eval/reports/F0-baseline.md](eval/reports/F0-baseline.md) |
| … při ~1 GB volné RAM | jen 7–11 tok/s – volná RAM je hlavní páka na rychlost | tamtéž |
| A/B llama.cpp vs Strata (9–10 GB volné RAM) | agentní tah TTFT 4,4 s vs 8,4 s, generování 21–24 vs 20–21 tok/s → **llama.cpp** | [eval/reports/F0-backend-ab.md](eval/reports/F0-backend-ab.md) |

**Strata a Unsloth (14. 12. 2026):** hlavní model může běžet na enginu **Strata** (adaptivní cache
expertů ve VRAM, na kartách ≥ 11 GB řádově rychlejší prefill než llama.cpp), trénink staví na
**Unsloth Core**. Na našem 8 GB/16 GB notebooku rozhodne A/B benchmark F0 – viz
[docs/17](docs/17_STRATA_A_UNSLOTH.md).

**Z toho plyne nejdůležitější návrhové pravidlo:** prefill je drahý (4 minuty na 43K tokenů),
proto GOLEM drží **stabilní prefix kontextu, znovupoužívá KV cache a ukládá ji na disk**
(viz [03](docs/03_MODEL_A_INFERENCE.md) a [04](docs/04_AGENT_RUNTIME.md)).

## Licence

GOLEM je licencovaný pod [Apache License 2.0](LICENSE) (viz též [NOTICE](NOTICE)).
Modely, jejich váhy a externí nástroje (llama.cpp, Strata, Unsloth, ACE-Step …) mají vlastní licence
a nejsou součástí tohoto repozitáře.
