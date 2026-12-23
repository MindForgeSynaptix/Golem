import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))

import pytest

from money import format_czk

N = "\u00a0"


@pytest.mark.parametrize("amount, want", [
    ("1234.5", f"1{N}234,50{N}Kč"), ("1234", f"1{N}234,\u2013{N}Kč"), ("0", f"0,\u2013{N}Kč"), ("999", f"999,\u2013{N}Kč"),
    ("0.125", f"0,13{N}Kč"), ("-0.125", f"\u22120,13{N}Kč"), ("2.675", f"2,68{N}Kč"), ("1.005", f"1,01{N}Kč"),
    ("-7", f"\u22127,\u2013{N}Kč"), ("+0.999", f"1,\u2013{N}Kč"), ("-0.001", f"0,\u2013{N}Kč"), ("-0", f"0,\u2013{N}Kč"),
    (" 1234567.891 ", f"1{N}234{N}567,89{N}Kč"), ("999999.995", f"1{N}000{N}000,\u2013{N}Kč"), ("007.10", f"7,10{N}Kč"),
    ("123456789012345678901234567890.125", f"123{N}456{N}789{N}012{N}345{N}678{N}901{N}234{N}567{N}890,13{N}Kč"),
])
def test_format(amount, want):
    assert format_czk(amount) == want


@pytest.mark.parametrize("amount", ["", " ", "1,5", "1e3", "abc", ".5", "5.", "--1", "1 000", "1_000", "NaN"])
def test_errors(amount):
    with pytest.raises(ValueError):
        format_czk(amount)
