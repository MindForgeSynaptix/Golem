V souboru `bookings.py` doplň funkci
`free_slots(bookings: list[tuple[str, str]], opens: str, closes: str, minutes: int) -> list[tuple[str, str]]`,
která najde volná místa v rozvrhu místnosti.

Pravidla:

1. Časy jsou texty `HH:MM` (24 hodin, s úvodní nulou). Rezervace je dvojice začátek, konec; konec už do ní nepatří.
2. Rezervace přicházejí v libovolném pořadí, mohou se překrývat, být uvnitř jiné nebo ležet zčásti či celé mimo
   otevírací dobu. Seznam na vstupu neměň.
3. Rezervace, která má konec dřív než začátek, pokračuje přes půlnoc: v tomto dni obsadí čas od začátku do zavření.
   Rezervace se stejným začátkem a koncem nezabírá nic.
4. Po každé rezervaci následuje 5 minut úklidu, kdy místnost volná není. Před rezervací úklid není. Navazuje-li na
   rezervaci hned další nebo začíná-li během úklidu, úklid proběhne až po ní.
5. Vrať všechna souvislá volná místa v otevírací době dlouhá aspoň `minutes` minut jako dvojice `HH:MM`, od
   nejčasnějšího. Místo se nedělí na kusy.
6. `minutes` menší než 1 nebo `opens` ne dřív než `closes` → `ValueError`.

Jen standardní knihovna Pythonu. Rozhraní funkce neměň. Přidej i vlastní testy do `test_bookings.py`
(spustitelné přes `python -m pytest`).
