#!/usr/bin/env python3
"""
Baseline Hermesu na úlohách golem-bench (akceptace F2: „coding/agentic ≥ baseline Hermesu se
stejným modelem“, docs/14).

    python scripts/bench_hermes.py --family coding-fix,coding-new,agentic --repeat 3
    python scripts/bench_hermes.py --task slugify --repeat 1

Stejné úlohy, fixtures, `setup`, prompt i verifikátor jako `golem eval`; agentem je Hermes Agent
(`hermes chat --oneshot`) proti stejnému llama-serveru. Hermes běží izolovaně od uživatelova
nastavení: `--safe-mode` (bez config.yaml, SOUL/AGENTS, paměti, skillů, pluginů a MCP v klientu),
`--source tool` (běhy se neukážou v seznamu relací), jen sady nástrojů `terminal,file`.
Na nic se neptá (stdin je prázdný) – běžné příkazy Hermes spouští sám, nebezpečné odmítne.

Pojistky férového srovnání (měření 1, 16. 12. 2026):
- před během se přes /props ověří, že server na --base-url má načtený model --expect-model
  (výchozí Qwen4-35B-A3B Q2 – stejný, se kterým běží `golem eval`); cesta k modelu jde do reportu;
- brána Hermesu načítá uživatelovy pluginy i s --safe-mode a plugin local-ai-autostart otevře
  Local AI (druhý model v paměti), kdykoli běží hermes.exe a na portu 8081 nic neposlouchá.
  Runner proto po dobu běhu drží port 8081 zástupným socketem (konfigurace se nemění) a po každé
  úloze kontroluje, že na portu 8080 neběží jiný model; jinak běh zastaví.

Výstup: data/eval/hermes/<čas>/ (pracovní složky, stream-json, report.md, report.json).
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import shutil
import subprocess
import sys
import time
import tomllib
from pathlib import Path

from golem_common import ROOT, port_in_use, utf8_console

AUTOSTART_PORT = 8081  # Local AI router uživatelova Hermesu (plugin local-ai-autostart)
OTHER_LLM_PORT = 8080  # llama-server Local AI

EVAL = ROOT / "eval"


def expand(s: str) -> str:
    return s.replace("${eval}", str(EVAL).replace("\\", "/"))


def load_tasks(families: list[str], task_filter: str | None) -> list[dict]:
    tasks = []
    for path in sorted((EVAL / "tasks").rglob("*.toml")):
        t = tomllib.loads(path.read_text(encoding="utf-8"))
        t["_dir"] = path.parent
        if t.get("split") != "dev" or (families and t.get("family") not in families):
            continue
        if task_filter and task_filter not in t["id"]:
            continue
        if t["verifier"].get("kind") != "command":
            continue  # baseline jen pro úlohy s příkazovým verifikátorem (coding, agentic, tool-use)
        tasks.append(t)
    return tasks


def prepare(task: dict, work: Path) -> None:
    fx = EVAL / task["fixture"] if task.get("fixture") else None
    if fx:
        src = fx / "workspace" if (fx / "workspace").is_dir() else fx
        shutil.copytree(src, work)
    else:
        work.mkdir(parents=True)
    for cmd in task.get("setup") or []:
        subprocess.run(cmd, shell=True, cwd=work, check=True, capture_output=True, timeout=120)


def prompt_of(task: dict) -> str:
    p = (task["_dir"] / task["prompt_file"]).read_text(encoding="utf-8")
    if task.get("extra_instruction"):
        p += "\n\n" + task["extra_instruction"]
    return p.replace("${golem}", str(ROOT).replace("\\", "/"))


def verify(task: dict, work: Path) -> tuple[bool, str]:
    hidden = EVAL / task["fixture"] / "tests_hidden" if task.get("fixture") else None
    if hidden and hidden.is_dir():
        shutil.copytree(hidden, work / "tests_hidden", dirs_exist_ok=True)
    v = task["verifier"]
    env = {**os.environ, "PYTHONIOENCODING": "utf-8", "PYTHONUTF8": "1"}
    for k, val in (v.get("env") or {}).items():
        env[k] = str(work) if val == "." else expand(str(val))
    try:
        r = subprocess.run(expand(v["command"]), shell=True, cwd=work, env=env, capture_output=True,
                           text=True, encoding="utf-8", errors="replace", timeout=300)
    except subprocess.TimeoutExpired:
        return False, "verifikátor překročil 300 s"
    out = (r.stdout + r.stderr).strip()
    return r.returncode == 0, out[-1500:]


def run_hermes(task: dict, work: Path, slot: Path, a) -> dict:
    (slot / "prompt.txt").write_text(prompt_of(task), encoding="utf-8")
    timeout = int(task.get("timeout_s", 900))
    cmd = [a.hermes, "chat", "--oneshot", "--query-file", str(slot / "prompt.txt"),
           "--provider", "custom", "--base-url", a.base_url, "--api-key", "local", "-m", a.model,
           "--safe-mode", "--source", "tool", "-t", a.toolsets,
           "--max-turns", str(task.get("max_turns", 40)),
           "--reasoning", a.reasoning, "--format", "stream-json", "--in", str(work)]
    started = time.monotonic()
    with open(slot / "stream.jsonl", "w", encoding="utf-8") as out, open(slot / "stderr.txt", "w", encoding="utf-8") as err:
        try:
            # limit jako golem eval: po timeout_s konec, pokus se počítá jako neúspěch
            p = subprocess.run(cmd, cwd=work, stdin=subprocess.DEVNULL, stdout=out, stderr=err,
                               timeout=timeout)
            code = p.returncode
        except subprocess.TimeoutExpired:
            code = "timeout"
    elapsed = time.monotonic() - started
    res = {"exit": code, "time_s": round(elapsed, 1), "tool_calls": 0, "tool_errors": 0,
           "tokens_in": 0, "tokens_out": 0, "final_text": ""}
    for line in (slot / "stream.jsonl").read_text(encoding="utf-8", errors="replace").splitlines():
        try:
            e = json.loads(line)
        except json.JSONDecodeError:
            continue
        if e.get("type") == "tool_use":
            res["tool_calls"] += 1
        elif e.get("type") == "tool_result" and e.get("is_error"):
            res["tool_errors"] += 1
        elif e.get("type") == "result":
            res["final_text"] = (e.get("text") or "")[-1500:]
            tok = e.get("tokens") or {}
            res["tokens_in"], res["tokens_out"] = tok.get("input", 0), tok.get("output", 0)
    return res


def served_model(base_url: str) -> str:
    """Cesta k modelu, který server opravdu načetl (llama-server /props)."""
    import urllib.request
    root = base_url.rstrip("/").removesuffix("/v1")
    with urllib.request.urlopen(root + "/props", timeout=10) as r:
        return json.loads(r.read().decode("utf-8")).get("model_path", "")


def hold_port(port: int):
    """Zástupný posluchač, aby autostart plugin Hermesu nespouštěl Local AI (viz docstring)."""
    import socket
    s = socket.socket()
    s.bind(("127.0.0.1", port))
    s.listen(16)
    return s


def main() -> int:
    utf8_console()
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--family", default="coding-fix,coding-new,agentic")
    ap.add_argument("--task")
    ap.add_argument("--repeat", type=int, default=1)
    ap.add_argument("--base-url", default="http://127.0.0.1:7701/v1")
    ap.add_argument("--model", default="golem-main")
    ap.add_argument("--reasoning", default="high", help="jako profil think GOLEMu (reasoning_effort high)")
    ap.add_argument("--toolsets", default="terminal,file")
    ap.add_argument("--hermes", default=shutil.which("hermes") or "hermes")
    ap.add_argument("--expect-model", default="Qwen4-35B-A3B-UD-Q2_K_XL",
                    help="část názvu souboru modelu, který musí server mít načtený")
    a = ap.parse_args()

    model_path = served_model(a.base_url)
    if a.expect_model.lower() not in Path(model_path).name.lower():
        print(f"server na {a.base_url} má načtený {model_path!r}, ne {a.expect_model}", file=sys.stderr)
        return 2
    for port, what in ((AUTOSTART_PORT, "Local AI (router)"), (OTHER_LLM_PORT, "Local AI (llama-server)")):
        if port_in_use("127.0.0.1", port):
            print(f"na portu {port} běží {what} – druhý model v paměti zkreslí měření; zavři ho", file=sys.stderr)
            return 2
    guard = hold_port(AUTOSTART_PORT)

    families = [f for f in a.family.split(",") if f]
    tasks = load_tasks(families, a.task)
    if not tasks:
        print("filtru neodpovídá žádná úloha", file=sys.stderr)
        return 2
    version = subprocess.run([a.hermes, "--version"], capture_output=True, text=True, encoding="utf-8",
                             errors="replace").stdout.splitlines()[:1]
    run_dir = ROOT / "data" / "eval" / "hermes" / dt.datetime.now().strftime("%Y%m%d-%H%M%S")
    run_dir.mkdir(parents=True)
    print(f"Hermes baseline · {len(tasks)} úloh × {a.repeat} · {a.base_url} · {version[0] if version else '?'}\n"
          f"  výstupy: {run_dir}", flush=True)
    rows = []
    started_all = time.monotonic()
    for t in tasks:
        for n in range(1, a.repeat + 1):
            slot = run_dir / t["id"].replace("/", "__") / str(n)
            work = slot / "work"
            slot.mkdir(parents=True)
            prepare(t, work)
            res = run_hermes(t, work, slot, a)
            if port_in_use("127.0.0.1", OTHER_LLM_PORT):
                print(f"během úlohy se na portu {OTHER_LLM_PORT} spustil jiný model – měření přerušeno",
                      file=sys.stderr)
                guard.close()
                return 3
            ok, detail = (False, "časový limit") if res["exit"] == "timeout" else verify(t, work)
            row = {"task": t["id"], "family": t["family"], "attempt": n, "pass": ok, **res, "verifier": detail}
            rows.append(row)
            (slot / "result.json").write_text(json.dumps(row, ensure_ascii=False, indent=2), encoding="utf-8")
            print(f"  {'✓' if ok else '✗'} {t['id']} #{n}: {res['time_s']:.0f} s, nástroje {res['tool_calls']}"
                  f" (chyby {res['tool_errors']}), exit {res['exit']}", flush=True)

    guard.close()
    ids = list(dict.fromkeys(r["task"] for r in rows))
    md = [f"# Hermes baseline – {run_dir.name}\n",
          f"Hermes: {version[0] if version else '?'} · model {Path(model_path).name} ({a.model} @ {a.base_url})"
          f" · reasoning {a.reasoning}"
          f" · nástroje {a.toolsets} · celkem {time.monotonic() - started_all:.0f} s\n",
          "| Úloha | Výsledek | Ø čas | Nástroje (chyby) | Ø tokeny out |", "|---|---|---|---|---|"]
    summary = []
    for i in ids:
        rs = [r for r in rows if r["task"] == i]
        p = sum(r["pass"] for r in rs)
        avg = lambda k: sum(r[k] for r in rs) / len(rs)
        md.append(f"| {i} | {p}/{len(rs)} | {avg('time_s'):.0f} s | {sum(r['tool_calls'] for r in rs)}"
                  f" ({sum(r['tool_errors'] for r in rs)}) | {avg('tokens_out'):.0f} |")
        summary.append({"task": i, "passed": p, "attempts": len(rs), "avg_time_s": round(avg("time_s"), 1)})
    total = sum(r["pass"] for r in rows)
    md.append(f"\n**Celkem: {total}/{len(rows)}**")
    (run_dir / "report.md").write_text("\n".join(md) + "\n", encoding="utf-8")
    (run_dir / "report.json").write_text(json.dumps({"run": run_dir.name, "hermes": version, "model": a.model, "model_path": model_path,
                                                     "base_url": a.base_url, "tasks": summary, "rows": rows},
                                                    ensure_ascii=False, indent=2), encoding="utf-8")
    print("\n".join(md))
    return 0


if __name__ == "__main__":
    sys.exit(main())
