> Podklad k [docs/18](../18_ENGINE_GOLEM.md) z porady tří agentů 25. 12. 2026 (návrh B: vlastní engine s jádrem v Rustu). Neupravený text: část čísel
> pozdější měření opravila, platí docs/18. Cesty k cizím zdrojákům odpovídají pracovní složce mimo repozitář.

# Návrh B: vlastní engine s jádrem v Rustu (CUDA C++ na kartě, AVX-VNNI na procesoru)

Značky: **[M]** změřeno (FAKTA.md), **[K]** viděno v kódu, **[V]** výpočet, **[O]** odhad, **[N]** neověřené tvrzení autora,
**[W]** dokumentace na webu. Výpočty: `navrhy/B-vypocty/` (sim2.py, cas.py, pred.py, dalsi.py, ten.py). Nic nebylo spuštěno ani přeloženo.
Cesty: `q4f` = stavba/q4f/csrc, `flact` = karantena/flact/crates/flact-qwen4/src, `bel` = stavba/bel.

## 0. Závěr předem
- Nejsilnější verze: **obal, plánovač, cache, procesorová část a server v Rustu; výpočetní jádra pro kartu převzatá z qwen4_fast** za úzkým C ABI.
  Ne od nuly a ne port flactu.
- Střední odhad [V+O]: čeština 59–67 tok/s (laťka 46, s ISTOU 48,4), kód 109–111 tok/s (laťka 61, nejlepší měření 65,7), čtení 25K 2 200–2 600 tok/s (laťka 1 830).
- Nepříznivý odhad: čeština 42–46 tok/s, tedy **prohra nebo remíza**, kód 72–73. Rozhoduje jedno číslo, které dnes nemáme:
  čas kroku B=1 převzatých jader na naší kartě bez výpadků. Proto etapa E0 jen měří a může projekt zastavit.
- Golem píše ~36 ze 47,5 minuty [M]. Zrychlení psaní 1,3× ušetří 8 min, 1,7× 15 min [V]. Čtení je proti tomu drobnost (95 % vstupu z mezipaměti).

## 1. Z čeho vyjít

| Cesta | Pro | Proti | Verdikt |
|---|---|---|---|
| Od nuly | čistý kód | ~15 tis. řádků jader (QSA, DeltaNet, IQ kvanty, prefill na tensor cores) by se psalo znovu | ne |
| Port flact-qwen4 | už je v Rustu, má MTP, WY commit, růst KV | nečte naše formáty, Linux, vlastní ztrátový převod | ne, jen nápady |
| **Jádra qwen4_fast v Rustu** | čte přímo naše GGUF, na Windows už tu běželo, má testy shody 0-diff [N] | jeden velký struct, `std::exit` při chybě, hrubá cache | **ano** |

**qwen4_fast [K]:** engine_iq.cu 4 517 řádků, kernels_iq_w4.cuh 5 546, kernels_iq_sm86.cuh 4 623, cpu_moe_iq.hpp 2 208, serve.py 3 928. Jádra jsou použitelná,
řízení ne: `CUDA_CHECK` končí `std::exit` (engine_iq.cu:155–163), protokol je CLI/stdin. Windows větve existují (`WinMmapUVA` engine_iq.cu:46).
Rušení požadavku jde přes SIGUSR1, na Windows tedy nefunguje. Q2_K_XL i ISTA čte bez převodu.

**flact [K]:** čtečka GGUF zná jen Q4_K, Q5_K, Q6_K, Q8_0, IQ4_NL, IQ4_XS a nekvantované typy (gguf.rs:57–63). **IQ3_XXS, IQ3_S, IQ2_* ani IQ1_M nepřečte, naše soubory tedy neotevře.**
- *Převod:* experty dekóduje, otočí Walsh-Hadamardem a znovu kvantuje na Q2/Q3/Q4. Autorovy vlastní shody jsou 0,985 / 0,949 / 0,833 (runtime.rs:52–54).
  Z našich ~3bitových vah by to byla druhá ztráta za sebou (šum zhruba dvojnásobný [O]) a ISTA by přišla o svou kalibraci. Formát nepřebírat.
- *Linux:* flact-core/safetensors.rs:4–20 (mmap, madvise, unix fd), flact-engine/tier_dispatcher.rs:684–705 (posix_memalign, O_DIRECT, pread), futex od ř. 2637,
  `/sys/devices/system/cpu` ř. 2727–2842, build.rs (nvcc, `ar`, -fPIC).
- *Převzít nápady:* tok MTP se slitým doplněním KV (live_engine.rs:7036+), délku návrhu podle jistoty, `ensure_kv_capacity` (3462), `commit_speculative` (4684), VNNI jádro nad půlbajty.

Obě licence (Apache 2.0, MIT) převzetí s uvedením autorů dovolují.

## 2. Jeden krok dekódování

```
KARTA   vrstva i: HC + pozornost/DeltaNet + router -> [ID expertů + int8 vstup do sdílené paměti, zvonek]
                  sdílený expert + trefy v cache   -> čeká na zvonek CPU -> přičte výpadky -> vrstva i+1
P-JÁDRA 4 vlákna: zvonek -> chybějící experti (dynamické kousky, VNNI) -> výsledek -> zvonek
E-JÁDRA řízení DMA (copy engine): výpadky na pozadí do cache; čtení engramu; tokenizer, server
```
1. **Výpadek počítá procesor a karta si experta mezitím stáhne pro příště.** Na PCIe se synchronně čeká, jen když je výpadků ve vrstvě hodně (dělba podle změřených rychlostí).
2. **Cache se mění po každém kroku** tabulkou ukazatelů v paměti karty, graf se nemusí znovu zachytávat. Stav cache přežívá mezi požadavky.
3. **Procesorový formát:** magnitudy v tabulkách IQ3_XXS a IQ3_S mají 8 hodnot, v IQ2 3 (spočteno z q4f/ggml_iq_tables_host.hpp), se znaménkem tedy ≤16. Váhy lze
   **bezeztrátově** přepsat na půlbajty s původními měřítky a počítat `vpshufb + vpdpbusd`. IQ1_M podle mě také, nutno ověřit.
   Expert má pak ~1,57 MiB a omezuje ho hlavně RAM: 33–45 us na 4 P-jádrech [O] proti 104–116 us přes PCIe [M] a ~170 us s tabulkovým jádrem qwen4_fast [O].
4. **Ztráty mimo výpočet:** `lm_head` (398 MiB Q6_K, ~1,9 ms) dvoustupňově: hrubá kopie ~130 MiB vybere 256 kandidátů, přesné řádky se dočtou z RAM. Úspora ~1,3 ms a ~270 MiB [V], nutno ověřit proti přesným logitům.
5. **Engram uvnitř grafu:** vrstva 1 čeká na zvonek se řádky PLE. Dnes qwen4_fast na Windows krok dělí na návrh → synchronizaci → čtení řádků → ověření (engine_iq.cu ~3720–3870).

### Zvonek, nebo malé grafy?
Prázdná synchronizace stojí 7 us [M], 40 za krok tedy jen **0,3 ms** [V]. Zvonek proto není hlavní zdroj rychlosti a má riziko: jádro na kartě točí smyčku, dokud procesor neodpoví (cpu_moe_iq.hpp:2170–2179).
Základ: zvonek s časovým limitem 50 ms; po vypršení se krok zahodí (stav se bez commitu nezměnil) a zopakuje. Když E0 ukáže zisk < 0,8 ms, použijí se malé grafy po vrstvách.

### Co mění WDDM
- **Dávkování:** při paketovém plánování ovladač spouštění slučuje; s hardwarovým plánováním GPU (HAGS) to podle NVIDIA není třeba, odeslání ale dál stojí volání OS [W1]. V registru není `HwSchMode` nastaveno, skutečný stav neznám. Změřit.
- **Připnutá paměť:** limit řídí Windows, typicky ~50 % RAM, tj. ~16 GB (zaměstnanec NVIDIA na fóru, ne dokumentace) [W2]. qwen4_fast připíná 12,4 GiB + 0,95 GiB vložení, je tedy blízko stropu. Náš návrh připíná jen ~1 GB (kruhový buffer).
- **TDR:** výchozí limit 2 s, pak Windows resetují kartu [W3]. Proto limit 50 ms ve zvonku. Zda jde točící se jádro přerušit, dokumentace neříká.
- **Stream memory ops** (`cuStreamWaitValue32`): starší dokumentace uvádí zapnutí jen na Linuxu, nová o Windows mlčí [W4]. Nestavět na nich.
- **Virtuální paměť CUDA:** API má podporu Windows handlů a růst bez kopírování; WDDM výslovně nezmiňuje [W5]. Ověřit dotazem na zařízení, náhradou je KV po segmentech.

### Proč má qwen4_fast tady krok 31–35 ms místo 14 ms
| Příčina | Podklad | Protiopatření |
|---|---|---|
| Slabší karta: paměť 256 proti 448 GB/s, 24 proti 46 SM, PCIe x8 proti x16 | [V] samotné škálování 14 ms dává **24–27 ms** | jen účinnější jádra |
| Čekání na procesor skoro v každé vrstvě s výpadkem: 1 výpadek jde vždy na CPU, jinak nejméně 1 (cpu_moe_iq.hpp:2013–2020) | [K] | rychlé jádro, práce jen na P-jádrech |
| 6 vláken = 4 P + 2 E, pevné stejné díly, čeká se na nejpomalejší | [K]; se 4 vlákny krok o ~8 % kratší [M] | dynamické kousky, E-jádra mimo kritickou cestu |
| PCIe čte shader z připnuté paměti (`k_stage_uva_cold_iq`, :2147), ne copy engine | [K] | DMA |
| Cache se mění po 8 krocích (bez návrhů), odpověď začíná na 36–50 % tref | [K]+[M] | změna každý krok |
| Procesor a karta sdílejí příkon notebooku | hypotéza | změřit v E0 |

Pozor: krok tu **nesleduje úspěšnost cache** (34,8 ms při 81 %, 33,8 při 70 %). Převažuje tedy pevná část a první řádek tabulky může být ten hlavní.

## 3. Časový rozpočet
**Předpoklady:** cache 4 200 MiB (kap. 6 vychází opatrněji na ~4 000, tj. o 0,1 ms při B=1 a ~0,8 ms při B=8 víc), LRU nad skutečným záznamem expertů (zaklad2.mct), po sobě jdoucí tokeny jako dávka. T = základ + g·(B−1) + režie + Σ přes vrstvy max(0, zvonek + čekání − překrytí).

| Scénář | karta B=1 | přírůstek na token | CPU na experta | zvonek | režie |
|---|---|---|---|---|---|
| příznivý | 13,5 ms | 1,3 ms | 36 us | 15 us | 0,4 ms |
| střední | 15,5 ms | 2,0 ms | 45 us | 25 us | 0,8 ms |
| nepříznivý | 20,0 ms | 3,0 ms | 90 us | 50 us | 1,5 ms |

Kontrola: stejný model s konstantami llama.cpp (15,7 ms, 7,8 GB/s) dává 22,0 ms při cache 3 600 (měřeno ~22) a 25,7 při 2 400 (25,2); při 1 200 nadhodnocuje (33,1 proti 29,3).
Ověřuje to jen část o výpadcích. Základ karty a čas CPU ověřené **nejsou**. Spodní mez z propustnosti: B=1 čte ~2,5 GB, tj. 9,9 ms teoreticky, ~11,6 ms při dosažitelných 218 GB/s [N].

| B | různých expertů/krok | výpadků | trefa | příznivý | **střední** | nepříznivý | PCIe na pozadí |
|---|---|---|---|---|---|---|---|
| 1 | 320 | 32 | 90 % | 14,2 | **17,0** | 24,0 | 3 ms |
| 2 | 493 | 64 | 87 % | 16,0 | **19,9** | 29,1 | 7 ms |
| 4 | 759 | 127 | 83 % | 20,0 | **25,8** | 38,8 | 13 ms |
| 8 | 1 171 | 252 | 79 % | 28,2 | **37,8** | 57,7 | 26 ms |

ISTA vychází o 0–1,5 ms lépe. S cache 3 000 MiB je střední scénář 17,4 / 20,8 / 27,8 / 42,4 ms, cache tedy rozhoduje hlavně u velkých B.

**tok/s** (k času kroku přičten návrh: střední 1 / 2 / 3 ms pro B=2 / 4 / 8):

| | tokenů/krok [O] | příznivý | **střední** | nepříznivý | laťka |
|---|---|---|---|---|---|
| čeština B=1 | 1 | 70 | **59** | 42 | 44–46 (ISTA 48,4) |
| čeština B=2 | 1,4 | 83 | **67** | 46 | |
| čeština B=4 | 1,6 | 75 | **58** | 39 | |
| čeština B=8 | 2,0 | 67 | **50** | 32 | |
| kód B=4 | 3,0 | 141 | **109** | 72 | 58–61 (65,7) |
| kód B=8 | 4,5 | 151 | **111** | 73 | |

Moje subjektivní šance: porazit laťku v kódu ~80 %, v češtině ~60 %, ve **všech** řádcích ~50 %.

## 4. Předvídání tokenů
- **DFlash2** (~159 MiB na kartě) jako první: jádra jsou hotová (kernels_dflash2.cuh, 1 228 řádků), na ISTĚ dal v kódu 5,03 tokenu na krok [M].
- **Návrh z kontextu** (n-gramy, přípony): zdarma, pro opakovaný kód, úpravy souborů a JSON. Má přednost, když shoda trvá ≥ 3 tokeny.
- **MTP hlava** (~464 MiB, její experti mohou být v cache jako ostatní): až pokus. Zůstane, jen když v češtině přidá aspoň 0,25 tokenu na krok proti DFlash2. Její přijetí v češtině neznáme.
- **Volba B:** token se přidá, když `souhrnná pravděpodobnost × 1/rychlost > přírůstek času`, tj. P > ΔT(B) · (tok/ms). Ve středním scénáři je práh ~0,2–0,3. ΔT i kalibrace jistoty se průběžně měří.
  Čeština tak poběží hlavně na B=1–2, kód na 4–8. V dfl3.mct (skutečné návrhy, 3,96 tokenu na krok) je jen 82 výpadků proti 127 u po sobě jdoucích tokenů, model je tedy pro B=4 spíš přísný.
- **Návrat po odmítnutí:** ověření rekurentní stav nemění, uloží jen kompaktní přírůstky (tvar WY) a commit použije přijatou část. qwen4_fast na to má hotové grafy (`graph_commit[8]`, engine_iq.cu:710). KV se vrátí posunem délky.
- **Gramatika:** maska platí i pro návrhy, vynucené tokeny (klíče JSON) se přijmou bez modelu.

## 5. Čtení promptu
Dávka 2 048 potřebuje téměř všechny experty (horní mez [V]): 9 356 MiB mimo kartu = **785 ms na PCIe**. Dnešních ~1 650 tok/s odpovídá *součtu* přenosu a ~450–550 ms výpočtu.

| Dávka | za sebou | přenos a výpočet souběžně (teoreticky) |
|---|---|---|
| 2 048 | 1 530–1 660 | 2 600 |
| 4 096 | 2 170–2 430 | 3 700–4 550 |

Postup: dávka 4 096, dvojitý buffer s předstihem dvou skupin a DMA bez synchronizace po vrstvě. Pracovní paměť si na dlouhé čtení půjčí místo z cache a pak ho vrátí.
Cíl **2 200–2 600 tok/s** (asi 60 % teorie). Rozklad na přenos a výpočet je nepřímý (sedí i na čísla autora z RTX 3070 [N]), E0 ho musí změřit.
Engram při čtení: 4 096 tokenů = 65 tis. řádků = ~0,49 s studeně při 135 tis. IOPS, proto číst o dávku napřed; strop ~8 400 tok/s [V].
**Agentní tah:** snímek rekurentního stavu (~63 MiB, ~5 ms) na konci každé zprávy; po zprávě se pak čtou jen nové tokeny místo až ~1 024 navíc.

## 6. Paměť
| Karta, 32K, 1 slot | MiB | |
|---|---|---|
| váhy bez expertů | ~1 740 | 2 009 − 270 (lm_head) |
| KV + rekurentní stav | 425 + 63 | |
| pracovní buffery | ~350 | při dlouhém čtení si půjčí z cache |
| DFlash2 | 159 | |
| **cache expertů** | **~4 000** | při stejném součtu jako llama.cpp (3 600) |

- **Ostrá sestava Golema** (131K, 4 sloty, dnes 1 000 MiB na cache a 30/26 tok/s [M]): KV podle skutečné délky (+1,2 GB při 40K), mmproj mimo kartu (+0,9), menší buffery a lm_head (+0,6), DFlash2 (−0,16)
  → **~3 500 MiB**, při plných 131K ~2 300 [V]. Tohle je pro uživatele větší zisk než rozdíl v jádrech, a **z velké části by šel udělat i v llama.cpp**.
- **Tři patra expertů:** karta (LRU s útlumem) → RAM v půlbajtech → GGUF přes mmap. Všech 10 240 expertů v půlbajtech je 15,7 GiB, na 32 GB stroji moc těsné (při mém čtení bylo volných 8,6 GB).
  Proto nastavitelná velikost: 5 000 nejčastějších (~7,7 GiB) pokrylo 82–83 % výpadků v téže stopě (optimistické). Zbytek jde přes PCIe.
- **Engram nebrzdí:** 16 řádků na token = ~0,12 ms souběžně (1,5 ms, kdyby se četly po jednom), B=8 ~0,95 ms, většinou schované za návrh a vrstvu 0. Použít `PrefetchVirtualMemory`, které podle dokumentace posílá čtení souběžně [W6].
- **Předpovídání expertů:** z expertů předchozí vrstvy podchytí jeden odhad 22 % výpadků s přesností 20 % (pred.py). Nestojí to za to; naučený prediktor v `bel` hlásí úsporu 0,8–1 ms [N]. Není v základu.
- **4 sloty:** společný fond stránek KV; aktivní sloty se skládají do jedné dávky. Stav nečinných slotů v RAM, na disk na žádost.

## 7. Co přidat pro Golema a co nechat llama.cpp
| Funkce | Řešení |
|---|---|
| OpenAI API, streamování, nástroje | axum + tokio (v Golemu už jsou), minijinja na šablonu, vlastní parser nástrojů |
| JSON schéma | `llguidance` (Rust), průměrně < 50 us na masku podle autorů [W7]; licenci ověřit |
| Zákaz tokenů, logit bias | maska před výběrem na kartě; pozor na dvoustupňový lm_head: zakázané řádky vyřadit už v hrubém kroku |
| Rušení, strop na přemýšlení | příznak mezi kroky (≤ 40 ms), počítadlo v řízení kroku |
| KV na disk, `/slots`, `/health`, `/props`, `/metrics` | stejné tvary jako llama-server, klient Golema se nemění |
| CUDA | vlastní tenké FFI nad naším C ABI (~40 funkcí), ne velká obalová knihovna |
| Windows | crate `windows` (vlákna, mmap, I/O), `tokenizers` nebo vlastní BPE |

**llama.cpp nechat:** obrázky, embedding, reranker, LoRA, všechny ostatní modely a nouzový provoz. Oba LLM se na kartu nevejdou, obrázek tedy znamená přepnutí enginu (načítání ~15 s).
Pokud to bude vadit, později přijímat hotová vložení z mmproj; jak se obrazové tokeny chovají v engramu, nevím.

## 8. Členění a etapy
Samostatný workspace (ADR-003: inference je samostatný proces). Rozsah je odhad řádků.

| Crate | Obsah | nový kód |
|---|---|---|
| `qe-cuda` | C ABI + převzatá jádra (~15 tis. řádků) | 2 500 |
| `qe-gguf` | mapování, tensory, převod do půlbajtů | 1 500 |
| `qe-cpu` | vlákna P-jader, VNNI/AVX2 | 2 000 |
| `qe-cache` | tři patra, politika, simulátor nad .mct | 1 200 |
| `qe-ple` | engram | 600 |
| `qe-core` | krok, předvídání, KV, sloty, snímky | 4 500 |
| `qe-text` | tokenizer, šablona, gramatika, nástroje | 2 500 |
| `qe-server` | HTTP | 2 500 |
| `qe-bench` | rychlost, KLD, rozpočet | 1 500 |

| Etapa | Obsah | Hotovo, když | **Zastavit, když** |
|---|---|---|---|
| **E0 Měření** (~800 ř.) | vestavěný profil qwen4_fast (T=1, T=8, návrh, commit; engine_iq.cu:3064–3075), zvonek, DMA vedle grafu, VNNI jádro, souběh CPU + karta, dotazy na vlastnosti zařízení | známe všechny konstanty z kap. 3 | karta B=1 bez výpadků > 21 ms a nelze určit jádra, která to stáhnou; nebo CPU > 90 us na experta |
| **E1 Knihovna** | C ABI, B=1, greedy, shoda s llama.cpp | stejné první místo ≥ 99 %, KLD ≤ 0,01; čeština ≥ 48 | < 42 tok/s po ladění |
| **E2 CPU + cache** | půlbajty, tři patra, DMA na pozadí | čeština ≥ 54 (Q2 i ISTA) | < 49 tok/s: neporáží llama.cpp s ISTOU |
| **E3 Předvídání** | DFlash2, n-gramy, volba B, pokus s MTP | kód ≥ 80, čeština není horší než E2 | kód < 66 |
| **E4 Čtení** | dávka 4 096, souběh, snímky stavu | 25K ≥ 2 200 tok/s, první token tahu ≤ 1,5 s | < 1 830: ponechat převzaté čtení |
| **E5 Server** | API, gramatika, sloty, rušení, KV na disk | kontraktní testy klienta a 40 úloh Golema bez zhoršení úspěšnosti | úspěšnost klesne mimo rozptyl |
| **E6 Ostrý provoz** | 131K, 4 sloty, souběh s prací uživatele | ≥ 1,5× dnešních 30/26 tok/s | zisk proti upravenému llama.cpp < 1,2× |

Když se projekt zastaví po E0–E2, zbyde použitelné VNNI jádro, simulátor cache a změřené meze; obojí jde nabídnout do llama.cpp.

## 9. Tři největší slabiny
1. **Základ karty může být 24–27 ms, ne 15,5.** Tolik dává přepočet autorových 14 ms na naši kartu a odpovídá to tomu, že krok nereaguje na úspěšnost cache. Pak čeština **prohraje** a pomůže jen přepsat jádra podle ggml.
   *Vyvrátí/potvrdí:* E0, krok T=1 se všemi experty v cache, rozpad po jádrech, vedle llama.cpp za stejných podmínek.
2. **Čeština má malou rezervu.** Přijetí návrhů je nízké (llama.cpp 1,38–1,46, qwen4_fast 1,6–2,0 tokenu na krok) a náskok stojí na odstranění výpadků (~6 z 22 ms). Lepší cache v llama.cpp by velkou část získala levněji.
   *Vyvrátí:* E2 proti llama.cpp s rychlejším (připnutým) přenosem a KV podle potřeby, stejný prompt, 5 opakování.
3. **Procesorová cesta je křehká v notebooku.** Sdílený příkon, práce uživatele na P-jádrech (qwen4_fast tu jednou spadl na polovinu), RAM 8–16 GiB navíc.
   *Vyvrátí:* E0, takt karty a čas kroku s VNNI smyčkou a bez ní, pak totéž se zatíženým prohlížečem. Pokles > 10 % znamená výpadky jen přes PCIe (B=1 asi o 3 ms horší [O]).

**Další, menší:** výsledek téhož tokenu závisí na tom, zda expert běžel na kartě, nebo na CPU, greedy text tedy nebude opakovatelný bit po bitu; `bel` navíc hlásí otevřenou chybu při obnově rekurentního stavu (RELEASE_NOTES-0.10.1.md:74), takže snímky potřebují vlastní test.
A ~19 tis. řádků nového kódu slouží **jedinému modelu**: s jeho nástupcem se velká část jader zahodí.

## Zdroje
[W1] developer.nvidia.com/blog/leveling-up-cuda-performance-on-wsl2-with-new-enhancements · [W2] forums.developer.nvidia.com/t/228235 · [W3] learn.microsoft.com/windows-hardware/drivers/display/timeout-detection-and-recovery ·
[W4] docs.nvidia.com/cuda/archive/9.2 a aktuální cuda-driver-api, group__CUDA__MEMOP · [W5] docs.nvidia.com/cuda/cuda-programming-guide, virtual-memory-management · [W6] learn.microsoft.com, PrefetchVirtualMemory · [W7] github.com/guidance-ai/llguidance
