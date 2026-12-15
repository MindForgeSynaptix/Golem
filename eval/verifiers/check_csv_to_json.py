"""Verifikátor tool-use/csv-to-json."""
import json
import sys

try:
    d = json.load(open(sys.argv[1], encoding="utf-8"))
except Exception as e:  # noqa: BLE001
    print(f"FAIL {e}")
    sys.exit(1)
ok = d.get("count") == 5 and d.get("total_qty") == 406 and d.get("most_expensive") == "pilka"
print("OK" if ok else f"FAIL {d}")
sys.exit(0 if ok else 1)
