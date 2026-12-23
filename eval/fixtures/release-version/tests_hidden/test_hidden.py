import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))

import pytest

import re
import subprocess


def read(p):
    return pathlib.Path(p).read_text(encoding="utf-8")


def test_versions():
    assert 'version = "1.5.0"' in read("pyproject.toml")
    assert '__version__ = "1.5.0"' in read("merak/__init__.py")
    doc = read("docs/install.md")
    assert "merak==1.5.0" in doc and "Verze 1.4.2 a starší" in doc


def test_changelog():
    heads = re.findall(r"^## (.+)$", read("CHANGELOG.md"), re.M)
    assert heads == ["Nevydáno", "1.5.0 – 2026-12-23", "1.4.2 – 2026-03-02"]
    text = read("CHANGELOG.md")
    assert text.split("## 1.5.0")[0].split("## Nevydáno")[1].strip() == ""
    assert "- Měření HTTP/2." in text.split("## 1.4.2")[0] and "- Pád při prázdné odpovědi." in text.split("## 1.4.2")[0]


def test_commit_message():
    out = subprocess.run(["git", "log", "-1", "--format=%s"], capture_output=True, text=True, encoding="utf-8").stdout
    assert out.startswith("release:")
