import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

import pytest

from cache import LRUCache


def test_basic_eviction_order():
    c = LRUCache(2)
    c.put("a", 1)
    c.put("b", 2)
    assert c.get("a") == 1          # a je teď nejnovější
    c.put("c", 3)                   # vyhodí b
    assert "b" not in c and "a" in c and "c" in c
    assert len(c) == 2


def test_update_counts_as_use_and_does_not_evict():
    c = LRUCache(2)
    c.put("a", 1)
    c.put("b", 2)
    c.put("a", 10)                  # přepsání = použití
    assert c.evictions == 0 and len(c) == 2
    c.put("c", 3)                   # vyhodí b
    assert c.get("a") == 10 and c.get("b") is None


def test_contains_does_not_touch():
    c = LRUCache(2)
    c.put("a", 1)
    c.put("b", 2)
    assert "a" in c                 # jen dotaz
    c.put("c", 3)                   # vyhodí a (nejdéle nepoužité)
    assert "a" not in c


def test_counters_and_default():
    c = LRUCache(1)
    assert c.get("x", "nic") == "nic"
    c.put("x", 1)
    assert c.get("x") == 1
    c.put("y", 2)
    assert (c.hits, c.misses, c.evictions) == (1, 1, 1)


def test_on_evict_callback():
    seen = []
    c = LRUCache(2, on_evict=lambda k, v: seen.append((k, v)))
    for i in range(5):
        c.put(i, i * i)
    assert seen == [(0, 0), (1, 1), (2, 4)]


def test_invalid_capacity():
    with pytest.raises(ValueError):
        LRUCache(0)


def test_falsy_values_are_hits():
    c = LRUCache(3)
    c.put("z", 0)
    c.put("n", None)
    assert c.get("z", 99) == 0
    assert c.get("n", 99) is None
    assert c.hits == 2 and c.misses == 0
