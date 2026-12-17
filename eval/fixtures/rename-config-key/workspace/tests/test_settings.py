from fetcher.client import request_params
from fetcher.settings import load_file, load_settings


def test_defaults():
    s = load_settings({"url": "u"})
    assert (s.timeout, s.retries) == (10, 0)


def test_config_file():
    s = load_file("config.json")
    assert s.timeout == 30 and s.retries == 3


def test_request_params():
    s = load_settings({"url": "u", "timeout": 5})
    assert request_params(s)["timeout"] == 5
