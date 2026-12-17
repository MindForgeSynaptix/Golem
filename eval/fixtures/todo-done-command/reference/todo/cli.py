"""Příkazová řádka: add, list, done."""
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
        mark = "x" if item.get("done") else " "
        print(f"{item['id']:>3}. [{mark}] {item['text']}")
    return 0


def cmd_done(args) -> int:
    items = storage.load()
    for item in items:
        if item["id"] == args.id:
            item["done"] = True
            storage.save(items)
            print(f"Hotovo: {item['text']}")
            return 0
    print(f"úkol #{args.id} neexistuje", file=sys.stderr)
    return 1


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(prog="todo")
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("add")
    p.add_argument("text")
    p.set_defaults(func=cmd_add)
    p = sub.add_parser("list")
    p.set_defaults(func=cmd_list)
    p = sub.add_parser("done")
    p.add_argument("id", type=int)
    p.set_defaults(func=cmd_done)
    args = ap.parse_args(argv)
    return args.func(args)
