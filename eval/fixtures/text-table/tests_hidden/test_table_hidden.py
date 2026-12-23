import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))

import pytest

from table import render


def test_basic_alignment():
    rows = [{"jmeno": "Eva", "kusy": 5}, {"jmeno": "Oldřich", "kusy": 120}]
    assert render(rows, ["jmeno", "kusy"]) == "jmeno   | kusy\n--------+-----\nEva     |    5\nOldřich |  120"


def test_no_trailing_spaces():
    out = render([{"a": "x", "b": "dlouhy"}, {"a": "y"}], ["a", "b"])
    assert out == "a | b\n--+-------\nx | dlouhy\ny |"


def test_float_bool_none():
    out = render([{"x": 3.14159, "y": True, "z": None}, {"x": -2.0, "y": False, "z": 1}], ["x", "y", "z"])
    assert out == "x     | y   | z\n------+-----+--\n 3,14 | ano |\n-2,00 | ne  | 1"


def test_truncate_cells_and_header():
    out = render([{"dlouhy nazev": "abcdefgh"}, {"dlouhy nazev": "abcde"}], ["dlouhy nazev"], width=5)
    assert out == "dlou…\n-----\nabcd…\nabcde"


def test_newline_and_unknown_keys():
    assert render([{"a": "x\ny", "zzz": 1}], ["a"]) == "a\n---\nx y"


def test_empty_rows():
    assert render([], ["id", "nazev"]) == "id | nazev\n---+------"


@pytest.mark.parametrize("args", [([], [], 5), ([], ["a"], 1)])
def test_errors(args):
    with pytest.raises(ValueError):
        render(*args)
