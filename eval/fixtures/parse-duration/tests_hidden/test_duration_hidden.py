import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))

import pytest

from duration import parse_duration


@pytest.mark.parametrize("text, want", [
    ("1h30min", 5400), ("1 h  30 min", 5400), ("2D", 172800), ("1d2h3min4s", 93784), ("  45s ", 45),
    ("1,5h", 5400), ("0.5 min", 30), ("1h 1.5min", 3690), ("0.5s", 1), ("2.5s", 3), ("90", 90), ("1,5", 2), ("0s", 0),
])
def test_valid(text, want):
    assert parse_duration(text) == want


@pytest.mark.parametrize("text", ["", "   ", "30min 1h", "1h 2h", "1.5h 10min", "-5s", "5 x", "1h 30", "h", "1h,", "1..5s", "5m"])
def test_invalid(text):
    with pytest.raises(ValueError):
        parse_duration(text)
