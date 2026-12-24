"""Sdílené pomocné funkce pro skripty GOLEMu (jen standardní knihovna Pythonu 3.11+)."""

from __future__ import annotations

import json
import os
import socket
import sys
import tomllib
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CONFIG_PATH = ROOT / "config" / "golem.toml"
IS_WINDOWS = os.name == "nt"


def utf8_console() -> None:
    """Na Windows při přesměrování výstupu nepadat na znacích mimo cp1250/cp1252."""
    for stream in (sys.stdout, sys.stderr):
        try:
            stream.reconfigure(encoding="utf-8", errors="replace")
        except (AttributeError, ValueError):
            pass


def overlay(base: dict, over: dict) -> dict:
    """Přepíše jen hodnoty, které `over` uvádí (tabulky se slučují)."""
    for k, v in over.items():
        base[k] = overlay(base[k], v) if isinstance(v, dict) and isinstance(base.get(k), dict) else v
    return base


def load_config(path: Path = CONFIG_PATH) -> dict:
    """config/golem.toml, volby zvoleného modelu a navrch nepovinné místní config/local.toml."""
    with open(path, "rb") as f:
        cfg = tomllib.load(f)
    local, over = path.with_name("local.toml"), {}
    if local.is_file():
        with open(local, "rb") as f:
            over = tomllib.load(f)
    main = cfg.get("llm", {}).get("main", {})
    preset = over.get("llm", {}).get("main", {}).get("preset", main.get("preset"))
    downloads = path.with_name("downloads.toml")
    if preset and downloads.is_file():
        with open(downloads, "rb") as f:
            overlay(main, tomllib.load(f).get(preset, {}).get("launch", {}))
    overlay(cfg, over)
    return cfg


def resolve(rel: str | os.PathLike) -> Path:
    """Cesta z configu (relativní ke kořeni repa, `~` = domovská složka) → absolutní."""
    p = Path(rel).expanduser()
    return p if p.is_absolute() else (ROOT / p).resolve()


def exe(name: str) -> str:
    return f"{name}.exe" if IS_WINDOWS else name


def port_in_use(host: str, port: int) -> bool:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.settimeout(0.5)
        return s.connect_ex((host, port)) == 0


def http_json(url: str, payload: dict | None = None, timeout: float = 600.0) -> tuple[int, dict | str]:
    """GET (payload None) nebo POST JSON. Vrací (status, json|text). Chyby HTTP nevyhazuje."""
    data = None if payload is None else json.dumps(payload).encode("utf-8")
    req = urllib.request.Request(url, data=data, method="GET" if data is None else "POST")
    req.add_header("Content-Type", "application/json")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            body = resp.read().decode("utf-8", "replace")
            status = resp.status
    except urllib.error.HTTPError as e:
        body = e.read().decode("utf-8", "replace")
        status = e.code
    try:
        return status, json.loads(body)
    except ValueError:
        return status, body


def main_llm_url(cfg: dict) -> str:
    m = cfg["llm"]["main"]
    return f"http://{m.get('host', '127.0.0.1')}:{m['port']}"
