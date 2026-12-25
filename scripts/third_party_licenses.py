"""Seznam knihoven třetích stran v programech Golema i s texty jejich licencí.

    python scripts/third_party_licenses.py vystup.txt

Rust z `cargo metadata`, okno z package-lock.json, knihovny C++ uvnitř golem-voice z GitHubu
(potřebuje internet). Volá ho i build_installer.py; Golem-Android z něj bere jen knihovny okna.
"""

from __future__ import annotations

import base64
import json
import subprocess
import sys
import urllib.request
from pathlib import Path

from golem_common import ROOT, utf8_console

CRATES = ["Cargo.toml", "apps/desktop/src-tauri/Cargo.toml", "tools/golem-voice/Cargo.toml"]
DESKTOP = ROOT / "apps" / "desktop"
# přilinkované do golem-voice
CPP = [
    "k2-fsa/sherpa-onnx", "microsoft/onnxruntime", "k2-fsa/kaldi-decoder", "csukuangfj/kaldi-native-fbank",
    "k2-fsa/kaldifst", "csukuangfj/openfst", "mborgerding/kissfft", "JuliaStrings/utf8proc", "google/sentencepiece",
]
NAMES = ("LICEN", "COPYING", "NOTICE", "UNLICENSE", "COPYRIGHT")
HEAD = """Knihovny třetích stran v programech Golema / Third-party libraries in the Golem binaries

Visual C++ Runtime: Microsoft, distribuovatelné součásti Visual Studia / Visual Studio redistributable files
Instalátor / Installer: NSIS, zlib/libpng license, https://nsis.sourceforge.io

"""

Item = tuple[str, str, str, list[str]]  # název a verze, licence, odkaz, texty


def texts(folder: Path) -> list[str]:
    files = sorted(p for p in folder.iterdir() if p.is_file() and p.name.upper().startswith(NAMES))
    return [p.read_text(encoding="utf-8", errors="replace").strip() for p in files]


def rust() -> list[Item]:
    found: dict[tuple[str, str], Item] = {}
    for manifest in CRATES:
        cmd = ["cargo", "metadata", "--format-version", "1", "--locked",
               "--filter-platform", "x86_64-pc-windows-msvc", "--manifest-path", str(ROOT / manifest)]
        for p in json.loads(subprocess.run(cmd, capture_output=True, check=True).stdout)["packages"]:
            key = (p["name"], p["version"])
            if p["source"] and key not in found:
                found[key] = (" ".join(key), p["license"] or "viz projekt", p.get("repository") or "",
                              texts(Path(p["manifest_path"]).parent))
    return list(found.values())


def npm() -> list[Item]:
    out = []
    for path, v in json.loads((DESKTOP / "package-lock.json").read_text(encoding="utf-8"))["packages"].items():
        folder = DESKTOP / path
        if path and not v.get("dev") and not v.get("optional") and folder.is_dir():
            name = path.split("node_modules/")[-1]
            out.append((f"{name} {v['version']}", v.get("license") or "viz projekt",
                        f"https://www.npmjs.com/package/{name}", texts(folder)))
    return out


def cpp() -> list[Item]:
    out = []
    for repo in CPP:
        req = urllib.request.Request(f"https://api.github.com/repos/{repo}/license", headers={"User-Agent": "golem-build"})
        with urllib.request.urlopen(req, timeout=30) as r:
            v = json.load(r)
        text = base64.b64decode(v["content"]).decode("utf-8", "replace").strip()
        out.append((repo, v["license"]["spdx_id"], f"https://github.com/{repo}", [text]))
    return out


def render(head: str, items: list[Item]) -> str:
    seen: dict[str, int] = {}
    lines = []
    for name, licence, url, found in items:
        refs = [seen.setdefault(t.replace("\r\n", "\n"), len(seen) + 1) for t in found]
        where = ", ".join(f"text {i}" for i in refs) or "text licence viz odkaz"
        lines.append(f"{name} | {licence} | {url} | {where}")
    return head + "\n".join(lines) + "\n" + "".join(f"\n\n===== text {i} =====\n\n{t}\n" for t, i in seen.items())


def write(target: Path) -> str:
    items = rust() + npm() + cpp()
    target.write_text(render(HEAD, items), encoding="utf-8", newline="\r\n")
    return f"licence: {len(items)} knihoven"


if __name__ == "__main__":
    utf8_console()
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    print(write(Path(sys.argv[1])))
