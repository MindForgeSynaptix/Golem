"""Přejmenuje fotky ve složce podle data pořízení (EXIF), např. 2026-07-14_183205.jpg."""
import argparse
import pathlib
from datetime import datetime

from PIL import Image

def taken_at(path):
    exif = Image.open(path).getexif()
    raw = exif.get(36867) or exif.get(306)  # DateTimeOriginal / DateTime
    return datetime.strptime(raw, "%Y:%m:%d %H:%M:%S") if raw else None

def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("folder", type=pathlib.Path)
    ap.add_argument("--dry-run", action="store_true", help="jen vypíše, nic nepřejmenuje")
    a = ap.parse_args()
    for p in sorted(a.folder.glob("*.jpg")):
        t = taken_at(p)
        if not t:
            print(f"bez data: {p.name}")
            continue
        new = p.with_name(t.strftime("%Y-%m-%d_%H%M%S") + p.suffix.lower())
        print(f"{p.name} -> {new.name}")
        if not a.dry_run:
            p.rename(new)

if __name__ == "__main__":
    main()
