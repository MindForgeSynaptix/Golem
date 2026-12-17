"""Hook PostToolUse (write|edit): syntaxe upraveného .py souboru. Chyba → kontext pro model."""
import json
import os
import sys

event = json.load(sys.stdin)
args = event.get("tool", {}).get("args", {})
path = args.get("path") or ""
if not path.endswith(".py"):
    sys.exit(0)
if not os.path.isabs(path):
    path = os.path.join(event.get("cwd") or os.getcwd(), path)
try:
    with open(path, encoding="utf-8") as f:
        compile(f.read(), path, "exec")
except SyntaxError as e:
    print(f"py_syntax: {os.path.basename(path)}:{e.lineno}: {e.msg} – oprav syntaxi.")
except OSError:
    pass
