V souboru `cache.py` implementuj třídu `LRUCache` – cache s pevnou kapacitou, která při zaplnění
vyhazuje nejdéle nepoužitou položku.

Rozhraní:

- `LRUCache(capacity: int, on_evict=None)` – `capacity < 1` je `ValueError`. `on_evict` je volitelná
  funkce `on_evict(key, value)`, zavolaná pro každou vyhozenou položku.
- `get(key, default=None)` – vrátí hodnotu a označí položku jako právě použitou; chybí-li, vrátí
  `default`.
- `put(key, value)` – vloží nebo přepíše hodnotu (přepsání se počítá jako použití, nic se nevyhazuje).
  Když by vložením nového klíče počet položek překročil kapacitu, vyhoď nejdéle nepoužitou.
- `len(cache)` – počet položek; `key in cache` – jen dotaz, **nemění** pořadí použití.
- Čítače `hits`, `misses` (podle volání `get`) a `evictions` (počet vyhozených položek).

`get` i `put` mají mít v průměru konstantní složitost. Jen standardní knihovna. Přidej vlastní testy
do `test_cache.py` (spustitelné přes `python -m pytest`).
