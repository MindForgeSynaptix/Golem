Napiš program `wordfreq.py` pro příkazovou řádku, který spočítá nejčastější slova v textovém souboru.

Použití: `python wordfreq.py SOUBOR [--top N] [--min-len M]`

- Soubor je v UTF-8. Slovo je souvislý úsek písmen (i českých: `čeština`, `Řehoř`), číslice a
  podtržítko slova oddělují. Velikost písmen se nerozlišuje – počítej a vypisuj malými písmeny.
- `--min-len M` (výchozí 1): slova kratší než `M` znaků se nepočítají.
- `--top N` (výchozí 10): vypiš nejvýš `N` nejčastějších slov.
- Výstup: jeden řádek na slovo ve tvaru `slovo<TAB>počet`, seřazeno podle počtu sestupně, při
  shodě podle slova vzestupně (běžné porovnání řetězců v Pythonu). Nic jiného nevypisuj.
- Neexistující soubor: krátká chybová zpráva na stderr a návratový kód 2.

Jen standardní knihovna. Logiku dej do funkce `count_words(text: str, min_len: int = 1) -> list[tuple[str, int]]`
(vrací všechna slova už seřazená), kterou program použije. Přidej vlastní testy do `test_wordfreq.py`
(spustitelné přes `python -m pytest`).
