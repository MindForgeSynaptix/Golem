Tohle je malá aplikace pro seznam úkolů na příkazové řádce (git repozitář). Přidej do ní příkaz `done`:

- `python -m todo done <id>` označí úkol s daným číslem jako hotový a vypíše `Hotovo: <text úkolu>`.
- Neexistující číslo: vypiš chybu na stderr a skonči s návratovým kódem 1 (nic neměň).
- `python -m todo list` u hotových úkolů ukazuje `[x]` místo `[ ]` (formát řádku jinak zůstává).
- Hotový stav se musí uložit do souboru se seznamem jako ostatní data.

Doplň test nového příkazu do `tests/`, zmínku o `done` do `README.md`, ověř, že `python -m pytest`
projde, a vše commitni. Zpráva commitu musí začínat `feat:`.
