# F8 – Porovnání inferenčních enginů (24. 12. 2026)

Porovnáno: llama.cpp, Strata, Magnitude, Betelgeuse, qwen4_fast, flact a model ISTA (GSQ-RCO).
Měřeno na notebooku s RTX 4060 (8 GB VRAM), i5-12450H, 32 GB RAM, Windows 11. Měřicí skript
`scripts/ab_bench.py`, surová data `ab/*.json` (A5x, B6–B7, C, E, F, G, H).

## Výsledek: **zůstat u llama.cpp a zapnout jí cache expertů** (zapnuto 24. 12. 2026)

Naše verze llama.cpp (b13141) už cache expertů umí, jen jsme ji nepoužívali. Se stejným modelem a stejným
programem zvedne generování z 25 na 41–44 tokenů/s a nepřijdeme o žádnou funkci. Nejrychlejší je
qwen4_fast (dvojnásobný prefill), ale nevynutí JSON schéma, nezakáže tokeny, nevidí obrázky a požadavky
zpracovává po jednom, takže Golema dnes neutáhne jako hlavní engine.

## Časy (kontext 32K, 1 slot, průměr 2 běhů po zahřátí)

| Engine | chat tok/s | kód tok/s | 6K prompt: první token | 25K prompt: první token | prefill 25K tok/s | agent: první token | agent 5 tahů |
|---|---|---|---|---|---|---|---|
| llama.cpp, dnešní nastavení | 25,2 | 25,3 | 7,5 s | 28,3 s | 895 | 3,7 s | 21,8 s |
| **llama.cpp + cache expertů 3 000 MiB** | **43,6** | 40,2 | 6,9 s | 26,9 s | 947 | 3,4 s | 18,9 s |
| qwen4_fast (vlastní překlad) | 25,1 | **57,8** | **4,1 s** | **13,9 s** | **1 827** | **2,4 s** | **12,9 s** |
| Betelgeuse (vlastní překlad) | 39,2 | 35,5 | 8,0 s | 28,4 s | 899 | 4,2 s | 26,9 s |
| Magnitude 0.3.51 | 22,1 | 20,7 | 11,5 s | 46,5 s | 544 | 6,0 s | 35,1 s |
| Strata Compact | 14,5 | 15,0 | 13,2 s | 50,1 s | 505 | 6,6 s | 43,2 s |
| **llama.cpp + cache, model ISTA GSQ-RCO IQ3_XXS** | **45,4** | 43,2 | 7,0 s | 27,5 s | 927 | 3,4 s | 19,0 s |
| flact – údaje autora, neověřené | 106–117 | – | – | – | 647–1 473 | – | – |

Všude stejný model Qwen4-35B-A3B UD-Q2_K_XL; výjimky: řádek ISTA, Strata (vlastní Compact) a flact (UD-IQ4_XS).
llama.cpp a Betelgeuse měřeny s načteným modelem na obrázky (mmproj), ostatní bez něj: je to pro ně
mírná výhoda (~0,9 GB VRAM). qwen4_fast běžel s předvídáním tokenů (DFlash2), Magnitude s MTP z modelu.

## Ostrá sestava Golema

4 sloty, mmproj, vedle na kartě embedding model a uspaný reranker. Jeden krátký běh na řádek, obrázek 1 575 tokenů.

| Nastavení | chat tok/s | kód tok/s | 7,7K prompt: první token | popis obrázku | VRAM na konci |
|---|---|---|---|---|---|
| kontext 131K, dnes (`fit`) | 16,7 | 16,6 | 11,7 s | 8,5 s | 7,4 GB |
| **kontext 131K, cache 1 000 MiB** | **30,2** | **26,3** | **10,1 s** | **6,2 s** | 7,9 GB (na doraz) |
| kontext 131K, cache 1 500 MiB, mmproj na CPU | 32,5 | 29,9 | 10,6 s | 44 s | 7,9 GB (na doraz) |
| kontext 98K, cache 1 200 MiB | 30,9 | 26,2 | 10,0 s | 16,5 s | 7,9 GB (na doraz) |
| kontext 65K, dnes (`fit`) | 22,7 | 22,7 | 9,7 s | 6,7 s | 7,4 GB |
| **kontext 65K, cache 1 500 MiB** | **32,4** | **29,6** | 9,7 s | 5,9 s | 7,8 GB |

Přepínače: `--fit off -ngl 99 --cpu-moe --moe-cache-mib 1000`. V Golemovi je zapíná `[llm.main] moe_cache_mib`
(výchozí -1 = velikost zvolí při každém startu podle počítače, viz docs/03 kap. 2; 0 = vypnuto). Platí jen u modelů,
které mají v `config/downloads.toml` naměřenou spotřebu `moe_cache` (zatím Qwen4 Q2). Se zapnutým `fit` nemá cache žádný účinek (15,6 tok/s), proto ji volba vypíná. Riziko: karta je plná. Když si paměť vezme ještě něco dalšího (probuzený reranker, hra,
druhý model), Windows část odloží do RAM a čtení promptu se zpomalí až na polovinu; to platí i pro dnešní
nastavení, jen má menší náskok.

**Ověření v běžícím Golemovi** (oddělená složka, kontext 131K, cache 1 000 MiB):

| Zkouška | Výsledek |
|---|---|
| jeden agent, 18 minut nepřetržité práce | 24–29 tok/s, bez poklesu |
| tři agentní úlohy naráz (`golem eval --auto-approve --parallel 3`) | 3/3 splněné, 45 platných volání nástrojů, 0 neplatných, VRAM nejvýš 7,8 GB |
| prompt 48 116 tokenů s větou schovanou uprostřed | první token 59 s (810 tok/s), věta nalezena, pak 31 tok/s |

Hlas běží na procesoru, kartu nepotřebuje; rychlost hovoru s cache jsme neměřili.

## Co umí pro Golema

| | nástroje | JSON schéma | zákaz tokenů | obrázky | souběh | Windows |
|---|---|---|---|---|---|---|
| llama.cpp | ano | ano | ano | ano | ano | ano |
| Betelgeuse | ano | ano | ano | ano | ano (jako llama.cpp) | jen vlastní překlad |
| Magnitude | ano | ano | ano | neověřeno (mmproj nepřipojen) | ano | ano |
| qwen4_fast | ano | **ne, tiše ignoruje** | **ne** | **ne, barvu si vymyslí** | **po jednom** | ano |
| Strata | ano | ne (docs/17) | neměřeno | neměřeno (běžela bez nich) | neměřeno | ano |
| flact | neměřeno | neměřeno | neměřeno | neměřeno | neměřeno | **ne, jen Linux** |

## Bezpečnost

Postup: vydavatel a historie účtu, web, hlášení uživatelů, čtení zdrojového kódu (síť, procesy, registr,
automatické spouštění, zakódované bloky), kontrolní součty, podpisy, sken ESET. Antivirus nenašel nic
v žádném projektu. Kontrola snižuje riziko, stoprocentní záruka to není.

| Projekt | Vydavatel | Nález | Závěr |
|---|---|---|---|
| ISTA (GSQ-RCO) | rakouský výzkumný ústav ISTA, DASLab | není to engine, ale kvantizované modely | důvěryhodné |
| Magnitude | firma Magnitude AI Inc. | programy platně podepsané, součty sedí; během testu se spojil jen s Hugging Face; aktualizuje se sám | důvěryhodné |
| Betelgeuse | Betelgeuse-AI, nástavba llama.cpp | soubory staví GitHub, nepodepsané, součty sedí | bez nálezu |
| qwen4_fast | jednotlivec, účet od 2021 | soubory staví GitHub; kód bez skrytých částí; instalátor umí měnit nastavení jiných programů | bez nálezu; instalátor nepoužívat, přeložit ze zdrojů |
| flact | nový účet (prosinec 2024), 6 commitů | zdrojový kód bez nálezu, ale hotové programy nahrál autor ručně, takže nejde ověřit, že odpovídají kódu | hotové programy nespouštět |

## Poznámky k měření

- **Betelgeuse**: hotový program na tomto procesoru padá (vyžaduje AVX-512; hlášeno jako issue 58). Přeloženo
  z commitu `1a584e5` pro AVX2 a RTX 40; na Windows bylo potřeba doplnit prázdnou náhradu za část Glimmer.
  Předvídání DFlash2 ho zpomalilo (z 38 na 26–28 tokenů/s).
- **qwen4_fast**: přeloženo z commitu `d0e0fcf` nástroji NVIDIA CUDA 12.8 a MSVC. Cache expertů měl při měření
  zapnutou (vlastní, přizpůsobivá): 2 454 z 10 240 expertů, 2,96 GiB na kartě.
  Krátký test (jeden běh): výchozí chat 27,9 a kód 36,3 tok/s; cache zvětšená na 3 076 expertů (`--vram-reserve-mb 0`)
  32,6 a 39,8, ale karta je bez rezervy; bez DFlash2 26,6 a 27,9. Kód tedy zrychluje hlavně předvídání tokenů a zisk
  závisí na zadání (57,8 v hlavní tabulce, 36,3 tady).
- **Magnitude**: spuštěn jen samotný engine bez instalace; první načtení modelu trvá minuty (ladí se pro kartu).
- **llama.cpp + DFlash2** (cache 2 400 MiB, bez mmproj): kód 44,8, chat 36,8 tokenů/s, tedy v chatu ztráta.
- **ISTA IQ3_XXS** má 15,5 GB (náš Q2_K_XL 16,2 GB), nástroje, JSON, zákaz tokenů i obrázky fungují. Autoři
  uvádějí 100,2 % kvality původního modelu proti 96 % u **jejich** Q2_K_XL (rozdíly kolem 2 % jsou podle nich šum,
  měřeno s n-gram tabulkou v BF16, 41 GB). Náš Q2_K_XL je od Unslothu a v jejich tabulce není.
  Kvalitu jsme změřili potom: oba modely 25 z 31 úloh ([F8-modely](F8-modely.md)).
- Každé měření začíná kontrolou, že neběží zapomenutá kopie enginu (`ab_bench.py` jinak odmítne měřit). Dvě kola
  ostré sestavy se kvůli zapomenutým serverům zahodila a změřila znovu; tabulky obsahují jen platná data.
- **flact** nespuštěn: potřebuje Linux nebo WSL.
