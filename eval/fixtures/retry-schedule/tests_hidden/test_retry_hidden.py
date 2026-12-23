import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))

import pytest

from retry import Retry


def test_first_try_is_immediate():
    assert Retry().can_try(0) and Retry().can_try(123.0) and Retry().next_at() == 0


def test_doubling_and_cap():
    r = Retry(base=2, cap=10, max_attempts=9)
    waits = []
    for i in range(5):
        r.failed(100 * i)
        waits.append(r.next_at() - 100 * i)
    assert waits == [2, 4, 8, 10, 10]


def test_boundary_included():
    r = Retry(base=5)
    r.failed(10)
    assert not r.can_try(14.999)
    assert r.can_try(15)


def test_gives_up_exactly_at_limit():
    r = Retry(base=1, max_attempts=3)
    r.failed(0); r.failed(0)
    assert r.next_at() is not None
    r.failed(0)
    assert r.next_at() is None and not r.can_try(1e9)


def test_success_resets_everything():
    r = Retry(base=1, max_attempts=2)
    r.failed(5); r.failed(6)
    r.succeeded(7)
    assert r.can_try(7) and r.next_at() == 0
    r.failed(8)
    assert r.next_at() == 9


@pytest.mark.parametrize("kw", [{"base": 0}, {"base": -1}, {"base": 5, "cap": 4}, {"max_attempts": 0}])
def test_invalid(kw):
    with pytest.raises(ValueError):
        Retry(**kw)


def test_equal_cap_is_fine():
    Retry(base=4, cap=4, max_attempts=1)
