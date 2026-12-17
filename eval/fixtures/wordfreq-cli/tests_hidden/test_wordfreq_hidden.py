import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

import subprocess

from wordfreq import count_words


def run(*args):
    return subprocess.run([sys.executable, str(ROOT / "wordfreq.py"), *args], capture_output=True,
                          text=True, encoding="utf-8", cwd=ROOT,
                          env={**__import__("os").environ, "PYTHONIOENCODING": "utf-8"})


def test_count_words_order_and_case():
    assert count_words("b a B c a b") == [("b", 3), ("a", 2), ("c", 1)]


def test_czech_letters_and_separators():
    got = dict(count_words("Řehoř řekl: ŘEHOŘ! pes_2 pes3"))
    assert got == {"řehoř": 2, "řekl": 1, "pes": 2}


def test_min_len():
    assert count_words("a bb ccc bb", min_len=2) == [("bb", 2), ("ccc", 1)]


def test_cli_sample(tmp_path):
    r = run("sample.txt", "--top", "3")
    assert r.returncode == 0, r.stderr
    assert r.stdout.splitlines() == ["kočka\t5", "pes\t3", "dírou\t2"]


def test_cli_min_len_and_default_top(tmp_path):
    f = tmp_path / "t.txt"
    f.write_text(" ".join(f"slovo{chr(97 + i)}" * 1 for i in range(15)) + " xy xy", encoding="utf-8")
    r = run(str(f), "--min-len", "3")
    lines = r.stdout.splitlines()
    assert r.returncode == 0 and len(lines) == 10
    assert all("\t" in l for l in lines) and not any(l.startswith("xy") for l in lines)


def test_cli_missing_file():
    r = run("neni-tu.txt")
    assert r.returncode == 2 and r.stderr.strip() and not r.stdout.strip()
