# F5 – Učení dovedností (23. 12. 2026)

Golem umí z dokumentace napsat dovednost, sám si na ni vymyslet úlohy a změřit, jestli mu pomáhá. Ovládání
`golem skill learn` nebo obrazovka **Dovednosti**, popis v [docs/08](../../docs/08_SKILLY_CTX2SKILL.md).

## Výsledek

| Dovednost | Podklad | S dovedností | Bez ní | Rozdíl [95% interval] | Učení |
|---|---|---|---|---|---|
| `sd-cli` | 9 kB, návod k sd-cli | 29 z 30 | 3 z 30 | **+87 p. b. [+73, +97]** | 75 min |
| `tauri-opravneni` | 35 kB, tři stránky o Tauri 2 | 25 z 30 | 16 z 30 | **+30 p. b. [+10, +50]** | 108 min |
| `llama-server` | 141 kB, README serveru | 14 z 30 | 7 z 30 | **+23 p. b. [+10, +40]** | 140 min |

Akceptace F5 chtěla tři vygenerované dovednosti s prokázaným přínosem (interval nad nulou). **Je splněná.**
Všechny tři čekají v `data/skills-generated` na schválení uživatelem.

Úlohy v měření vznikly předem z podkladu a učení je nevidělo. Řešitel podklad také nevidí, dostane jen
dovednost, nebo nic. Přínos Tauri vyšel ve třech nezávislých měřeních: +33, +33 a +30 p. b.

## Co ukázalo živé použití

Čísla nestačila. Na otázku, jak v Tauri povolit příkaz jen jednomu oknu, Golem s naučenou dovedností napoprvé
odpověděl špatně. Našly se tři chyby:

1. **Dovednost schválená za běhu nešla v otevřené relaci načíst.** Opraveno, nástroj `skill` se podívá na disk.
2. **Kontrola proti podkladu zahodila správnou půlku věty.** Jeden krok ze dvou v dovednosti chyběl. Pokyn pro
   kontrolu teď říká, ať mění jen to, čemu podklad odporuje; nová kontrola už správnou větu nechala být.
3. **Chyběla ukázka kódu**, a tak si Golem název funkce vymyslel.

Větu v `tauri-opravneni` jsem opravil ručně podle zdrojového kódu Tauri a dokumentace. Potom byla odpověď celá
správná. Ukázka kódu přibyla až po posledním měření (+30 p. b.).

## Kontrola proti podkladu

Každý řádek hotové dovednosti se porovná s podkladem. Oprava se přijme, jen když citovaná věta v podkladu opravdu
je a oprava nepřidává neznámý název. Opraveno bylo 2 + 3 + 1 řádků. Názvy, které v podkladu nejsou, vyřazuje
ještě předtím samostatný filtr.

## Učení z vlastní práce (Trace2Skill)

Z osmi záznamů programovacích úloh (4 neúspěšné, 4 úspěšné) vzniklo 12 obecných lekcí. Měřilo se na úloze `slugify`,
která v učení nebyla: s lekcemi prošel 1 pokus ze 4, bez nich 0 ze 4. **Přínos doložený není**, dovednost proto
k ničemu nedoporučuji a v projektu není. Všech sedm neúspěchů mělo tutéž příčinu:
zkrácení textu přesně na konci slova. To je skutečná slabina, kterou lekce z jiných úloh nepopisují.

## Omezení

- **Úlohy píše i hodnotí tentýž model**, který je řeší. Měří se hlavně znalost podkladu, ne celá práce v projektu.
- **Velký podklad se do dovednosti nevejde.** U llama-serveru prošla i s dovedností jen necelá polovina úloh.
  Učení na to teď upozorní, když je podklad víc než 6× větší než dovednost; takový patří do dokumentů.
- S oficiálními implementacemi Ctx2Skill a Trace2Skill se porovnání nedělalo.
