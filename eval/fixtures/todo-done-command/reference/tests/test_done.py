from todo.cli import main


def test_done(tmp_path, monkeypatch, capsys):
    monkeypatch.setenv("TODO_FILE", str(tmp_path / "t.json"))
    main(["add", "a"])
    assert main(["done", "1"]) == 0
    main(["list"])
    assert "[x] a" in capsys.readouterr().out
