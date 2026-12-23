V souboru `duration.py` doplň funkci `parse_duration(text: str) -> int`, která převede zápis délky na
celé vteřiny.

Pravidla:

1. Zápis je jedna nebo víc částí `číslo + jednotka`. Jednotky: `d`, `h`, `min`, `s`; na velikosti písmen
   nezáleží. Mezi číslem a jednotkou i mezi částmi smí být libovolný počet mezer, ale nemusí být žádná:
   `1h30min`, `1 h 30 min`.
2. Číslo může mít desetinnou část s tečkou nebo čárkou (`1,5h`, `0.5 min`), ale jen v poslední části zápisu.
   Desetinné číslo v jiné než poslední části je chyba.
3. Jednotky musí jít od největší po nejmenší a žádná se nesmí opakovat (`30min 1h` i `1h 2h` je chyba).
4. Výsledek se zaokrouhlí na celé vteřiny, polovina nahoru (`0.5s` → `1`, `2.5s` → `3`).
5. Samotné číslo bez jednotky jsou vteřiny (`90` → `90`, `1,5` → `2`), ale jen když je v zápisu samo.
6. Mezery na začátku a na konci nevadí. Cokoli jiného (prázdný text, záporné číslo, neznámá jednotka,
   zbylé znaky) je chyba.

Každá chyba vyhodí `ValueError`.

Jen standardní knihovna Pythonu. Rozhraní funkce neměň. Přidej i vlastní testy do `test_duration.py`
(spustitelné přes `python -m pytest`).
