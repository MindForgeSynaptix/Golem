#!/usr/bin/env python3
"""
Prokládané srovnání GOLEM vs. Hermes na úlohách golem-bench (akceptace F2, měření 2).

    python scripts/bench_vs_hermes.py --rounds 5
    python scripts/bench_vs_hermes.py --resume data/eval/m2/20261216-150000

Na rozdíl od měření 1 (celé kolo jednoho harnessu, pak celé kolo druhého) se harnessy střídají
po každé úloze: v kole r u úlohy i jde první GOLEM, když je (r + i) sudé, jinak Hermes. Kolísání
rychlosti serveru tak dopadá na oba stejně.

- GOLEM: `target/release/golem.exe eval --task <id> --variant f2-m2-r<r> --auto-approve`,
  výsledek se čte z data/eval/eval.db (eval_results).
- Hermes: stejné funkce jako scripts/bench_hermes.py (izolace --safe-mode, stejné úlohy,
  fixture, setup, prompt i verifikátor).
- Pojistky z bench_hermes.py: server musí mít načtený --expect-model, na :8080/:8081 nesmí běžet
  Local AI, po dobu běhu drží runner port 8081 zástupným socketem (autostart plugin Hermesu)
  a po každém pokusu kontroluje :8080.

Výstup: data/eval/m2/<čas>/progress.jsonl (řádek na pokus), hermes/…, report.md, report.json.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import math
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

import bench_hermes as bh
from golem_common import ROOT, port_in_use, utf8_console

GOLEM_EXE = ROOT / "target" / "release" / "golem.exe"
EVAL_DB = ROOT / "data" / "eval" / "eval.db"


def golem_runs(variant: str) -> set[str]:
    if not EVAL_DB.exists():
        return set()
    with sqlite3.connect(f"file:{EVAL_DB.as_posix()}?mode=ro", uri=True) as c:
        return {r[0] for r in c.execute("select run_id from eval_runs where variant_id = ?", (variant,))}


def run_golem(task: dict, variant: str, log: Path) -> dict:
    before = golem_runs(variant)
    cmd = [str(GOLEM_EXE), "eval", "--task", task["id"], "--repeat", "1", "--variant", variant,
           "--auto-approve"]
    started = time.monotonic()
    with open(log, "w", encoding="utf-8") as out:
        try:
            subprocess.run(cmd, cwd=ROOT, stdin=subprocess.DEVNULL, stdout=out, stderr=subprocess.STDOUT,
                           timeout=int(task.get("timeout_s", 900)) + 600)
        except subprocess.TimeoutExpired:
            return {"pass": False, "time_s": round(time.monotonic() - started, 1), "error": "runner timeout"}
    new = golem_runs(variant) - before
    with sqlite3.connect(f"file:{EVAL_DB.as_posix()}?mode=ro", uri=True) as c:
        c.row_factory = sqlite3.Row
        rows = [dict(r) for r in c.execute(
            f"select * from eval_results where task_id = ? and run_id in ({','.join('?' * len(new))})",
            (task["id"], *new))] if new else []
    if len(rows) != 1:
        return {"pass": False, "time_s": round(time.monotonic() - started, 1),
                "error": f"v eval.db {len(rows)} výsledků (log {log.name})"}
    r = rows[0]
    return {"pass": r["status"] == "pass", "time_s": round((r["time_ms"] or 0) / 1000, 1),
            "tool_calls": r["tool_calls"], "tool_errors": r["tool_errors"], "turns": r["turns"],
            "tokens_out": r["tokens_out"], "gen_tok_s": r["gen_tok_s"], "status": r["status"],
            "run_id": r["run_id"], "session_id": r["session_id"]}


def run_hermes(task: dict, slot: Path, a) -> dict:
    work = slot / "work"
    slot.mkdir(parents=True, exist_ok=True)
    if work.exists():
        import shutil
        shutil.rmtree(work)
    bh.prepare(task, work)
    res = bh.run_hermes(task, work, slot, a)
    ok, detail = (False, "časový limit") if res["exit"] == "timeout" else bh.verify(task, work)
    out = {"pass": ok, **{k: res[k] for k in ("time_s", "tool_calls", "tool_errors", "tokens_out", "exit")},
           "verifier": detail[-600:]}
    (slot / "result.json").write_text(json.dumps(out, ensure_ascii=False, indent=2), encoding="utf-8")
    return out


def fisher_two_sided(a: int, b: int, c: int, d: int) -> float:
    """Fisherův exaktní test pro tabulku [[a, b], [c, d]] (pass/fail × harness)."""
    n, r1, c1 = a + b + c + d, a + b, a + c
    def p(x: int) -> float:
        return math.comb(c1, x) * math.comb(n - c1, r1 - x) / math.comb(n, r1)
    p0 = p(a)
    lo, hi = max(0, r1 + c1 - n), min(r1, c1)
    return min(1.0, sum(p(x) for x in range(lo, hi + 1) if p(x) <= p0 * (1 + 1e-9)))


def report(out_dir: Path, rows: list[dict], meta: dict) -> str:
    ids = list(dict.fromkeys(r["task"] for r in rows))
    md = [f"# Měření 2: GOLEM vs. Hermes – {out_dir.name}\n",
          f"Model {meta['model_path_name']} · {meta['rounds']} kol · prokládání po úlohách · "
          f"Hermes {meta['hermes_version']}\n",
          "| Úloha | GOLEM | Hermes | Ø čas G / H | Ø nástrojů G / H |", "|---|---|---|---|---|"]
    tot = {"golem": [0, 0], "hermes": [0, 0]}
    fam = {}
    for i in ids:
        cell = {}
        for h in ("golem", "hermes"):
            rs = [r for r in rows if r["task"] == i and r["harness"] == h]
            p = sum(r["pass"] for r in rs)
            tot[h][0] += p
            tot[h][1] += len(rs)
            f = fam.setdefault(i.split("/")[0].split("-")[0], {"golem": [0, 0], "hermes": [0, 0]})
            f[h][0] += p
            f[h][1] += len(rs)
            avg = lambda k: sum((r.get(k) or 0) for r in rs) / len(rs) if rs else 0
            cell[h] = (p, len(rs), avg("time_s"), avg("tool_calls"))
        g, h = cell["golem"], cell["hermes"]
        md.append(f"| {i} | {g[0]}/{g[1]} | {h[0]}/{h[1]} | {g[2]:.0f} s / {h[2]:.0f} s | {g[3]:.1f} / {h[3]:.1f} |")
    (gp, gn), (hp, hn) = tot["golem"], tot["hermes"]
    md.append(f"| **Celkem** | **{gp}/{gn}** | **{hp}/{hn}** | | |\n")
    md.append(f"Fisherův test (oboustranný): p = {fisher_two_sided(gp, gn - gp, hp, hn - hp):.2f}\n")
    for k, f in fam.items():
        (a, b), (c, d) = f["golem"], f["hermes"]
        md.append(f"- {k}: GOLEM {a}/{b}, Hermes {c}/{d}, p = {fisher_two_sided(a, b - a, c, d - c):.2f}")
    md.append("")
    text = "\n".join(md) + "\n"
    (out_dir / "report.md").write_text(text, encoding="utf-8")
    (out_dir / "report.json").write_text(json.dumps({**meta, "rows": rows}, ensure_ascii=False, indent=2),
                                         encoding="utf-8")
    return text


def main() -> int:
    utf8_console()
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--family", default="coding-fix,coding-new,agentic")
    ap.add_argument("--task")
    ap.add_argument("--rounds", type=int, default=5)
    ap.add_argument("--resume", help="složka rozběhnutého měření, které se má dokončit")
    ap.add_argument("--variant-prefix", default="f2-m2")
    ap.add_argument("--base-url", default="http://127.0.0.1:7701/v1")
    ap.add_argument("--model", default="golem-main")
    ap.add_argument("--reasoning", default="high")
    ap.add_argument("--toolsets", default="terminal,file")
    ap.add_argument("--hermes", default=bh.shutil.which("hermes") or "hermes")
    ap.add_argument("--expect-model", default="Qwen4-35B-A3B-UD-Q2_K_XL")
    a = ap.parse_args()

    if not GOLEM_EXE.exists():
        print(f"chybí {GOLEM_EXE} – nejdřív cargo build --release -p golem-cli", file=sys.stderr)
        return 2
    model_path = bh.served_model(a.base_url)
    if a.expect_model.lower() not in Path(model_path).name.lower():
        print(f"server na {a.base_url} má načtený {model_path!r}, ne {a.expect_model}", file=sys.stderr)
        return 2
    for port in (bh.AUTOSTART_PORT, bh.OTHER_LLM_PORT):
        if port_in_use("127.0.0.1", port):
            print(f"na portu {port} běží Local AI – druhý model v paměti zkreslí měření; zavři ho", file=sys.stderr)
            return 2
    guard = bh.hold_port(bh.AUTOSTART_PORT)

    tasks = bh.load_tasks([f for f in a.family.split(",") if f], a.task)
    if not tasks:
        print("filtru neodpovídá žádná úloha", file=sys.stderr)
        return 2
    version = subprocess.run([a.hermes, "--version"], capture_output=True, text=True, encoding="utf-8",
                             errors="replace").stdout.splitlines()[:1]
    out_dir = Path(a.resume) if a.resume else ROOT / "data" / "eval" / "m2" / dt.datetime.now().strftime("%Y%m%d-%H%M%S")
    out_dir.mkdir(parents=True, exist_ok=True)
    progress = out_dir / "progress.jsonl"
    rows = [json.loads(l) for l in progress.read_text(encoding="utf-8").splitlines() if l.strip()] \
        if progress.exists() else []
    done = {(r["round"], r["task"], r["harness"]) for r in rows}
    meta = {"model_path": model_path, "model_path_name": Path(model_path).name, "rounds": a.rounds,
            "hermes_version": version[0] if version else "?", "base_url": a.base_url,
            "tasks": [t["id"] for t in tasks], "variant_prefix": a.variant_prefix}
    print(f"Měření 2 · {len(tasks)} úloh × {a.rounds} kol × 2 harnessy · {meta['model_path_name']}\n"
          f"  výstupy: {out_dir} · hotovo {len(done)} pokusů", flush=True)

    for r in range(1, a.rounds + 1):
        for i, t in enumerate(tasks):
            order = ("golem", "hermes") if (r + i) % 2 == 0 else ("hermes", "golem")
            for h in order:
                if (r, t["id"], h) in done:
                    continue
                stamp = dt.datetime.now().strftime("%H:%M:%S")
                slot = out_dir / h / t["id"].replace("/", "__") / str(r)
                slot.mkdir(parents=True, exist_ok=True)
                if h == "golem":
                    res = run_golem(t, f"{a.variant_prefix}-r{r}", slot / "golem.log")
                else:
                    res = run_hermes(t, slot, a)
                if port_in_use("127.0.0.1", bh.OTHER_LLM_PORT):
                    print(f"na portu {bh.OTHER_LLM_PORT} se spustil jiný model – měření přerušeno "
                          f"(pokračuj přes --resume {out_dir})", file=sys.stderr)
                    guard.close()
                    return 3
                row = {"round": r, "task": t["id"], "harness": h, "start": stamp, **res}
                rows.append(row)
                with open(progress, "a", encoding="utf-8") as f:
                    f.write(json.dumps(row, ensure_ascii=False) + "\n")
                tps = f", {res['gen_tok_s']:.1f} tok/s" if res.get("gen_tok_s") else ""
                print(f"  [{stamp}] k{r} {'✓' if res['pass'] else '✗'} {h:6} {t['id']}: {res['time_s']:.0f} s,"
                      f" nástroje {res.get('tool_calls')}{tps}{' · ' + res['error'] if res.get('error') else ''}",
                      flush=True)
        report(out_dir, rows, meta)

    guard.close()
    print(report(out_dir, rows, meta))
    return 0


if __name__ == "__main__":
    sys.exit(main())
