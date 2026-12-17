from todo.cli import main


def test_add_and_list(tmp_path, monkeypatch, capsys):
    monkeypatch.setenv("TODO_FILE", str(tmp_path / "t.json"))
    assert main(["add", "koupit mléko"]) == 0
    assert main(["add", "zalít kytky"]) == 0
    capsys.readouterr()
    main(["list"])
    out = capsys.readouterr().out.splitlines()
    assert out == ["  1. [ ] koupit mléko", "  2. [ ] zalít kytky"]
