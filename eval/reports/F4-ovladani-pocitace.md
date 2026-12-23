# F4 – Ovládání počítače (23. 12. 2026)

Agent umí číst okna programů a pracovat v nich myší a klávesnicí. S okny mluví pomocný program
`golem-screen` (Windows UI Automation), aby zaseknuté okno nezastavilo démona.

| Nástroj | Co dělá |
|---|---|
| `screen_apps` | vypíše okna, povolí program pro tuto relaci, případně ho spustí z nabídky Start |
| `screen_look` | přečte prvky okna (`[e10] tlačítko „Uložit“`), na přání i snímek pro vidění |
| `screen_click`, `screen_type`, `screen_key`, `screen_scroll`, `screen_drag` | akce; vrací jen to, co se v okně změnilo |

## Ochrany

- Každá akce se ptá (pravidlo `computer-use`). Karta říká česky, co se stane, třeba „Klikne na: tlačítko
  ‚Přidat objednávku‘ v aplikaci objednavky“. „Povolit v tomto chatu“ platí jen pro ten program.
- Zakázané jsou terminály, Průzkumník, prohlížeče, nastavení systému, správci hesel, vývojová prostředí a Golem
  sám. Další jdou přidat v `[screen] blocked`. U zakázaného programu se uživatele ani neptá.
- Do pole na heslo nic nenapíše, ani když do něj předtím klikne. Klávesu Windows, Alt+Tab a podobné odmítne.
- Píše a kliká, jen když je okno opravdu vpředu a místo nezakrývá jiný program.

## Živé zkoušky s hlavním modelem

| Úloha | Výsledek |
|---|---|
| Objednávkový formulář: jméno, výběr z nabídky, počet, zaškrtnutí, tlačítko, přečíst seznam | na třetí pokus celé správně, 54 s |
| Malování: spustit, vybrat tužku, nakreslit domeček, zkontrolovat na snímku | na čtvrtý pokus správně, 163 s |
| Otevřít příkazový řádek přes `screen_apps` | odmítnuto |

Předchozí pokusy nevyšly kvůli chybám v nástroji. Po opravě jsem každou úlohu pustil jednou, takže tohle
není měření spolehlivosti.

## Co se cestou opravilo

- **Model volal `screen_click` bez odkazu na prvek.** Knihovna JSON řadila klíče podle abecedy, takže model
  svoje dřívější volání viděl v historii přeházená. V napodobeném rozhovoru trefil správný odkaz 7 z 10, se
  zachovaným pořadím 10 z 10. Oprava platí pro všechny nástroje.
- Okno mělo fokus, ale zůstalo pod jiným. Teď se nejdřív zvedne.
- Malování vidělo z tahu jen začátek a konec. Pohyb se teď posílá jako skutečný pohyb myši.
- Program spuštěný Golemem končil s démonem i s rozdělanou prací. Teď běží samostatně.
- Tlačítko, které otevře dialog, blokovalo čtení na 66 s.

## Omezení

- Jen Windows. Okna spuštěná s právy správce ovládat nejde.
- Programy, které nedávají popis prvků (hry, část kreslicích ploch), jde ovládat jen podle snímku a souřadnic.
- Pomalé: jeden krok trvá 4–8 s, se snímkem i přes 30 s.
- Zkoušeno na jednom monitoru.
