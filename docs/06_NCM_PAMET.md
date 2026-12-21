# 06 – NCM: neuromorfní kognitivní paměť

## 1. Výchozí bod

NCM od BioCortex AI (Jablonec) je **uzavřený produkt** – veřejné API ani kód jsme nenašli.
Z veřejných informací víme, co dělá a jak se měří:

- paměť **mimo jazykový model**, nezávislá na modelu (lze vyměnit model a paměť zůstane),
- vyhledávání podle **logických a sémantických asociací**, ne jen přesných řetězců,
- dodá **související historii včetně dřívějších chyb a jejich řešení**,
- 2. generace: **asociace druhého řádu** (vzpomínky odvozené z primárních) a 100× kapacita,
- do dotazu vkládá **jen několik vybraných vzpomínek**, nikdy celou paměť,
- metriky: % odpovědí podpořených pamětí (78 %), relevance první vzpomínky (53 %),
  podíl kroků s ≥ 1 užitečnou vzpomínkou (82 %), celková pomoc na krok (222 %).

**GOLEM NCM je vlastní implementace** stejných principů, inspirovaná také ACT-R (aktivace
deklarativní paměti), hebbovským učením a konsolidací ve spánku. Používáme stejné metriky,
abychom věděli, jestli jsme na úrovni.

## 2. Typy paměti

| Typ | Obsah | Příklad |
|---|---|---|
| Pracovní | cíl, plán, todo, otevřené otázky aktuální úlohy | „Opravuji test X, hypotéza: race condition“ |
| Epizodická | konkrétní události s časem a kontextem | „12. 12. agent spustil Qwen4 s MTP – bylo pomalejší“ |
| Sémantická | fakta, znalosti, konvence | „Na tomto notebooku MTP zpomaluje generování“ |
| Procedurální | jak se něco dělá (odkaz na skill, recept, příkaz) | „Aktualizace llama.cpp: `novy_model.py`“ |
| Preference | co uživatel chce / nechce | „Odpovídej česky, stručně“ |
| Entita | osoby, projekty, soubory, služby, modely | „ProjectHermes/LocalAI“ |
| Reflexe (2. řád) | abstrakce odvozené z více vzpomínek | „Zrychlovací triky, které vyžadují víc čtení expertů, na tomto HW selhávají“ |

## 3. Datový model

```text
MemoryNode {
  id, kind, scope (global | user | project:<id> | persona:<id> | agent:<id>),
  content (text), summary (≤ 1 věta), entities[], tags[],
  embedding (memory_vectors), embedding_model (verze!),
  created_at, valid_from, valid_to (časová platnost faktu),
  access_log → base-level aktivace B, strength, importance (0–1), confidence (0–1),
  valence (úspěch / neúspěch / neutrální), pinned, status (active | superseded | archived),
  provenance { source_event_ids[], session_id, tool, url, model, author (user|agent|import) }
}
MemoryEdge {
  src, dst, kind: temporal_next | causal | semantic | coactivation | derived_from |
                  contradicts | supersedes | part_of | about | solved_by | caused_error,
  weight (0–1), created_at, last_reinforced
}
```

Úložiště (dodatek ADR-002): vše v `data/golem.db` – `memory_nodes`, `memory_edges`,
`memory_access`, `memory_entities`, `memory_vectors` (f32 BLOB + verze modelu) a fulltext
`memory_fts` (SQLite FTS5, bez diakritiky, BM25); migrace `0006_memory.sql`. Vektory aktivních
uzlů drží `golem-memory` v RAM a hledá přesně (10K × 1024 ≈ 40 MB, ~5 ms); graf se čte po
skocích z indexovaných hran, bez celé kopie v RAM.

Embedding model: **Qwen3-Embedding-0.6B** (Q8_0, 1024 dimenzí, multilingvní, Apache-2.0),
llama-server `--embedding --pooling last` na portu 7702, na GPU s malým kontextem (~1 GB VRAM),
spouští a hlídá ho démon – před hlavním modelem, aby s ním `--fit` počítal. Asymetrický: dotaz nese instrukci (`Instruct: …\nQuery: …`), dokument ne. Kalibrace
podobností: parafráze 0,86–0,96, rozpor ~0,80, jiný fakt téhož tématu 0,52–0,65, dotaz →
relevantní vzpomínka ~0,70, nesouvisející 0,22–0,29.

## 4. Kódování (zápis)

Běží asynchronně po každém tahu, nízká priorita, slot 1, profil `fast`/`precise`:

1. **Filtr salience** (heuristiky, bez LLM): chyba nástroje a její oprava, rozhodnutí,
   explicitní „zapamatuj si“, preference, nový fakt o prostředí, dokončený úkol, zpětná vazba.
2. **Extrakce** (LLM, JSON schéma): kandidáti `{kind, content, entities, importance, valence}`.
3. **Deduplikace**: podobnost obsahu > 0,92 s existující vzpomínkou → posílit existující
   (access + strength), ne duplikovat. V pásmu 0,60–0,92 (až 3 nejbližší) rozhodne model:
   parafráze, změna, nebo jiná informace. Vektor vzpomínky nese i situaci (začátek zprávy
   uživatele v `summary`), duplicity se ale porovnávají jen podle obsahu (blok 6).
4. **Detekce rozporu**: podobné téma, opačné tvrzení → hrana `contradicts`; novější
   s lepší provenancí → `supersedes`, starší `valid_to = now`; nejasné → dotaz uživateli.
5. **Propojení**: `temporal_next` s předchozí epizodou relace, `about` k entitám,
   `derived_from` k eventům, `solved_by` mezi chybou a opravou, `caused_error`.
6. **Redakce**: secrets/PII filtr před zápisem (nikdy neukládat klíče, hesla, tokeny).

Explicitní zápis: nástroj `memory.remember` (agent nebo uživatel „zapamatuj si…“), `pin`.

**Stav F3 blok 2** (`golem-memory/src/encoder.rs`, `golem-app/src/memory.rs`): enkodér běží na pozadí
po každém běhu agenta (`AgentRuntime::run` → `MemoryHooks::after_run`), jen s pomocným slotem
(`limits.summary_slot`, jinak by přepsal KV relace) a profilem `[memory] encode_profile` (výchozí
`precise`, bez přemýšlení). Salience je čistě heuristická (explicitní žádost, preference, korekce,
změna stavu, chyba a oprava, dokončená práce, rozhodnutí nebo příčina) – bez signálu se LLM nevolá.
Extrakce (`prompts/memory/extract.md`, JSON schéma s polem `scope`) dá nejvýš 6 kandidátů; slabé
(confidence < 0,5, importance < 0,2, < 12 znaků) zahodí. Podobnost ≥ 0,92 ve stejném scope = posílení;
pásmo 0,60–0,92 rozhodne model (`prompts/memory/relate.md`: duplicate → posílit, contradicts →
nová `supersedes` stará, different → nová). Scope: preference → `user`, nápověda „global“ →
`global`, jinak `project:<cesta>`; persona s vlastní pamětí jen `persona:<id>`.
**Neautomatizuje se:** relace s nedůvěryhodným obsahem (`tainted` – web, e-mail…), veřejné persony
(`policy_profile`), persony s `memory_scope = "none"` (paměť vůbec), eval (`without_memory`).
Krátce žijící `golem -p` a TUI před koncem čekají na rozdělaný zápis (`flush`, max 120 / 60 s).

## 5. Vybavování (čtení) – každý tah, cíl p95 < 240 ms

```
cue = poslední zpráva + cíl úlohy + aktivní soubory/entity + poslední chyba nástroje
1. kandidáti:  vektory top-50  ∪  BM25 (FTS5) top-50  ∪  shoda entit (30)  ∪  posledních 5 epizod relace
2. šíření aktivace: z 20 nejrelevantnějších po grafu 2 skoky, útlum 0,5/skok × váha hrany
   (supersedes/contradicts aktivaci nešíří); pak předvýběr 60 nejslibnějších do skórování
   (tak se k chybě „se stejným stack trace“ dostane i její oprava a související rozhodnutí)
3. skóre:  A = B_base(ACT-R) + S_spread + w1·sim + w2·importance + w3·scope_match
               + w4·valence_bonus(chyby+opravy při debuggingu) − superseded − nízká confidence
   B_base = ln( Σ_j t_j^(−d) ),  d ≈ 0,5   (čas od každého přístupu)
4. rerank top-20 cross-encoderem (bge-reranker-v2-m3) – NE v každém tahu: na CPU trvá sekundy;
   použije ho knowledge base / nástroj `memory search` (rozhodnutí F3)
5. výběr top-k (3–7) s MMR diverzitou do rozpočtu 1,5K tokenů
6. vložit na konec kontextu jako blok „Vzpomínky“ s id: [m:4821] …
```

Stav F3 blok 2: vybavení běží centrálně v `AgentRuntime::run` (TUI, `golem -p`, server, Telegram);
cue = čistý text zprávy uživatele (bez `<prostředí>`, skillů a hooků), blok `<vzpomínky>` se připojí
na konec zprávy (systémový prompt zůstává stabilní kvůli KV cache) a event `memory.retrieved` nese
id, počet a čas. Ladění (`chyb`, `error`, `padá`…) zapne bonus za valenci. Text zprávy v UI se
zobrazuje bez bloku (`user_prompt_text`, desktop `userPromptText`).

Rozpočet a k se řídí typem úlohy (debugging víc epizod, chat víc preferencí). Váhy `w1..w4`
a `d` jsou parametry, které ladí RSI na paměťovém benchmarku.

## 6. Zpětná vazba (učení paměti)

- **Použití**: model cituje `[m:id]` (instrukce v systémovém promptu) nebo judge/heuristika
  pozná použití → `access` + posílení `strength`.
- **Hebbovské učení**: vzpomínky použité společně → hrana `coactivation` (+Δ váha).
- **Nepoužité, ale vložené** → mírné snížení „retrieval prioru“ (ne mazání).
- **Uživatelská korekce** („to není pravda“) → `confidence` dolů, kandidát na `superseded`.

Stav F3 blok 2: citace `[m:xxxxxx]` (posledních 6 znaků ULID) v odpovědích běhu se porovnají
s vloženými vzpomínkami → přístup `used`, posílení, `coactivation` mezi společně citovanými
(+0,1, start 0,3); event `memory.reinforced`. Vložené a necitované dostanou postih
0,05·ln(1 + retrieved − used); přístup `retrieved` se do ACT-R aktivace nepočítá (jinak by se
vybavované vzpomínky posilovaly samy). Korekce zatím jen přes rozpor v enkodéru (`supersedes`).

## 7. Konsolidace („spánek“) – při nečinnosti / v noci

1. **Shlukování** dnešních epizod (embeddingy, aglomerativně) podle tématu.
2. **Abstrakce 2. řádu**: každý shluk → reflexe (sémantická/procedurální vzpomínka) s hranami
   `derived_from` na zdrojové epizody (asociace druhého řádu jako v NCM 2. gen).
3. **Rozklad**: aktivace pod prahem + nízká importance + ne `pinned` → `archived`
   (z vybavování zmizí, z disku ne; trvalé mazání jen na pokyn uživatele).
4. **Řešení rozporů**: projít `contradicts`, rozhodnout nebo zařadit otázku pro uživatele.
5. **Replay**: vybrané důležité epizody → fronta pro Trace2Skill a datasety Trenažéru.
6. **Re-embedding** při změně embedding modelu (verze v uzlu → migrační job).

**Stav F3 blok 3** (`golem-memory/src/consolidate.rs`, `golem-app/src/memory.rs`): démon každých
10 min zkontroluje, jestli od poslední konsolidace (event `memory.consolidated`, nejdál den zpět)
nastal termín `[memory] consolidation_cron` a agent `consolidation_idle_min` minut nepracoval;
ručně `golem memory consolidate [--dry-run]`. Kroky: (1) re-embedding aktivních vzpomínek bez
vektoru aktuálního modelu (i zápis při výpadku embedding serveru a import); (2) shlukování nových
epizod/faktů/postupů (od poslední konsolidace, nejdál `consolidation_lookback_days`) v rámci scope
hladově k centroidu s prahem `consolidation_cluster_threshold` 0,6 (Qwen3: jiný fakt k témuž
tématu 0,52–0,65); (3) shluk ≥ 3 → model (`prompts/memory/consolidate.md`, pomocný slot, profil
`encode_profile`) → nejvýš 2 reflexe `kind = reflection` (tag = semantic/procedural/preference,
jistota nejvýš 0,8) s hranami `derived_from`; reflexe z jediné vzpomínky, na sporném zdroji nebo
skoro stejná jako jiná z téhož shluku (podobnost ≥ 0,75) se zahodí; zdroj se konsoliduje jen
jednou; (4) rozpory → hrany `contradicts` a seznam v reportu (rozhodne uživatel); (5) rozklad:
starší než `decay_min_age_days` 30, důležitost < 0,35, ACT-R aktivace (bez `retrieved`) < −7 →
`archived`; nikdy připnuté, preference ani reflexe. Replay pro Trace2Skill zatím ne (F4/F5).

## 8. Knowledge base (dokumenty) vs. NCM

| | NCM | Knowledge base |
|---|---|---|
| Obsah | zkušenosti, fakta o uživateli/prostředí, rozhodnutí | dokumenty, weby, papery, repozitáře |
| Zápis | automaticky z práce | import (soubory, URL, crawl) |
| Vyhledávání | asociace + aktivace | hybridní RAG + GraphRAG (entity a vztahy z dokumentů) |
| Propojení | NCM uzly mohou odkazovat na KB chunky (`about`) | |

Knowledge base: chunking podle struktury (nadpisy, kód podle AST), contextual retrieval
(krátký kontext k chunku), query expansion, multi-hop, reranking, citace, verze dokumentů,
hodnocení důvěryhodnosti zdrojů, **knowledge gap detection** (fronta výzkumných úloh).

**Stav (F3 blok 5, [report](../eval/reports/F3-blok5.md)):**

| Část | Stav |
|---|---|
| Úložiště | ✅ migrace `0007_kb.sql`: `kb_documents`, `kb_chunks`, `kb_vectors`, `kb_fts` (FTS5 bez diakritiky) ve stejné `golem.db`; vektory v RAM jen pro aktuální embedding model (`golem-memory::kb`) |
| Import | ✅ `golem kb add` – soubory, složky (respektuje `.gitignore`, bez skrytých souborů a citlivých jmen jako `.env`, `auth.json`, `*.pem`), URL přes pojistky nástroje `web` (blokace soukromých adres, limit velikosti); Markdown, text, HTML (→ Markdown), kód (~30 přípon); redakce tajemství před uložením. PDF zatím ne |
| Chunking | ✅ Markdown podle nadpisů (cesta nadpisů = kontext, bloky kódu se netrhají, samotný nadpis zůstane u obsahu), kód podle bloků na nejvyšší úrovni (symbol = kontext), text podle odstavců; limit `chunk_tokens`, malé sousední úseky se slučují. **Odchylka:** kód heuristikou (prázdný řádek + řádek v 1. sloupci), ne podle AST – tree-sitter by byla nová závislost |
| Contextual retrieval | ✅ levná varianta: „Název › Nadpis“ se přidá k textu pro embedding a je ve fulltextu (bez volání modelu) |
| Verze | ✅ stejný zdroj + scope s jiným obsahem (nebo jiným dělením – `CHUNKER_VERSION`, `chunk_tokens`) → nové úseky, `version + 1`; stejný obsah = beze změny |
| Vyhledávání | ✅ vektory (Qwen3-Embedding, vlastní instrukce dotazu `[kb] query_instruction`) ∪ BM25 → RRF (k = 60) → nejvýš `per_doc` úseků z dokumentu → `k` do `token_budget` |
| Citace | ✅ `[kb:<posledních 6 znaků id>]` + „Název › Nadpis (zdroj:řádky)“; v nástroji cesta relativně k projektu |
| Důvěryhodnost | ✅ základ: `trust` = `local` / `web`; výsledek s obsahem z webu označí výstup nástroje jako nedůvěryhodný (taint → zpřísněná policy). Hodnocení spolehlivosti zdrojů zatím ne |
| Scope | ✅ `global` (výchozí) nebo `project:<cesta>`; agent vidí globální + svého projektu |
| Nástroj `kb` | ✅ `op`: search, read (úsek se sousedy), list; jen čtení. Agent ho dostane, když policy povolí `kb search` bez ptaní – pravidlo `kb-read` (schváleno uživatelem 17. 12. 2026) |
| Spánek | ✅ konsolidace doplní chybějící vektory KB (výpadek embeddingu) |
| Později | reranker (model ke stažení), query expansion, multi-hop, GraphRAG, `about` hrany NCM → KB, knowledge gap detection, crawl, PDF, UI |

## 9. Rozhraní

| Kanál | Operace |
|---|---|
| Nástroj `memory` | `search(query, scope, k)`, `remember(content, kind)`, `forget(id)` (potvrzení), `pin(id)` |
| UI „Paměť“ | ✅ blok 4 (`apps/desktop/src/components/MemoryPanel.tsx`): metriky (aktivní podle druhu, podíl citovaných z vybavených za 7 dní, vazby, poslední konsolidace), časová osa nových vzpomínek po dnech, výpis s filtry (fulltext bez diakritiky, scope, druh, stav, připnuté) a stránkováním, detail (původ, důležitost/jistota/síla, entity, přístupy) s grafem sousedů (1 krok, vlastní SVG místo Sigma.js – bez nové závislosti; celý graf později), oprava (nová verze nahradí starou a převezme hrany), připnutí, archivace/obnovení, konsolidace teď i náhled; citace `[m:id]` v chatu otevřou detail. Trvalé mazání a export z UI zatím ne (export: `golem memory export`) |
| API | ✅ WebSocket `memory` (`op`: overview, browse, show, pin, forget, restore, revise) a `memory_consolidate` (docs/13); ruční úpravy → event `memory.edited` |
| Export/import | JSONL (uzly + hrany), kompatibilní mezi verzemi – ✅ `golem memory export [--all] [--scope] [-o]` / `import` (id se zachová, opakovaný import nic nezdvojí, vektory se neexportují a po importu se doplní) |
| CLI | ✅ `golem memory [stats\|list\|search\|show\|forget\|pin [--off]\|consolidate [--dry-run]\|export\|import]` |
| Knowledge base | ✅ nástroj `kb` (search, read, list) a `golem kb [stats\|add <cesta\|url>… [--scope global\|project]\|list\|search\|show\|remove\|reembed]` (kap. 8) |

## 10. Metriky a cíle (paměťový benchmark `golem memory bench`)

| Metrika | Definice | Cíl v F3 | BioCortex NCM 2 |
|---|---|---|---|
| Podpora odpovědí | % odpovědí, kde judge potvrdí, že vzpomínka pomohla | ≥ 60 % | 78 % |
| Relevance první vzpomínky | top-1 relevantní (judge) | ≥ 40 % | 53 % |
| Kroky s užitečnou vzpomínkou | % kroků s ≥ 1 výrazně užitečnou | ≥ 65 % | 82 % |
| Celková pomoc na krok | Σ užitečnosti vzpomínek / krok | ≥ 150 % | 222 % |
| Latence | p95 vybavení (vč. embeddingu dotazu, 10K uzlů) | < 240 ms ¹ | – |
| Škodlivost | % kroků, kde vzpomínka uškodila (zastaralá/nepravdivá) | < 3 % | – |

¹ Původně < 120 ms, podle pokynu uživatele („pokud se do 120 ms nevejde, zvedni limit na
240 ms“) po měření v bloku 1 zvednuto. Blok 6 ukázal, že `--n-gpu-layers 0` u CUDA buildu stejně
počítá na GPU a po pár sekundách klidu čeká na její probuzení (embedding dotazu až 530 ms).
Embedding proto běží celý na GPU s malým kontextem: ~20 ms při generování hlavního modelu,
~95 ms po klidu; rychlost hlavního modelu se nezměnila ([F3-blok6](../eval/reports/F3-blok6.md)).

Testovací scénáře: víceúrovňové relace s opakující se chybou, změna preference v čase
(časová platnost), přepnutí modelu mezi relacemi, rozporné informace, 10K+ uzlů (škálování).

## 11. Implementační kroky (F3)

1. ✅ Schéma SQLite (FTS5 + vektory, dodatek ADR-002), `SqliteMemory`, migrace 0006, embedding server pod démonem.
2. ✅ Encoder (salience → extrakce → dedup / rozpor → propojení), napojení na agenta, testy (blok 2).
3. ✅ Retriever (hybrid + aktivace + MMR; rerank mimo tah), benchmark latence (`examples/recall_bench.rs`).
4. ✅ Feedback (citace, coactivation – blok 2), konsolidace jako cron úloha (blok 3).
5. ✅ UI paměti (blok 4), nástroj `memory` (✅ blok 2), ✅ export/import JSONL a `golem memory` (blok 3).
6. ✅ Paměťový benchmark (`golem memory bench`, `eval/memory/timeline.toml`), ladění vah na dev,
   porovnání s „jen vektorový RAG“ – výsledek a otevřené body v [F3-blok6](../eval/reports/F3-blok6.md).
