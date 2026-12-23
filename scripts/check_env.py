#!/usr/bin/env python3
"""
Kontrola prostředí GOLEMu: nástroje, GPU, paměť, llama.cpp, model, porty.

    python scripts/check_env.py
    python scripts/check_env.py --json     # strojově čitelný výstup

Návratový kód 1, pokud chybí něco povinného pro aktuální fázi (F0: spuštění modelu).
"""

from __future__ import annotations

import argparse
import ctypes
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

from golem_common import ROOT, exe, load_config, port_in_use, resolve, utf8_console

OK, WARN, FAIL = "OK", "!!", "XX"
rows: list[dict] = []


def add(area: str, name: str, status: str, detail: str, required_phase: str = "") -> None:
    rows.append({"area": area, "name": name, "status": status, "detail": detail, "phase": required_phase})


def version_of(cmd: list[str]) -> str | None:
    found = shutil.which(cmd[0])
    if not found:
        return None
    try:
        # plná cesta: na Windows tak jdou spustit i npm.cmd / pnpm.cmd
        out = subprocess.run([found, *cmd[1:]], capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=30)
        text = (out.stdout or out.stderr).strip().splitlines()
        return text[0] if text else "?"
    except (OSError, subprocess.TimeoutExpired):
        return "?"


def mem_gb() -> tuple[float, float] | None:
    if os.name != "nt":
        return None

    class MS(ctypes.Structure):
        _fields_ = [("dwLength", ctypes.c_ulong), ("dwMemoryLoad", ctypes.c_ulong),
                    ("ullTotalPhys", ctypes.c_ulonglong), ("ullAvailPhys", ctypes.c_ulonglong),
                    ("ullTotalPageFile", ctypes.c_ulonglong), ("ullAvailPageFile", ctypes.c_ulonglong),
                    ("ullTotalVirtual", ctypes.c_ulonglong), ("ullAvailVirtual", ctypes.c_ulonglong),
                    ("ullAvailExtendedVirtual", ctypes.c_ulonglong)]

    ms = MS()
    ms.dwLength = ctypes.sizeof(MS)
    ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(ms))  # type: ignore[attr-defined]
    return ms.ullTotalPhys / 1024**3, ms.ullAvailPhys / 1024**3


def main() -> int:
    utf8_console()
    ap = argparse.ArgumentParser()
    ap.add_argument("--json", action="store_true")
    a = ap.parse_args()
    cfg = load_config()

    # --- nástroje -------------------------------------------------------------------------
    tools = [
        ("Python", [sys.executable, "--version"], "F0"),
        ("uv", ["uv", "--version"], "F4"),
        ("git", ["git", "--version"], "F0"),
        ("ffmpeg", ["ffmpeg", "-version"], "F4"),
        ("Node.js", ["node", "--version"], "F2"),
        ("npm", ["npm", "--version"], "F2"),
        ("pnpm", ["pnpm", "--version"], "F2"),
        ("rustc", ["rustc", "--version"], "F1"),
        ("cargo", ["cargo", "--version"], "F1"),
        ("CMake", ["cmake", "--version"], "F3"),
        ("clang (LLVM)", ["clang", "--version"], "F3"),
        ("protoc", ["protoc", "--version"], "F3"),
        ("nvcc (CUDA toolkit, volitelné)", ["nvcc", "--version"], ""),
        ("strata (backend B, volitelně – A/B F0)", ["strata", "--version"], ""),
        ("unsloth CLI (volitelně – Desktop/Studio)", ["unsloth", "--version"], ""),
    ]
    for name, cmd, phase in tools:
        v = version_of(cmd)
        if v:
            add("nástroje", name, OK, v, phase)
        else:
            add("nástroje", name, FAIL if phase == "F0" else WARN, "nenalezeno", phase)
    if sys.version_info < (3, 11):
        add("nástroje", "Python ≥ 3.11 (tomllib)", FAIL, sys.version, "F0")

    msvc = Path(os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)")) / "Microsoft Visual Studio" / "Installer" / "vswhere.exe"
    if os.name == "nt":
        if msvc.exists():
            out = subprocess.run([str(msvc), "-products", "*", "-requires", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
                                  "-property", "displayName"], capture_output=True, text=True, errors="replace")
            name = out.stdout.strip().splitlines()
            add("nástroje", "MSVC C++ Build Tools", OK if name else WARN, name[0] if name else "VC Tools nenalezeny", "F1")
        else:
            add("nástroje", "MSVC C++ Build Tools", WARN, "vswhere nenalezen – Build Tools nejspíš chybí", "F1")

    # --- hardware ------------------------------------------------------------------------
    smi = shutil.which("nvidia-smi")
    if smi:
        out = subprocess.run([smi, "--query-gpu=name,memory.total,memory.used,driver_version", "--format=csv,noheader"],
                             capture_output=True, text=True, errors="replace")
        add("hardware", "GPU", OK if out.returncode == 0 else WARN, out.stdout.strip() or out.stderr.strip(), "F0")
    else:
        add("hardware", "GPU", FAIL, "nvidia-smi nenalezen", "F0")
    mem = mem_gb()
    if mem:
        total, avail = mem
        add("hardware", "RAM", OK if avail >= 6 else WARN,
            f"{total:.1f} GB celkem, volno {avail:.1f} GB" + ("" if avail >= 6 else " – zavři náročné aplikace před startem modelu"), "F0")
    du = shutil.disk_usage(ROOT)
    add("hardware", "Disk (repo)", OK if du.free > 30 * 1024**3 else WARN, f"volno {du.free / 1024**3:.0f} GB", "F0")

    # --- llama.cpp a model ---------------------------------------------------------------
    server = resolve(cfg["paths"]["llamacpp_dir"]) / exe("llama-server")
    if server.exists():
        v = version_of([str(server), "--version"]) or "?"
        out = subprocess.run([str(server), "--version"], capture_output=True, text=True, errors="replace")
        ver = " ".join((out.stdout + out.stderr).split())[:120]
        add("inference", "llama-server", OK, f"{server} | {ver or v}", "F0")
    else:
        add("inference", "llama-server", FAIL, f"nenalezen: {server} – python scripts/fetch_models.py main", "F0")

    backend = cfg.get("inference", {}).get("backend", "llama.cpp")
    add("inference", "zvolený backend", OK, f"{backend} ([inference] backend v config/golem.toml)", "F0")
    if backend == "strata" and not shutil.which(cfg["llm"]["strata"].get("cli", "strata")):
        add("inference", "Strata", FAIL, "backend = strata, ale příkaz 'strata' chybí (docs/15 kap. 1a)", "F0")

    m = cfg["llm"]["main"]
    model = resolve(m["model"])
    if model.exists():
        parts = sorted(model.parent.glob(model.name.replace("00001-of-", "*-of-")))
        size = sum(p.stat().st_size for p in parts) / 1024**3
        add("model", "Qwen4 hlavní model", OK, f"{len(parts)} části, {size:.1f} GB", "F0")
        if "-of-" in model.name:
            total_parts = int(model.stem.rsplit("-of-", 1)[1])
            if len(parts) != total_parts:
                add("model", "části modelu", FAIL, f"nalezeno {len(parts)} z {total_parts}", "F0")
    else:
        add("model", "Qwen4 hlavní model", FAIL, f"nenalezen: {model} – python scripts/fetch_models.py main", "F0")
    mp = resolve(m.get("mmproj", ""))
    add("model", "mmproj (vision)", OK if m.get("mmproj") and mp.exists() else WARN,
        f"{mp.stat().st_size / 1024**3:.2f} GB" if m.get("mmproj") and mp.exists() else "chybí – bez vidění", "F0")
    for lora in m.get("lora", []):
        lp = resolve(lora["path"])
        add("model", f"LoRA {lp.name}", OK if lp.exists() else FAIL, str(lp), "F0")

    # --- média ---------------------------------------------------------------------------
    media = cfg.get("media", {})
    for part, label in [("image", "obrázky"), ("audio", "hudba a zvuky")]:
        prog = resolve(media.get(part, {}).get("exe", "?"))
        add("média", label, OK if prog.is_file() else WARN,
            str(prog) if prog.is_file() else f"chybí: python scripts/fetch_models.py {part}", "F4")
    voice = resolve(exe(cfg.get("voice", {}).get("exe", "?")))
    add("média", "hlas (golem-voice)", OK if voice.is_file() else WARN,
        str(voice) if voice.is_file() else "chybí: python scripts/fetch_models.py voice, pak scripts/build_voice.py", "F4")

    # --- porty ---------------------------------------------------------------------------
    for label, port in [("golem-daemon", cfg["server"]["port"]), ("llm.main", m["port"])]:
        add("porty", f"{label} :{port}", WARN if port_in_use("127.0.0.1", port) else OK,
            "obsazený (běží už?)" if port_in_use("127.0.0.1", port) else "volný", "F0")
    if port_in_use("127.0.0.1", 8080):
        add("porty", "Hermes Local AI :8080", WARN, "běží – drží velký model v RAM; před startem GOLEM modelu zavřít", "F0")

    # --- výstup --------------------------------------------------------------------------
    if a.json:
        print(json.dumps(rows, ensure_ascii=False, indent=2))
    else:
        area = None
        for r in rows:
            if r["area"] != area:
                area = r["area"]
                print(f"\n== {area.upper()} ==")
            phase = f" [{r['phase']}]" if r["phase"] else ""
            print(f"  [{r['status']}] {r['name']}{phase}: {r['detail']}")
        print("\nLegenda: [OK] v pořádku, [!!] chybí/varování (potřeba až ve fázi v závorce), [XX] chybí pro F0")
    return 1 if any(r["status"] == FAIL for r in rows) else 0


if __name__ == "__main__":
    sys.exit(main())
