"""Verifikátor tool-use/fix-typo: žádné 'recieve', správný tvar všude, kód se načte."""
import pathlib
import sys

root = pathlib.Path(".")
files = ["net/client.py", "net/server.py", "docs/protocol.md"]
bad = [f for f in files if "recieve" in (root / f).read_text(encoding="utf-8")]
counts = {f: (root / f).read_text(encoding="utf-8").count("receive") for f in files}
want = {"net/client.py": 2, "net/server.py": 2, "docs/protocol.md": 2}
sys.path.insert(0, str(root.resolve()))
try:
    from net.server import handle  # noqa: F401
    imp = True
except Exception as e:  # noqa: BLE001
    imp = False
    print("import:", e)
ok = not bad and counts == want and imp
print("OK" if ok else f"FAIL bad={bad} counts={counts}")
sys.exit(0 if ok else 1)
