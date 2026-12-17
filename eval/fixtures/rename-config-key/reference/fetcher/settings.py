"""Načtení konfigurace."""
import json
import warnings
from dataclasses import dataclass
from pathlib import Path


@dataclass
class Settings:
    url: str
    timeout_s: float = 10
    retries: int = 0


def load_settings(data: dict) -> Settings:
    if "timeout_s" in data:
        timeout_s = data["timeout_s"]
    elif "timeout" in data:
        warnings.warn("klíč 'timeout' je zastaralý, použij 'timeout_s'", DeprecationWarning, stacklevel=2)
        timeout_s = data["timeout"]
    else:
        timeout_s = 10
    return Settings(url=data["url"], timeout_s=float(timeout_s), retries=int(data.get("retries", 0)))


def load_file(path: str | Path = "config.json") -> Settings:
    return load_settings(json.loads(Path(path).read_text(encoding="utf-8")))
