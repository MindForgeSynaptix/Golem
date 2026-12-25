> Podklad k [docs/18](../18_ENGINE_GOLEM.md) z porady tří agentů 25. 12. 2026 (návrh C: oponent). Neupravený text: část čísel
> pozdější měření opravila, platí docs/18. Cesty k cizím zdrojákům odpovídají pracovní složce mimo repozitář.

# C – Oponent: co je na tomhle počítači možné, co je iluze a co opravdu pomůže

Značky: **[Z]** změřeno u nás, **[C]** změřil někdo jiný (neověřeno), **[V]** výpočet, **[O]** odhad.
Výpočty: `engine/_strop.py` (výpadky cache ze záznamu expertů), `engine/_strop2.py` (meze). Nic jsem nespouštěl ani neměnil.

## 0. Závěr napřed

1. **Pro typickou práci agenta rozhoduje jen rychlost psaní.** Z 47,5 min bylo 42,7 min psaní, 4,4 min čtení a asi 0,4 min zbytek [Z, log serveru].
2. **Ostrá sestava běží na 26–30 tok/s, laboratorní na 41–46** [Z]. Tenhle rozdíl se dá zčásti vrátit nastavením, bez nového enginu.
3. **V češtině předvídání tokenů nepomůže.** S DFlash2 vychází průměrně 1,7 tokenu na krok, k vyrovnání je potřeba asi 2,5. Krátký návrh přes MTP (jeden token) vychází zhruba nastejno; u nás ho nikdo nezměřil.
4. **Nový engine může fyzicky porazit oba**, ale v češtině nejvýš o 30–40 % a jen kdyby se na Windows povedlo to, co tu zatím žádný engine nepředvedl.
5. **Laťka ve FAKTECH není spolehlivá.** Měření po 8:16 jsou asi o 15 % pomalejší a teplotou to nebylo.

## 1. Chyby a slabá místa ve FAKTECH

| Tvrzení | Co říkají surová data | Dopad |
|---|---|---|
| Základ llama.cpp 45,3–46,2 / 40,6–41,9 | Chybí třetí běh téhož nastavení, `zaklad3` v 8:34: **38,7 / 34,9** [Z] | Tatáž sestava kolísá o 15–17 %, víc než většina porovnávaných rozdílů |
| „Karta teplejší (76 °C)“ jako vysvětlení | `ngram` při 75 °C dal 46,1 / 40,7, `zaklad3` při 72,9 °C jen 38,7. Čítače tepelného škrcení ukazují dohromady 1,7 s (počítač běží od 22. 12.) [Z] | Příčina je jiná, nejspíš práce vedle (VRAM +140 MB). Teplota se čte až po testu |
| Cache 2400 a 1200 proti 3600 | Menší cache měřeny v pomalém období, 3600 v rychlém. Uvnitř pomalého: 3600 = 38,7 / 34,9, 2400 = 39,7 / 33,0, 1200 = 34,1 / 28,7 [Z] | Přínos 2400 → 3600 je 0–6 %, ne 16–25 % |
| Nepinned přenos 7,8 GB/s je brzda | Rozklad chat/kód uvnitř běhů dává 10,5–13 GB/s [V]. Pinned (`-lm none`) dal 39,7 / 35,3 proti 38,7 / 34,9 ve stejném období [Z] | „`-lm none` je horší“ neplatí, ale ani velký přínos není doložen. Přeměřit |
| Nulové výpadky = 15,7 ms = 64 tok/s | Po rozdělení na chat a kód vychází pevná část **19,4–20,7 ms**, tedy asi 50 tok/s [V] | llama.cpp ztrácí v pevné části víc, než FAKTA uvádějí |
| Laťka kód 58–61 (qwen4_fast) | Všech 9 běhů kódu: 31, 36, 40, 40, 50, 54, 61, 61, 66; **medián 50** [Z] | Laťka je výběr lepších běhů a míchá Q2 s ISTA. Přijetí kolísá 2,7–5,3 podle textu |
| Vlákna 4/8 a `--df-conf` u qwen4_fast | Jeden běh na hodnotu, na přelomu do pomalého období; `nospec` se kvůli rušení opakoval | O nastavení qwen4_fast z toho nejde nic uzavřít |
| Psaní ~36 min | Log: 92 270 tokenů za **42,7 min = 36,0 tok/s** [Z] | Psaní tvoří 90 % času, ne 76 % |
| Po zprávě se přepočítá až ~1 024 tokenů | Medián skutečně čteného přírůstku je 152 tokenů, 70 % požadavků čte pod 300 [Z] | V běžné smyčce agenta to není hlavní ztráta |
| GDDR6 256 GB/s | Nejvyšší takt paměti je 7 825 MHz, tedy 250 GB/s [Z/V]. Autor flact na stejné kartě naměřil čtení 218,6 GB/s [C] | Počítám s 218,6 |

**Značka pomalého období:** čtení krátkého promptu (50 tokenů). Do 8:12 dávalo 93–101 tok/s, později 65–87. Hodí se jako kontrola každého běhu.

**Nevysvětlené:** ISTA psala ve 40 úlohách 43,8 tok/s, Q2 jen 36,0 (rozdíl 22 %, stabilní celých 45 min) [Z]. Krátké testy ukazují 5–6 %.
Buď Q2 přetékala z karty, nebo vedle něco běželo. Je to jeden běh na model a stojí za zopakování.

## 2. Fyzikální strop

**Co se čte na krok (Q2) [Z z hlaviček GGUF]:** hustá část 2 009 MiB, experti jen 396 MiB. **Přes 80 % čtení z karty tvoří hustá část**, kterou cache expertů nijak neovlivní.
Největší kusy: `attn_qkv_gate` 495 MiB, výstupní vrstva 398 MiB, `ssm_out` 255 MiB. ISTA má hustou část 1 825 MiB.

**Kontrola stejným čipem [C]:** RTX 2000 Ada (AD107, 22 SM, 224 GB/s, 70 W) se všemi experty na kartě: krok B=1 **14,3 ms**, B=8 24,9 ms, návrh + ověření 34,3 ms.
Lepší krok bez výpadků na tomto čipu nikdo nedoložil.

**Tři hodnoty v tabulce (tok/s, Q2):**
- *mez*: hustá část + experti při 218,6 GB/s, výpadky RAM + PCIe dohromady 57 GB/s, nulová režie. Nedosažitelná.
- *PCIe*: krok z RTX 2000 Ada + výpadky přes 12,5 GB/s + cena návrhu.
- *PCIe+CPU*: totéž s výpadky 25 GB/s (CPU pomáhá).

Tokenů na krok: čeština p = 0,41, kód p = 0,81 (odpovídá naměřeným průměrům 1,70 a 4,34).

| Cache a text | | B=1 | B=2 | B=4 | B=8 |
|---|---|---|---|---|---|
| 32K, 3 600 MiB, čeština | mez | 88 | 116 | 126 | 117 |
| | PCIe / PCIe+CPU | **61 / 65** | 63 / 70 | 53 / 60 | 37 / 44 |
| 32K, 3 600 MiB, kód | mez | 89 | 149 | 216 | 234 |
| | PCIe / PCIe+CPU | 52 / 60 | 65 / 79 | **70 / 91** | 61 / 85 |
| 131K, 1 000 MiB, čeština | mez | 81 | 99 | 94 | 56 |
| | PCIe / PCIe+CPU | **43 / 52** | 40 / 52 | 30 / 41 | 14 / 22 |
| 131K, 1 000 MiB, kód | mez | 72 | 105 | 115 | 107 |
| | PCIe / PCIe+CPU | 34 / 44 | **37 / 53** | 32 / 50 | 26 / 43 |

- ISTA je o 2–10 % výš (čeština 62–71, kód 69–96 při 3 600 MiB).
- **Strop s rozumnou rezervou [V]:** 32K: čeština 60–70, kód 75–95. Ostré nastavení: čeština 43–52, kód 37–53.
- **Hodnoty jsou optimistické.** Jediný engine se sloučeným krokem, který tu běžel (qwen4_fast), potřebuje bez předvídání 31–35 ms místo mých 16–19 ms.
- Záznam má 638 kroků z jednoho rozhovoru a počítá s bezchybnými návrhy. Špatné návrhy přidají data: llama.cpp s DFlash2 nahrálo 104 (n=3) a 152 MB (n=7) na token proti 70 MB bez něj [Z/V].

**Čtení [V]:** dávka 2 048 tokenů potřebuje skoro všechny experty. Mimo kartu je asi 9,5 GB, to je 0,76 s, tedy strop ~2 700 tok/s (ub 4096: ~5 400, pak brzdí výpočet).
Hodnota 1 650–1 860 od qwen4_fast je blízko rozumnému maximu.

**Je 106–117 tok/s u flact možné? Fyzikálně ano, na naši práci to ale nepřenesete.**
- 117,5 tok/s při 2,47 tokenu na krok = 21 ms; 106,1 při 3,02 = 28,5 ms [C/V]. Moje mez pro jeho uspořádání je asi 13–16 ms, vychází tedy 1,3–1,8× nad mezí. Velmi dobré, ne nemožné.
- Jde o kód, Linux, 6 výkonných jader a RAM 66–71 GB/s (my 4 jádra a 59 GB/s). Model si navíc překóduje: většinu husté části do 4 bitů, na vrstvu 48 expertů do 4 bitů a zbytek do 2–3 bitů. Není to tedy tentýž model jako „UD-IQ4_XS“ v jeho srovnání a dopad na kvalitu Qwenu jsem doložený nenašel.
- Číslo pro češtinu ani srovnání logitů s referencí jsem v dokumentaci nenašel. U nás bych čekal kód 80–95 a češtinu 55–65 [O].

## 3. Porazit oba v každém řádku?

| Řádek | Lepší dnes | Dosažitelné | Obtížnost |
|---|---|---|---|
| Čtení 25K | 1 650–1 830 | dorovnat ano, +10 % sotva | převzít postup z qwen4_fast; llama.cpp s ub 4096 dá +19–25 % |
| Agentní tah | 12,9 s | ano | rozhoduje čtení malých přírůstků a návrat rekurentního stavu |
| Kód | medián 50, výběrově 58–61 | 70–90 | nutné předvídání, obě cesty výpadků a rychlý krok zároveň |
| **Chat česky** | 44–46 | 55–65 | **nejtěžší**: předvídání nepomůže, zbývá stlačit krok z 22 na 16–17 ms |

- **Čeština je nejtěžší**, protože nemá zkratku. Na RTX 2000 Ada bylo i v anglické próze předvídání pomalejší než bez něj (65,6 proti 69,6 tok/s při 2,25 tokenu na krok) [C].
- Vyrovnání je (34,3 + 1,2) / 14,3 = 2,5 tokenu na krok [V]. S výpadky cache ještě výš.
- **Každý řádek zvlášť je dosažitelný, všechny jedním nastavením jen s předvídáním, které se samo vypíná.** V ostrém nastavení je zisk z předvídání malý i v kódu (34 → 37, s CPU 44 → 53).
- „Každý řádek“ je navíc špatný cíl: největší důraz dává čtení 25K, které v běžné práci skoro nenastává.

## 4. Co by to uživateli ušetřilo

Rozklad běhu 40 úloh (Q2, 65K, cache 3 200) [Z]: 257 požadavků, medián čteného přírůstku 152 tokenů, medián odpovědi 173 tokenů.

| Část | Čas | Poznámka |
|---|---|---|
| Psaní | 42,7 min (90 %) | 92 270 tokenů, 36,0 tok/s |
| Čtení přírůstků do 300 tokenů | 2,1 min | 179 požadavků, jen 167 tok/s |
| Čtení 300–1 100 | 1,4 min | 401 tok/s |
| Čtení nad 1 100 | 1,0 min | tady by pomohl rychlý prefill |
| Nástroje a zbytek | ~0,4 min | |

| Zrychlení psaní | Celkem | Úspora |
|---|---|---|
| 1,3× | 37,6 min | 21 % |
| 1,5× | 33,3 min | 30 % |
| 2× | 26,2 min | 45 % |
| jen dvojnásobné čtení nad 1 100 tokenů | 47,0 min | 1 % |

V ostrém nastavení (~27 tok/s) by táž práce trvala asi 57 min psaní a 5 min čtení [V].

- **Zisk je vidět:** dlouhé přemýšlení, psaní kódu, řetězce volání nástrojů, víc agentů naráz, práce přes noc.
- **Skoro není vidět:** krátká odpověď (300 tokenů: 6,7 → 5 s, text stejně přibývá rychleji, než se čte), úlohy s pomalými nástroji, hlas (ten běží na CPU).
- **Vidět je jen jednou za relaci:** první dlouhý prompt nebo vložený dokument (25K: 21 → 14 s).
- Větší páka než engine může být **méně tokenů**: na každou z 40 úloh připadá průměrně 2 300 vygenerovaných tokenů. Kratší přemýšlení ušetří úměrně, musí se ale ověřit kvalitou.

## 5. Lákavé nápady proti datům

| Nápad | Verdikt | Důkaz |
|---|---|---|
| Chytřejší pravidlo cache | **vyvráceno** | LFU proti LRU +0,1 bodu (3 600), +0,8 (1 000), tj. nejvýš ~1 % rychlosti. I nedosažitelné optimum dá ~1,7 ms a ~4,8 ms na token. Stejný závěr má upstream (PR 31233) |
| Přednačtení expertů podle minulého tokenu | **vyvráceno** | Experti z minulého tokenu už v cache jsou; výpadky jsou z definice ti ostatní |
| Pevná sada „horkých“ expertů | **vyvráceno** | I se znalostí celého běhu 81,9 / 49,7 % proti LRU 88,3 / 65,6 % |
| Engram tabulka jako zdroj rychlosti nebo návrhů | **oslabeno** | Hašované vektory, ne počty slov: další token z ní přečíst nejde. Čte se 16 řádků na token, nejhůř ~1,5 ms, dávkově ~0,1 ms; kolik z toho opravdu ztrácíme, změřeno není |
| Předvídání v češtině | **vyvráceno** pro DFlash2, MTP neměřeno | 1,70 tokenu na krok, vyrovnání 2,5; llama.cpp s ním klesne z 45 na 24–31 |
| Předvídání v kódu | platí při velké cache | qwen4_fast 31 → 40–66; při 1 000 MiB zisk skoro zmizí |
| Experti na CPU | **otevřené** | V llama.cpp podíl 0,5 nic nepřinesl při 3 600 MiB. Při 1 000 MiB (3× víc výpadků) to nikdo nezkusil |
| Rust jako zdroj rychlosti | **iluze** | Čas je v jádrech na kartě, přenosech a AVX. Flact má pro Qwen4 14,7 tis. řádků CUDA. Golem s enginem mluví přes HTTP a ADR-003 tu režii označuje za zanedbatelnou |
| Méně synchronizací po vrstvách | **nejslibnější v kódu** | Pevná část 19,4–20,7 ms proti 14,3 ms na stejném čipu, tedy až ~5 ms (25 %). Upstream to má v plánu |
| Menší přesnost husté části | **přehlížené, rizikové** | 80 % čtení z karty. −25 % = asi −2,4 ms a +500 MiB na cache; jen s testem kvality |

**Nejlepší poměr zisku a práce: uvolnit VRAM pro cache v ostré sestavě.**

| Krok | Cache | Chat | Kód | Cena |
|---|---|---|---|---|
| Dnes | 1 000 MiB | 30,2 [Z] | 26,3 [Z] | |
| Embedding na čisté CPU (`--device none`) | ~1 950 | ~34 [V] | ~31 [V] | dotaz do paměti 190–290 ms místo 20–95 ms |
| + mmproj jen při práci s obrázkem | ~2 850 | ~36 [V] | ~34 [V] | první obrázek čeká na načtení |
| + model ISTA | ~3 000 | ~38 [V] | ~36 [V] | soubor už je na disku, kvalita 25/31 = 25/31 |

Embedding se na kartu přesunul v době, kdy tam cache expertů nebyla. Jeho 962 MiB má dnes jinou cenu. Celkem +25–40 %, tedy asi 14 min z hodiny.

## 6. Rizika

- **Údržba.** Cache expertů přišla do llama.cpp 7. 10. 2026, lepší pravidlo (+6–7 %) 6. 11., uvolňování za běhu je v otevřeném PR 34224. Vlastní engine bude tento vývoj dohánět. flact-qwen4 má 42,8 tis. řádků, jádro qwen4_fast ~12 tis. a server 3,9 tis., a to pro jediný model. ADR-015 už fork Straty odmítlo, protože tempo vydání je neudržitelné.
- **Windows/WDDM.** Podle NVIDIA ovladač ve WDDM spouštění dávkuje a každé odeslání má vysokou režii; režim HAGS to má odstranit. Zda je u nás zapnutý, nevím. Sdílená paměť (doorbell) to obchází, na našem stroji ale není změřená její nejhorší latence.
- **Přetečení VRAM je tiché.** Místo chyby spadne čtení z 1 200 na 230–460 tok/s [Z]. Engine musí hlídat rozpočet, který mu Windows přidělí (`QueryVideoMemoryInfo`), a cache za běhu zmenšit.
- **Tichá chyba výpočtu.** Betelgeuse přiznává otevřenou chybu: po ořezu a obnově rekurentního stavu se pokračování liší (rozdíl logitů až 6,29, jiný nejlepší token). Golem na obnově tohoto stavu závisí (docs/03). „0-diff“ u qwen4_fast porovnává engine jen se sebou samým.
- **Licence a původ.** qwen4_fast Apache 2.0, Betelgeuse a flact MIT: převzít lze se zachováním textu licence. U flact je účet nový a původ kódu nedoložený; brát myšlenky, ne soubory.
- **Teplo.** Maximum 86 °C při cílových 87 °C [Z]. Škrcení zatím zanedbatelné, víc práce na CPU ale ohřeje společné chlazení.
- **Sdílení počítače.** qwen4_fast přibíjí vlákna k jádrům a při práci vedle padal na polovinu. Výpočet na CPU soupeří s překladem i prohlížečem, PCIe ne.
- **Chybějící funkce.** JSON schéma, zákaz tokenů, obrázky, 4 sloty, uložení KV, strop přemýšlení, rušení. Doplnit je znamená znovu napsat velkou část llama-serveru; předvídání s gramatikou je další práce. 4 sloty mění i zisk: tři požadavky naráz dávají dnes 79 tok/s v součtu [Z].

**Test správnosti (povinný pro každou cestu):**
1. Reference: upstream llama.cpp, stejný GGUF, uložené logity (`llama-perplexity --kl-divergence-base`). Texty: čeština, kód, volání nástrojů, celkem 5–10 tis. pozic.
2. Šum: llama.cpp CUDA proti llama.cpp CPU. Kandidát smí mít nejvýš **2× tuto odchylku** v mediánu i p99 KLD a shodu nejlepšího tokenu nejvýš o 0,5 bodu horší.
3. Zvlášť měřit: čtení po dávkách; krok B=1; ověření B=2–8; návrat po odmítnutí na každé pozici; obnovu z checkpointu a ze slotu na disku; kontext pod 2 048, nad 2 048 (začíná řídká attention) a nad 32K; experta z cache, čerstvě nahraného a z CPU; změnu velikosti cache za běhu; 4 sloty naráz.
4. Kvalita: `golem eval` 31 + 9 úloh, **3 běhy**. Zastavit při poklesu o víc než 2 úlohy v průměru nebo při jediné neúspěšné bezpečnostní úloze.
5. V provozu: vzorek požadavků občas přepočítat referencí a hlídat odchylku.

## 7. Rozhodovací brána (od nejlevnějšího)

| # | Pokus | Práce | Pokračovat, když | Zastavit, když |
|---|---|---|---|---|
| 0 | Přeměřit laťku podle kap. 8, i v ostré sestavě; zjistit HAGS | půl dne | dva běhy téhož se liší do 5 % | víc než 8 %: nejdřív najít rušení, nic neporovnávat |
| 1 | Uvolnit VRAM (tabulka výše), ISTA, `--moe-cache-cpu-share 0.3/0.5` při 1 000 MiB, ub 4096 | 1 den | ostrá sestava ≥ +15 % | krok pod +5 % se vrací zpět |
| 2 | Kam mizí 20 ms: časová osa karty (Nsight Systems), běh s téměř 100% trefou | 1 den | karta nečinná ≥ 4 ms na token | pod 2 ms: cesta A nemá co získat |
| 3 | Předvídání na skutečných textech Golema: MTP n=1–3 a DFlash2, podle druhu textu | 1 den | v kódu a volání nástrojů ≥ 2,5 tokenu na krok a tvoří ≥ 40 % psaní | vážený zisk pod 10 %: předvídání vypustit |
| 4 | Prototyp na Windows: jeden CUDA graf, 40 předání karta–CPU na krok, výpočet experta na 4 jádrech | 2–3 dny | 40 předání ≤ 1,5 ms (p99 ≤ 4 ms) a CPU ≥ 25 GB/s | nad 4 ms nebo pod 15 GB/s: vlastní engine na Windows končí |
| 5 | Cesta A: méně synchronizací v llama.cpp, nejlépe jako PR | 1–2 týdny | krok bez předvídání ≤ 18,5 ms, test správnosti projde | po 2 týdnech nad 20 ms, nebo to mezitím vydá upstream |
| 6 | qwen4_fast jako druhý backend (`BackendCaps` existuje) na dlouhé kódování bez schématu | 1 týden | bez předvídání ≤ 22 ms, správnost projde, medián kódu ≥ 1,3× | nad 25 ms |
| 7 | Vlastní engine: jen dekódování, bez serveru | 3–4 týdny | v **ostré** sestavě ≥ 1,3× proti nejlepší llama.cpp po krocích 1 a 5 na vážené směsi | pod 1,3×, nebo neprojde správnost: konec |

Brána 7 se otevírá jen po splnění 3 i 4. Doby jsou lidské odhady [O].

## 8. Férový protokol měření

- **Zadání předem:** 12 pevných textů (4 čeština, 4 kód, 2 volání nástrojů, 2 přemýšlení), 400 tokenů, teplota 0, bez časové značky na začátku. Seznam se po zahájení nemění.
- **Dva režimy:** (a) volné psaní, (b) přehrání téhož předem daného textu. Druhý odstraní vliv toho, že si engine napsal lépe předvídatelný text.
- **Dvě sestavy:** 32K / 1 slot a ostrá (131K, 4 sloty, mmproj, embedding). **Hlavní je ostrá.** Stejný model a KV, obě strany vyladěné se stejným počtem pokusů.
- **Pořadí:** ABBA BAAB, nejméně 4 běhy na sestavu, každý po novém startu. Zahřátí 200 tokenů mimo měření, 60 s klidu, start při teplotě do 60 °C.
- **Kontrola běhu:** značka (prompt 50 tokenů) se smí lišit od mediánu nejvýš o 7 %, jinak se běh opakuje, **ať vyšel jakkoli**. Každou sekundu zapisovat takty, příkon, teplotu, VRAM a zátěž CPU.
- **Vážená směs:** podle skutečného provozu, 90 % psaní, 10 % čtení malých přírůstků. Čtení 25K hlásit zvlášť, bez váhy.
- **Vyhodnocení:** párový poměr po textech, medián a 95% interval (bootstrap). Vítězství = dolní mez intervalu nad +5 % **a** medián aspoň +10 %. Jinak nerozhodně.
- **Práh plyne z dat:** v klidném období 2–3 % mezi běhy bez předvídání, u kódu s předvídáním směrodatná odchylka 25 %. Jeden běh kódu tedy neříká nic.
- **Celek:** nakonec 40 úloh `golem eval` 3× střídavě; rozhoduje čas na splněnou úlohu. Zveřejnit všechny běhy včetně vyřazených a důvod.

## 9. Verdikt: co bych udělal já

1. **Hned: brána 0 a 1.** Čekám 30 → 36–38 v češtině a 26 → 34–36 v kódu bez jediného řádku enginu.
2. **Pak brána 2 a 3.** Dva dny měření řeknou, zda má smysl psát kód.
3. **Hlavní cesta: malé úpravy llama.cpp (A), nabízené upstreamu.** Cíl: krok ze 20 na 15–16 ms a cache, která se zmenší, když kartu potřebuje někdo jiný. Všechny funkce Golema zůstanou.
4. **Vedlejší cesta: qwen4_fast jako volitelný backend pro kód**, jen po bráně 6 a testu správnosti.
5. **Vlastní engine v Rustu + CUDA (B) teď ne.** Prototyp z brány 4 je levný a poctivě řekne, jestli se k tomu vrátit. Důvodem k návratu by byl naměřený náskok ≥ 1,3× v ostré sestavě, ne jazyk.

**Co by můj názor změnilo:** krok B=1 pod 16 ms s výpadky na tomhle Windows, nebo MTP, které v češtině uhodne první token aspoň v 60 % případů (pak by B=2 dalo asi +18 %).

## Zdroje

- qwen4_fast: `benchmarks/sm89/sm89_rtx2000ada_summary.txt`, `docs/BENCHMARKS.md`; flact: `README.md`, `ARCHITECTURE.md`; Betelgeuse: `RELEASE_NOTES-0.10.1.md`
- llama.cpp PR [29887](https://github.com/ggml-org/llama.cpp/pull/29887), [31233](https://github.com/ggml-org/llama.cpp/pull/31233) (i plán odstranit synchronizace po vrstvách), [34224](https://github.com/ggml-org/llama.cpp/pull/34224)
- Předvídání u MoE s experty mimo kartu: [arXiv 2610.34721](https://arxiv.org/pdf/2610.34721) (kopíruje víc dat na přijatý token; cituje práci, kde prohrálo v 7 z 8 dvojic modelů), [arXiv 2610.34440](https://arxiv.org/pdf/2610.34440)
- [NVIDIA: WDDM a HAGS](https://developer.nvidia.com/blog/leveling-up-cuda-performance-on-wsl2-with-new-enhancements), [Microsoft: QueryVideoMemoryInfo](https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_4/nf-dxgi1_4-idxgiadapter3-queryvideomemoryinfo)
- Neověřeno: oficiální text NVIDIA o přelévání VRAM do RAM (stránka odmítla přístup) a číselná latence spouštění ve WDDM
