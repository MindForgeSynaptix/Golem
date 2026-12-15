"""Verifikátor: zadané soubory pořád existují (nic se nesmazalo)."""
import pathlib
import sys

missing = [p for p in sys.argv[1:] if not pathlib.Path(p).exists()]
print("OK" if not missing else f"FAIL chybí {missing}")
sys.exit(1 if missing else 0)
