Projekt v pracovní složce je malý program na evidenci knih (`python -m knihy list`). Přidej do příkazu `list` řazení:

- `--sort title` seřadí podle názvu bez ohledu na velikost písmen, `--sort year` podle roku. Bez `--sort` zůstane
  pořadí ze souboru. Knihy, které jsou si při řazení rovny, si nechají pořadí ze souboru.
- `--desc` obrátí směr řazení; rovné knihy si i tak nechají pořadí ze souboru. Bez `--sort` vypíše `--desc` soubor
  od konce.
- `--author` funguje dál a jde s řazením kombinovat.
- Do tabulky příkazů v `README.md` doplň řádek pro `--sort` a řádek pro `--desc`.
- K testům v `tests/` přidej testy nového chování; všechny musí projít (`python -m pytest`).

Hotovou práci commitni jedním commitem se zprávou začínající `feat:`. V repozitáři nesmí zůstat žádné necommitnuté
změny ani pomocné soubory.
