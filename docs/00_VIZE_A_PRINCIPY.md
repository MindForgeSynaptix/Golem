# 00 – Vize a principy

## Vize

GOLEM je **osobní autonomní kognitivní systém**, který běží lokálně na vlastním hardwaru,
pracuje s počítačem stejně jako člověk (terminál, soubory, prohlížeč, GUI, hlas), dlouhodobě si
pamatuje, sám si vytváří dovednosti, měřitelně se zlepšuje a umí dotrénovat i vlastní modely.
Modely jsou vyměnitelné – **nástroje, paměť, skilly, pravidla a pracovní prostředí zůstávají**.

## Cíle (co musí umět)

1. **Harness parita** se špičkou 2026: chat, projekty, coding agent, kontext, subagenti, hooky,
   skilly, MCP, pluginy, plánování, background úlohy, hlas, obrázky, zvuk, hudba, chatboti.
2. **Rychlost** na slabém HW: první token < 2 s u navazující zprávy, žádný zbytečný re-prefill,
   UI 60 fps, studený start démona < 1 s (bez modelu).
3. **Spolehlivost s malým kvantem**: ≥ 95 % validních volání nástrojů s Q2 modelem díky
   validaci, opravám JSON, gramatice a retry.
4. **Paměť napříč relacemi a modely** (NCM) – měřitelná užitečnost vzpomínek.
5. **Učení**: Ctx2Skill (z dokumentů), Trace2Skill (z vlastních běhů), RSI (z evaluací),
   Trenažér (z dat do vah).
6. **Bezpečná autonomie**: agent může navrhnout cokoli, ale nemůže obejít ani odstranit pojistky.

## Nefunkční požadavky

| Oblast | Cíl |
|---|---|
| Latence nástrojů | interní nástroj (read/grep/edit) p95 < 50 ms |
| Paměť démona | < 150 MB RAM bez modelů (16 GB RAM je vzácných – model si bere většinu) |
| Vybavení vzpomínek | p95 < 240 ms včetně embeddingu dotazu (původně 120 ms, změněno v F3 – docs/06 kap. 10) |
| Odolnost | pád workeru/modelu nesmí shodit jádro; obnova úlohy z checkpointu |
| Auditovatelnost | každá akce je event v neměnném logu s hash řetězem |
| Offline | vše kromě webu a cloud GPU funguje bez internetu |
| Přenositelnost | Windows 11 primárně, Linux/macOS sekundárně (Rust + Tauri to umí) |
| Lokalizace | čeština první jazyk UI i hlasu, angličtina druhá |

## 12 principů návrhu

1. **Rust drží systém, Python drží ML, C++/CUDA drží matematiku.** Žádná těžká logika
   v Pythonu na kritické cestě agenta, žádné ML experimenty v Rustu, kde je PyTorch napřed.
2. **Prefix-stabilní kontext.** Systémový prompt, nástroje a instrukce se během relace nemění;
   nové věci se jen připojují. Prefill je na tomto HW nejdražší operace.
3. **Event sourcing.** Pravda = append-only log eventů. Z něj se staví UI, audit, replay,
   Trace2Skill, datasety pro trénink i RSI evaluace.
4. **Všechno je nástroj, nástroje mluví MCP.** Vestavěné nástroje, Python workery i externí
   služby mají stejný kontrakt (JSON Schema, oprávnění, audit).
5. **Malý kontext, progresivní odhalování.** Do promptu jde jen index skillů a jádro nástrojů;
   zbytek se načte na vyžádání (`skill_load`, `tool_search`).
6. **Ověřitelný signál dřív než sebezlepšování.** Eval sada (golem-bench) vzniká ve fázi 0–1,
   RSI až ve fázi 6. Bez měření není zlepšení.
7. **Nezměnitelné jádro.** Policy engine, audit, eval harness, RSI kontrolér a holdout data
   jsou mimo dosah agenta (ACL + hash + podpis klíčem uživatele).
8. **GPU je sdílený vzácný zdroj.** 8 GB VRAM pronajímá GPU arbiter (exkluzivní leasy,
   fronta, uspávání modelů). Žádná komponenta nesahá na GPU bez leasu.
9. **Vyměnitelné modely a backendy.** Lokální llama.cpp, volitelně cloud (OpenRouter,
   Anthropic, OpenAI) jako fallback, učitel nebo nezávislý soudce.
10. **Embedded první, servery až potřeba.** SQLite + LanceDB místo Postgres/Neo4j/Redis/
    Temporal; upgrade cesta zdokumentovaná.
11. **Kompatibilita se standardy.** Agent Skills (`SKILL.md`), definice agentů jako v Claude
    Code (Markdown + frontmatter), `AGENTS.md`/`CLAUDE.md`, MCP 2026-07-28, OpenAI API.
12. **Lidská kontrola tam, kde jde o nevratné.** Schvalování rizikových akcí, změn kódu jádra,
    nasazení nových vah a mazání dat.

## Úrovně inteligence (z poznámky „programy a struktura do hloubky“)

| Úroveň | Obsah | Oprávnění |
|---|---|---|
| L1 Operational | uvažování, plánování, nástroje, agenti, paměť | běžná práce podle policy |
| L2 Learning | skilly (Ctx2Skill/Trace2Skill), reflexe, konsolidace paměti | zápis do knihovny skillů a paměti, verzováno |
| L3 Evolution | RSI, experimenty, trénink, změny kódu harnessu | jen v izolaci (worktree/sandbox); nasazení přes gate |

Vyšší úroveň **navrhuje** změny nižší, **nasazení** prochází testy, benchmarky a schválením.

## Co GOLEM vědomě není (zatím)

- Není to distribuovaná cloudová platforma – je to jeden uživatel, jeden notebook, volitelně
  vzdálený GPU worker.
- Není to „plně autonomní RSI bez člověka“ – viz [07_RSI.md](07_RSI.md), proč a jak bezpečně.
- Neslibuje kvalitu frontier cloud modelu z Q2 lokálního modelu – kompenzuje to nástroji,
  pamětí, skilly, ověřováním a možností zavolat silnější model.
