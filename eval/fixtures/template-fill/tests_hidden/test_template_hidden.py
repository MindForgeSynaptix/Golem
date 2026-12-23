import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))

import pytest

from template import fill


@pytest.mark.parametrize("t, v, want", [
    ("Ahoj {jmeno}!", {"jmeno": "Evo"}, "Ahoj Evo!"), ("{ a }+{a}", {"a": 2}, "2+2"), ("{příjmení}", {"příjmení": "Malá"}, "Malá"),
    ("{a|nic}", {}, "nic"), ("{a|nic}", {"a": None}, "nic"), ("{a|nic}", {"a": ""}, "nic"), ("{a|nic}", {"a": 0}, "0"), ("{a|nic}", {"a": False}, "False"),
    ("[{a|}]", {}, "[]"), ("[{a| x }]", {}, "[ x ]"), ("[{a}]", {"a": None}, "[]"), ("{a|b|c}", {}, "b|c"),
    ("{{a}}", {"a": 1}, "{a}"), ("{{{a}}}", {"a": 1}, "{1}"), ("{a}", {"a": "{b}"}, "{b}"), ("{a}{b}", {"a": "{b}", "b": "{{"}, "{b}{{"), ("", {}, ""),
])
def test_fill(t, v, want):
    assert fill(t, v) == want


def test_missing_key():
    with pytest.raises(KeyError) as e:
        fill("{chybi}", {})
    assert e.value.args[0] == "chybi"


@pytest.mark.parametrize("t", ["{", "a } b", "{a", "{}", "{1x}", "{a b}", "{a|x{y}", "{ }", "{-a}"])
def test_invalid(t):
    with pytest.raises(ValueError):
        fill(t, {"a": 1, "b": 2, "y": 3})
