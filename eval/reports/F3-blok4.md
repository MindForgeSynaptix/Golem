# F3 blok 4 – UI paměti (17. 12. 2026)

Navazuje na [F3-blok3](F3-blok3.md). Cíl podle docs/12 (panel Paměť: graf asociací, časová osa,
filtry, editace, metriky) a docs/06 kap. 9 a 11 (krok 5): uživatel v desktopu vidí, co si agent
pamatuje a proč, a umí to opravit.

## Co přibylo

| Část | Kde | Poznámka |
|---|---|---|
| Dotazy pro UI | `golem-memory/src/browse.rs` | `browse` (filtry scope/druh/stav/připnuté, fulltext FTS5 se všemi slovy jako prefixem, stránkování podle `rid`), `detail` (pole, entity, hrany se shrnutím souseda, přístupy), `timeline` (nové vzpomínky po dnech v místním čase), `usage` (přístupy podle druhu za N dní, podíl citovaných z vybavených), `restore` (z archivu, vrátí i vektor do indexu), `revise` (nová verze bez deduplikace, převezme vlastnosti i hrany, starou nahradí `supersedes`) |
| Úložiště | `store.rs` | zápis uzlu oddělený od deduplikace (`insert_node`) – oprava se jinak „posílila“ do původní vzpomínky |
| Aplikace | `golem-app/src/memory.rs` | `MemoryRequest` + `ui_request`: přehled (statistiky, časová osa, metriky, plán a poslední report konsolidace), výpis, detail, úpravy; každá ruční úprava → event `memory.edited`; konsolidace nikdy dvakrát souběžně (démon × UI) |
| Démon | `golem-server/src/hub.rs` | WebSocket `memory` (párování přes `req`) a `memory_consolidate` (výsledek všem jako `memory_consolidated`) |
| Desktop | `apps/desktop/src/memory.ts`, `components/MemoryPanel.tsx` | panel Paměť (vstup v levém panelu, vylučuje se s Monitoringem): čtyři čísla, časová osa (jedna řada, popisek při najetí, tabulka pro čtečky), filtry, výpis se stránkováním, detail s grafem sousedů (barva + popisek druhu vazby, síla = tloušťka, klik = přechod), oprava / připnutí / archivace / obnovení, náhled a spuštění konsolidace s výsledkem (reflexe a rozpory jako odkazy) |
| Chat | `components/Markdown.tsx` | citace `[m:ABC123]` (mimo kód) → tlačítko, které otevře detail vzpomínky |
| Vývoj | `apps/desktop/vite.config.ts` | port démona se čte z `[server] port` v `GOLEM_HOME` (dřív napevno 7700) |

Odchylka od docs/06: graf je vlastní SVG se sousedy jedné vzpomínky, ne Sigma.js nad celou pamětí
(žádná nová závislost; celý graf až bude potřeba). Trvalé mazání z UI není – archiv jde obnovit.

## Testy

- `browse_detail_revise_restore` (golem-memory): řazení a stránkování, fulltext bez diakritiky
  a s prefixem, všechna slova musí sedět, filtry scope/druh/připnuté; detail (entity, směr hrany,
  přístupy, vektor); oprava → stará `superseded`, nová od uživatele s jistotou ≥ 0,9, převzatá
  hrana + `supersedes`, vybaví se opravená; nahrazenou opravit ani obnovit nejde; archiv →
  obnovení → zase se vybaví; časová osa (7 dní, 4 vzpomínky), metriky a podíl citovaných.
- `ui_requests_edit_and_audit` (golem-app): přehled, výpis, pin přes krátké id, oprava přenese
  připnutí, druhá archivace = česká chyba, obnovení, neexistující id = chyba; eventy
  `memory.edited` v pořadí pin → revise → forget → restore.
- hub: parsování `memory` (`req`, `request.op`), neznámé `op` odmítnuto, `memory_consolidate`.
- unit: dotaz filtru FTS (bez operátorů FTS z textu).

## Živé ověření

Dočasný `GOLEM_HOME` s pamětí z bloku 3, démon na portu 7710 bez hlavního modelu, embedding
server na :7702, Vite na :1421, prohlížeč v aplikaci.

| Krok | Výsledek |
|---|---|
| otevření panelu | 16 aktivních, druhy, 19 vazeb, poslední konsolidace s reportem, časová osa 30 dní |
| hledání „vlakny embedding“ (bez diakritiky) | 2 vzpomínky o vláknech |
| detail reflexe | zdroj konsolidace, graf: 3× zobecňuje (LNK…), seznam vazeb |
| oprava faktu o `just` | nová verze `W6Y872` (uživatel, oprava `MISC01`), převzatá vazba na reflexi + nahrazení; vektor doplněn |
| připnout → archivovat → obnovit | detail, výpis i čísla se pokaždé obnoví |
| náhled konsolidace | „0 shluků k zobecnění, 0 do archivu“ |
| konsolidace bez modelu | proběhne (vektory, rozklad), poznámka „model nedostupný… reflexe vynechány“ |
| úzké okno 375 px | výpis na celou šířku, detail místo výpisu s „Zpět na seznam“ |

Nalezeno a opraveno při ověření: detail se odroloval se seznamem (teď lepí), popisky grafu byly
nečitelné, české tvary čísel („6 epizody“ → „6 epizod“, „1 rozporů“ → „1 rozpor“), legenda grafu
zaváděla směrem („zobecňuje“ i u opačné hrany → neutrální „zobecnění“), obnovení z archivu
neobnovilo výpis, v úzkém okně výpis přetékal.

Neověřeno živě: klik na citaci `[m:id]` ve skutečné odpovědi agenta (převod textu na odkaz
ověřen v prohlížeči, otevření detailu používá stejnou cestu jako odkazy v panelu); spuštění
v Tauri (jen prohlížeč s Vite).

## Co zbývá v F3

Knowledge base (dokumenty, RAG), paměťový benchmark + baseline „jen vektorový RAG“, předehřátí
embeddingu pro první tah po pauze.
