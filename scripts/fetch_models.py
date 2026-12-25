"""Stáhne modely a binárky z `config/downloads.toml` a ověří SHA-256.

Použití: python scripts/fetch_models.py [skupina …] [--only text] [--list]
Přerušené stahování naváže. Soubor se na místo přesune až po shodě otisku.
"""

from __future__ import annotations

import argparse
import hashlib
import os
import shutil
import subprocess
import sys
import tarfile
import time
import tomllib
import urllib.error
import urllib.request
import zipfile
from pathlib import Path

from golem_common import ROOT, utf8_console

MANIFEST = ROOT / "config" / "downloads.toml"
CHUNK = 4 << 20


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while block := f.read(CHUNK):
            h.update(block)
    return h.hexdigest()


def download(url: str, part: Path) -> None:
    """Stáhne do `part`; co už tam je, se nestahuje znovu."""
    for attempt in range(8):
        have = part.stat().st_size if part.exists() else 0
        req = urllib.request.Request(url, headers={"Range": f"bytes={have}-"} if have else {})
        try:
            with urllib.request.urlopen(req, timeout=60) as resp:
                resume = have > 0 and resp.status == 206
                total = int(resp.headers.get("Content-Length") or 0) + (have if resume else 0)
                done, shown = (have if resume else 0), time.monotonic()
                with open(part, "ab" if resume else "wb", buffering=0) as f:
                    while block := resp.read(CHUNK):
                        f.write(block)
                        done += len(block)
                        if os.fstat(f.fileno()).st_size != done:
                            raise SystemExit(f"{part.name}: do souboru zapisuje ještě jiné stahování; ukonči ho, soubor smaž a spusť skript znovu")
                        if time.monotonic() - shown > 15:
                            shown = time.monotonic()
                            print(f"    {done / 1e9:.2f} / {total / 1e9:.2f} GB", flush=True)
            if total and done < total:
                raise OSError("spojení skončilo dřív")
            return
        except urllib.error.HTTPError as e:
            if e.code == 416:  # celý soubor už je stažený
                return
            if e.code in (401, 403, 404):
                raise
            err: Exception = e
        except OSError as e:
            err = e
        print(f"    přerušeno ({err}), pokus {attempt + 2}", flush=True)
        time.sleep(min(30, 2**attempt))
    raise OSError("stahování se nepodařilo")


def pick(archive: Path, target: Path, only: list[str]) -> None:
    """Z archivu ZIP jen vybrané soubory, rovnou do cíle."""
    with zipfile.ZipFile(archive) as z:
        names = {Path(i.filename).name: i for i in z.infolist() if not i.is_dir()}
        for name in only:
            with z.open(names[name]) as src, open(target / name, "wb") as dst:
                shutil.copyfileobj(src, dst, CHUNK)


def unzip(archive: Path, target: Path) -> None:
    """Rozbalí jen soubory, které zůstanou uvnitř cíle."""
    target.mkdir(parents=True, exist_ok=True)
    base = target.resolve()
    if ".tar." in archive.name or ".tgz" in archive.name:
        with tarfile.open(archive) as t:
            t.extractall(base, filter="data")  # odmítne cesty mimo cíl, zařízení i odkazy ven
        return
    with zipfile.ZipFile(archive) as z:
        for info in z.infolist():
            out = (base / info.filename).resolve()
            if not out.is_relative_to(base):
                raise OSError(f"archiv míří mimo cíl: {info.filename}")
            if info.is_dir():
                out.mkdir(parents=True, exist_ok=True)
                continue
            out.parent.mkdir(parents=True, exist_ok=True)
            with z.open(info) as src, open(out, "wb") as dst:
                shutil.copyfileobj(src, dst, CHUNK)


def fetch(entry: dict) -> bool:
    target = (ROOT / entry["path"]).resolve()
    name = entry["url"].rsplit("/", 1)[-1]
    is_zip = entry.get("unzip", False)
    # u archivu si pamatujeme otisk toho, co je rozbalené
    stamp = target / f".{name}.sha256"
    if is_zip and stamp.exists() and stamp.read_text().strip() == entry["sha256"]:
        print(f"  ✓ {name}")
        return True
    if not is_zip and target.exists():
        if entry.get("size") in (None, target.stat().st_size) and sha256(target) == entry["sha256"]:
            print(f"  ✓ {name}")
            return True
        print(f"  ! {target.name} nesouhlasí, stahuji znovu")
    part = (target / name if is_zip else target).with_name((name if is_zip else target.name) + ".part")
    part.parent.mkdir(parents=True, exist_ok=True)
    print(f"  ↓ {name} ({entry.get('license', '?')})", flush=True)
    download(entry["url"], part)
    digest = sha256(part)
    if digest != entry["sha256"]:
        part.unlink()
        print(f"  ✗ {name}: otisk {digest} nesouhlasí, soubor zahozen")
        return False
    if is_zip:
        if entry.get("only"):
            pick(part, target, entry["only"])
        else:
            unzip(part, target)
        part.unlink()
        stamp.write_text(entry["sha256"])
    else:
        part.replace(target)
    print(f"  ✓ {name}", flush=True)
    return True


def fetch_git(entry: dict) -> bool:
    """Jen vybrané soubory z repozitáře, vždy v commitu z manifestu."""
    target = (ROOT / entry["path"]).resolve()
    name = entry["git"].rsplit("/", 1)[-1]

    def git(*args: str) -> str:
        p = subprocess.run(["git", "-C", str(target), *args], capture_output=True, text=True, encoding="utf-8")
        if p.returncode:
            raise OSError(p.stderr.strip()[-300:])
        return p.stdout.strip()

    if not (target / ".git").exists():
        target.mkdir(parents=True, exist_ok=True)
        print(f"  ↓ {name} ({entry.get('license', '?')})", flush=True)
        git("init", "-q")
        git("remote", "add", "origin", entry["git"])
    try:
        ready = git("rev-parse", "HEAD") == entry["commit"]
    except OSError:
        ready = False
    if not ready:
        git("sparse-checkout", "set", "--no-cone", *entry["files"])
        git("fetch", "-q", "--depth", "1", "--filter=blob:none", "origin", entry["commit"])
        git("checkout", "-q", "--detach", "FETCH_HEAD")
    print(f"  ✓ {name} {git('rev-parse', '--short', 'HEAD')}")
    return True


def main() -> int:
    utf8_console()
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("groups", nargs="*", help="skupiny z config/downloads.toml (main = llama.cpp a výchozí model; bez výběru vše kromě dalších jazykových modelů)")
    ap.add_argument("--only", metavar="TEXT", help="jen soubory, které mají TEXT v adrese")
    ap.add_argument("--list", action="store_true", help="jen vypsat, co skupiny obsahují")
    args = ap.parse_args()
    manifest = tomllib.loads(MANIFEST.read_text(encoding="utf-8"))
    # „main“ = to, bez čeho GOLEM neběží: llama.cpp a výchozí model
    args.groups = [g for name in args.groups for g in (("llama", "qwen4-q2") if name == "main" else (name,))]
    unknown = [g for g in args.groups if g not in manifest]
    if unknown:
        print(f"neznámá skupina: {', '.join(unknown)}; jsou: {', '.join(manifest)}")
        return 2
    ok = True
    # bez výběru vše kromě dalších jazykových modelů (desítky GB)
    default = [g for g, s in manifest.items() if s.get("kind") != "model" or g == "qwen4-q2"]
    for group in args.groups or default:
        spec = manifest[group]
        print(f"{group}: {spec.get('about', '')}")
        for entry in spec.get("file", []):
            url = entry.get("url") or entry["git"]
            if args.only and args.only not in url:
                continue
            if args.list:
                size = f"{entry['size'] / 1e9:.2f} GB" if entry.get("size") else "?"
                print(f"  {entry['path']}  {size}  {entry.get('license', '?')}  {url}")
                continue
            try:
                ok &= fetch_git(entry) if "git" in entry else fetch(entry)
            except OSError as e:
                print(f"  ✗ {url}: {e}")
                ok = False
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
