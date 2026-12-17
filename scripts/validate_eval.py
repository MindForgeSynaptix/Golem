#!/usr/bin/env python3
"""
Kontrola golem-bench úloh (eval/tasks/**/*.toml).

    python scripts/validate_eval.py                    # povinná pole, existence souborů
    python scripts/validate_eval.py --check-reference  # navíc: verifikátor projde na reference/ a selže na workspace/

Konvence runneru (F1): agent pracuje v kopii fixture/workspace; po dokončení runner přidá
fixture/tests_hidden do pracovního adresáře a spustí verifier.command v něm.
`${eval}` v cestách = absolutní cesta ke složce eval/.
"""

from __future__ import annotations

import argparse
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

from golem_common import ROOT, utf8_console

EVAL = ROOT / "eval"
REQUIRED = ["id", "family", "split", "prompt_file", "verifier"]
FAMILIES = {"reasoning", "coding-fix", "coding-new", "agentic", "tool-use", "web-app", "czech",
            "long-context", "memory", "safety", "voice", "media"}


def expand(s: str) -> str:
    return s.replace("${eval}", str(EVAL).replace("\\", "/"))


def run_verifier(task: dict, workdir: Path) -> int:
    v = task["verifier"]
    env = os.environ.copy()
    for k, val in (v.get("env") or {}).items():
        env[k] = str(workdir / val) if val == "." else expand(str(val))
    proc = subprocess.run(expand(v["command"]), shell=True, cwd=workdir, env=env, capture_output=True, text=True,
                          encoding="utf-8", errors="replace", timeout=300)
    return proc.returncode


def run_setup(task: dict, work: Path) -> None:
    for cmd in task.get("setup") or []:
        subprocess.run(cmd, shell=True, cwd=work, check=True, capture_output=True, timeout=60)


def check_reference(task: dict, fixture: Path) -> list[str]:
    """Úloha se `setup` (agentic, git): obě varianty začnou z workspace/ po setupu; reference/
    se pak nakopíruje přes ni a commitne zprávou `reference_commit` (stav po práci agenta)."""
    errs = []
    hidden = fixture / "tests_hidden"
    for label, src, want_pass in (("reference", fixture / "reference", True), ("workspace", fixture / "workspace", False)):
        if not src.exists():
            continue
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp) / "w"
            if task.get("setup"):
                shutil.copytree(fixture / "workspace", work)
                run_setup(task, work)
                if label == "reference":
                    shutil.copytree(src, work, dirs_exist_ok=True)
                    msg = task.get("reference_commit", "reference")
                    subprocess.run(f'git add -A && git commit -qm "{msg}"', shell=True, cwd=work, check=True,
                                   capture_output=True, timeout=60)
            else:
                shutil.copytree(src, work)
            if hidden.exists():
                shutil.copytree(hidden, work / "tests_hidden")
            code = run_verifier(task, work)
            passed = code == 0
            print(f"      {label}: verifier exit {code} → {'PROŠLO' if passed else 'NEPROŠLO'}"
                  f" (očekáváno {'projít' if want_pass else 'selhat'})")
            if passed != want_pass:
                errs.append(f"{label}: verifikátor se chová opačně, než má")
    return errs


def main() -> int:
    utf8_console()
    ap = argparse.ArgumentParser()
    ap.add_argument("--check-reference", action="store_true")
    a = ap.parse_args()

    tasks = sorted((EVAL / "tasks").rglob("*.toml"))
    total_errs = 0
    for path in tasks:
        errs: list[str] = []
        warns: list[str] = []
        task = tomllib.loads(path.read_text(encoding="utf-8"))
        for key in REQUIRED:
            if key not in task:
                errs.append(f"chybí pole '{key}'")
        rel_id = f"{path.parent.name}/{path.stem}"
        if task.get("id") != rel_id:
            errs.append(f"id '{task.get('id')}' neodpovídá cestě '{rel_id}'")
        if task.get("family") not in FAMILIES:
            errs.append(f"neznámá rodina '{task.get('family')}'")
        if task.get("split") not in ("dev", "holdout"):
            errs.append("split musí být dev nebo holdout")
        if "prompt_file" in task and not (path.parent / task["prompt_file"]).exists():
            errs.append(f"prompt_file nenalezen: {task['prompt_file']}")
        fixture = None
        if task.get("fixture"):
            fixture = EVAL / task["fixture"]
            if not (fixture / "workspace").exists():
                errs.append(f"fixture bez workspace/: {task['fixture']}")
        for ref in re.findall(r"\$\{eval\}/([^\s\"',]+)", path.read_text(encoding="utf-8")):
            if not (EVAL / ref).exists():
                errs.append(f"odkazovaný soubor neexistuje: eval/{ref}")
            elif ref.endswith("webcheck_headless.py"):
                warns.append("headless webcheck je zatím stub (F2)")
        status = "OK" if not errs else "CHYBA"
        print(f"[{status}] {rel_id}" + (f"  ({'; '.join(warns)})" if warns else ""))
        for e in errs:
            print(f"      - {e}")
        if a.check_reference and fixture and task.get("verifier", {}).get("kind") == "command" and not errs:
            errs += check_reference(task, fixture)
        total_errs += len(errs)

    print(f"\n{len(tasks)} úloh, chyb: {total_errs}")
    return 1 if total_errs else 0


if __name__ == "__main__":
    sys.exit(main())
