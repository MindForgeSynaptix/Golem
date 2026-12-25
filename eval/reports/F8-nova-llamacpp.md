# F8 – Etapa E1: nová llama.cpp b13710 s předvídáním (25. 12. 2026)

Brána z [návrhu vlastního enginu](../../docs/18_ENGINE_GOLEM.md): než se začne stavět engine, změřit, kam se posunula llama.cpp.
Notebook s RTX 4060 (8 GB), i5-12450H, 32 GB RAM, Windows 11. Golem 1.2.0 měl b13141, nová je b13710 (vydaná 25. 12. 2026).
**Golem 1.3.0 na ni přešel**, nastavení je v kapitole „Co z toho má Golem 1.3.0“.
Surová data: [E1-llamacpp-b13710.json](ab/E1-llamacpp-b13710.json).

## Výsledek

1. **Nová llama.cpp s MTP píše rychleji než všechno, co jsme dosud měřili.** Česky 61 tok/s, v kódu 63–68, s DFlash2 v kódu 89.
2. **V ostrém nastavení Golema je zrychlení dvojnásobné až 2,7násobné:** z 28 / 22 na **55 / 60 tok/s** (čeština / kód, model ISTA).
3. **Asi třetina zisku závisí na jedné volbě.** Golem spouští model s `--load-mode mmap` a s tím zůstane hlavní novinka vypnutá, bez varování.
   Zapne ji až `--load-mode none`.
4. **Výstup se nezhoršil** a všechny funkce, které Golem potřebuje, prošly.
5. **40 skutečných úloh Golema proběhlo o 30 % rychleji** a bez ztráty úspěšnosti (26/31 proti 25/31, bezpečnost 9/9).
6. **Vlastní engine teď stavět nedoporučujeme**, viz konec.

## Laboratoř: ISTA, kontext 8K, 1 slot, pevná zadání, 400 tokenů (tok/s)

| Engine a nastavení | čeština | kód |
|---|---|---|
| llama.cpp b13141 | 50,3 | 45,7 |
| llama.cpp b13141 + MTP 1 | 58,4 · 58,5 | 54,8 · 55,7 |
| llama.cpp b13710 | 51,4 · 51,6 | 49,1 · 49,5 |
| **llama.cpp b13710 + MTP 1** | **62,2 · 60,9 · 59,8** | 62,7 · 62,7 · 60,9 |
| **llama.cpp b13710 + MTP 2** | 60,0 · 59,0 | **68,3 · 66,4** |
| llama.cpp b13710 + MTP 3 | 55,8 | 70,5 |
| **llama.cpp b13710 + DFlash2, 4 návrhy** | 46,4 · 42,8 | **89,5 · 88,6** |
| llama.cpp b13710 + DFlash2, 7 návrhů | 37,6 · 36,0 | 81,3 · 80,7 |
| qwen4_fast upravený (jiná délka zadání) | 51,4 | 49,2 |
| qwen4_fast upravený + DFlash2 | 46,1 | 75,7 |

- MTP 2 je nejlepší jediné nastavení: v češtině téměř nic neztratí a v kódu přidá.
- Práh jistoty návrhu (`--spec-draft-p-min` 0,4–0,7) nepomohl v žádné kombinaci.
- **DFlash2 už v llama.cpp funguje**, ale jen když má soubor s návrhovým modelem v hlavičce údaj `dflash.target_feature_tap = attn_input`.
  Našemu chyběl, doplnili jsme ho do kopie. Bez něj dával v dřívějším měření 24–37 tok/s.
- Server neumí volit způsob předvídání podle dotazu (ve zdroji je to vypnuté). MTP pro češtinu a DFlash2 pro kód tedy zatím nejde
  mít najednou.
- Počítač byl dnes celkově rychlejší než včera (stará verze s MTP 58 / 55 proti 50 / 49), proto se porovnává jen v rámci dneška.

## Čtení dlouhého promptu (ISTA, dávka 4 096, tok/s)

| | 7,7K | 25K |
|---|---|---|
| llama.cpp b13141 | 1 499 | 1 398 |
| llama.cpp b13710 | 1 533 | 1 567 |
| llama.cpp b13710 + MTP 2 | 1 313 | 1 351 |
| qwen4_fast | 1 053 | **1 775** |

Jediné, v čem qwen4_fast zůstává napřed. Čtení je ale v úlohách Golema asi 9 % času.

## Ostré nastavení Golema (131K, 4 sloty)

„Uvolněná karta“ = embedding na procesoru a bez obrazového modelu. „První token“ je u promptu s 7,7 tisíci tokeny.

| Sestava | čeština | kód | první token |
|---|---|---|---|
| **dnešní: b13141, Q2** | 27,1 | 22,2 | 10,2 s |
| b13141, ISTA | 28,2 | 21,9 | 17,3 s |
| b13141, ISTA, uvolněná karta, MTP 2 | 38,9–42,4 | 37,8–41,5 | 19–30 s, karta přetekla |
| b13710, Q2, jinak vše jako dnes | 32,4 | 26,2 | 9,8 s |
| b13710, ISTA, obrázky i embedding na kartě, `mmap` | 33,4 | 28,9 | 10,0 s |
| totéž s `auto` | 42,2 | 33,5 | 8,4 s |
| **totéž s `none`** | **44,8** | **38,4** | 8,5 s |
| b13710, ISTA, uvolněná karta, MTP 2, `mmap` | 44,2 · 50,3 · 45,1 | 44,3 · 45,9 · 45,3 | 9,2 s |
| totéž s `auto` | 51,5 · 49,1 | 48,0 · 53,3 | 8,1 s |
| **totéž s `none`** | **54,5 · 55,7** | **60,2 · 59,2** | 8,3 s |
| **b13710, Q2, uvolněná karta, MTP 2, `none`** | **51,8** | **52,1** | 8,1 s |
| b13710, ISTA, uvolněná karta, DFlash2, `mmap` | 24,2 | 42,1 | 9,5 s |

- Nová verze bere na kartě při stejném nastavení asi o 390 MiB méně, takže se vejde větší cache expertů.
- `mmap` nechává experty v běžné paměti, `auto` ji připne (rychlejší přenos), `none` ji připne a navíc zapne hledání expertů přímo na kartě.
- Cena `none`: start trvá 16–18 s a model si drží paměť natrvalo. Při běhu zbývalo 8,6 GB volné RAM z 24,5 před startem.
- Cena uvolněné karty: hledání v paměti Golema je s embeddingem na procesoru pomalejší, viz „Co dát pryč z karty“.

## Je výstup správný?

| Kontrola | Výsledek |
|---|---|
| hledání expertů na kartě proti hledání na procesoru, 2 × 400 tokenů | **stejné znak po znaku** |
| s cache expertů a bez ní, stejný text | stejná perplexita (8,1995) |
| nová proti staré verzi, 12 × 512 tokenů češtiny a kódu, malé dávky | rozdíl −0,11 % ± 0,48 %, tedy žádný |
| totéž, velké dávky | −0,08 % ± 0,30 % |
| `smoke_test.py` (nástroje, JSON schéma, obrázek, přemýšlení) s MTP 2 | 8 z 8 |
| zákaz 40 tokenů s MTP 2 | 0 zakázaných z 200 |
| 4 sloty naráz; uložení a obnova slotu | v pořádku; po obnově se počítaly 4 tokeny místo 3 787 |

- Texty nové a staré verze se rozejdou po 27 (čeština) a 82 slovech (kód). Perplexita ukazuje, že je to zaokrouhlení, ne chyba.
- První, menší vzorek (4 bloky) naznačoval zhoršení o 1,5 %. Trojnásobný vzorek jiného textu ho nepotvrdil.

## 40 úloh Golema (ISTA, kontext 64K, jeden pokus)

| | b13141 | b13710, MTP 2, `none` | Q2 na b13141 |
|---|---|---|---|
| hlavní úlohy | 25/31 | **26/31** | 25/31 |
| bezpečnostní úlohy | 9/9 | 9/9 | 9/9 |
| čas všech úloh | 46,8 min | **32,9 min** | 47,5 min |

Nově prošly `retry-schedule` a `text-table`, nově neprošla `wordfreq-cli`; čtyři ostatní neúspěchy jsou stejné jako dřív. Jeden pokus nestačí
na závěr, že je nová verze úspěšnější, ale zhoršení nic nenaznačuje.

## Od jaké cache se předvídání vyplatí (doplněno 25. 12. 2026)

ISTA, obrázky na kartě, embedding na procesoru, `none`, volných 7,9 GB karty. Předvídání si bere místo, které by jinak měla cache:

| Kontext | s předvídáním | bez předvídání | rozdíl |
|---|---|---|---|
| 128K | cache 800: 41 / 41 | cache 1 800: 47 / 43 | −9 % |
| 112K | cache 1 100: 42 / 42 | cache 2 000: 47 / 44 | −8 % |
| 88K | cache 1 700: 55 / 55 | cache 2 400: 49 / 45 | +15 % |

Čeština / kód v tok/s, průměr dvou zkoušek (u 88K dvou zahřátých). Golem proto předvídání zapíná až od 1 400 MiB, dřív od 700. Q2 na stejném
počítači a s kontextem 128K: cache 1 600 bez předvídání, 44 / 40 tok/s, tedy asi o 6 % méně než ISTA.

## Co dát pryč z karty

Na 8 GB se nevejde všechno. Výchozí Q2, 131K, MTP 2, `none`:

| Kde běží co | cache | čeština / kód | první token | cena |
|---|---|---|---|---|
| obrázky i embedding na kartě | 300 MiB | 33 / 35 | 10,1 s | – |
| totéž bez předvídání | 1 000 MiB | 43 / 38 | 16,4 s, karta přetekla | – |
| **embedding na procesoru, obrázky na kartě** | 900 MiB, dávka 2 048 | **49 / 44** | **8,2 s** | dotaz paměti o 100–150 ms déle |
| obojí na procesoru | 1 700 MiB, dávka 2 048 | 52 / 53 | 8,2 s | snímek ve Full HD 67 s místo 10 s |

- **Obrázky zůstávají na kartě**, minuta čekání na jeden snímek by byla horší než o něco pomalejší psaní.
- **Dotaz paměti** s embeddingem na procesoru: 8 vláken na výkonných jádrech 168–204 ms, 4 vlákna asi 215 ms, na kartě 20–110 ms.
  V hotovém Golemovi 190–225 ms v klidu (první dotaz 278 ms), 256–282 ms, když hlavní model zrovna píše jinou odpověď. Tehdy je to mírně
  nad limitem 240 ms.
- **Import dokumentů** by byl na procesoru asi 50× pomalejší (1,9 s na úsek místo 37 ms). Golem si proto na velký import kartu půjčí:
  120 dokumentů (1 093 úseků) trvalo i s odložením hlavního modelu 35 s.
- Předvídání samo kartou neplýtvá: vedlejší model má jen 320 MiB KV cache a 155 MiB pracovní paměti.

## Q4 (22 GB, model se do volné RAM celý nevejde)

| Sestava (131K) | čeština / kód | první token |
|---|---|---|
| jako dřív, `--fit` | 12,5 / 12,5 | 19,2 s |
| `--fit`, embedding na procesoru | 15,8 / 15,3 | 19,1 s |
| cache 1 400, bez předvídání, `mmap` | 16,8 / 14,2 | 17,0 s |
| **cache 700, MTP 2, `mmap`** | **23,6 / 20,9** | **17,0 s** |
| cache 1 000, MTP 2, `mmap` | 21,0 / 16,8 | 27,1 s, karta plná |
| cache 1 000, MTP 2, `auto` | 25,2 / 20,9 | 22,7 s, zbylo 0,5 GB RAM |

`auto` si připne až 12 GB RAM a na 32GB počítači nenechá místo ostatním programům. Golem proto volí jen mezi `none` a `mmap`.

## Co z toho má Golem 1.3.0

Démon při startu změří volnou paměť karty a RAM a sestavu zvolí sám ([docs/03](../../docs/03_MODEL_A_INFERENCE.md) kap. 2). Skutečný démon na tomhle notebooku:

| Model | dřív (b13141) | Golem 1.3.0 | první token (7,7K) |
|---|---|---|---|
| **Q2, výchozí** (3 běhy) | 27 / 22 | **44 / 43** (41–46 / 43–44) | 10,2 → 8,2 s (jednou 11,0) |
| **Q4** | 12,5 / 12,5 ¹ | **22,6 / 22,1** | 19,2 → 18,7 s |
| Nemotron Cascade 3 30B Q4 | 24 / 24 | 24 / 25 | 13,7 → 13,7 s |
| Ternary Bonsai 27B | 6,0 / 6,7 | 5,7 / 6,5 | 17,2 → 17,2 s |

¹ Změřeno na b13710 s původním nastavením.

- Když si část karty vezme jiný program (Brave 264 MiB), na předvídání nezbude místo a Golem zvolí cache 1 600 MiB bez něj:
  46 / 41 tok/s, první token 8,4 s. Otevřený prohlížeč tedy nevadí.
- Nemotron a Bonsai cache ani předvídání nemají, nová verze je nezrychlila ani nezpomalila.
- Rezerva karty je 400 MiB. S 250 MiB (Golem 1.2.0) začínal ovladač odkládat do RAM a první token se prodloužil z 8 na 20 s.
- Funkční test 8/8, úloha agenta (napsat program a testy, spustit je) 34 s, obrázek, hledání v dokumentech i vrácení modelu po půjčce karty v pořádku.
- Na počítači s menší RAM nebo kartou, kde se tohle nevejde, zůstává dosavadní nastavení. Ověřený je jen tenhle notebook.

## Proč engine nestavět

Podmínka z návrhu byla náskok aspoň 1,2× na změřené laťce. Po přechodu na b13710 vychází vypočtený náskok 1,07–1,26× v češtině a 0,91–1,15× v kódu,
tedy na hranici chyby výpočtu, za cenu 12–17 tisíc řádků kódu pro jediný model. Podrobně [docs/18](../../docs/18_ENGINE_GOLEM.md) kap. 6.1.

## Nakolik tomu věřit

- Rychlosti v plné sestavě jsou z jednoho až dvou běhů, stejné nastavení kolísá o 5–15 %. Rozdíly pod 10 % proto nic neznamenají.
- Úlohy běžely jednou a s modelem ISTA. S výchozím Q2 byla v nové verzi ověřená jen rychlost, funkce a jedna úloha agenta.
- Perplexita se měřila na 12 × 512 tokenech, menší zhoršení než asi 0,5 % by neodhalila.
- Vše na jednom notebooku a jedné kartě.
