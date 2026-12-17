V souboru `textutil.py` doplň funkci `slugify(text: str, max_len: int = 60) -> str`, která z libovolného
textu (i českého) udělá krátký identifikátor do URL.

Pravidla:

1. Odstraň diakritiku (`Žluťoučký kůň` → `zlutoucky kun`) a převeď vše na malá písmena.
2. Každý souvislý úsek znaků, které nejsou `a–z` ani `0–9`, nahraď jednou pomlčkou `-`.
   Na začátku a na konci výsledku pomlčka nebude.
3. Je-li výsledek delší než `max_len`, zkrať ho tak, aby se neusekl uprostřed slova: vezmi nejdelší
   začátek o délce nejvýš `max_len`, který končí celým slovem (před pomlčkou). Pokud už první slovo
   je delší než `max_len`, usekni ho natvrdo na `max_len` znaků.
4. Když z textu nezbude nic (prázdný text, jen interpunkce…), vrať `n-a`.
5. `max_len` menší než 1 je chyba – vyhoď `ValueError`.

Jen standardní knihovna Pythonu. Rozhraní funkce neměň. Přidej i vlastní testy do `test_textutil.py`
(spustitelné přes `python -m pytest`).
