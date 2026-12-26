# F7 – Trenažér malých modelů (23. 12. 2026)

Lokální část: malý specialista od popisu přes data a trénink až po změřený model. Ovládání `golem train` nebo
obrazovka **Trénink**, popis v [docs/09 kap. 9](../../docs/09_TRENAZER.md).

## Zkouška: třídič požadavků `router`

Rozhodne, čeho se požadavek týká: povídání, kód, soubory, web, média, počítač, paměť, plánování.
Základ Qwen3-0.6B (Apache-2.0), měření na 96 ručně psaných větách, které při učení neviděl.

| Model | Správně | Čas na rozhodnutí |
|---|---|---|
| původní Qwen3-0.6B | 20 z 96 (21 %) | 258 ms |
| **dotrénovaný** | **85 z 96 (89 %)** | 222 ms |
| hlavní model Qwen4-35B | 93 z 96 (97 %) | 1 056 ms |

Rozdíl proti původnímu je **+68 p. b., 95% interval +57 až +77**. Cíl byl aspoň +10, takže **akceptace lokální
části je splněná**. Všichni dostali stejné zadání a směli odpovědět jen názvem kategorie; oba malé modely běžely
na procesoru ve stejné kvantizaci. Nejslabší druh je plánování (8 z 12): „Připomeň mi zítra zavolat“ si plete
s jinými druhy.

## Průběh

| Krok | Výsledek | Čas |
|---|---|---|
| data od hlavního modelu | 1 253 příkladů, použito 792 + 88 kontrolních | 91 min |
| – vyřazeno | 8 kopií, 6 podobných měřicí sadě, 22 sporných | |
| trénink (LoRA r 16) | 144 ze 196 kroků, zastaven sám, nejlepší byl krok 72 | 6 min |
| převod do GGUF Q8 | 639 MB | 0,5 min |

VRAM: odhad 4 215 MiB, skutečnost 4 048 MiB. Hlavní model se po dobu tréninku odložil a pak se sám vrátil.

## Co se cestou opravilo

- Transformers si při načtení modelu stahoval z Hugging Face cizí spustitelný kód (hub kernels). Je to vypnuté.
- Základní model se stahuje před půjčením grafiky, ne až po něm. Poprvé kvůli tomu hlavní model čekal 9 minut.

## Kvalita vět (26. 12. 2026)

Sada, kterou si uživatel nechal vyrobit s modelem ISTA, měla při ručním čtení 290 vadných vět z 880: útržky,
useknuté věty, cizí a vymyšlená slova. V povídání nebyl jediný pozdrav.

| Příčina | Oprava |
|---|---|
| rovná uvozovka v textu ukončila řetězec v JSON a z jedné zprávy byly dvě | zprávy se píšou po řádcích |
| profil `fast` má pokutu za opakování 1,5, ta vytlačuje česká slova | profil `write` bez pokuty |
| jen styly, žádná témata | osm témat na kategorii (`[topics]`) |
| nikdo nekontroloval pravopis a smysl | model po sobě opravuje, útržky vyřazuje program, nesmysly slepá kontrola |

Nová sada `router-21434401` vznikla za 30 minut: 1 276 příkladů, vyřazeno 3 útržky, 3 podobné měřicí sadě
a 43 sporných nebo vadných. Rozseknuté věty zmizely, **čeština modelu ale čistá není**: při čtení jsem přepsal
312 z 880 vět (překlepy, tvary slov, nesmysly, ale i jen kostrbaté věty). Model vlastní chyby spolehlivě nepozná.
Sadu z tlačítka je proto dobré před tréninkem přečíst. Na opravené sadě se zatím netrénovalo.

## Omezení

- **Třídič nic neřídí a do agenta se nezapojí.** Hlavní model je přesnější a úspora by byla malá
  ([F3-blok11](F3-blok11.md)).
- Data psal i kontroloval hlavní model, na jeho systematické chyby se tak nepřijde. Měřicí sadu psal Claude, ne uživatel.
- DPO je vyzkoušené jen technicky na miniaturním modelu. GRPO, Optuna, multi-LoRA, drafter a REAP hotové nejsou.
- **Qwen4 na cloudu se nedělal**, potřebuje pronajatou GPU a účet uživatele. Tahle část akceptace F7 zůstává otevřená.
