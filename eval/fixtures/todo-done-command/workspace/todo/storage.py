"""Uložení úkolů do JSON souboru."""
import json
import os
from pathlib import Path


def path() -> Path:
    return Path(os.environ.get("TODO_FILE", "todo.json"))


def load() -> list[dict]:
    p = path()
    if not p.exists():
        return []
    return json.loads(p.read_text(encoding="utf-8"))


def save(items: list[dict]) -> None:
    path().write_text(json.dumps(items, ensure_ascii=False, indent=2), encoding="utf-8")
