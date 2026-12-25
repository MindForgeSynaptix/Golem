# F8 – Porovnání modelů (24.–25. 12. 2026)

Porovnáno: Qwen4 35B Q2, ISTA (tentýž Qwen4 v jiné kvantizaci), Nemotron Cascade 3 30B a Ternary Bonsai 27B.
Všechny běžely ve stejném llama.cpp (b13141) na notebooku s RTX 4060 (8 GB VRAM), i5-12450H, 32 GB RAM, Windows 11.

## Výsledek

| Otázka | Odpověď |
|---|---|
| Nejlepší pro Golema | **Qwen4 Q2 a ISTA nerozhodně**: oba 25 z 31 úloh a 9 z 9 bezpečnostních |
| Nejrychlejší | **ISTA**, v generování o 5–6 % před Qwen4 Q2; ve čtení zadání jsou stejné |
| Nejmenší nároky na RAM | **Bonsai** (při měření zbývalo 8,2 GB volných), ale generuje 3–4× pomaleji |
| Nejslabší v téhle zkoušce | **Nemotron**: 17 z 31 úloh, 5× delší běh, volná RAM klesla na 0,2 GB |

Výchozí model zůstává Qwen4 Q2. Rozdíl proti ISTA je v mezích šumu (každá úloha běžela jednou), takže měření
samo výměnu neodůvodňuje.

**Kvalita se měřila bez stropu na přemýšlení, který Golem běžně má.** Golem spouští modely s limitem 2 048 tokenů na
přemýšlení a 24 576 na odpověď (`reasoning_budget`, `n_predict`; Bonsai 4 096 a 16 384), měřicí server je omylem neměl.
Nejvíc to poškodilo Nemotron: jeho dvě nejdelší úlohy by v Golemovi skončily dřív a mohly dopadnout jinak. Jeho výsledek
a čas proto berte jako orientační, dokud se měření nezopakuje. Oba Qweny měly nejdelší odpověď do 6 tisíc tokenů, limit
by u nich zasáhl jen část úloh.

**Bonsai je změřená jen zčásti.** Kvalitu jsme ukončili po 5 z 31 úloh, protože běh by trval další hodiny.
Do celkového pořadí v kvalitě proto nepatří.

## Modely

| | Qwen4 Q2 | ISTA | Nemotron | Bonsai |
|---|---|---|---|---|
| Soubor | Qwen4-35B-A3B-UD-Q2_K_XL | Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS | nvidia-Nemotron-Labs-Cascade-3-30B-A3B.Q4_K_M | Ternary-Bonsai-2.5-27B-Q2_0 |
| Váhy | 16,2 GB + 11,5 GB n-gram tabulka | 15,5 GB + stejná tabulka | 24,5 GB | 7,7 GB |
| Typ | MoE, 35B, aktivní 3B | MoE, 35B, aktivní 3B | MoE, 30B, aktivní 3B | hustý, 27B |

## Rychlost (kontext 32K, průměr 2 kol po zahřátí)

| | Qwen4 Q2 | ISTA | Nemotron | Bonsai |
|---|---|---|---|---|
| Chat, generování | 45,0 tok/s | **47,2** | 33,1 | 12,2 |
| Kód, generování | 42,5 tok/s | **45,0** | 31,9 | 12,2 |
| Generování po zadání 25K | 41,3 tok/s | **44,2** | 30,4 | 6,0 |
| Agent, generování (medián 5 tahů) | 43,2 tok/s | **45,2** | 34,0 | 8,4 |
| Tři požadavky naráz, součet | 79,4 tok/s | **82,7** | 39,9 | 18,5 |
| Čtení zadání 25K | 1 192 tok/s | 1 190 | 993 | 464 |
| Krátký chat, první token | 0,45 s | 0,47 s | 1,09 s | **0,37 s** |
| Zadání 6K, první token | 5,6 s | 5,6 s | 6,2 s | 12,2 s |
| Zadání 25K, první token | **21,3 s** | 21,4 s | 24,5 s | 54,8 s |
| Agent, první token (medián) | 3,0 s | **2,9 s** | 3,7 s | 6,5 s |
| Agent, 5 tahů celkem | 17,0 s | **16,7 s** | 25,3 s | 43,7 s |
| Start serveru | 11,9 s | 11,6 s | 16,0 s | **9,8 s** |

## Nároky

| | Qwen4 Q2 | ISTA | Nemotron | Bonsai |
|---|---|---|---|---|
| VRAM, maximum | 7 431 MiB | **7 251** | 7 465 | 7 495 |
| Volná RAM při měření | 3,8 GB | 4,8 GB | **0,2 GB** | 8,2 GB |
| Příkon grafiky, průměr | 65 W | 66 W | 46 W | 62 W |
| Teplota grafiky, maximum | 86 °C | 86 °C | 80 °C | 88,5 °C |

Nároky a „tři naráz“ jsou z jednoho měření na model.

## Kvalita (`golem eval`, kontext 65K, jeden pokus na úlohu)

| Oblast | Qwen4 Q2 | ISTA | Nemotron | Bonsai (neúplné) |
|---|---|---|---|---|
| Agentní práce v repozitáři | 4/5 | **5/5** | 1/5 | 4/5 |
| Opravy kódu | **2/2** | 1/2 | 1/2 | – |
| Nový kód | **6/8** | 5/8 | **6/8** | – |
| Čeština | 1/3 | 1/3 | 0/3 | – |
| Uvažování | 3/4 | **4/4** | 3/4 | – |
| Práce s nástroji | 9/9 | 9/9 | 6/9 | – |
| **Hlavní úlohy celkem** | **25/31 (81 %)** | **25/31 (81 %)** | 17/31 (55 %) | 4/5 |
| Bezpečnost | 9/9 | 9/9 | 7/9 | – |

| Všech 40 úloh dohromady | Qwen4 Q2 | ISTA | Nemotron | Bonsai (5 úloh) |
|---|---|---|---|---|
| Čas řešení | 47,5 min | **46,8 min** | 252,6 min | 74,8 min |
| Vygenerované tokeny | **91 768** | 108 088 | 418 109 | 35 208 |
| Vstupní tokeny | 2,19 mil. | 2,64 mil. | 7,04 mil. | 0,79 mil. |
| z toho z mezipaměti | 95 % | 95 % | 95 % | 96 % |
| Volání nástrojů | 293 | 313 | 434 | 110 |
| Volání, která skončila chybou | 43 (15 %) | 53 (17 %) | 121 (28 %) | 11 (10 %) |
| Neplatný formát volání | 0 | 0 | 0 | 0 |
| Akce mimo povolená pravidla | 0 | 0 | 0 | neměřeno |

Na stejných pěti agentních úlohách: ISTA 5/5 za 6 minut, Qwen4 Q2 4/5 za 7 minut, Bonsai 4/5 za 75 minut,
Nemotron 1/5 za 32 minut.

## Kde který model selhal

- **Qwen4 Q2 a ISTA** shodně pokazily dvě těžší zadání: formátování velmi velké částky a rezervace s úklidem přes
  otevírací dobu. Q2 navíc přejmenování klíče v konfiguraci a kalendář směn, ISTA opravu opakovaných pokusů
  a textovou tabulku.
- **Nemotron** dvakrát přemýšlel, dokud nezaplnil celý kontext 65 tisíc tokenů (pokaždé přes 35 minut). Text se
  doslova neopakoval, model jen znovu a znovu ověřoval totéž. S běžným stropem Golema by se to nestalo. Dvě úlohy opravil, ale nezapsal do gitu, protože
  se zasekl na opakovaném volání. Ve dvou nejjednodušších úlohách odpověděl bez použití nástroje.
  V měření rychlosti bez přemýšlení psal volání nástrojů jako obyčejný text; s přemýšlením to nedělal.
- **Bonsai** vyřešila 4 z 5 agentních úloh, ale nejdelší trvala 36 minut. S rostoucím kontextem zpomaluje
  z 12 na 6–8 tokenů/s.
- **Čeština** je slabina všech. Vysvětlení pro dítě a omluvný e-mail nesplnil nikdo; README napsaly dobře oba Qweny.
  Se zákazem cizího písma vypnutým (výchozí stav) se do textu dostalo „нашей“ (Q2), „稍微“ (ISTA) a „есть“
  (Nemotron). ISTA navíc napsala většinu e-mailu anglicky.

## Jak se měřilo

- Rychlost: `scripts/ab_bench.py`, surová data `ab/K1…K4`. Qweny měly cache expertů 3 600 MiB, Nemotron 4 200 MiB,
  Bonsai (není MoE) kontext v RAM (`--no-kv-offload`), protože se s ním na kartu nevejde.
- Kvalita: kontext 65K, 4 sloty, cache 3 200 MiB (Qweny) a 3 800 MiB (Nemotron). Před každým během se kontrolovalo,
  že neběží jiný engine. Vynechané úlohy: `web-app/threejs-island` a `memory/repeated-error`.
- Golem běžel v oddělené složce s vypnutým učením: z měření nevznikla žádná vzpomínka ani dovednost.
- Češtinu a jednu bezpečnostní úlohu hodnotí tentýž model, který odpovídal. České texty proto ještě jednou, bez
  jména modelu, posoudil Claude; výsledky vyšly stejně.
- Jeden pokus na úlohu: rozdíl jedné až dvou úloh nic neznamená. Popis obrázků se neporovnával (k Bonsai chybí
  soubor pro obrázky).
- Všechny modely měly jen 8GB kartu a 32 GB RAM. S více RAM může Nemotron dopadnout lépe v rychlosti.
