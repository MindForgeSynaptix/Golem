from retry import Retry


def test_waits_after_failure():
    r = Retry(base=10)
    r.failed(100)
    assert not r.can_try(101)
