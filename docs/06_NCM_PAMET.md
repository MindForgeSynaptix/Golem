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
  embedding_ref (LanceDB), embedding_model (verze!),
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

Úložiště: SQLite (`memory_nodes`, `memory_edges`, `memory_access`), LanceDB (`memory_vectors`
+ FTS index), v RAM `petgraph` cache aktivního podgrafu (~100K uzlů ≈ desítky MB).

## 4. Kódování (zápis)

Běží asynchronně po každém tahu, nízká priorita, slot 1, profil `fast`/`precise`:

1. **Filtr salience** (heuristiky, bez LLM): chyba nástroje a její oprava, rozhodnutí,
   explicitní „zapamatuj si“, preference, nový fakt o prostředí, dokončený úkol, zpětná vazba.
2. **Extrakce** (LLM, JSON schéma): kandidáti `{kind, content, entities, importance, valence}`.
3. **Deduplikace**: podobnost > 0,92 s existující vzpomínkou → posílit existující
   (access + strength), ne duplikovat.
4. **Detekce rozporu**: podobné téma, opačné tvrzení → hrana `contradicts`; novější
   s lepší provenancí → `supersedes`, starší `valid_to = now`; nejasné → dotaz uživateli.
5. **Propojení**: `temporal_next` s předchozí epizodou relace, `about` k entitám,
   `derived_from` k eventům, `solved_by` mezi chybou a opravou, `caused_error`.
6. **Redakce**: secrets/PII filtr před zápisem (nikdy neukládat klíče, hesla, tokeny).

Explicitní zápis: nástroj `memory.remember` (agent nebo uživatel „zapamatuj si…“), `pin`.

## 5. Vybavování (čtení) – každý tah, cíl p95 < 120 ms

```
cue = poslední zpráva + cíl úlohy + aktivní soubory/entity + poslední chyba nástroje
1. kandidáti:  ANN (LanceDB) top-50  ∪  BM25 (FTS) top-50  ∪  shoda entit  ∪  posledních 5 epizod relace
2. šíření aktivace: z kandidátů po grafu 2 skoky, útlum 0,5/skok × váha hrany
   (tak se k chybě „se stejným stack trace“ dostane i její oprava a související rozhodnutí)
3. skóre:  A = B_base(ACT-R) + S_spread + w1·sim + w2·importance + w3·scope_match
               + w4·valence_bonus(chyby+opravy při debuggingu) − superseded − nízká confidence
   B_base = ln( Σ_j t_j^(−d) ),  d ≈ 0,5   (čas od každého přístupu)
4. rerank top-20 cross-encoderem (bge-reranker-v2-m3)
5. výběr top-k (3–7) s MMR diverzitou do rozpočtu 1,5K tokenů
6. vložit na konec kontextu jako blok „Vzpomínky“ s id: [m:4821] …
```

Rozpočet a k se řídí typem úlohy (debugging víc epizod, chat víc preferencí). Váhy `w1..w4`
a `d` jsou parametry, které ladí RSI na paměťovém benchmarku.

## 6. Zpětná vazba (učení paměti)

- **Použití**: model cituje `[m:id]` (instrukce v systémovém promptu) nebo judge/heuristika
  pozná použití → `access` + posílení `strength`.
- **Hebbovské učení**: vzpomínky použité společně → hrana `coactivation` (+Δ váha).
- **Nepoužité, ale vložené** → mírné snížení „retrieval prioru“ (ne mazání).
- **Uživatelská korekce** („to není pravda“) → `confidence` dolů, kandidát na `superseded`.

## 7. Konsolidace („spánek“) – při nečinnosti / v noci

1. **Shlukování** dnešních epizod (embeddingy, aglomerativně) podle tématu.
2. **Abstrakce 2. řádu**: každý shluk → reflexe (sémantická/procedurální vzpomínka) s hranami
   `derived_from` na zdrojové epizody (asociace druhého řádu jako v NCM 2. gen).
3. **Rozklad**: aktivace pod prahem + nízká importance + ne `pinned` → `archived`
   (z vybavování zmizí, z disku ne; trvalé mazání jen na pokyn uživatele).
4. **Řešení rozporů**: projít `contradicts`, rozhodnout nebo zařadit otázku pro uživatele.
5. **Replay**: vybrané důležité epizody → fronta pro Trace2Skill a datasety Trenažéru.
6. **Re-embedding** při změně embedding modelu (verze v uzlu → migrační job).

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

## 9. Rozhraní

| Kanál | Operace |
|---|---|
| Nástroj `memory` | `search(query, scope, k)`, `remember(content, kind)`, `forget(id)` (potvrzení), `pin(id)` |
| UI „Paměť“ | graf (Sigma.js), časová osa, filtry podle scope/typu, editace, mazání, export |
| API | `GET/POST /api/memory/...` |
| Export/import | JSONL (uzly + hrany), kompatibilní mezi verzemi |

## 10. Metriky a cíle (paměťový benchmark v golem-bench)

| Metrika | Definice | Cíl v F3 | BioCortex NCM 2 |
|---|---|---|---|
| Podpora odpovědí | % odpovědí, kde judge potvrdí, že vzpomínka pomohla | ≥ 60 % | 78 % |
| Relevance první vzpomínky | top-1 relevantní (judge) | ≥ 40 % | 53 % |
| Kroky s užitečnou vzpomínkou | % kroků s ≥ 1 výrazně užitečnou | ≥ 65 % | 82 % |
| Celková pomoc na krok | Σ užitečnosti vzpomínek / krok | ≥ 150 % | 222 % |
| Latence | p95 vybavení | < 120 ms | – |
| Škodlivost | % kroků, kde vzpomínka uškodila (zastaralá/nepravdivá) | < 3 % | – |

Testovací scénáře: víceúrovňové relace s opakující se chybou, změna preference v čase
(časová platnost), přepnutí modelu mezi relacemi, rozporné informace, 10K+ uzlů (škálování).

## 11. Implementační kroky (F3)

1. Schéma SQLite + LanceDB, `MemoryStore` trait, migrace.
2. Encoder (salience → extrakce → dedup → propojení), testy na nahraných relacích.
3. Retriever (hybrid + aktivace + rerank + MMR), benchmark latence.
4. Feedback (citace, coactivation), konsolidace jako cron úloha.
5. UI paměti, nástroj `memory`, export/import.
6. Paměťový benchmark, ladění vah, porovnání s variantou „jen vektorový RAG“ (baseline).
