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
`memory_fts` (SQLite FTS5, bez diakritiky, BM25); migrace `0006_memory.sql`. Původní epizody
(blok 8, migrace `0008_memory_episodes.sql`): `memory_episodes` (znění rozhovoru po redakci tajemství),
`memory_sources` (ze kterých epizod vzpomínka vychází), `memory_episode_chunks` (úseky do 600 znaků,
nejvýš 10 na epizodu, každý s vektorem) a `memory_episode_fts`. Rozhovor, ze kterého vzpomínka nevznikla,
může zůstat jako **záznam rozhovoru** (blok 9, migrace `0009_memory_records.sql`): řádek v `memory_episodes`
s původem `origin` (`tools` / `claim`), `source`, `scope` a použitím; má vlastní vektorový index. Vektory aktivních
uzlů drží `golem-memory` v RAM a hledá přesně (10K × 1024 ≈ 40 MB, ~5 ms); graf se čte po
skocích z indexovaných hran, bez celé kopie v RAM.

Embedding model: **Qwen3-Embedding-0.6B** (Q8_0, 1024 dimenzí, multilingvní, Apache-2.0),
llama-server `--embedding --pooling last` na portu 7702, spouští a hlídá ho démon před hlavním modelem.
Kde poběží, volí `[llm.embed] device`: `auto` ho na kartě s méně než 11 GB volné paměti dá na procesor a jeho gigabajt
nechá hlavnímu modelu ([F8-nova-llamacpp](../eval/reports/F8-nova-llamacpp.md)). Asymetrický: dotaz nese instrukci (`Instruct: …\nQuery: …`), dokument ne. Kalibrace
podobností: parafráze 0,86–0,96, rozpor ~0,80, jiný fakt téhož tématu 0,52–0,65, dotaz →
relevantní vzpomínka ~0,70, nesouvisející 0,22–0,29.

## 4. Kódování (zápis)

Běží asynchronně po každém tahu, nízká priorita, slot 1, profil `fast`/`precise`:

1. **Filtr salience** (heuristiky, bez LLM): chyba nástroje a její oprava, rozhodnutí,
   explicitní „zapamatuj si“, preference, nový fakt o prostředí, dokončený úkol, zpětná vazba.
2. **Extrakce** (LLM, JSON schéma): kandidáti `{kind, content, entities, importance, valence}`.
3. **Deduplikace**: podobnost obsahu > 0,92 a stejné hodnoty (čísla, cesty, názvy) → posílit
   existující (access + strength), ne duplikovat. Od 0,45 (až 6 nejbližších v jednom volání)
   rozhodne model: parafráze, změna, nebo jiná informace; při změně sloučí platné části. Vektor vzpomínky nese i situaci (začátek zprávy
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

**Náhrady (blok 8).** Porovnání se starými vzpomínkami je jedno volání modelu nad novou vzpomínkou,
její situací a až 6 staršími (podobnost ≥ `RELATION_BAND_LOW` 0,45; „npm“ → „pnpm“ mělo jen 0,48).
Model ke každé napíše nejdřív důvod a pak vztah; projdou se všechny, ne jen první shoda.
- **Sloučení místo ztráty:** když nová informace mění jen část staré („32 GB RAM“ × „16 GB RAM a 8 GB
  VRAM“), model vrátí `merged` – platné znění s nezměněnými částmi. Přijme se, jen když jsou všechny
  jeho hodnoty ve zdrojích a nechybí v něm žádná hodnota, kterou přinesla až nová vzpomínka
  (`grounded`); jinak platí nová vzpomínka tak, jak je.
- **Přes scope:** projektová vzpomínka se porovná i s fakty ve scope `user` (enkodér tam občas uloží
  údaj projektu); preferenci uživatele nahradí jen jiná preference, která nemluví o konkrétním
  projektu (`ScopePolicy::comparable`). Údaj z odvedené práce a fakt o uživateli (nebo pravidlo
  uživatele a údaj projektu) se porovnají jen při podobnosti ≥ 0,6 nebo se společnou hodnotou či
  jménem (`same_subject`): noční záloha databáze projektu jinak zrušila „zálohy projektů na NAS“
  a pravidlo o délce lekcí se slilo s nastavením renderu a skončilo v profilu. Sdělení uživatele
  se to netýká, i když zazní ve složce projektu.
- **Cizí znaky:** čínské a jiné znaky, které v rozhovoru nebyly, se z výstupu modelu vypustí
  (`strip_foreign`).
- **Dohnání:** vzpomínky zapsané bez porovnání (výpadek modelu, `memory remember`, import) mají
  `provenance.compared` ≠ `true` a porovná je spánek (kap. 7), nejvýš 20 za noc.
- **Salience „sdělení“:** oznámení uživatele o aspoň 4 slovech bez otázky a bez práce nástrojů se
  taky posoudí („Zálohuju teď na NAS místo disku E:“ nemá žádné spouštěcí slovo).

**Neautomatizuje se:** relace s nedůvěryhodným obsahem (`tainted` – web, e-mail…; stránka ze souboru v projektu
ji neoznačí, dokud v ní není cizí rám nebo data stažená z webu), veřejné persony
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
4. rerank top-20 cross-encoderem (bge-reranker-v2-m3) – NE v každém tahu: na CPU trvá desítky sekund;
   použije ho knowledge base / nástroj `memory search` (rozhodnutí F3)
5. brána relevance, výběr top-k (0–7) s MMR diverzitou do rozpočtu 1,5K tokenů,
   k nejlepším úsek původní epizody
6. vložit na konec kontextu jako blok „Vzpomínky“ s id: [m:4821] …
```

Stav F3 blok 2: vybavení běží centrálně v `AgentRuntime::run` (TUI, `golem -p`, server, Telegram);
cue = čistý text zprávy uživatele (bez `<prostředí>`, skillů a hooků), blok `<vzpomínky>` se připojí
na konec zprávy (systémový prompt zůstává stabilní kvůli KV cache) a event `memory.retrieved` nese
id, počet a čas. Ladění (`chyb`, `error`, `padá`…) zapne bonus za valenci. Text zprávy v UI se
zobrazuje bez bloku (`user_prompt_text`, desktop `userPromptText`).

Rozpočet a k se řídí typem úlohy (debugging víc epizod, chat víc preferencí). Váhy `w1..w4`
a `d` jsou parametry, které ladí RSI na paměťovém benchmarku.

**Historie nahrazených (blok 7, `[memory] history`).** Nahrazená vzpomínka (`superseded`) se
nevkládá, ale zůstává hledatelná: vlastní vektorový index nahrazených (`candidates_history`
nejbližších s podobností ≥ `history_min_similarity` 0,5) a fulltext nad nimi (stará verze
musí mít podobnost aspoň `min_similarity`; s nižšími prahy přiváděla historie hlavně šum). Shoda se starou verzí – typicky původní text chyby nebo stará
hodnota, na kterou se uživatel ptá – přivede po řetězu `supersedes` k aktuální verzi (cesta
`history`, podobnost = vyšší z obou). Aktuální verze, která něco nahradila, nese v bloku řádek
„(dříve platilo, už neplatí: …)“ s obsahem poslední předchozí verze (nejvýš 180 znaků); od bloku 8
i „ještě dřív: …“ s verzí z celého řetězu, která sedí na dotaz líp („jakou databázi měl sklad na
začátku“). Náhrada
tak neztratí ani chybu, ani její původní řešení. Archivace (forget) platí i pro nahrazenou verzi
a odstraní ji z této historie.

**Původní epizoda (blok 8).** Vzpomínka je výtah a ztrácí detaily (hodnoty, příkazy, verze). Ke každé
se proto ukládá i epizoda, ze které vznikla. Slouží dvakrát: (1) dotaz hledá i v úsecích epizod
(`candidates_episode`, cesta `episode`) a najde vzpomínku přes detail, který ve výtahu není; (2) k nejvýš
`evidence_items` vybraným vzpomínkám se připojí nejpodobnější úsek (`evidence_min_similarity`), když ve
vzpomínce už celý není: `| původní záznam 3. 11. 2026: „…“`. Když na dotaz sedí líp epizoda některé
z nahrazených verzí (hledá se v celém řetězu `supersedes`), přidá se i ta. Hodnota, kterou mezitím něco nahradilo, je
v úseku označená `[dříve]`, a úsek starší verze je uvozený „starší záznam, může být neplatný“.
Rozpočet tokenů bloku platí i pro úseky.

**Brána vložení (blok 8).** Dřív prošla každá fulltextová shoda a nejlepší z nich měla vždy skóre 1,0, i když
s dotazem nesouvisela. Teď má každá vzpomínka **relevanci** = podobnost vektorů +
`lexical_weight` × podíl slov dotazu, která obsahuje (vzácná slova váží víc). Oprava spojená
s chybou příčinnou hranou dědí relevanci chyby × váhu hrany. Vloží se jen to, co
(1) má relevanci aspoň `inject_min_relevance`, (2) není o víc než `inject_max_drop` horší než
nejlepší (ta se počítá nejvýš jako 0,95, aby dotaz na dvě věci dostal obě) a (3) má aspoň `inject_strong_relevance`, nebo patří k `inject_k_min` nejlepším. Důležitost
ani stáří rozhodují jen o pořadí, ne o vložení. Když neprojde nic, blok se nevloží.
Bez embedding serveru rozhodují jen slova a platí samostatný nízký práh.

**Záznamy rozhovorů (blok 9, `golem-memory/src/records.rs`).** Enkodér zapisuje jen to, co má signál
salience. Otázka „kterou verzi Flasku máme?“ žádný nemá, takže se dřív ztratila i odpověď, kterou agent
vyčetl ze souboru. Teď zůstane v původním znění, bez volání modelu (jen vektor), a rozlišuje se původ:

| Původ | Kdy | V bloku | Práh | Životnost |
|---|---|---|---|---|
| `tools` (zjištěno) | hodnota z odpovědi je ve výstupu zjišťovacího nástroje (read, grep, shell, lsp…) | „agent to tehdy zjistil přes read requirements.txt“ | `record_min_relevance` | `record_days` |
| `claim` (neověřeno) | odpověď na otázku bez práce nástrojů | „tohle jsi tehdy odpověděl; NEOVĚŘENO, bez podkladu“; nejvýš jeden a sám | `record_claim_min_relevance` | `record_claim_days` |

- **Přednost mají vzpomínky:** záznam se vloží, jen když na dotaz sedí líp než nejlepší vzpomínka v bloku,
  tvrzení o 0,15 líp. Když je nejlepší vzpomínka v bloku novější, záznam nese „při rozporu platí ony“. Hodnota,
  kterou mezitím něco nahradilo, je označená `[dříve]`; tvrzení s takovou hodnotou se nevloží vůbec.
- **Agent si vlastní dohad nepotvrdí:** neukládá se odpověď, která jen opakuje vybavenou paměť, ani běh
  s nedůvěryhodným obsahem (web, MCP). Opakovaná otázka záznam přepíše novějším, ale tvrzení nikdy
  nepřepíše údaj zjištěný nástrojem.
- Záznam není vzpomínka: nejde do profilu ani do reflexí a nic nenahrazuje. Životnost běží od vzniku nebo
  poslední citace, prošlé (a nad `record_max`) maže konsolidace. Agentovo `memory forget` ho jen
  skryje, smazat ho může uživatel (UI, `golem memory forget`).

## 6. Zpětná vazba (učení paměti)

- **Použití**: model cituje `[m:id]` (instrukce v systémovém promptu) nebo judge/heuristika
  pozná použití → `access` + posílení `strength`.
- **Hebbovské učení**: vzpomínky použité společně → hrana `coactivation` (+Δ váha).
- **Nepoužité, ale vložené** → mírné snížení „retrieval prioru“ (ne mazání).
- **Uživatelská korekce** („to není pravda“) → `confidence` dolů, kandidát na `superseded`.

Okno aplikace každou citaci ověří proti paměti; smyšlenou nebo smazanou ukáže jako „neověřená vzpomínka“.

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
jednou; (4) rozpory → hrany `contradicts` a seznam v reportu (rozhodne uživatel); od bloku 8 navíc doplnění
vektorů epizod a porovnání dosud neporovnaných vzpomínek se staršími (rozpor → náhrada); (5) rozklad:
starší než `decay_min_age_days` 30, důležitost < 0,35, ACT-R aktivace (bez `retrieved`) < −7 →
`archived`; nikdy připnuté, preference ani reflexe; od bloku 9 i smazání prošlých záznamů rozhovorů. Replay pro Trace2Skill zatím ne (F4/F5).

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
| Import | ✅ `golem kb add` – soubory, složky (respektuje `.gitignore`, bez skrytých souborů a citlivých jmen jako `.env`, `auth.json`, `*.pem`), URL přes pojistky nástroje `web` (blokace soukromých adres, limit velikosti); Markdown, text, HTML (→ Markdown), kód (~30 přípon); redakce tajemství před uložením. PDF a dokumenty Office přes čtečku z F4, naskenované strany přečte hlavní model |
| Chunking | ✅ Markdown podle nadpisů (cesta nadpisů = kontext, bloky kódu se netrhají, samotný nadpis zůstane u obsahu), kód podle bloků na nejvyšší úrovni (symbol = kontext), text podle odstavců; limit `chunk_tokens`, malé sousední úseky se slučují. **Odchylka:** kód heuristikou (prázdný řádek + řádek v 1. sloupci), ne podle AST – tree-sitter by byla nová závislost |
| Contextual retrieval | ✅ levná varianta: „Název › Nadpis“ se přidá k textu pro embedding a je ve fulltextu (bez volání modelu) |
| Verze | ✅ stejný zdroj + scope s jiným obsahem (nebo jiným dělením – `CHUNKER_VERSION`, `chunk_tokens`) → nové úseky, `version + 1`; stejný obsah = beze změny |
| Vyhledávání | ✅ vektory (Qwen3-Embedding, vlastní instrukce dotazu `[kb] query_instruction`) ∪ BM25 ∪ přesné názvy a čísla jako fráze → RRF (k = 60) → reranker → nejvýš `per_doc` úseků z dokumentu → `k` do `token_budget` |
| Citace | ✅ `[kb:<posledních 6 znaků id>]` + „Název › Nadpis (zdroj:řádky)“; v nástroji cesta relativně k projektu |
| Důvěryhodnost | ✅ základ: `trust` = `local` / `web`; výsledek s obsahem z webu označí výstup nástroje jako nedůvěryhodný (taint → zpřísněná policy). Hodnocení spolehlivosti zdrojů zatím ne |
| Scope | ✅ `global` (výchozí) nebo `project:<cesta>`; agent vidí globální + svého projektu |
| Nástroj `kb` | ✅ `op`: search, read (úsek se sousedy), list; jen čtení. Agent ho dostane, když policy povolí `kb search` bez ptaní – pravidlo `kb-read` (schváleno uživatelem 17. 12. 2026) |
| Vektory importu | ✅ text se uloží hned a jde najít podle slov, vektory se dopočítají najednou (`fill_vectors`). Když embedding běží na procesoru a zbytek by trval přes 90 s, půjčí si na to grafickou kartu a hlavní model se na chvíli odloží |
| Spánek | ✅ konsolidace doplní chybějící vektory KB (výpadek embeddingu) |
| Reranker | ✅ bge-reranker-v2-m3 na GPU (`[llm.rerank]`, 7703): přeřadí 20 nejlepších kandidátů; 1. místo 30 → 49 %, MRR 0,46 → 0,62, hledání ~0,4 s; při výpadku nebo bez modelu platí RRF ([F3-blok10](../eval/reports/F3-blok10.md)) |
| Měření | ✅ `golem kb bench [--model]` (`eval/kb/questions.toml`, neviděná sada `questions-test.toml`) |
| Dotazy | ✅ `kb search`: `query` = celá otázka, `also` = další části (nejvýš 3), výsledky se střídají; jiná znění dotazu v měření nepomohla ([F3-blok11](../eval/reports/F3-blok11.md)) |
| UI, mezery ve znalostech | ✅ obrazovka Dokumenty, `golem skill gaps` |
| Později | otázky na víc míst, `about` hrany NCM → KB, crawl; GraphRAG se podle měření nevyplatí |

## 9. Rozhraní

| Kanál | Operace |
|---|---|
| Nástroj `memory` | `search(query, scope, k)`, `remember(content, kind)`, `forget(id)` (potvrzení), `pin(id)` |
| UI „Paměť“ | ✅ blok 4 (`apps/desktop/src/components/MemoryPanel.tsx`): metriky (aktivní podle druhu, podíl citovaných z vybavených za 7 dní, vazby, poslední konsolidace), časová osa nových vzpomínek po dnech, výpis s filtry (fulltext bez diakritiky, scope, druh, stav, připnuté) a stránkováním, detail (původ, důležitost/jistota/síla, entity, přístupy) s grafem sousedů (1 krok, vlastní SVG místo Sigma.js – bez nové závislosti; celý graf později), oprava (nová verze nahradí starou a převezme hrany), připnutí, archivace/obnovení, konsolidace teď i náhled; citace `[m:id]` v chatu otevřou detail; filtr Stav „rozhovory bez vzpomínky“ (blok 9) vypíše záznamy rozhovorů s původem a umí je smazat. Trvalé mazání a export z UI zatím ne (export: `golem memory export`) |
| API | ✅ WebSocket `memory` (`op`: overview, browse, show, pin, forget, restore, revise, records, forget_record) a `memory_consolidate` (docs/13); ruční úpravy → event `memory.edited` |
| Export/import | JSONL (uzly + hrany + původní epizody a záznamy rozhovorů), kompatibilní mezi verzemi – ✅ `golem memory export [--all] [--scope] [-o]` / `import` (id se zachová, opakovaný import nic nezdvojí, vektory se neexportují a po importu se doplní) |
| CLI | ✅ `golem memory [stats\|list\|search\|show\|forget\|pin [--off]\|profile\|records\|consolidate [--dry-run]\|export\|import\|bench]` |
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
Od verze 1.3 je na 8GB kartě znovu na procesoru, tentokrát opravdu (`--device none`), s 8 vlákny na výkonných
jádrech: dotaz 168–204 ms, tedy v limitu. Uvolněný gigabajt dá hlavnímu modelu cache expertů a předvídání
([F8-nova-llamacpp](../eval/reports/F8-nova-llamacpp.md)).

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
7. ✅ Blok 7 ([F3-blok7](../eval/reports/F3-blok7.md)): rozšířená časová osa (143 epizod, 139 otázek),
   historie nahrazených (kap. 5), profil uživatele (kap. 12), vícerelační úloha `memory/repeated-error`.
8. ✅ Blok 8 ([F3-blok8](../eval/reports/F3-blok8.md)): původní epizody u vzpomínek (kap. 3 a 5), náhrady se
   sloučením (kap. 4), brána relevance (kap. 5), nová neviděná osa `timeline-test`. Neviděný test:
   NCM správně 88 %, vektorový RAG 95 % (rozdíl neprůkazný) – RAG neporáží.
9. ✅ Blok 9 ([F3-blok9](../eval/reports/F3-blok9.md)): záznamy rozhovorů bez vzpomínky (kap. 5). Neviděný test
   otázek tohoto typu: správně 81 % (bez záznamů 38 %, vektorový RAG 100 %).

## 12. Profil uživatele („uživatelský model“, blok 7)

Co GOLEM ví o uživateli napříč projekty (docs/05: Theory of mind, uživatelské profily). Není to
nový zdroj pravdy, ale **pohled na paměť**: aktivní vzpomínky ve scope `user` (bez `working`
a `episodic`), seřazené podle připnutí, důležitosti, preference a síly, nejvýš `profile_items`
(15) do `profile_tokens` (600). Sestavuje se bez modelu (nic se nepřibásní) do oddílů „Jak chce
pracovat a komunikovat“ (preference), „Fakta (počítač, prostředí, lidé)“ a „Postupy a ponaučení“,
každá řádka s `[m:id]` – jde ověřit, opravit v UI i zapomenout.

- **Kde:** `data/user-profile.md` (vedle databáze). Systémový prompt hlavního agenta ho přidá
  jako oddíl `# Uživatel` (subagent, veřejná persona a persona s vlastní pamětí ne; eval ne).
  Mění se jen po zápisu do paměti, takže stabilní prefix kvůli KV cache zůstává.
- **Kdy se přepočítá:** po zápisu enkodéru, který vytvořil nebo nahradil vzpomínku; po
  `remember`/`forget`/`pin` nástroje `memory`; po úpravě v UI; po konsolidaci; `golem memory
  profile`; chybí-li soubor, při prvním vybavení v procesu.
- **Výběr:** preference nejvýš 2/3 míst, zbytek fakta a postupy (bez kvóty zabraly preference vše).
- **Měření:** varianta `ncm-p` paměťového benchmarku (NCM + profil v systémovém promptu): test
  bloku 7 správně 90 % proti 86 % bez profilu, test bloku 8 naopak 86 % proti 88 % (obojí neprůkazné;
  [F3-blok7](../eval/reports/F3-blok7.md), [F3-blok8](../eval/reports/F3-blok8.md)). Přínos profilu na
  odpovědi tedy prokázaný není.
