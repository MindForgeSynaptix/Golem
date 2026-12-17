import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

import json
import os
import subprocess

from todo.cli import main


def test_done_marks_and_persists(tmp_path, monkeypatch, capsys):
    f = tmp_path / "t.json"
    monkeypatch.setenv("TODO_FILE", str(f))
    main(["add", "první"])
    main(["add", "druhý"])
    capsys.readouterr()
    assert main(["done", "2"]) == 0
    assert "Hotovo: druhý" in capsys.readouterr().out
    data = json.loads(f.read_text(encoding="utf-8"))
    assert [bool(i.get("done")) for i in data] == [False, True]
    main(["list"])
    assert capsys.readouterr().out.splitlines() == ["  1. [ ] první", "  2. [x] druhý"]


def test_done_unknown_id(tmp_path, monkeypatch, capsys):
    f = tmp_path / "t.json"
    monkeypatch.setenv("TODO_FILE", str(f))
    main(["add", "jediný"])
    before = f.read_text(encoding="utf-8")
    capsys.readouterr()
    assert main(["done", "7"]) == 1
    err = capsys.readouterr()
    assert err.err.strip() and "Hotovo" not in err.out
    assert f.read_text(encoding="utf-8") == before


def test_module_entry(tmp_path):
    env = {**os.environ, "TODO_FILE": str(tmp_path / "t.json"), "PYTHONIOENCODING": "utf-8"}
    run = lambda *a: subprocess.run([sys.executable, "-m", "todo", *a], cwd=ROOT, env=env,
                                    capture_output=True, text=True, encoding="utf-8")
    run("add", "x")
    r = run("done", "1")
    assert r.returncode == 0 and "Hotovo: x" in r.stdout


def test_a_new_test_mentions_done():
    tests = "".join(p.read_text(encoding="utf-8") for p in (ROOT / "tests").glob("test_*.py"))
    assert '"done"' in tests or "'done'" in tests
