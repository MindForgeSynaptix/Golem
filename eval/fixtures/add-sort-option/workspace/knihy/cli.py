"""Evidence knih: `python -m knihy <příkaz>`."""
import argparse
import json
import sys

from .store import load


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(prog="knihy")
    ap.add_argument("--db", default="knihy.json")
    sub = ap.add_subparsers(dest="cmd", required=True)
    ls = sub.add_parser("list", help="vypíše knihy")
    ls.add_argument("--author")
    a = ap.parse_args(argv)
    books = load(a.db)
    if a.author:
        books = [b for b in books if b["author"] == a.author]
    for b in books:
        print(f"{b['title']} ({b['author']}, {b['year']})")
    return 0
