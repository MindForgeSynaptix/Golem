"""Příkazová řádka: add, list."""
import argparse
import sys

from . import storage


def cmd_add(args) -> int:
    items = storage.load()
    new_id = max((i["id"] for i in items), default=0) + 1
    items.append({"id": new_id, "text": args.text, "done": False})
    storage.save(items)
    print(f"Přidáno #{new_id}: {args.text}")
    return 0


def cmd_list(args) -> int:
    for item in storage.load():
        print(f"{item['id']:>3}. [ ] {item['text']}")
    return 0


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(prog="todo")
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("add")
    p.add_argument("text")
    p.set_defaults(func=cmd_add)
    p = sub.add_parser("list")
    p.set_defaults(func=cmd_list)
    args = ap.parse_args(argv)
    return args.func(args)
