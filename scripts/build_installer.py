"""Sestaví instalátor `target/installer/Golem-Setup-<verze>.exe` (installer/golem.nsi, NSIS 3).

Nic velkého v něm není: modely, llama.cpp a další programy stahuje až při instalaci
`golem models install` podle config/downloads.toml.

    python scripts/build_installer.py                 # programy i instalátor
    python scripts/build_installer.py --only-build    # jen programy
    python scripts/build_installer.py --skip-build    # jen instalátor z hotových programů

Podepsané vydání (.github/workflows/release.yml, docs/15 kap. 1b3) vzniká na dvakrát, protože se nejdřív
podepisují programy a teprve pak instalátor, do kterého se zabalí:

    python scripts/build_installer.py --stage         # programy a soubory do target/installer/files
    python scripts/build_installer.py --pack          # instalátor z (podepsaných) souborů tamtéž
"""

from __future__ import annotations

import argparse
import hashlib
import os
import re
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path

import third_party_licenses
from golem_common import ROOT, utf8_console

OUT = ROOT / "target" / "installer"
STAGE = OUT / "files"
DESKTOP = ROOT / "apps" / "desktop"
RELEASE = ROOT / "target" / "release"
# složky repozitáře, které instalace potřebuje, a co z nich vynechat
FOLDERS = ["config", "prompts", "schemas", "skills", "scripts/hooks", "eval", "python"]
SKIP = ("eval/reports/", "skills/golem/golem-self-dev/", "python/ctx2skill_ref/")
RUNTIME = ["vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll", "msvcp140_1.dll", "vcomp140.dll"]


def version() -> str:
    """Verze z hlavního Cargo.toml; programy mimo hlavní sestavu musí mít stejnou."""
    read = lambda p: tomllib.loads((ROOT / p / "Cargo.toml").read_text(encoding="utf-8"))
    main = read(".")["workspace"]["package"]["version"]
    for p in ("apps/desktop/src-tauri", "tools/golem-voice"):
        if (other := read(p)["package"]["version"]) != main:
            sys.exit(f"{p}/Cargo.toml má verzi {other}, Golem {main}; sjednoť je")
    return main


def rust_env() -> dict[str, str]:
    """Do programů se nesmí dostat cesty z počítače, na kterém vznikly (je v nich jméno uživatele)."""
    home = Path.home()
    cargo = Path(os.environ.get("CARGO_HOME", home / ".cargo"))
    rustup = Path(os.environ.get("RUSTUP_HOME", home / ".rustup"))
    maps = {cargo: "cargo", rustup: "rustup", ROOT: "golem", home: "home"}
    # pozdější pravidlo má přednost, domovská složka proto první
    flags = [f"--remap-path-prefix={p}={n}" for p, n in reversed(maps.items())]
    env = dict(os.environ, CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags))
    env["PATH"] = f"{cargo / 'bin'}{os.pathsep}{env['PATH']}"
    env.pop("GOLEM_HOME", None)
    return env


def run(cmd: list[str], env: dict[str, str], cwd: Path = ROOT) -> None:
    print("»", " ".join(cmd), flush=True)
    exe = shutil.which(cmd[0], path=env["PATH"])
    if not exe:
        sys.exit(f"chybí program {cmd[0]}")
    code = subprocess.call([exe, *cmd[1:]], cwd=cwd, env=env)
    if code:
        sys.exit(code)


def build(env: dict[str, str]) -> None:
    crates = ["golem-daemon", "golem-cli", "golem-doc", "golem-screen"]
    run(["cargo", "build", "--release", *(a for c in crates for a in ("-p", c))], env)
    run([sys.executable, str(ROOT / "scripts" / "build_voice.py")], env)
    run(["npm", "run", "tauri", "--", "build", "--no-bundle"], env, DESKTOP)


def runtime_dlls() -> list[Path]:
    """Knihovny Visual C++ ze složky pro šíření s programem (Visual Studio nebo Build Tools)."""
    found: dict[str, Path] = {}
    for base in filter(None, (os.environ.get("ProgramFiles(x86)"), os.environ.get("ProgramFiles"))):
        vs = Path(base) / "Microsoft Visual Studio"
        for p in sorted(vs.glob("*/*/VC/Redist/MSVC/*/x64/Microsoft.VC*/*.dll")):
            found[p.name.lower()] = p
    missing = [d for d in RUNTIME if d not in found]
    if missing:
        sys.exit(f"chybí knihovny Visual C++: {', '.join(missing)} (nainstaluj Visual Studio Build Tools)")
    return [found[d] for d in RUNTIME]


def without_home(program: bytes) -> bytes:
    """Knihovny v C (aws-lc) mají v ladicích hláškách cestu ke svému zdrojáku, `--remap-path-prefix`
    na ně neplatí. Jméno složky uživatele se nahradí stejně dlouhým textem."""
    home = Path.home()
    for old in {str(home), home.as_posix()}:
        new = old[: -len(home.name)] + "_" * len(home.name)
        for enc in ("utf-8", "utf-16-le"):
            a, b = old.encode(enc), new.encode(enc)
            if len(a) == len(b):  # jinak ji zachytí check_private
                program = re.sub(re.escape(a), lambda _: b, program, flags=re.IGNORECASE)
    return program


def stage() -> None:
    if STAGE.exists():
        shutil.rmtree(STAGE)
    programs = [RELEASE / f"{n}.exe" for n in ("golem", "golem-daemon", "golem-doc", "golem-screen")]
    programs += [
        ROOT / "target" / "voice" / "release" / "golem-voice.exe",
        DESKTOP / "src-tauri" / "target" / "release" / "golem-desktop.exe",
    ]
    files = {p: p.name for p in [*programs, *runtime_dlls()]}
    for name in ("LICENSE", "NOTICE", "README.md"):
        files[ROOT / name] = name
    # jen to, co je nebo může být v gitu: žádná místní nastavení ani data
    listed = subprocess.run(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", *FOLDERS],
        cwd=ROOT, capture_output=True, check=True,
    ).stdout.decode("utf-8")
    for rel in filter(None, listed.split("\0")):
        if not rel.startswith(SKIP) and (ROOT / rel).is_file():
            files[ROOT / rel] = rel
    for src, rel in files.items():
        if not src.is_file():
            sys.exit(f"chybí {src}; sestav programy bez --skip-build")
        dst = STAGE / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        if src.suffix == ".exe":
            dst.write_bytes(without_home(src.read_bytes()))
        else:
            shutil.copyfile(src, dst)
    # program pro hlas leží v instalaci vedle ostatních
    cfg = STAGE / "config" / "golem.toml"
    text = cfg.read_text(encoding="utf-8")
    patched = text.replace('exe = "target/voice/release/golem-voice"', 'exe = "golem-voice"')
    if patched == text:
        sys.exit("v config/golem.toml chybí [voice] exe")
    cfg.write_text(patched, encoding="utf-8", newline="\n")
    print(third_party_licenses.write(STAGE / "THIRD-PARTY-LICENSES.txt"))


def check_private() -> None:
    """Jméno uživatele ani jeho složka se do instalátoru nesmějí dostat."""
    home = str(Path.home())
    needles = {v.lower() for v in (home, home.replace("\\", "/"), home.replace("\\", "\\\\"))}
    raw = [n.encode(e) for n in needles for e in ("utf-8", "utf-16-le")]
    bad = [p for p in STAGE.rglob("*") if p.is_file() and any(n in p.read_bytes().lower() for n in raw)]
    if bad:
        sys.exit("cesta k tvé domovské složce je v: " + ", ".join(str(p.relative_to(STAGE)) for p in bad))


def ns(s: str) -> str:
    return s.replace("$", "$$").replace('"', '$\\"')


def write_lists() -> None:
    """Seznam souborů (odinstalátor maže jen je) a nabídka modelů z config/downloads.toml."""
    dirs: dict[str, list[str]] = {}
    for p in sorted(STAGE.rglob("*")):
        if p.is_file():
            rel = p.relative_to(STAGE)
            dirs.setdefault("" if rel.parent == Path(".") else str(rel.parent), []).append(rel.name)
    install, remove = ["!macro GolemFiles"], ["!macro GolemRemove"]
    for d, names in dirs.items():
        at = f"$INSTDIR\\{ns(d)}" if d else "$INSTDIR"
        install.append(f'  SetOutPath "{at}"')
        for n in names:
            install.append(f'  File "{STAGE / d / n}"')
            remove.append(f'  Delete "{at}\\{ns(n)}"')
    folders = {str(q) for d in dirs if d for q in (Path(d), *Path(d).parents) if str(q) != "."}
    remove += [f'  RMDir "$INSTDIR\\{ns(d)}"' for d in sorted(folders, key=len, reverse=True)]

    catalog = tomllib.loads((ROOT / "config" / "downloads.toml").read_text(encoding="utf-8"))
    english = dict(re.findall(r'^\s*"((?:[^"\\]|\\.)*)": "((?:[^"\\]|\\.)*)",$', (DESKTOP / "src" / "en.ts").read_text(encoding="utf-8"), re.M))
    models, extras, texts, ids = [], [], [], []
    for gid, g in catalog.items():
        if g.get("hidden") or g.get("required"):
            continue
        var = gid.replace("-", "_")
        size = sum(f["size"] for f in g["file"] if not f.get("build"))
        for lang, tr in (("CZECH", lambda s: s), ("ENGLISH", lambda s: english.get(s, s))):
            gb = f"{size / 1e9:.1f} GB"
            name = f"{tr(g['name'])}, {gb.replace('.', ',') if lang == 'CZECH' else gb}"
            about = tr(g["about"])
            about = about[0].upper() + about[1:] + ("" if about.endswith(".") else ".")
            licences = ", ".join(dict.fromkeys(english[x] if lang == "ENGLISH" and x in english else x for x in (f["license"] for f in g["file"] if not f.get("build"))))
            word = "Licence" if lang == "CZECH" else "License"
            texts += [
                f'LangString N_{var} ${{LANG_{lang}}} "{ns(name)}"',
                f'LangString D_{var} ${{LANG_{lang}}} "{ns(about)} {word}: {ns(licences)}."',
            ]
        off = "" if gid in ("memory", "docs", "voice", "image", "audio", "video") else "/o "
        block = [f'  Section {off}"$(N_{var})" Sec_{var}', f"    AddSize {size // 1024}", "  SectionEnd"]
        (models if g.get("kind") == "model" else extras).extend(block)
        ids.append((var, gid, g.get("kind") == "model"))
    each = ["!macro GolemGroups DO", *(f'  !insertmacro ${{DO}} "{v}" "{i}" {int(m)}' for v, i, m in ids), "!macroend"]
    required = sum(f["size"] for g in catalog.values() if g.get("required") for f in g["file"])
    parts = [
        f"!define LLAMA_KB {required // 1024}",
        *install, "!macroend", *remove, "!macroend",
        *texts, "!macro GolemModels", *models, "!macroend", "!macro GolemExtras", *extras, "!macroend", *each,
    ]
    (OUT / "lists.nsh").write_text("\n".join(parts) + "\n", encoding="utf-8-sig")


def makensis(path: str | None) -> str:
    for p in (path, os.environ.get("NSIS_EXE"), shutil.which("makensis"), r"C:\Program Files (x86)\NSIS\makensis.exe"):
        if p and Path(p).is_file():
            return p
    sys.exit("chybí NSIS 3 (https://nsis.sourceforge.io): nainstaluj ho, nebo předej --nsis <cesta k makensis.exe>")


def main() -> int:
    utf8_console()
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--skip-build", action="store_true")
    ap.add_argument("--only-build", action="store_true")
    ap.add_argument("--stage", action="store_true", help="sestavit a připravit soubory, instalátor ještě nedělat")
    ap.add_argument("--pack", action="store_true", help="jen zabalit připravené soubory")
    ap.add_argument("--nsis", help="cesta k makensis.exe")
    args = ap.parse_args()
    ver = version()
    nsis = "" if args.stage or args.only_build else makensis(args.nsis)
    if not args.skip_build and not args.pack:
        build(rust_env())
    if args.only_build:
        return 0
    if not args.pack:
        stage()
        check_private()
    if args.stage:
        print(f"připraveno: {STAGE}")
        return 0
    write_lists()
    target = OUT / f"Golem-Setup-{ver}.exe"
    code = subprocess.call([
        nsis, "/V2", "/INPUTCHARSET", "UTF8", f"/DVERSION={ver}", f"/DLISTS={OUT / 'lists.nsh'}",
        f"/DOUTFILE={target}", f"/DICON={DESKTOP / 'src-tauri' / 'icons' / 'icon.ico'}", str(ROOT / "installer" / "golem.nsi"),
    ])
    if code == 0:
        print(f"hotovo: {target} ({target.stat().st_size / 1e6:.0f} MB)")
        print(f"SHA-256: {hashlib.sha256(target.read_bytes()).hexdigest()}")
    return code


if __name__ == "__main__":
    sys.exit(main())
