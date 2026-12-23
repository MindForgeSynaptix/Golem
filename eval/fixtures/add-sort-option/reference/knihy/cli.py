"""Evidence knih: `python -m knihy <příkaz>`."""
import argparse

from .store import load


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(prog="knihy")
    ap.add_argument("--db", default="knihy.json")
    sub = ap.add_subparsers(dest="cmd", required=True)
    ls = sub.add_parser("list", help="vypíše knihy")
    ls.add_argument("--author")
    ls.add_argument("--sort", choices=["title", "year"], help="řazení podle názvu nebo roku")
    ls.add_argument("--desc", action="store_true", help="obrácené pořadí")
    a = ap.parse_args(argv)
    books = load(a.db)
    if a.author:
        books = [b for b in books if b["author"] == a.author]
    if a.sort == "title":
        books = sorted(books, key=lambda b: b["title"].lower(), reverse=a.desc)
    elif a.sort == "year":
        books = sorted(books, key=lambda b: b["year"], reverse=a.desc)
    elif a.desc:
        books = books[::-1]
    for b in books:
        print(f"{b['title']} ({b['author']}, {b['year']})")
    return 0
