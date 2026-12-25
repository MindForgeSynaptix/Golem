> Podklad k [docs/18](../18_ENGINE_GOLEM.md) z porady tří agentů 25. 12. 2026 (návrh A: úprava llama.cpp). Neupravený text: část čísel
> pozdější měření opravila, platí docs/18. Cesty k cizím zdrojákům odpovídají pracovní složce mimo repozitář.

# Návrh A – nejlepší engine jako úprava llama.cpp, řízený z Rustu

Stav k 25. 12. 2026. Nic jsem nespouštěl ani nepřekládal.
Značky: **[M]** změřeno na cílovém počítači (logy v `engine/mereni`), **[K]** viděl jsem v kódu, **[U]** popis PR nebo kód
upstreamu na GitHubu (četl jsem ho přes nástroj, který stránku shrnuje), **[V]** můj výpočet, **[O]** odhad,
**[A]** tvrzení autora, neověřené. BEL = `stavba/bel`, Q4F = `stavba/q4f`.

## 0. Závěr

**Nestavět fork. Povýšit na nový upstream, zapnout MTP a přidat 2–3 malé záplaty.** Naše verze b13141 je z 10. 12.;
aktuální je b13710 z 25. 12. **[U]**. Za těch 15 dní upstream sám přidal většinu toho, co bych jinak psal:

| PR (sloučeno) | Co dělá | Proč nás zajímá |
|---|---|---|
| #33963 (9. 12.) | hledání v cache expertů a kopírování výpadků uvnitř grafu na GPU, pro 1–8 tokenů | ruší synchronizaci po každé vrstvě, zásahy počítá během kopírování |
| #34577 (18. 12.) | totéž i pro mmap experty připnuté na místě | funguje i s výchozím načítáním |
| #33473 (15. 12.) | nevyužitý výpočetní buffer slouží při psaní jako cache expertů | velký ubatch už nebere paměť cache |
| #34973 (17. 12.) | znovu zapíná fúzi gate/up/SwiGLU u expertů v cache | méně kernelů (zisk v PR neuveden) |
| #33695 (16. 12.) | opravuje vstup DFlash2 pro Qwen4 | přijetí v kódu 29 → 51 % **[A]** |
| #35301, #34318 | předehřátí cache, `--moe-cache-fit` | první dotaz, automatické nastavení |
| #34174 (21. 12.) | KV vrstev QSA mimo kartu (`--kv-offload-dir`) | paměť při 131K |

#33963 je sice sloučené den před b13141, ale v b13141 není: ve zdrojáku té verze chybí **[U]** a v nainstalované
`llama.dll` není řetězec `LLAMA_MOE_CACHE_IN_GRAPH` **[K]**.

### Opravy FAKTA.md
1. **Experti už připnutí jsou.** Každý log: `pin: pinned 12112.00 of 12656.00 MiB of mmap'd weights` **[M]**. `-lm none` není horší:
   běžel na zahřátém počítači, kde i základ (`zaklad3`) dal jen 38,7/34,9 tok/s.
2. **Přenos jede ~11,7 GB/s, ne 7,8.** Regrese míchala chladný a zahřátý stav. V jednom běhu (`zaklad2`): chat 21,6 ms
   a 24,6 MiB/token, kód 24,6 ms a 57,8 MiB/token → 11,7 GB/s a **19,4 ms při nulových výpadcích = ~51 tok/s, ne 64** **[V]**.
3. **DFlash2 v llama.cpp byl změřen vadně**, viz bod 2. Jako soud o metodě ta měření neplatí.
4. Kolísání teplotou je ±10–16 %. Každé srovnání musí být A/B/A.

## 1. Kde se ztrácí čas (chladná karta, Q2, cache 3 600 MiB)

| Část kroku | chat | kód | Zdroj |
|---|---|---|---|
| kernely GPU | ~16–17,5 ms | ~16–17,5 ms | **[O]** qwen4_fast s trefou 99,9 % a bez předvídání: 62,6 tok/s = 16,0 ms (`q4_opak.log`) **[M]** |
| synchronizace a režie 42 částí grafu | ~2–3,4 ms | ~2–3,4 ms | **[V]** zbytek do 19,4 ms |
| přenos expertů (nepřekrytý s výpočtem) | 2,2 ms | 5,2 ms | **[V]** z trasy a rychlosti 11,7 GB/s |
| **celkem** | **21,6 ms** | **24,6 ms** | **[M]** |

Kernelům se pod ~13 ms nedostaneme: na token se čte 2 009 MiB jádra + 396 MiB expertů = 2,52 GB, tj. 9,9 ms při teoretických
256 GB/s, reálně 11–13,5 ms **[V]**. Prostor v holém psaní je tedy asi 15–25 %, zbytek musí dodat předvídání.

| # | Zásah | Kde | Zisk | Obtížnost | Riziko |
|---|---|---|---|---|---|
| 1 | hledání a plnění cache v grafu | hotovo v upstreamu | −1,5 až −2,5 ms. Na Windows s RTX 5090 7,14 → 5,66 ms a 14,31 → 12,62 ms **[A]** | povýšení | vypíná se s `--moe-cache-cpu-share`, trasou a eval callbackem |
| 2 | překrytí přenosu se zásahy | součást #33963 | −0,5 až −1 ms chat, −1,5 až −2,5 ms kód **[O]** | povýšení | druhý průchod vrstvou stojí část zisku |
| 3 | výpočetní buffer jako cache | hotovo (#33473) | ub 4096: buffer 1 205 MiB × 0,75 → až +850 MiB; ub 2048: až +450 MiB **[V]**. Cache 3 600 → 4 400: −0,6 ms chat, −1,2 ms kód | povýšení | po čtení promptu se banky plní znovu (~100 tokenů) |
| 4 | připnout všech 12 656 MiB | `-lm none` | ~0,1 ms; hlavně aby v grafu byly všechny vrstvy | nastavení | 12,7 GB RAM nejde odložit na disk |
| 5 | kernel pro 2–8 tokenů čtoucí sdíleného experta jednou | `ggml-cuda/mmvq.cu`, `mul_mat_vec_q_moe` | B=2 ~ −1 ms, B=4 ~ −3,8 ms, B=8 ~ −9,9 ms **[V]** | vysoká | u IQ3_S autor BEL po změně prahu dostal poškozený výstup (q3.22) |
| 6 | fúze a rychlejší kernely HC, GDN, QSA | větev `qwen4-5090-stack` (issue #34126) | −1 až −3 ms **[O]**; autor 2,4–3,3× na RTX 5090 s DFlash2 **[A]** | vysoká | 106 commitů, bez odpovědi správců; čekat na jednotlivé PR |

K č. 5: 8 tokenů čte 3 168 MiB místo 1 394 MiB unikátních, 4 tokeny 1 584 místo 909 MiB **[V]**.

**Co nedělat:** stálé umístění expertů, předpovídání expertů, výpadky na CPU. Lepší politika vyřazování dá podle simulace
≤0,8 bodu trefy, CPU share u nás zisk nepřinesl **[M]** a autor BEL došel k témuž **[A]**.

## 2. Předvídání: proč byl DFlash2 drahý a co s ním

Tři nezávislé příčiny:

1. **Obří buffer.** Draft si vzal 2 026 MiB výpočetního bufferu **[M]**: 2 048 výstupů × 248 320 slov × 4 B **[V]**. Karta přetekla
   (čtení 436 tok/s) a cache musela na 2 600 MiB. Oprava bez záplaty: `--spec-draft-n-ubatch 256` → ~250 MiB **[V]**.
2. **Špatný vstup.** b13141 dává draftu průměr proudů, DFlash2 pro Qwen4 je trénovaný na vstupu attention. Opravuje to #33695, ale
   řídí se klíčem `dflash.target_feature_tap` v GGUF; **náš soubor ho nemá** **[K]**, takže by i b13710 tiše použil průměr **[U]**. Klíč
   (`attn_input`) je nutné doplnit, nebo draft převést novým konvertorem. qwen4_fast bere správný vstup
   (Q4F `csrc/engine_iq.cu:2458`) a na stejném modelu přijímá v kódu 2,74 tokenu na krok, chat 1,72 **[M]**.
3. **Zkrácený blok.** S `n-max 3` běží draft na kratším bloku, než na jaký byl trénován: první pozice v kódu 0,51 proti 0,81 při
   `n-max 7` **[M]**. Opravuje to otevřené #35503 (`--spec-draft-full-block`).

### MTP hlava je lepší začátek – už změřeno (cache 3 000, pořadí A/B/C/A)

| | chat | kód | přijetí chat / kód |
|---|---|---|---|
| bez předvídání (průměr `z_a`, `z_b`) | 40,7 | 36,5 | – |
| **draft-mtp, n=1** | **46,6 (+15 %)** | **46,2 (+27 %)** | **66 % / 93 %** |
| draft-mtp, n=2 | 45,8 | 44,0 | 59 % / 73 % |

MTP je v obou našich souborech (`blk.40`) a **v češtině přijímá 66 %**, zatímco DFlash2 na první pozici 21–28 %. Jeden návrh stojí 3,4 ms
**[M]**. Druhý token stojí celkem 44 % (chat) a 52 % (kód) jednoho kroku, takže se vyplatí při přijetí nad ~0,45–0,5 **[V]**.
Buffer MTP má 514 MiB a `--spec-draft-n-ubatch 256` ho zmenší na ~65 MiB **[V]**.

### Řízení předvídání
- **Čeština:** MTP n=1. DFlash2 v češtině ne.
- **Kód:** MTP n=1 jako základ. DFlash2 n=3 jen když po opravě vstupu porazí MTP aspoň o 10 %.
- **Opisování (úpravy souborů, výstupy nástrojů):** přidat `ngram-mod`; návrhy bez modelu mají přednost **[U]**. Výchozí `n-min 48`
  a `n-max 64` obcházejí cache (nad 32 tokenů se jen čte) → `n-min 8`, `n-max 24`.
- **Regulátor (záplata P1):** v `common/speculative.cpp` klouzavé přijetí na slot; pod 0,45 předvídání vypnout a po 64 tokenech znovu
  zkusit. BEL má podobný `--spec-draft-adaptive` (`common/arg.cpp:4504`), upstream ne **[U]**. Pro DFlash2 navíc `--spec-draft-p-min 0.35`:
  bez něj je pravděpodobnostní režim pomalejší než hladový (#35833) **[A]**.

## 3. Čtení promptu

**Proč je qwen4_fast rychlejší.** Studené experty posílá zvláštním proudem do dvou střídavých bufferů po 32 a mezitím počítá experty
z karty (`engine_iq.cu:2797–2912`). llama.cpp posílá a počítá po sobě; `ggml_backend_sched_prefetch_inputs` váhy vynechává i v b13710 **[U]**.

Model času llama.cpp z logů: **T ≈ 0,5 s + 0,52 ms/token na jeden ubatch** (chladno; 1 573 → 1,34 s, 2 048 → 1,57 s, 3 621 → 2,39 s,
4 092 → 2,64 s) **[M/V]**. Přenos je při ub 4096 ~0,8 s, samotný výpočet tedy ~1,8 s = strop ~2 200 tok/s.

1. **Hned: `-ub 4096 -b 4096`** (Golem má 1024). 7,7K: 1 242 → 1 502; 25K vedle prohlížeče: 1 055 → 1 255 tok/s **[M]**. Díky #33473 to už
   nebere cache pro psaní. Na 8192 ne: buffer 2 410 MiB kartu přeplnil (232 tok/s) **[M]** a po překrytí přenosu by nic nepřinesl.
2. **Záplata P2: dvojitý buffer vrstev.** Převzít streamer z BEL (`ggml-cuda.cu:3772–4000`, ~230 řádků: dva sloty, události, zvláštní
   proud) a plán vrstev (`llama-context.cpp:5777–5900`). Změna proti BEL: BEL při vstupu do čtení cache **zruší** a pak ji obnoví, což je
   u krátkých agentních přírůstků drahé (3 GiB = ~0,27 s). Sloty (2 × 332 MiB) proto umístit do vypůjčených bank z #33473. Přenosy ~0,8 s
   se schovají za výpočet: 2,64 → ~2,0–2,2 s na 4 096 tokenů **[O]**. Obtížnost střední až vysoká (2–3 týdny).
3. **Drobnost:** server kvůli checkpointům dělí prompt na neúplné dávky (u 25K samostatných 896 tokenů a poslední 4). Ztráta
   ~0,5–0,7 s z 20 s **[M]**; zarovnat checkpoint na hranici ubatch.

## 4. Paměť karty při 131K

Ostrá sestava má na cache 1 000 MiB. Simulace: 94,5 MiB/token v chatu a 171 v kódu = 8,5 a 15,3 ms přenosu; při 2 400 MiB
42,8 a 90,2 MiB = 3,8 a 8,1 ms **[V]**. **Každý získaný GB tu znamená 4–7 ms na token, víc než jakýkoli kernel.**

| Krok | Uvolní | Cena | Stav |
|---|---|---|---|
| výpočetní buffer jako cache | ~+450 (ub 2048) až +850 MiB (ub 4096) | žádná | upstream |
| `--spec-draft-n-ubatch 256` | 450 MiB (MTP) | nezměřeno | nastavení |
| KV jen pro použitou délku (131K = 1,7 GB, 32K = 425 MiB) | až ~1,2 GB u běžného tahu | přestavba při růstu | záplata P3 |
| KV vrstev QSA mimo kartu | ~1,36 GB **[V]** | psaní 55 → 48 tok/s u příbuzného #33774 **[A]** | #34174 sloučeno, #33774 otevřené |
| obrazový model načítat na vyžádání | ~0,9 GB | první obrázek +1–2 s **[O]** | řídí Golem |
| KV v q4_0 | ~0,8 GB | kvalitu nutno změřit | nastavení |

**P3 – pružná hranice cache a KV.** Rezervovat adresy na celý kontext a mapovat po krocích 8K buněk; když KV roste, cache
odevzdá banky. Základ je v BEL: `ggml_backend_cuda_vmm_alloc/resize` (`ggml-cuda.cu:1345–1420`) a `llama-memory-governor.cpp`.

**Použitelnost BEL na Windows:**
- VMM funkce nemají omezení na Linux a podporu zjišťují za běhu (`ggml-cuda.cu:379–394`) **[K]**. Zda ji ovladač pod WDDM na této kartě
  hlásí, **neověřeno**; dokumentace NVIDIA to neříká. Rozhodne jeden dotaz `cuDeviceGetAttribute`.
- Pevné rozložení, na kterém VMM banky stojí, přijímá jen 40 vrstev IQ4_XS/IQ4_XS/Q4_K (`llama-moe-cache.cpp:947`) **[K]**. Q2 ani
  ISTA jím neprojdou.
- BasinKV (historie KV v RAM): jen jedna sekvence, bez ukládání stavu, na Windows bez ověření na GPU, s otevřenou chybou při návratu
  rekurentního stavu. **Nebrat** – Golem potřebuje 4 sloty a ukládání slotů.
- BEL v `src/` váhy nepřipíná a při našem měření běžela s mmap, takže její horší výsledek je zčásti nejspíš nastavením.

## 5. Tabulka engram/PLE

**Při psaní nebrzdí, při prvním dlouhém čtení může.** **[V]**
- 16 řádků po 72 B = 1 152 B na token, nejvýš 16 náhodných čtení po 4 KB.
- Psaní: nejhůř 16 × 94 µs = 1,5 ms po sobě, souběžně ~0,12 ms, z mezipaměti ~0. Upstream čtení předem ohlašuje (`llama_prefetch_rows`) **[U]**.
- Čtení 25K za studena: až 407 tis. čtení / 135 tis. IOPS = ~3 s z ~15–20 s. Zčásti to asi vysvětluje pomalé první čtení qwen4_fast.
- Oprava: řádky další dávky číst na pozadí během výpočtu té současné (qwen4_fast to dělá v režimu PLE direct, na Windows přes mmap: `engine_iq.cu:1360–1380` a `3357–3405`).
  Otevřené #33976 přidává 36MiB cache řádků; na notebooku s Windows hlásí psaní 20,5 → 23,5 tok/s **[A]**, jinde beze změny.
- Do RAM ani na kartu tabulku nedávat: 11 GB RAM potřebují experti a zbytek systému.

## 6. Co jde hned

**Bez výměny programu (b13141):**
```
--spec-type draft-mtp --spec-draft-n-max 1 --spec-draft-n-ubatch 256
-ub 4096 -b 4096 --moe-cache-mib <co se vejde, rezerva ~400 MiB>
```
Čekám chat 48–52, kód 48–52, čtení 25K 1 250–1 400 tok/s **[O]**. V Golemovi stačí `ubatch_size` a `extra_args` v `[llm.main]`.

**S b13710 (hotový balíček, bez překladu):** totéž + `-lm none --moe-cache-cpu-share 0`. V logu ověřit, že je hledání v grafu
zapnuté; `LLAMA_MOE_CACHE_IN_GRAPH=0` slouží jako kontrolní běh. Model ISTA přidá ~5 % (jádro 1 825 MiB místo 2 009).

## 7. Odhad proti laťce (32K, 1 slot, chladná karta; zahřátá −10 až −16 %)

| Řádek | Laťka | Jen nastavení | b13710 + nastavení | + záplaty P1, P2 | Verdikt |
|---|---|---|---|---|---|
| chat česky | 44–46 | 48–52 | **52–62** | 53–63 | porazí, vysoká jistota |
| kód | 58–61 | 48–52 | **54–65** | 56–70 | **nejisté**, střed ~61 |
| čtení 25K | 1 650–1 830 | 1 250–1 400 | 1 250–1 450 | **1 550–2 000** | **spíš remíza**, bez P2 prohra |
| první token agentního tahu | 2,4 s | 2,2–2,6 s | 2,1–2,5 s | **1,6–2,2 s** | s P2 porazí |
| 5 tahů | 12,9 s | 12–14 s | 11,5–13,5 s | **9,5–12,5 s** | s P2 pravděpodobně |
| ostrá sestava 131K: chat / kód | 30 / 26 | 33–37 / 31–35 | 38–46 / 36–44 | 42–52 / 40–50 s P3 | největší užitek pro uživatele |

Výpočet chatu s MTP: krok 35,6 ms → chladně 32,4; větší cache −1,9; bez synchronizací −1,8 až −2,8; překrytí −1 až −2 → 25,7–27,7 ms
na 1,66 tokenu = 60–65. Kód: 39,2 → 29,2–31,7 ms na 1,93 tokenu = 61–66. Rozsahy v tabulce jsou posunuté dolů o rezervu
na druhý průchod vrstvou a na to, že úspory se nemusí sčítat.
DFlash2 v kódu po opravách: krok 42–48 ms na ~2,7–3,1 tokenu = 56–74 tok/s **[O]**.
Agentní tah: ~3 000 nových tokenů v jedné dávce = 0,5 + 1,56 + 0,12 s. Velikost tahu je odhad z testu, nezměřil jsem ji.

**Kde laťku pravděpodobně nepřekonám:** čtení 25K (výpočet sám má strop ~2 200 tok/s) a kód s velmi předvídatelným
výstupem, kde qwen4_fast s ISTA dosáhl 61–66 tok/s při 5 tokenech na krok.

## 8. Údržba

- Tempo: b13141 → b13710 za 15 dní, tj. ~38 sestavení denně; `llama-moe-cache.cpp` dostal od 27. 11. nejméně 17 změn **[U]**.
  Dlouhodobý fork právě tohoto souboru jeden člověk neudrží.
- **Výchozí je oficiální balíček**, připnutý verzí a součtem v `config/downloads.toml` jako dnes. Povyšovat jednou za 4–8 týdnů, jen
  když projde brána.
- **Záplaty** jako 3 samostatné soubory nad připnutým tagem, každá s vypínačem v proměnné prostředí a s co nejvíc kódem ve
  vlastních souborech. P2 nabídnout upstreamu; po přijetí ji zahodit. Vlastní sestavení jen pro sm_89, volitelné.
- **Brána v Rustu** (Golem engine spouští jako samostatný proces, ADR-003): shoda výstupu při teplotě 0 se zásahem a bez něj, gramatika,
  zákaz tokenů, obrázek, 4 sloty, uložení a obnova slotu, rychlost A/B/A. Při neúspěchu zůstane stará verze.
- Celý BEL nepřebírat: jediný commit bez historie, úzká podpora typů, na Windows bez ověření na GPU.
- **Co patří do Rustu:** volba cache, ubatch a předvídání podle počítače a typu úlohy, načítání mmproj, sledování VRAM a brána. Přepis
  jádra do Rustu rychlost nepřidá, čas tráví GPU.

### Pořadí prací
1. MTP n=1 + ub 4096 + malý buffer draftu na b13141 (hodiny).
2. b13710 vedle stávající verze, brána, A/B/A (1–2 dny).
3. DFlash2 s doplněným klíčem proti MTP v kódu (půl dne). Pak rozhodnout.
4. P1 regulátor (2–4 dny), P2 streamer (2–3 týdny), P3 pružná KV (3–4 týdny, jen pokud karta hlásí VMM).

## 9. Tři největší slabiny a měření, které návrh vyvrátí

1. **Zisk z povýšení na tomto stroji nikdo nezměřil.** Čísla jsou z RTX 5090. *Vyvrátí:* b13710 s hledáním v grafu a bez něj, A/B/A bez
   předvídání. Úspora pod 1 ms → chat zůstane kolem 48–52 a kód laťku nepřekoná.
2. **Kód stojí na přijetí návrhů a jednom krátkém testu** (93 % z 155 návrhů). *Vyvrátí:* MTP n=1 na 10 skutečných úlohách Golema se
   zahřátou kartou. Přijetí pod 75 % nebo pod 55 tok/s → řádek kód je prohraný, zbývá DFlash2.
3. **Čtení závisí na P2, nejtěžší záplatě, a výsledek může být jen remíza.** *Vyvrátí ještě před psaním:* změřit čtení s co největší cache
   a s minimální při stejném ubatch. Pokud rozdíl přenesených dat nevysvětlí ~0,8 s na 4 096 tokenů, není co překrývat a P2 nemá smysl.
