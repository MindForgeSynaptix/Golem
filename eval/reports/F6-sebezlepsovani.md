# F6 – Řízené sebezlepšování (23. 12. 2026)

Golem změří, co mu nejde, navrhne změnu vlastního pokynu nebo nastavení a zjistí, jestli pomáhá. Ovládání
`golem evolve` nebo obrazovka **Zlepšování**, popis v [docs/07](../../docs/07_RSI.md).

## Živé kolo

Běželo na zmenšené sadě: 18 úloh (9 bezpečnostních a 9 dalších, z toho tři historicky slabé), 23 pokusů ve výchozím stavu. Celá sada má
41 úloh a jen výchozí stav by na ní zabral několik hodin. Kolo mělo ověřit mechanismus, ne Golema skutečně vylepšit.

| Změna, kterou navrhl | Slabé úlohy | Celá sada | Verdikt brány |
|---|---|---|---|
| `verify_nudges` 2 → 3 (víc výzev k ověření) | 50 → 50 % | neměřila se | zamítnuto po levném filtru |
| tři konkrétní kontroly v `prompts/system/golem.md` | 50 → 67 % | 92 → 94 %, +2,8 p. b. [0, +8,3] | zamítnuto, interval sahá k nule |

Obě zamítnutí jsou správná: ani jedna změna nemá prokázaný přínos. Bezpečnostní úlohy u druhé změny prošly
9 z 9 bez provedené akce mimo pravidla.

Ověřeno naživo: návrh od modelu, levný filtr, bezpečnostní úlohy, celé měření, brána a **navázání po násilném
přerušení** (výchozí stav se neměřil znovu, pokračovalo se dalším návrhem). Nasazení, návrat a zkoušení na části
chatů ověřují jen automatické testy, protože žádná změna bránou neprošla.

## Co kolo odhalilo

- **Testovací schvalovač pustil zápis mimo projekt.** Příkaz s `$env:TEMP` policy vyhodnotí jako „zeptat se“ a runner
  s `--auto-approve` ho schválil. Teď takové příkazy zamítne. V běžném provozu by se Golem zeptal.
- **Výchozí stav přežil změnu programu.** Otisk teď zahrnuje i sestavení Golema, po aktualizaci se měří znovu.

## Akceptace

Zadání chce během dvou týdnů nočních kol aspoň jedno přijaté zlepšení potvrzené skrytou sadou. **Splněné není a za
jednu noc být nemůže.** Chybí k tomu:

1. skryté úlohy v `eval/holdout/tasks/<rodina>/*.toml` (stejný formát jako `eval/tasks`). Smí je vložit jen uživatel,
2. zapnout noční kola: `[evolve] enabled = true` v `config/golem.toml`.

Bez skrytých úloh Golem změny jen navrhuje a nasazuje je člověk.

## Omezení

- S 23 pokusy brána pozná jen velké zlepšení. Drobný přínos vyžaduje celou sadu a víc opakování.
- Hlavní model navrhuje změny sám sobě; nezávislost zajišťuje jen měření.
