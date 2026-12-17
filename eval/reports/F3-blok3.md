# F3 blok 3 – spánek (konsolidace) a správa paměti (17. 12. 2026)

Navazuje na [F3-blok2](F3-blok2.md). Cíl podle docs/06 kap. 7 a 11 (krok 4–5): paměť se v noci
při nečinnosti sama uklidí a zobecní, uživatel ji umí prohlížet, opravovat, exportovat a importovat.

## Co přibylo

| Část | Kde | Poznámka |
|---|---|---|
| Konsolidace | `golem-memory/src/consolidate.rs` | re-embedding → shluky (hladově k centroidu, v rámci scope) → reflexe 2. řádu (`prompts/memory/consolidate.md`, JSON schéma) s `derived_from` → rozpory `contradicts` → rozklad do archivu (ACT-R) |
| Export/import | `golem-memory/src/transfer.rs` | JSONL podle `schemas/memory.schema.json`, bez vektorů; import validuje kind/scope/status/valenci/čas, prožene obsah redakcí, zachová id (opakovaný import nic nezdvojí), hrany jen mezi existujícími uzly |
| Úložiště | `store.rs` | `find_short`/`resolve` (krátké id `m:xxxxxx` přes SQL místo procházení), `edges_of`, `missing_vectors`, `reembed_missing`, `stats` |
| Plán a spuštění | `golem-app/src/memory.rs` | `ConsolidationSchedule` (`consolidation_cron`, `consolidation_idle_min`), `consolidation_due` (termín cronu po poslední konsolidaci + žádná práce agenta N minut), `run_consolidation` (model v pomocném slotu; bez něj aspoň re-embedding a rozklad), event `memory.consolidated` |
| Démon | `golem-daemon/src/main.rs` | úloha „spánek“: kontrola každých 10 min |
| CLI | `golem-cli/src/memory.rs` | `golem memory stats / list / search / show / forget / pin [--off] / consolidate [--dry-run] / export / import` |
| Config | `[memory]` | `consolidation_idle_min`, `consolidation_lookback_days`, `consolidation_cluster_threshold` 0,6, `consolidation_min_cluster` 3, `consolidation_max_cluster` 12, `consolidation_max_clusters` 10, `decay_min_age_days` 30, `decay_max_importance` 0,35, `decay_activation` −7 |

Bezpečnost rozkladu: archivuje se jen to, co je starší než 30 dní, má důležitost pod 0,35 a ACT-R
aktivaci pod −7 (≈ jediný přístup před 14 dny; přístupy `retrieved` se nepočítají). Nikdy
připnuté, preference a reflexe. Archiv není mazání – `golem memory list` ho nezobrazí, `show` ano.

## Testy

- `consolidation_reflects_decays_and_reembeds`: dry-run nic nezmění a model nevolá; ostrý běh
  doplní chybějící vektor (vzpomínka se pak vybaví přes vektory), ze shluku 4 epizod vznikne 1
  reflexe (`kind = reflection`, scope shluku, jistota oříznutá na 0,8, 2 hrany `derived_from`),
  reflexe na sporných zdrojích a třetí reflexe (nad limit) se zahodí, rozpor → 1 hrana
  `contradicts` (neznámé id z odpovědi modelu se ignoruje), archivuje se jen stará nepřipnutá
  ne-preference; reflexe se vybaví na dotaz k tématu; druhá konsolidace model nevolá.
- `export_import_roundtrip`: aktivní/všechny, entity, hrany, neplatné řádky (č. 4, 5), opakovaný
  import = 3× „už existuje“, archiv zůstane archivem, re-embedding, `stats`.
- unit: shlukování podle centroidu, mapování krátkých id z odpovědi modelu, parsování voleb
  z `[memory]`, validace scope; `consolidation_schedule` (termín za posledních 24 h, práce agenta
  odkládá, po konsolidaci až další termín).

## Živé ověření

Qwen4-35B-A3B Q2 (:7701), Qwen3-Embedding-0.6B (:7702, CPU 4 vlákna), dočasný `GOLEM_HOME`
s pamětí z bloku 2 + import 10 syntetických vzpomínek (3 o LNK1104, 4 o vláknech embedding
serveru včetně podstrčeného rozporu 4 × 6 vláken, 2 různé, 1 stará drobnost před 60 dny).

| Krok | Výsledek |
|---|---|
| `memory import` ×2 | 10 vzpomínek + 10 vektorů; podruhé 10× „už existovalo“ |
| `memory consolidate --dry-run` | 3 shluky: LNK1104 (3), vlákna (3), příkazy `just` v projektu (3 – včetně vzpomínek z bloku 2); 1 k archivaci |
| 1. ostrý běh (bez pojistek) | 86 s, 3 volání modelu → 7 reflexí; rozpor 4 × 6 vláken nalezen; ale: 2–3 téměř stejné reflexe na shluk, vymyšlená „obecná zásada“, reflexe postavená na sporné vzpomínce, jistota 0,9 všude |
| úpravy | prompt („většinou jedna“, „nic, co ze vzpomínek neplyne“, sporné tvrzení do reflexe nepiš), nejvýš 2 reflexe, strop jistoty 0,8, zahodit reflexi na sporném zdroji, zahodit skoro stejnou (≥ 0,75; změřeno: překrývající se dvojice 0,79, různé poznatky 0,58) |
| ostrý běh po úpravách | 3 reflexe (LNK1104: diagnóza + prevence; `just`: 1), 3 zahozené, rozpor nalezen, 1 archivováno; druhý běh: 0 shluků, 0 k archivaci |
| `memory search "linker LNK1104 při buildu"` | na prvních dvou místech reflexe, pak epizoda; 124 ms (teplý embedding) |

Neověřeno živě: spuštění z démona (interval 10 min + termín cronu) – logika termínu a nečinnosti
je pokrytá testem `consolidation_schedule`, napojení v démonu jen překladem.

## Zjištění

- Práh shlukování: původně navržených 0,72 by podle kalibrace Qwen3 z bloku 1 (jiný fakt k témuž
  tématu 0,52–0,65) shlukovalo jen skoro-parafráze → 0,6; živě dal tři smysluplné shluky.
- Rozpor mezi vzpomínkami THRC03 × THRD04 měl podobnost 0,90 – nad pásmem enkodéru (0,80–0,92) by
  se při zápisu posílil jako „duplikát“; ve skutečnosti vznikly importem, takže enkodér je neviděl.
  Konsolidace je druhá pojistka.
- `golem memory … | head` skončí chybou zápisu do zavřené roury (obecné chování CLI, data v pořádku).

## Co zbývá v F3

UI paměti (graf, časová osa, editace), knowledge base (dokumenty, RAG), paměťový benchmark +
baseline „jen vektorový RAG“, předehřátí embeddingu pro první tah po pauze, replay do Trace2Skill
(F4/F5).
