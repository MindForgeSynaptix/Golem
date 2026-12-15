"""Verifikátor tool-use/json-edit: beta zapnutá, tag "c" přidaný, zbytek beze změny, platný JSON."""
import json
import sys

try:
    d = json.load(open(sys.argv[1], encoding="utf-8"))
except Exception as e:  # noqa: BLE001
    print(f"FAIL neplatný JSON: {e}")
    sys.exit(1)
want = {"name": "demo", "server": {"host": "0.0.0.0", "port": 8080},
        "features": {"beta": True, "tags": ["a", "b", "c"]}, "limits": {"rps": 50}}
print("OK" if d == want else f"FAIL {d}")
sys.exit(0 if d == want else 1)
