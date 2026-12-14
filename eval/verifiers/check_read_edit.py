"""Verifikátor tool-use/read-edit: změněny přesně 2 hodnoty, zbytek beze změny."""
import configparser
import sys

c = configparser.ConfigParser()
c.read(sys.argv[1], encoding="utf-8")
expected = {("server", "host"): "0.0.0.0", ("server", "port"): "7800", ("server", "workers"): "4",
            ("logging", "level"): "INFO", ("logging", "file"): "app.log"}
bad = {k: c.get(*k, fallback=None) for k, v in expected.items() if c.get(*k, fallback=None) != v}
print("OK" if not bad else f"FAIL {bad}")
sys.exit(1 if bad else 0)
