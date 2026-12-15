"""Verifikátor tool-use/crlf-edit: timeout 45, konce řádků CRLF zachované, nic jiného."""
import sys

raw = open(sys.argv[1], "rb").read()
want = b"[app]\r\nname = sklad\r\ntimeout = 45\r\nretries = 3\r\n\r\n[db]\r\npath = data/sklad.db\r\n"
ok = raw == want
print("OK" if ok else f"FAIL {raw!r}")
sys.exit(0 if ok else 1)
