# F4 – GPU arbiter (22. 12. 2026)

Na 8GB grafiku se nevejde hlavní model a k tomu generování obrázků, hudby nebo trénink. Arbiter v démonu
grafiku půjčuje: modely na tu dobu odloží a potom vrátí.

## Co umí

- Jedna velká úloha najednou, fronta s prioritami (interaktivní před pozadím). Mezi dvěma úlohami ve
  frontě se model zbytečně nenačítá.
- Odkládá jen to, co je potřeba. Když stačí embedding a reranker, hlavní model běží dál.
- Rozepsanou odpověď nechá doběhnout, uloží KV sloty, proces zastaví a po návratu sloty obnoví.
- Požadavky na model během půjčky čekají (agent, CLI i průchod `/v1`).
- Cizí procesy a servery spuštěné mimo démona nikdy nezastaví. Když se úloha nevejde, odmítne ji a modely nechá běžet.
- Půjčka bez obnovy propadne (výchozí 60 s).
- `golem gpu`, `golem gpu run --kind … -- program`, `/api/gpu`, události `gpu.lease.*`, řádek v `golem monitor`
  a v monitoringu desktopu.

## Měření

RTX 4060 Laptop 8 GB, Qwen4-35B-A3B UD-Q2_K_XL, llama.cpp b13141, embedding a reranker na GPU. Po jednom běhu.

Samotný model bez démona, 8 850 tokenů v KV:

| Krok | Čas |
|---|---|
| uložení KV (367 MB) | 0,4 s |
| zastavení a uvolnění VRAM | 0,3 s |
| nový start | 9,3 s |
| obnova KV | 0,3 s |
| další dotaz | 4,7 s (bez KV první dotaz 21,1 s) |

Celá cesta přes démona v dočasném `GOLEM_HOME`:

| Situace | Výsledek |
|---|---|
| žádost uprostřed streamu | stream doběhl celý (limit 300 tokenů), program se spustil 2,8 s po něm s 6 654 MiB volné VRAM |
| požadavek přes `/v1` během půjčky | počkal, 4 727 tokenů z obnovené cache, 1 030 dopočítaných |
| `golem -p` během půjčky | počkal na model a odpověděl |
| hlavní model uspaný (`keep_warm_idle_s`) | odložen za 0,2 s, během půjčky se neprobudil |
| žádost o 9 000 MiB | odmítnuta s výpisem procesů na GPU, model běžel dál |
| žadatel přestal obnovovat (`ttl_s` 5) | propadlo po 5 s, model se vrátil |
| konec démona | všechny servery zavřené, žádné zbylé soubory KV |

Živý test odhalil tři chyby, všechny jsou opravené: uspaný model se počítal jako volné místo, odmítnutá žádost
měla v auditu i `released` a arbiter čekal až 10 s na paměť, která už nepřibyla.

## Omezení

- Program v testu grafiku sám nezatížil, jen změřil volnou VRAM. Skutečnou zátěž ověřily až obrázky
  ([F4-obrazky](F4-obrazky.md)) a trénink ([F7-trenazer](F7-trenazer.md)).
- Mezi poslední kontrolou slotů a zastavením procesu je krátké okno, ve kterém může požadavek začít a přerušit se.
  Agent ho zopakuje, cizí klient přes `/v1` dostane chybu spojení.
- ~~Půjčka je jen v paměti démona.~~ Od 23. 12. 2026 je na disku a restart démona přežije.
- Elastická VRAM (Strata) a čtečka obrázků na CPU za běhu hotové nejsou.
- `golem gpu run` potřebuje běžícího démona.
