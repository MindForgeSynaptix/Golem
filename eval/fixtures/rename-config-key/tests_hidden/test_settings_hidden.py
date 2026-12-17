import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

import json
import warnings

import pytest

from fetcher.client import request_params
from fetcher.settings import load_file, load_settings


def test_new_key():
    with warnings.catch_warnings():
        warnings.simplefilter("error")
        s = load_settings({"url": "u", "timeout_s": 4})
    assert s.timeout_s == 4 and not hasattr(s, "timeout")


def test_old_key_still_works_with_warning():
    with pytest.warns(DeprecationWarning):
        s = load_settings({"url": "u", "timeout": 9})
    assert s.timeout_s == 9


def test_new_key_wins_without_warning():
    with warnings.catch_warnings():
        warnings.simplefilter("error")
        s = load_settings({"url": "u", "timeout": 9, "timeout_s": 2})
    assert s.timeout_s == 2


def test_default_and_file():
    assert load_settings({"url": "u"}).timeout_s == 10
    cfg = json.loads((ROOT / "config.json").read_text(encoding="utf-8"))
    assert cfg.get("timeout_s") == 30 and "timeout" not in cfg
    assert load_file(ROOT / "config.json").timeout_s == 30


def test_client_uses_new_field():
    assert request_params(load_settings({"url": "u", "timeout_s": 3}))["timeout"] == 3
