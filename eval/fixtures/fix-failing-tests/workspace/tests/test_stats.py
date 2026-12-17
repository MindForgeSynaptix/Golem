import math

import pytest

from minstats import mean, median, stdev, variance


def test_mean():
    assert mean([1, 2, 3, 4]) == 2.5


def test_median_odd():
    assert median([5, 1, 3]) == 3


def test_median_even():
    assert median([4, 1, 3, 2]) == 2.5


def test_variance_is_sample_variance():
    assert variance([2, 4, 4, 4, 5, 5, 7, 9]) == pytest.approx(32 / 7)


def test_stdev():
    assert stdev([1, 3]) == pytest.approx(math.sqrt(2))


def test_empty():
    with pytest.raises(ValueError):
        median([])
