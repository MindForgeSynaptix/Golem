V souboru `table.py` doplň funkci `render(rows: list[dict], columns: list[str], width: int = 20) -> str`, která
z řádků udělá textovou tabulku.

Pravidla:

1. První řádek jsou názvy sloupců v pořadí `columns`, druhý oddělovač z pomlček `-`, pak data. Sloupce odděluje
   ` | `, v řádku s pomlčkami `-+-`.
2. Šířka sloupce = nejdelší buňka včetně názvu, nejvýš `width` znaků. Delší text (i název) zkrať na `width` znaků
   tak, že poslední z nich je `…`.
3. Čísla (`int`, `float`) zarovnej doprava, všechno ostatní včetně názvů sloupců doleva. `bool` není číslo: piš
   `ano`/`ne`.
4. `float` piš na dvě desetinná místa s čárkou (`3.14159` → `3,14`).
5. Chybějící klíč nebo `None` je prázdná buňka. Klíče, které nejsou v `columns`, ignoruj.
6. Znak nového řádku v textu nahraď mezerou.
7. Na konci řádků nesmí být žádné mezery a na konci výsledku žádný nový řádek.
8. Prázdný seznam `rows` → jen názvy sloupců a oddělovač. Prázdné `columns` nebo `width` menší než 2 → `ValueError`.

Jen standardní knihovna Pythonu. Rozhraní funkce neměň. Přidej i vlastní testy do `test_table.py`
(spustitelné přes `python -m pytest`).
