# F3 blok 11 – dotazy do dokumentů, větve v okně a drobné resty (23. 12. 2026)

## Dotazy do dokumentů

Otázka zněla, jestli hledání pomůže rozšíření dotazu o jiná znění a rozdělení otázky na víc částí. Hledá se vždy
přes reranker, dotazy psal hlavní model stejným voláním nástroje `kb`, jaké používá agent
(`golem kb bench --model`).

### Vývojová sada (45 otázek, `eval/kb/questions.toml`)

| Pokyn pro model | Skládání výsledků | 1. místo | do 3 | do 5 | MRR |
|---|---|---|---|---|---|
| doslovná otázka uživatele (srovnání) | – | 42 % | 67 % | 76 % | 0,55 |
| hesla + jiná znění | jen první dotaz | 42 % | 60 % | 69 % | 0,51 |
| hesla + jiná znění | střídavě | 42 % | 67 % | 69 % | 0,54 |
| hesla + jiná znění | nejvyšší skóre rerankeru | 38 % | 58 % | 67 % | 0,48 |
| hesla + jiná znění | součet pořadí | 44 % | 67 % | 73 % | 0,54 |
| **celá otázka, další dotaz jen pro další část** | **střídavě** | 42 % | **73 %** | **78 %** | **0,57** |
| celá otázka, další dotaz jen pro další část | součet pořadí | 42 % | 69 % | 76 % | 0,55 |

Jiná znění nepomáhají. Model otázku krátil na hesla a tím ji pro hledání zhoršil. Vybraný je proto pokyn hledat celou
větou a přidat další dotaz jen tam, kde se uživatel ptá na víc věcí.

### Neviděná sada (28 otázek, `eval/kb/questions-test.toml`), jediné spuštění po výběru

| | 1. místo | do 3 | do 5 | MRR |
|---|---|---|---|---|
| dřívější pokyn („otázka nebo klíčová slova“) | 32 % | 39 % | 54 % | 0,39 |
| **nový pokyn** | **36 %** | **54 %** | **57 %** | **0,46** |
| z toho otázky na jedno místo, do 5 (20 otázek) | | | 60 → 75 % | |
| z toho otázky na víc míst, do 5 (8 otázek) | | | 38 → 12 % | |

- Celkový přínos je malý a na takhle malé sadě neprůkazný.
- **Otázky na víc míst se nezlepšily**, na neviděné sadě vyšly dokonce hůř (1 z 8 proti 3 z 8). Počítá se jen případ,
  kdy jsou v pěti úsecích odpovědi na všechny části. Agent může hledat opakovaně, to měření nezachycuje.
- Neviděná sada je těžší: ani mezi 20 kandidáty není správný úsek u 7 z 28 otázek. Strop je v prvním výběru, ne v rerankeru.
- Doba hledání se nezměnila (medián 0,37 s), dotaz na dvě a víc věcí trvá kolem 0,7–1,1 s.

**GraphRAG se nestaví.** Největší ztráta je v prvním výběru kandidátů u obyčejných otázek a tu graf vztahů neřeší.
Další na řadě by byl lepší embedding nebo delší kontext úseků.

## Okno

Zkoušeno naživo s hlavním modelem v dočasné složce:

| Co | Výsledek |
|---|---|
| Upravit starší zprávu | vznikne větev, původní chat zůstane; se zaškrtnutou volbou se vrátily i soubory |
| Pokračovat odsud | větev s historií po vybranou odpověď |
| Panel Změny | seznam souborů a rozdíl proti stavu před chatem; změny provedené příkazy nevidí |
| Detail subagenta | zadání, kroky a výsledek, otevře se z odpovědi i z panelu Procesy |

Zkouška odhalila, že větev od první zprávy nesla název původního chatu. Opraveno.

## Půjčka grafiky a restart démona

Démon násilně ukončený uprostřed půjčené grafiky: nový démon půjčku převzal, spustil jen embedding a reranker
a hlavní model začal načítat 2 s po konci úlohy (běžel za 9 s). Dřív by ho spustil hned vedle ní.

Při tom se našla chyba: **druhý démon na obsazeném portu neskončil a spustil druhý hlavní model.** Port se teď
zabírá před spuštěním modelů a druhý démon skončí s hláškou.

## Třídič požadavků do agenta nejde

Dávalo by smysl nechat ho vypínat přemýšlení u běžného povídání. Měřeno na 4 otázkách:

| | s přemýšlením | bez něj |
|---|---|---|
| první slovo | 1,5 / 1,7 / 2,9 / 9,0 s | 0,3–0,8 s |

Hlavní model si přemýšlení u lehkých otázek zkracuje sám, úspora je většinou 1–2 s. Třídič stojí 0,2–0,5 s, drží
~640 MB paměti a 4 z 96 pracovních úkolů označil za povídání, takže by u nich přemýšlení vypnul neprávem.

## Místní nastavení

`config/local.toml` přepíše jen uvedené hodnoty z `config/golem.toml` a `config/mcp.local.json` přidá vlastní MCP
servery. Oba soubory git nesleduje, takže se do repozitáře nedostanou cesty konkrétního počítače.
