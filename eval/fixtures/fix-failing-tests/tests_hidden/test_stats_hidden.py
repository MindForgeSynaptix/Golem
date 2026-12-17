import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

import pytest

from minstats import mean, median, stdev, variance


def test_median_even_more():
    assert median([1, 2]) == 1.5
    assert median([10, -10, 0, 4]) == 2
    assert median([1.0, 2.0, 3.0, 100.0]) == 2.5


def test_median_odd_unchanged():
    assert median([7]) == 7 and median([3, 1, 2]) == 2


def test_sample_variance():
    assert variance([1, 2, 3, 4]) == pytest.approx(5 / 3)
    assert stdev([2, 4, 4, 4, 5, 5, 7, 9]) == pytest.approx((32 / 7) ** 0.5)


def test_errors_kept():
    with pytest.raises(ValueError):
        variance([1])
    with pytest.raises(ValueError):
        mean([])
