"""Verifikátor tool-use/append-changelog: původní obsah + jeden řádek na konci."""
import sys

t = open(sys.argv[1], encoding="utf-8").read().replace("\r\n", "\n")
orig = "# Změny\n\n- 1.3.0: nový export do CSV\n- 1.2.1: oprava tisku\n- 1.2.0: první veřejná verze\n"
ok = t.rstrip("\n") == orig + "- 1.4.0: oprava exportu"
print("OK" if ok else f"FAIL {t!r}")
sys.exit(0 if ok else 1)
