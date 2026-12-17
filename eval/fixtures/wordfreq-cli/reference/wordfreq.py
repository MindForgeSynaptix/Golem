"""Nejčastější slova v textovém souboru."""
import argparse
import re
import sys
from collections import Counter
from pathlib import Path

WORD = re.compile(r"[^\W\d_]+")


def count_words(text: str, min_len: int = 1) -> list[tuple[str, int]]:
    counts = Counter(w.lower() for w in WORD.findall(text) if len(w) >= min_len)
    return sorted(counts.items(), key=lambda kv: (-kv[1], kv[0]))


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("file")
    ap.add_argument("--top", type=int, default=10)
    ap.add_argument("--min-len", type=int, default=1)
    a = ap.parse_args(argv)
    path = Path(a.file)
    if not path.is_file():
        print(f"soubor nenalezen: {path}", file=sys.stderr)
        return 2
    for word, n in count_words(path.read_text(encoding="utf-8"), a.min_len)[: a.top]:
        print(f"{word}\t{n}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
