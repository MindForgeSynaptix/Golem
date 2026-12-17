"""Načtení konfigurace."""
import json
from dataclasses import dataclass
from pathlib import Path


@dataclass
class Settings:
    url: str
    timeout: float = 10
    retries: int = 0


def load_settings(data: dict) -> Settings:
    return Settings(url=data["url"], timeout=float(data.get("timeout", 10)), retries=int(data.get("retries", 0)))


def load_file(path: str | Path = "config.json") -> Settings:
    return load_settings(json.loads(Path(path).read_text(encoding="utf-8")))
