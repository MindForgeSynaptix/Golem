V souboru `template.py` doplň funkci `fill(template: str, values: dict[str, object]) -> str`.

Pravidla:

1. `{jmeno}` se nahradí hodnotou `values["jmeno"]` převedenou přes `str`. Jméno začíná písmenem nebo podtržítkem a
   pokračuje písmeny, číslicemi a podtržítky (i česká písmena). Mezery uvnitř závorek kolem jména nevadí.
2. `{jmeno|text}` má náhradní text: použije se, když klíč chybí nebo je hodnota `None` nebo `""`. Náhradní text
   může být prázdný a mezery v něm se zachovají. Nula a `False` jsou normální hodnoty.
3. Bez náhradního textu je chybějící klíč chyba `KeyError` se jménem klíče; `None` se bez náhradního textu
   nahradí prázdným textem.
4. `{{` a `}}` jsou doslovné závorky `{` a `}`.
5. Vložené hodnoty se už znovu neprocházejí: hodnota `"{x}"` zůstane ve výsledku tak, jak je.
6. Neuzavřená `{`, osamocená `}` nebo neplatné jméno (`{}`, `{1x}`, `{a b}`) je `ValueError`. Náhradní text nesmí
   obsahovat `{` ani `}`, jinak také `ValueError`.

Jen standardní knihovna Pythonu. Rozhraní funkce neměň. Přidej i vlastní testy do `test_template.py`
(spustitelné přes `python -m pytest`).
