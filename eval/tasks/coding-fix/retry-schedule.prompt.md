Modul `retry.py` plánuje opakované pokusy o odeslání zprávy, ale nedělá přesně to, co má. Oprav ho tak, aby platilo
všech pět pravidel (rozhraní neměň, čas dostává v parametru `now`, sám hodiny nečte):

1. První pokus je možný hned. Po N. neúspěchu v řadě se čeká `base * 2**(N-1)` vteřin, nejvýš ale `cap`.
2. Pokus je povolený od okamžiku, kdy čekání uplyne, včetně tohoto okamžiku.
3. Po `max_attempts` neúspěších v řadě se to vzdá: `next_at()` vrací `None` a `can_try()` vždy `False`.
4. Úspěch vynuluje počet neúspěchů a další pokus je možný hned, i kdyby se to předtím vzdalo.
5. Neplatné nastavení (`base <= 0`, `cap < base`, `max_attempts < 1`) vyhodí `ValueError` při vytvoření.

Existující test `test_retry.py` musí projít beze změny; přidej do něj testy na to, co jsi opravil.
