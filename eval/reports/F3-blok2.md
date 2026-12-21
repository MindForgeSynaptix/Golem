# F3 blok 2 – zápis do paměti a napojení na agenta (17. 12. 2026)

Navazuje na [F3-blok1](F3-blok1.md) (úložiště a vybavování). Cíl bloku: paměť se plní sama z práce
agenta, vzpomínky se dostanou do každého tahu, model je cituje a citace paměť učí.

## Co přibylo

| Část | Kde | Poznámka |
|---|---|---|
| Enkodér | `golem-memory/src/encoder.rs` | salience (heuristiky, bez LLM) → extrakce (`prompts/memory/extract.md`, JSON schéma se `scope`) → dedup ≥ 0,92 → pásmo 0,80–0,92 rozhodne model (`prompts/memory/relate.md`) |
| Háčky agenta | `golem-agent/src/memory.rs`, `runner.rs` | `MemoryHooks::recall` před během (blok `<vzpomínky>` na konec zprávy uživatele, event `memory.retrieved`), `after_run` po běhu (zprávy běhu, chyby nástrojů, taint, vložená id), `flush` |
| Napojení v aplikaci | `golem-app/src/memory.rs` | jedna `SqliteMemory` na proces a databázi, embedder z `[llm.embed]` (`query_instruction`, `dims`), scope podle projektu a persony, zpětná vazba z citací, enkodér na pozadí v pomocném slotu |
| Nástroj `memory` | `golem-app/src/memory.rs` | `op`: search / remember / forget / pin / list; registruje se jen když ho policy povolí bez ptaní; `remember` v relaci s nedůvěryhodným obsahem vrací ZAMÍTNUTO |
| Systémový prompt | `prompts/system/golem.md`, `SystemVars.memory` | oddíl „Paměť“ jen se zapnutou pamětí: blok jsou data, cituj `[m:id]`, zápis je automatický (nezakládej soubory s poznámkami) |
| Eval | `golem-cli/src/eval.rs` | `env.without_memory()` – úlohy se nesmí ovlivňovat přes vzpomínky |
| UI | TUI, `golem -p`, desktop | řádky 🧠 „z paměti“ / „zapamatováno“; text zprávy bez bloku `<vzpomínky>` |
| Config | `[memory] encode`, `encode_profile` | výchozí `true`, `precise` |

## Testy

- `golem-memory`: 8 unit + 6 integračních (enkodér s nahraným modelem: 3 kandidáti → 2 nové,
  1 zahozený, rozpor → `supersedes`, vybavení vrátí novou preferenci a starou ne; salience včetně
  signálu „změna“).
- `golem-agent`: `memory_is_recalled_into_prompt_and_run_reported` – blok dojde modelu, event,
  report po běhu (čistý text, jen zprávy běhu, vložená id), `user_prompt_text` blok odřízne.
- `golem-app`: vybavení → citace → `used` ×2 + `coactivation` + nová vzpomínka z enkodéru;
  nedůvěryhodná relace nic nezapíše; nástroj (remember → search → pin → list → forget → search
  prázdné, ZAMÍTNUTO v tainted relaci, neznámá operace = chyba).
- `golem-context`: oddíl „Paměť“ jen s `memory: true`, zmínka o nástroji jen když ho agent má.

## Živé ověření

Qwen4-35B-A3B Q2 (llama-server :7701, ctx 65536), Qwen3-Embedding-0.6B (:7702, CPU 4 vlákna),
dočasný `GOLEM_HOME` a projekt ve scratchpadu, `golem -p`, debug build.

| Relace | Zadání | Výsledek |
|---|---|---|
| 1 | „Zapamatuj si: testy `make check`, commity česky v imperativu“ | salience: explicitní žádost; 1 volání LLM → 4 vzpomínky (procedural + preference v `project:…`, entity projektu, 1 globální – viz níže) |
| 2 | „Jak se tu spouští testy a jak psát commity?“ (nová relace) | vybrány 3 vzpomínky; odpověď cituje `[m:W5GWNK]` a `[m:FFV2S2]` → `used`, síla 1 → 2, hrana `coactivation` |
| 3 | „Změna: make check jsme zrušili, od dneška `just test`“ | 1. pokus: salience nic nenašla (chyběl signál změny) → **opraveno** (signál „změna“); 2. pokus: 2 volání LLM, relate = contradicts → nová vzpomínka `supersedes` starou, stará `superseded` |
| 4 | „Jakým příkazem se spouští testy?“ | odpověď „`just test` (starší `make check` byl zrušen) [m:XTTBZA]“ – nahrazená vzpomínka se už nevybavila |
| 5 | nástroj: „ulož si, že release je `just release`; vyhledej commit zprávy“ (dočasné povolovací pravidlo jen v testovacím GOLEM_HOME) | remember 890 ms → `[m:ZFGFQ7]`, search 215 ms → preference o commitech; enkodér duplikát nevytvořil |

### Nálezy z živého ověření (opravené)

1. **Agent nevěděl, že se pamatuje sám** – v relaci 1 zkoušel zapsat `AGENTS.md` a zavolal
   subagenta `memory-curator`. Oddíl „Paměť“ v systémovém promptu byl podmíněný nástrojem
   `memory`, který policy zatím nepovoluje → nově podmínka `memory` (zapnutá paměť) a výslovné
   „zapamatuje se samo, nezakládej soubory s poznámkami“.
2. **Přechodný fakt jako globální vzpomínka** – „zápis a shell vyžadují schválení“ (vlastnost
   neinteraktivního běhu) skončil se scope `global`. Extrakční prompt nově vylučuje zamítnutá
   volání, režim oprávnění, dočasné chyby a „co agent udělal / neudělal“.
3. **Změna faktu bez signálu** – „Pozor, změna… od dneška…“ salience nepoznala. Přidán signál
   „změna“ (změna, od teď, od dneška, už ne, zrušil, místo toho, nově, přešli jsme…; nebo model
   sám napíše, že vzpomínka je zastaralá).
4. **Klíč argumentu nástroje** – core policy má pravidlo `memory-forget` na `"op": "forget"`;
   nástroj měl `action` → přejmenováno na `op` (policy se neměnila).

### Latence ve živém běhu (otevřené)

Hlášené časy vybavení v relacích: 471 / 1177 / 429 ms (debug build, 3–6 uzlů). Samotný embedding
dotazu: teplý ~93 ms, **první po nečinnosti 115–400 ms**. Srovnání dvou embed serverů ukázalo,
že studený start platí ten server, na který přijde požadavek první – jde o probouzení CPU
z úsporného stavu, ne o server (`--load-mode mlock` teplé požadavky zrychlí na ~70 ms, studený
start ne). Benchmark z bloku 1 (p95 106–192 ms, release, teplý server) platí pro souvislou práci;
pro první tah po pauze je potřeba ještě předehřátí (např. embedding při psaní zprávy v TUI /
desktopu) – navrženo jako samostatný krok před akceptací F3.

> **Oprava (blok 6, 21. 12. 2026):** příčinou není probouzení CPU, ale GPU: server ji používá
> i s `--n-gpu-layers 0` a karta po pár sekundách klidu přejde do úsporného stavu. Vyřešeno
> přesunem celého embeddingu na GPU, předehřívání není potřeba – viz [F3-blok6](F3-blok6.md).

## Co zbývá v F3

Konsolidace (cron „spánek“), UI paměti, export/import, knowledge base, paměťový benchmark +
baseline „jen vektorový RAG“, předehřátí embeddingu.

## Dodatek: pravidlo `memory-use` (17. 12. 2026)

Uživatel schválil povolovací pravidlo v `config/policy/default.toml`: `memory` s `op`
search/list/remember/pin = allow (forget dál ask podle `memory-forget`, jiná operace výchozí ask).
Nástroj se tím v běžných relacích registruje. Opravena chyba nalezená při tom: systémový prompt bral
seznam nástrojů z `tool_registry()`, kam `memory` nepatří (přidává ho `runtime()`), takže zmínka
o nástroji by v promptu chyběla → společná podmínka `GolemEnv::memory_tool_enabled`. Test
`memory_rules_in_core_policy` ověřuje rozhodnutí skutečné policy, registraci a oddíl v promptu.
