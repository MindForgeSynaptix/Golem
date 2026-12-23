import json

from knihy.cli import main


def test_author_filter(tmp_path, capsys):
    db = tmp_path / "k.json"
    db.write_text(json.dumps([{"title": "Bílá nemoc", "author": "Čapek", "year": 1937}, {"title": "Švejk", "author": "Hašek", "year": 1921}]), encoding="utf-8")
    assert main(["--db", str(db), "list", "--author", "Hašek"]) == 0
    assert capsys.readouterr().out == "Švejk (Hašek, 1921)\n"
