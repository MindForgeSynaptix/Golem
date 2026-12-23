V souboru `money.py` doplň funkci `format_czk(amount: str) -> str`, která z čísla zapsaného textem udělá částku
na českou fakturu.

Pravidla:

1. Vstup je desítkové číslo s tečkou, volitelně se znaménkem: `1234.5`, `-7`, `+0.999`. Mezery okolo nevadí.
   Cokoli jiného (`""`, `1,5`, `1e3`, `abc`, `.5`, `5.`) je chyba → `ValueError`.
2. Zaokrouhli na dvě desetinná místa, polovina se zaokrouhluje od nuly (`0.125` → `0,13`, `-0.125` → `-0,13`).
   Počítej přesně i pro čísla s mnoha číslicemi (nepoužívej `float`).
3. Desetinný oddělovač je čárka. Celou část rozděl po třech číslicích pevnou mezerou (U+00A0).
4. Celé částky se píšou s pomlčkou místo haléřů: `1234` → `1 234,– Kč` (pomlčka U+2013). Rozhoduje hodnota po
   zaokrouhlení.
5. Před `Kč` je pevná mezera (U+00A0).
6. Záporné částky začínají znakem minus U+2212, ne spojovníkem. Nula nikdy znaménko nemá, ani když vznikla
   zaokrouhlením záporného čísla.

Jen standardní knihovna Pythonu. Rozhraní funkce neměň. Přidej i vlastní testy do `test_money.py`
(spustitelné přes `python -m pytest`).
