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

## Omezení

- **Třídič zatím nic neřídí.** Je natrénovaný a změřený, do agenta zapojený není. Hlavní model je přesnější,
  specialista je 5× rychlejší a nezabírá ho.
- Data psal i kontroloval hlavní model, na jeho systematické chyby se tak nepřijde. Měřicí sadu psal Claude, ne uživatel.
- DPO je vyzkoušené jen technicky na miniaturním modelu. GRPO, Optuna, multi-LoRA, drafter a REAP hotové nejsou.
- **Qwen4 na cloudu se nedělal**, potřebuje pronajatou GPU a účet uživatele. Tahle část akceptace F7 zůstává otevřená.
