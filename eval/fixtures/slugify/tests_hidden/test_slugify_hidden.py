import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

import pytest

from textutil import slugify


def test_czech_diacritics():
    assert slugify("Žluťoučký kůň úpěl ďábelské ódy") == "zlutoucky-kun-upel-dabelske-ody"


def test_runs_and_edges():
    assert slugify("  --Hello,   World!!  ") == "hello-world"
    assert slugify("C++ & Python 3.12") == "c-python-3-12"


def test_empty():
    assert slugify("") == "n-a"
    assert slugify("!!! ??? ...") == "n-a"


def test_truncate_on_word_boundary():
    assert slugify("jedna dva tri ctyri", max_len=12) == "jedna-dva"
    assert slugify("jedna dva tri ctyri", max_len=13) == "jedna-dva-tri"
    assert slugify("jedna dva", max_len=9) == "jedna-dva"


def test_truncate_long_first_word():
    assert slugify("nejneobhospodarovavatelnejsimi lesy", max_len=10) == "nejneobhos"


def test_default_max_len():
    s = slugify("slovo " * 40)
    assert len(s) <= 60 and not s.endswith("-") and s.startswith("slovo-slovo")


def test_invalid_max_len():
    with pytest.raises(ValueError):
        slugify("abc", max_len=0)
