# F9 – Přesnější přepis řeči (25. 12. 2026)

Podnět: na „Goleme, řekni mi příběh“ přepis napsal „Voleme, řekněme příběh“. V chatech uživatele byly i věty
polsky („Dobrze“), azbukou („Вже ки ні“) a anglicky („Thank you to spraying“).

## Příčiny

1. Parakeet si jazyk každé věty tipuje sám z 25 jazyků a u krátkých vět se plete. Zvolit mu ho nejde.
2. Jméno „Goleme“ nezná, slyší tedy podobná slova.
3. Potlačení šumu v okně ukrajovalo souhlásky.

## Co se změnilo

| Úprava | Kde |
|---|---|
| Ve výstupní vrstvě modelu jsou v češtině sražené kousky slov s cizími písmeny (2 504 z 8 193) a polskými spřežkami | `tools/golem-voice` (`czech_joiner`), upravená kopie v `data/cache/stt` |
| Nápověda jména při hledání nejlepšího přepisu (`modified_beam_search`, „Goleme“ váha 4,5) | tamtéž (`HOTWORDS`) |
| Zbylé nesmysly („Voleme“, „Koleme“) a oslovení „Voláme, …“ se opraví na „Goleme“ | `golem-media/src/spoken.rs` (`fix_name`) |
| Potlačení šumu je vypnuté, ozvěna se odečítá dál | `apps/desktop/src/voice.ts` |

Rozbor videa (`video_look`) zůstává na původním přepisu všech jazyků.

## Měření

50 českých vět, 7 hlasů (6 ze Supertonicu, Jakub z Windows), k nim ozvěna pokoje, šum a mikrofon notebooku.
Na 20 větách se ladilo, 30 je kontrolních.

| Zkouška | Chybná slova před → po | „Goleme“ před → po |
|---|---|---|
| zhoršený zvuk, ladicí věty | 29,8 → 20,6 % | 4 → 13 z 21 |
| zhoršený zvuk, kontrolní věty | 33,1 → 27,8 % | 8 → 24 ze 30 |
| celá cesta: prohlížeč → démon → text (46 vět) | 37,2 → 29,0 % | 1 → 15 ze 17 |

Sloupec „Goleme“ v prvních dvou řádcích je bez opravy `fix_name`, ve třetím s ní. Samotné vypnutí potlačení šumu
ubralo na 46 větách asi 3–4 procentní body.

**Falešné jméno:** na 42 schválně podobných vět („Koleno mě bolí“, „Góly padly“) 3×, před úpravou 1×. S vahou 6 už
18×, proto zůstala 4,5.

**Čas:** přepis jedné věty trvá asi o 60 ms déle (128 → 190 ms).

## Co nepomohlo

- Delší seznam nápověd (řekni mi, přečti, otevři…): na ladicích větách lepší, na kontrolních ne.
- Přibrzdit všechna slova, která nejsou v českých textech Golema: rozdíl v rámci šumu.

## Meze

- Měřilo se na umělých hlasech, ne na nahrávce uživatele. Zvuk hovorů Golem neukládá.
- „řekni“ se ve špatném zvuku dál plete s „řekněme“ a krátké věty občas vyjdou anglicky.
