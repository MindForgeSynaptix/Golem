# F8 – Kde enginy ztrácejí čas (24.–25. 12. 2026)

Podklad pro návrh vlastního enginu ([docs/18](../../docs/18_ENGINE_GOLEM.md)). Notebook s RTX 4060 (8 GB), i5-12450H, 32 GB RAM,
Windows 11. llama.cpp b13141 a qwen4_fast d0e0fcf (vlastní překlad), modely Qwen4-35B-A3B Q2_K_XL a ISTA IQ3_XXS.
Surová data: [engine-profil.json](ab/engine-profil.json), záplata: [qwen4_fast-vymena-po-kroku.patch](ab/qwen4_fast-vymena-po-kroku.patch).

## Výsledek

1. **qwen4_fast počítá na kartě rychleji, llama.cpp lépe zachází s chybějícími experty.** Krok bez výpadků má qwen4_fast 14,0 ms (ISTA)
   a 16,3 ms (Q2), llama.cpp asi 19–22 ms. Na běžném textu ale qwen4_fast bez předvídání potřeboval 28–35 ms.
2. **Tu ztrátu jde odstranit.** Dvě proměnné prostředí a jedna změněná podmínka v kódu zrychlily qwen4_fast bez předvídání z 36 na 48 tok/s
   v češtině a z 33 na 46 v kódu. Výstup 400 tokenů je do posledního tokenu stejný jako před úpravou.
3. **MTP hlava modelu funguje v llama.cpp už dnes** a pomáhá i v češtině (+14 až +15 %, kód +21 až +27 %). DFlash2 v češtině nepomáhá.
4. **V ostrém nastavení Golema rozhoduje místo na kartě.** Bez uvolnění paměti tam MTP nepřidá nic.

## Stejné zadání, 400 tokenů, ISTA, kontext 8K (tok/s)

| Engine a nastavení | čeština | kód | běhů |
|---|---|---|---|
| llama.cpp + cache expertů | 46,3 · 41,4 | 42,6 · 38,3 | 2 |
| **llama.cpp + cache + MTP n=1** | **55,0 · 45,1** | **53,0 · 45,3** | 2 |
| qwen4_fast původní, bez předvídání | 36,5 · 35,5 · 35,2 | 28,2 · 34,6 · 35,5 | 3 |
| qwen4_fast původní, DFlash2 | 37,4 | 66,7 | 1 |
| výpadky jen přes PCIe | 43,9 | 44,1 | 1 |
| **PCIe + výměna expertů každý krok** | **47,6 · 48,5** | 46,5 · 45,2 | 2 |
| **totéž + DFlash2** | 43,5 | **69,9** | 1 |

Kdyby si upravený qwen4_fast sám volil, kdy předvídat, měl by asi 48 v češtině a 70 v kódu. V kódu tím vede, v češtině je
to s llama.cpp + MTP (průměr 50) **nerozhodně**.

## Krok bez výpadků (opakující se text, qwen4_fast bez předvídání)

| Délka | 200 | 400 | 900 | 1 600 | z rozdílu 1 600 − 400 |
|---|---|---|---|---|---|
| ISTA | 41,1 tok/s | 56,9 | 62,6 | 67,0 | **14,0 ms na token** |
| Q2 | – | 50,9 | – | 58,4 | **16,3 ms na token** |

llama.cpp na podobném textu s trefou 96 %: 42,7 (Q2) a 47,6 tok/s (ISTA), tedy 23,4 a 21,0 ms i se zbylými výpadky.

## Rychlé, ale špatné: kopírování expertů na pozadí

Výměna expertů během výpočtu naměřila až 56–60 tok/s. **Neplatí to:** výstup se od původního rozešel u 49. až 294. tokenu, protože se
přepisoval expert, kterého karta právě používala. Text přitom vypadal rozumně, na pohled se to nepoznalo. Odhalila to až podezřele
vysoká úspěšnost cache a porovnání token po tokenu. Každá úprava enginu proto musí projít testem shody.

## MTP v llama.cpp (Q2, cache 3 000 MiB, pořadí základ – MTP – MTP – základ)

| | čeština | kód | přijaté návrhy (čeština / kód) |
|---|---|---|---|
| základ | 42,7 · 38,6 | 38,4 · 34,5 | – |
| `--spec-type draft-mtp --spec-draft-n-max 1` | **46,6** | **46,2** | 66 % / 93 % |
| totéž s n-max 2 | 45,8 | 44,0 | 59 % / 73 % |

## Ostré nastavení Golema (131K, 4 sloty, Q2, po jednom běhu)

| Sestava | čeština | kód |
|---|---|---|
| dnešní, otevřený prohlížeč, cache 600 MiB | 29,1 | 18,2 |
| embedding na procesoru, bez obrazového modelu, cache 2 400 MiB | 33,1 | 26,5 |
| **totéž + MTP n=1, cache 2 100 MiB** | **34,5** | **32,2** |

- S otevřeným prohlížečem je cache 600 MiB rychlejší než 1 000 MiB (25,1 proti 21,5 v češtině), protože 1 000 už přeteče.
- MTP bez uvolnění paměti: 24,3 / 20,6 proti 25,3 / 21,3, tedy nic. V této sestavě navíc karta při čtení 8K promptu přetekla
  (první token 35 s místo 11 s), takže cache by musela být menší.
- Embedding na procesoru má cenu: dotaz do paměti 190–290 ms místo 20–95 ms (odhad ze starších měření), dohodnutý limit je 240 ms.

## Čtení dlouhého promptu (tok/s)

| | 7,7K | 25K |
|---|---|---|
| llama.cpp, ubatch 2 048 | 1 204–1 242 | 1 055 |
| llama.cpp, ubatch 4 096 | 1 502 | 1 255 |
| llama.cpp, ubatch 8 192 | – | 232 (přetekla karta) |
| qwen4_fast | první po startu ~950, další 1 434–1 584 | **1 650** (dříve 1 827) |

## Hranice počítače

RAM 50 GB/s na 4 vláknech a 59 na 12; PCIe 12,5 GB/s z připnuté paměti a 7,8 z nepřipnuté; jeden expert přes PCIe 0,116 ms; prázdná
synchronizace 7 µs; SSD po 4 KB 94 µs (jedno čtení), 135 tis. čtení za sekundu souběžně.

Simulace nad záznamem výběru expertů (Q2, 652 tokenů): při 3 600 MiB má obyčejné pravidlo LRU 88,3 % tref, nejlepší jednoduché LFU 88,4 %
a dokonalé (se znalostí budoucnosti) 93,5 %. **Chytřejší pravidlo tedy téměř nic nepřinese.** Simulátor: `scripts/moe_cache_sim.py`.

## Nakolik tomu věřit

- Většina hodnot je z jednoho až dvou krátkých běhů. **Totéž nastavení kolísá až o 15–20 %** (llama.cpp 46 → 39 během rána). Karta přitom
  držela plné takty, příčina je jinde: jednou si například správce oken Windows na chvíli vzal 7,5 GB sdílené grafické paměti.
- Shoda výstupu porovnává upravený qwen4_fast s původním, **ne s llama.cpp**. Správnost samotného qwen4_fast ověřená není.
- Měření DFlash2 v llama.cpp (24–37 tok/s) o metodě nic neříká: navrhovací model si vzal 2 GB a jeho soubor nemá správný popis vstupu.
- Běhy, které něco rušilo nebo mají špatný výstup, jsou v datech označené polem `neplatne`.
