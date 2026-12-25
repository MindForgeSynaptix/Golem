# 18 – Vlastní engine pro Golema: návrh a postup

Stav 25. 12. 2026: **návrh je odložený.** Etapa E1 ukázala, že většinu zisku dá nová llama.cpp (kap. 6.1), a Golem na ni od verze 1.3.0
přešel ([ADR-021](ADR.md), kap. 10). Vlastní engine v Golemovi není. Kapitoly 1–5 popisují stav před E1.
Měření: [F8-profil-enginu](../eval/reports/F8-profil-enginu.md) a [E1, nová llama.cpp](../eval/reports/F8-nova-llamacpp.md). Návrhy tří agentů, ze kterých vychází:
[úprava llama.cpp](podklady/engine-A-llamacpp.md), [vlastní engine v Rustu](podklady/engine-B-rust.md),
[oponent](podklady/engine-C-oponent.md). Značky: **[M]** změřeno u nás, **[V]** výpočet, **[O]** odhad, **[A]** tvrzení autora.

## 1. Závěr

**Ano, engine, který porazí llama.cpp i qwen4_fast, je na tomhle počítači reálný.** Nemá se ale psát od nuly:

- **řízení v Rustu** (plán kroku, cache expertů, předvídání, paměť karty, server) – v něm se dnes ztrácí čas,
- **výpočetní jádra pro kartu převzatá z qwen4_fast** (Apache-2.0, CUDA C++) – jsou nejrychlejší, jaká jsme změřili,
- **llama.cpp zůstává** pro obrázky, embedding, reranker, LoRA, ostatní modely a jako záloha i kontrola správnosti.

Rust sám rychlost nepřidá, čas tráví karta. Přidá bezpečné řízení paměti a vláken, přímé napojení na Golema a server bez Pythonu.

**Nejdřív ale nová verze llama.cpp.** Od naší b13141 v ní přibylo hledání expertů uvnitř grafu karty (PR 33963, 34577) a využití
výpočetního bufferu jako cache (PR 33473). Může posunout laťku tak, že se vlastní engine nevyplatí. Změřit ji je levnější než cokoli jiného.

## 2. Co ukázalo měření

| | llama.cpp | qwen4_fast | co z toho plyne |
|---|---|---|---|
| krok bez výpadků (ISTA / Q2) | asi 19–22 ms | **14,0 / 16,3 ms** [M] | vzít jádra z qwen4_fast |
| výměna expertů v cache | **po každém kroku** | po 8 krocích | řídit cache jako llama.cpp |
| chybějící expert | přes PCIe | dělí se s procesorem; na notebooku škodí | posílat vše přes PCIe |
| předvídání česky | **MTP: 66 % přijatých** [M] | DFlash2: 1,5–2,0 tokenu na krok, zdržuje | česky MTP |
| předvídání v kódu | MTP: 93 % přijatých, +21 až +27 % [M] | **DFlash2: 3,3–5 tokenů na krok** [M] | kód DFlash2 |
| čtení 25K | 1 255 tok/s | **1 650–1 827** [M] | vzít čtení z qwen4_fast |
| funkce pro Golema | **všechny** | bez JSON schématu, zákazu tokenů, obrázků a souběhu | dopsat v Rustu |

Že to jde spojit, už je vyzkoušené: s výpadky jen přes PCIe a výměnou po každém kroku dal qwen4_fast **48 tok/s česky** (dřív 36) a
s DFlash2 **70 v kódu** (dřív 67), s výstupem shodným token po tokenu [M].

## 3. Cíl

Stejné zadání, ISTA, kontext 8K, 1 slot; ostrá sestava zvlášť. Laťka je vždy lepší z obou enginů **po vyladění**, ne ve výchozím stavu.

| Řádek | Laťka dnes [M] | Upravený qwen4_fast [M] | Cíl enginu | Podklad cíle |
|---|---|---|---|---|
| čeština | 50 (llama.cpp + MTP; 45–55) | 48 | **≥ 60** | kap. 5 |
| kód | 67 (qwen4_fast + DFlash2) | 70 | **≥ 85** | kap. 5 |
| čtení 25K | 1 650–1 827 (qwen4_fast) | stejné | **≥ 2 100** | kap. 4.4 |
| ostrá sestava, čeština / kód | 34,5 / 32 (llama.cpp, uvolněná karta + MTP) | neměřeno | **≥ 1,3× vyladěné llama.cpp** | kap. 4.5 |

**Co to dá uživateli:** ve 40 úlohách šlo 90 % času na psaní a 9 % na čtení [M]. Psaní 1,3× rychlejší zkrátí práci o 21 %, 1,5× o 30 %,
2× o 45 % [V]. Dvojnásobná rychlost čtení dlouhých promptů ušetří asi 1 %, proto je čtení až na konci.

## 4. Architektura

```
 Golem (Rust)  ── HTTP, stejné tvary jako llama-server ──┐
                                                          ▼
 golem-engine (samostatný proces, ADR-003)
 ┌──────────────────────────── Rust ─────────────────────────────┐
 │ ge-server   API, streamování, sloty, rušení, metriky           │
 │ ge-text     tokenizer, šablona, nástroje, JSON schéma, zákazy  │
 │ ge-core     krok, volba předvídání, KV, návrat rekurentního    │
 │             stavu, rozpočet paměti karty                       │
 │ ge-cache    které experty jsou na kartě, výměna po kroku       │
 │ ge-ple      engram tabulka, čtení řádků předem                 │
 │ ge-gguf     čtení našich GGUF beze změny formátu               │
 └───────────────┬────────────────────────────────────────────────┘
                 │ úzké C rozhraní (asi 40 funkcí), chyby se vracejí, proces nekončí
 ┌───────────────▼──────────── CUDA C++ ──────────────────────────┐
 │ ge-cuda     jádra z qwen4_fast: krok 1–8 tokenů, čtení, DFlash2 │
 │             + nově MTP hlava, bez vlastního řízení              │
 └────────────────────────────────────────────────────────────────┘
 llama.cpp vedle: obrázky, embedding, reranker, LoRA, jiné modely, záloha
```

Samostatný workspace mimo hlavní crates, aby Golem nepotřeboval CUDA k překladu. V `golem-llm` přibude `BackendKind` se schopnostmi
(`BackendCaps`) stejně jako u Straty. Co engine neumí, pošle Golem do llama.cpp.

### 4.1 Cache expertů
- Výměna **po každém kroku**, pravidlo LRU s krátkým útlumem. Chytřejší pravidlo nemá smysl: LRU 88,3 %, nejlepší LFU 88,4 % [M].
- Chybějící expert se pošle **jednou**: rovnou do svého místa v cache, a z něj se počítá. Dnes se přenáší dvakrát (pro výpočet a pak do cache).
- Během přenosu karta počítá experty, které už má.
- **Pravidlo bezpečnosti:** místo v cache se smí přepsat, až když karta potvrdí, že krok, který ho používá, skončil. Porušení se na pohled
  nepozná, viz [profil](../eval/reports/F8-profil-enginu.md). V Rustu to má hlídat typ: zápis do místa vyžaduje doklad o dokončení.
- Procesor chybějící experty **nepočítá**. Vrátit se k tomu lze, jen když samostatný test ukáže zisk v ostré sestavě s malou cache.

### 4.2 Předvídání podle textu
| Text | Návrhy | Proč |
|---|---|---|
| čeština a běžná próza | MTP, 1 token | přijato 66 % [M] |
| kód, volání nástrojů | DFlash2, až 8 tokenů | 3,3–5 tokenů na krok [M] |
| opisování (úpravy souborů, JSON) | shoda s kontextem | návrhy zdarma; přínos u nás nezměřený |
| nic z toho se nevyplácí | vypnuto | DFlash2 v češtině brzdí: 43,5 proti 48,5 [M] |

O způsobu nerozhoduje jazyk, ale **průběžně měřená výhodnost**: token navíc se zkusí, když pravděpodobnost přijetí krát ušetřený čas převáží
čas, který stojí. Každý způsob se po čase znovu krátce vyzkouší. Odmítnutý návrh nesmí změnit rekurentní stav, zapisuje se až přijatá část.

### 4.3 Engram tabulka
Nebrzdí: 16 řádků na token je při souběžném čtení asi 0,12 ms [V]. Zůstává na disku; řádky pro další dávku se čtou předem, protože při prvním
dlouhém čtení může chybět až několik sekund [V]. Jako zdroj návrhů použít nejde, jsou v ní vektory, ne slova.

### 4.4 Čtení promptu
Dávka 4 096 tokenů a přenos expertů další vrstvy, zatímco se počítá současná. Dnes přenos a výpočet z větší části čekají na sebe [V]. Po každé
zprávě uložit snímek rekurentního stavu (asi 63 MiB), aby se při dalším tahu nečetlo znovu až 1 024 tokenů.

### 4.5 Paměť karty
V ostré sestavě je to **největší páka**: 29/18 → 34,5/32 tok/s jen uvolněním karty a MTP [M].
- KV cache roste po kouscích podle skutečné délky rozhovoru. Plných 131K stojí 1,7 GB, běžný tah čtvrtinu.
- Velikost cache expertů se mění za běhu podle toho, kolik karty Windows zrovna dovolí. S otevřeným prohlížečem je 600 MiB rychlejší než 1 000 [M].
- Přetečení karty je tiché a drahé (čtení spadne na čtvrtinu [M]), proto se hlídá před každou velkou dávkou.
- **Připnutá paměť má strop společný pro celé Windows.** qwen4_fast jí bere 12,4 GB a jednou nejspíš kvůli tomu nenaběhl. Engine musí umět připnout jen část.

### 4.6 Napojení na Golema
Povinné: streamování, volání nástrojů, JSON schéma, zákaz tokenů, rušení, strop na přemýšlení, 4 sloty, uložení slotů na disk, `/health` a metriky.
Na schéma prověřit knihovnu `llguidance` (včetně licence). Obrázek znamená dočasné přepnutí na llama.cpp, protože oba modely se na kartu nevejdou.

## 5. Vychází to? Rozpočet kroku (ISTA, cache asi 4 GB) [V]

| | čeština, 1 token | čeština, MTP | kód, DFlash2 |
|---|---|---|---|
| výpočet na kartě | 14,0 [M] | 15 | 21 |
| návrh a potvrzení | – | 2–3,5 | 2,4 [M] |
| chybějící experti | 2–3,5 | 4–6,5 | 8–16 |
| řízení | 0,5 | 0,5 | 0,5 |
| **krok celkem** | **16,5–18 ms** | **21,5–25,5 ms** | **32–40 ms** |
| tokenů na krok | 1 | 1,66 [M] | 3,25 [M] |
| **tok/s** | **55–60** | **65–77** | **81–102** |

Počítá se s 32, 62 a 120–150 chybějícími experty po 0,104 ms; dolní mez předpokládá, že se část přenosu schová za výpočet. **Upravený
qwen4_fast je na 21 ms v češtině a 46 ms v kódu**, k cíli tedy chybí odstranit druhý přenos, počkat méně a přidat MTP. Skutečnost bývá horší než
rozpočet, proto je cíl v kap. 3 nižší.

## 6. Postup a brány

Každá etapa má číslo, při kterém se práce **zastaví**. Poměřuje se vždy s nejlepší tehdejší llama.cpp.

| Etapa | Obsah | Pokračovat, když | Zastavit, když |
|---|---|---|---|
| **E0 Měření** ✅ | hranice počítače, krok bez výpadků, předvídání, pokusná záplata | krok ≤ 21 ms | – (vyšlo 14,0 / 16,3 ms) |
| **E1 Nová laťka** ✅ | aktuální llama.cpp + MTP vedle dnešní verze, laboratorní i ostrá sestava; přijetí MTP na skutečných úlohách Golema | engine má proti ní podle kap. 5 náskok aspoň 1,2× | llama.cpp dá ≥ 60 česky a ≥ 80 v kódu: engine nestavět |
| **E2 Správnost** | qwen4_fast proti llama.cpp: shoda pravděpodobností na češtině, kódu a volání nástrojů; 40 úloh | odchylka ≤ 2× rozdíl mezi llama.cpp na kartě a na procesoru, úspěšnost úloh neklesne o víc než 2 | neprojde a chyba nejde najít |
| **E3 Jádro** | C rozhraní, `ge-core`, `ge-cache`: jeden přenos, výměna každý krok | čeština bez předvídání ≥ 54 | < 50 po ladění |
| **E4 Předvídání** | MTP v enginu, DFlash2, samočinná volba | čeština ≥ 60, kód ≥ 85 | čeština < 1,1× nebo kód < 1,1× laťky z E1 |
| **E5 Paměť** | rostoucí KV, cache měněná za běhu, 131K | ostrá sestava ≥ 1,3× llama.cpp | < 1,2× |
| **E6 Server** | API, JSON schéma, zákazy, sloty, rušení, uložení na disk | testy klienta `golem-llm` a 40 úloh projdou | úspěšnost klesne |
| **E7 Čtení** | dávka 4 096, souběžný přenos, snímky stavu | 25K ≥ 2 100 tok/s | < dnešní čtení: nechat původní |
| **E8 Nasazení** | volitelný engine v Nastavení, llama.cpp zůstává záloha | týden běžné práce bez pádu a bez chybného výstupu | – |

Rozsah: asi 12–17 tisíc řádků nového Rustu [O] a k tomu zhruba 15 tisíc řádků převzatých jader. Po E3 je hotová nejmenší použitelná věc,
po E5 se ví, jestli to Golemovi opravdu pomůže. Proto je server až po paměti.

### 6.1 Výsledek E1: nová llama.cpp laťku posunula

| Řádek | Laťka před E1 | **Laťka po E1** (llama.cpp b13710) [M] | Rozpočet enginu z kap. 5 [V] | Náskok enginu |
|---|---|---|---|---|
| čeština | 50 | **61** (MTP 1) | 65–77 | 1,07–1,26× |
| kód | 67 | **89** (DFlash2), 67 (MTP 2) | 81–102 | 0,91–1,15× |
| ostrá sestava, čeština / kód | 34,5 / 32 | **55 / 60** | cíl byl ≥ 1,3×, tedy 72 / 78 | nedoložený |
| čtení 25K | 1 775 | 1 567; qwen4_fast 1 775 | ≥ 2 100 | 1,18× |

- **Podmínka pokračování není splněná.** Náskok 1,2× vychází jen v češtině a jen na horním konci rozpočtu; skutečnost bývá horší než výpočet.
- Podmínka zastavení (60 česky a 80 v kódu) je splněná po částech: MTP dá 61 česky, DFlash2 89 v kódu, ale jedno nastavení obojí naráz nedá.
- Cíl „porazit oba enginy“ plní v psaní už nová llama.cpp: upravený qwen4_fast měl ve stejný den 51 česky a 76 v kódu.
- Levnější cesta ke zbytku: volba předvídání podle textu jako malá záplata llama.cpp (server ji má připravenou, ale vypnutou).
- K enginu se vrátit, když se vývoj llama.cpp pro Qwen4 zastaví, nebo když půjde získat aspoň 1,2× na změřené, ne vypočtené věci.

## 7. Jak měřit, aby se vítězství nedalo vyrobit

- Pevná zadání bez časové značky (čeština, kód, nástroje, přemýšlení), 400 tokenů, teplota 0. Seznam se po začátku nemění.
- Střídat A–B–B–A, aspoň 4 běhy na každé nastavení. Totéž nastavení u nás kolísá o 15–20 %, jeden běh nic neznamená.
- **Vítězství = medián aspoň +10 % a spodní mez 95% intervalu nad +5 %.** Jinak nerozhodně.
- Před každým během ověřit, že neběží jiný engine, a zapsat paměť karty, takty a volnou RAM. Zveřejnit i vyřazené běhy s důvodem.
- **Test shody po každé změně:** výstup s úpravou a bez ní token po tokenu, k tomu odmítnuté návrhy, obnovený stav a změna cache za běhu.
- Golem se z měření nesmí učit: samostatný `GOLEM_HOME`, učení vypnuté.

## 8. Rizika

| Riziko | Co s ním |
|---|---|
| **Tichá chyba výpočtu**, text vypadá dobře | test shody jako brána; už jednou zachytil poškozené váhy |
| Správnost qwen4_fast proti llama.cpp nikdo neověřil | E2, dřív než se napíše řádek enginu |
| Upstream nás předběhne | E1 hned a porovnání v každé bráně; engine smí skončit |
| Engine slouží jedinému modelu | jádra oddělená za C rozhraním; s nástupcem Qwen4 se jejich velká část zahodí |
| Údržba | llama.cpp zůstává výchozí, dokud engine neprojde E8 |
| Windows: strop připnuté paměti, přetečení karty | hlídat a couvat, viz 4.5 |
| Práce vedle na počítači | žádná vlákna napevno přibitá k jádrům |

## 9. Co jsme zvážili a zamítli

| Nápad | Proč ne |
|---|---|
| Psát celý engine od nuly | asi 15 tisíc řádků jader, která už existují a jsou rychlá |
| Přenést flact (Rust, udává 106–117 tok/s na stejné kartě) | naše soubory nepřečte, model podruhé ztrátově převádí, jen Linux, čísla neověřená; bereme nápady |
| Trvalý fork llama.cpp | denně desítky sestavení; malé záplaty nabízet upstreamu |
| Betelgeuse jako základ | jeho pevné rozložení nepřijme Q2 ani ISTA a má otevřenou chybu při obnově rekurentního stavu [A] |
| Chytřejší pravidlo cache, předpovídání expertů, pevná sada | simulace: nejvýš setiny, pevná sada je horší než LRU |
| Počítat chybějící experty na procesoru | na notebooku zpomaluje [M] |
| DFlash2 v češtině | potřebuje asi 2,5 tokenu na krok, má 1,5–2,0 [M] |

## 10. Co se udělalo bez nového enginu

Golem 1.3.0 přešel na llama.cpp b13710 (na pokyn uživatele 25. 12. 2026). Čísla jsou z plné sestavy (131K, 4 sloty), čeština / kód:

1. **Nová llama.cpp** (`config/downloads.toml`): sama o sobě 27 / 22 → 32 / 26.
2. **`load_mode = "auto"`:** s cache expertů a dost velkou RAM načte model celý, tím se zapne hledání expertů na kartě.
3. **MTP 2 a embedding na procesoru:** celkem **44 / 43** s výchozím Q2. Čtení obrázků zůstalo na kartě: na procesoru by snímek ve Full HD
   trval 67 s místo 10, za což by psaní zrychlilo jen o 6 až 20 %.
4. **ISTA místo Q2** jako výchozí model se neměnila, rozhodne uživatel: v testu 40 úloh 26/31 (Q2 dřív 25/31), v plné sestavě 50 / 50 tok/s.

## 11. Kde se porada rozešla a co rozhodlo

| Spor | Kdo co tvrdil | Rozhodlo měření |
|---|---|---|
| strop llama.cpp bez výpadků | původní výpočet 64 tok/s, oponent a A asi 50 | měli pravdu oponent a A |
| krok jader qwen4_fast na naší kartě | B počítal 15,5 ms, bál se 24–27 | 14,0 / 16,3 ms, základ enginu drží |
| výpadky na procesoru | B je chtěl jako hlavní cestu, A a oponent ne | přenos jen přes PCIe je o čtvrtinu rychlejší |
| předvídání česky | oponent: nepomůže | s DFlash2 pravda, s MTP +14 až +15 % |
| uvolnění karty v ostré sestavě | oponent čekal 36 / 34 bez MTP | 33 / 26,5; k 34,5 / 32 je potřeba i MTP |
| stavět vlastní engine | A a oponent ne, B jen etapu měření | brána pro krok splněná, rozhodne E1 |

## 12. Zdroje a licence

qwen4_fast (Apache-2.0, commit d0e0fcf), Betelgeuse (MIT), flact (MIT), llama.cpp (MIT). Převzatá jádra si ponechají text licence a
uvedení autorů, změny se označí. PR llama.cpp: [33963](https://github.com/ggml-org/llama.cpp/pull/33963),
[34577](https://github.com/ggml-org/llama.cpp/pull/34577), [33473](https://github.com/ggml-org/llama.cpp/pull/33473),
[33695](https://github.com/ggml-org/llama.cpp/pull/33695). Další odkazy jsou v podkladech.
