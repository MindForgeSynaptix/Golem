import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))

import pytest

import json

from knihy.cli import main

BOOKS = [("beta", "X", 2001), ("Alfa", "Y", 1999), ("Gama", "X", 2001), ("alfa", "X", 1980)]


def run(tmp_path, capsys, *args):
    db = tmp_path / "k.json"
    db.write_text(json.dumps([dict(zip(("title", "author", "year"), b)) for b in BOOKS]), encoding="utf-8")
    assert main(["--db", str(db), "list", *args]) == 0
    return [line.split(" (")[0] for line in capsys.readouterr().out.splitlines()]


@pytest.mark.parametrize("args, want", [
    ([], ["beta", "Alfa", "Gama", "alfa"]),
    (["--sort", "title"], ["Alfa", "alfa", "beta", "Gama"]),
    (["--sort", "title", "--desc"], ["Gama", "beta", "Alfa", "alfa"]),
    (["--sort", "year"], ["alfa", "Alfa", "beta", "Gama"]),
    (["--sort", "year", "--desc"], ["beta", "Gama", "Alfa", "alfa"]),
    (["--desc"], ["alfa", "Gama", "Alfa", "beta"]),
    (["--author", "X", "--sort", "title"], ["alfa", "beta", "Gama"]),
])
def test_order(tmp_path, capsys, args, want):
    assert run(tmp_path, capsys, *args) == want


def test_readme():
    rows = [l for l in pathlib.Path("README.md").read_text(encoding="utf-8").splitlines() if l.startswith("|")]
    assert any("--sort" in r for r in rows) and any("--desc" in r for r in rows) and len(rows) >= 6
