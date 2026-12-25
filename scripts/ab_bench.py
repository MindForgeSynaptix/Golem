#!/usr/bin/env python3
"""
A/B benchmark inferenčních backendů GOLEMu (docs/17 kap. 5, protokol docs/16 kap. 5).

Měří běžící OpenAI-kompatibilní server (llama.cpp nebo Strata) stejnou sadou a zapíše JSON:

    python scripts/ab_bench.py --label llama-A1 --out eval/reports/ab/llama-A1.json
    python scripts/ab_bench.py --label strata-B1 --out eval/reports/ab/strata-B1.json
    python scripts/ab_bench.py --summary eval/reports/ab           # tabulka ze všech JSON

Případy (každý prompt začíná unikátní značkou, aby cache nezkreslila „čerstvý“ prefill):
  chat      krátká otázka, 200 tokenů odpovědi (generování)
  code      krátké zadání, 300 tokenů kódu (generování; tady nejvíc pomáhá předvídání tokenů)
  p4k/p16k  čerstvý prompt ~4K / ~16K tokenů, 32 tokenů odpovědi (prefill, TTFT)
  agent     5 tahů: systémový prompt + 3 nástroje, každý tah přidá ~1 500 slov souboru a pokračuje
            z vlastních odpovědí (jak to dělají agentní klienti) – prefill přírůstku, TTFT, generování
  tool      jedno volání nástroje (validita)
Čas se měří na klientovi (streaming): TTFT = první obsahový token, generování = tokeny / čas po něm.
Tokeny odpovědi se počítají z `usage.completion_tokens` (nebo z počtu chunků, když chybí).
"""

from __future__ import annotations

import argparse
import csv
import json
import os
import random
import statistics
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from golem_common import load_config, main_llm_url, utf8_console  # noqa: E402

WORDS = ("model expert cache prefill decode token vrstva paměť grafika procesor disk soubor agent nástroj "
         "plán úloha kontext slot kvantizace router zpráva odpověď rychlost měření výsledek").split()
FAST = {"temperature": 0.7, "top_p": 0.8, "top_k": 20, "presence_penalty": 1.5,
        "chat_template_kwargs": {"enable_thinking": False, "reasoning_effort": "off"}}
AUTH: dict = {}   # hlavička Authorization, když ji server vyžaduje (--key)
TOOLS = [{"type": "function", "function": {"name": n, "description": d, "parameters": {
    "type": "object", "properties": {"path": {"type": "string"}}, "required": ["path"]}}}
    for n, d in [("read_file", "Přečte soubor."), ("write_file", "Zapíše soubor."), ("list_dir", "Vypíše složku.")]]


def words(n: int, seed: int) -> str:
    r = random.Random(seed)
    return " ".join(r.choice(WORDS) for _ in range(n))


def stream_chat(url: str, model: str, messages: list, max_tokens: int, **extra) -> dict:
    body = {"model": model, "messages": messages, "max_tokens": max_tokens, "stream": True,
            "stream_options": {"include_usage": True}, "cache_prompt": True}
    body.update(FAST)
    body.update(extra)
    req = urllib.request.Request(f"{url}/v1/chat/completions", data=json.dumps(body).encode(),
                                 headers={"Content-Type": "application/json", **AUTH})
    t0 = time.perf_counter()
    first = None
    chunks = 0
    text = ""
    usage: dict = {}
    timings: dict = {}
    tool_calls = 0
    with urllib.request.urlopen(req, timeout=1800) as resp:
        for raw in resp:
            line = raw.decode("utf-8", "replace").strip()
            if not line.startswith("data:"):
                continue
            data = line[5:].strip()
            if data == "[DONE]":
                break
            try:
                ev = json.loads(data)
            except ValueError:
                continue
            usage = ev.get("usage") or usage
            timings = ev.get("timings") or timings
            for ch in ev.get("choices") or []:
                d = ch.get("delta") or {}
                piece = (d.get("content") or "") + (d.get("reasoning_content") or "")
                if d.get("tool_calls"):
                    tool_calls += 1
                    piece = piece or "x"
                if piece:
                    if first is None:
                        first = time.perf_counter()
                    chunks += 1
                    text += d.get("content") or ""
    end = time.perf_counter()
    n_out = usage.get("completion_tokens") or chunks
    gen_s = max(end - (first or end), 1e-6)
    return {"ttft_s": round((first or end) - t0, 3), "total_s": round(end - t0, 3), "out_tokens": n_out,
            "gen_tok_s": round((n_out - 1) / gen_s, 2) if n_out > 1 else None,
            "prompt_tokens": usage.get("prompt_tokens"), "server_timings": timings,
            "cached_tokens": (usage.get("prompt_tokens_details") or {}).get("cached_tokens"),
            "tool_call_chunks": tool_calls, "text": text[:300]}


def run(url: str, model: str, label: str) -> dict:
    tag = random.randint(10**8, 10**9)
    res: dict = {"label": label, "url": url, "model": model, "ts": time.strftime("%Y-%m-%d %H:%M:%S"), "cases": {}}

    def case(name, fn):
        print(f"  {name} …", flush=True)
        try:
            res["cases"][name] = fn()
        except Exception as e:  # noqa: BLE001
            res["cases"][name] = {"error": f"{type(e).__name__}: {e}"}
        r = res["cases"][name]
        print(f"    {json.dumps({k: v for k, v in r.items() if k not in ('text', 'server_timings', 'turns')}, ensure_ascii=False)}")

    # zahřátí (zahazuje se)
    stream_chat(url, model, [{"role": "user", "content": f"[{tag}-w] Ahoj, odpověz jedním slovem."}], 16)

    case("chat", lambda: stream_chat(url, model, [{"role": "user", "content":
         f"[{tag}-c] Popiš v deseti větách, jak funguje mixture-of-experts model."}], 200, ignore_eos=True))
    case("code", lambda: stream_chat(url, model, [{"role": "user", "content":
         f"[{tag}-k] Napiš v Pythonu třídu LRU cache s metodami get, put a delete a k ní testy v pytest. Jen kód."}],
         300, ignore_eos=True))
    case("p4k", lambda: stream_chat(url, model, [{"role": "user", "content":
         f"[{tag}-4] " + words(3300, tag) + "\nShrň to jednou větou."}], 32))
    case("p16k", lambda: stream_chat(url, model, [{"role": "user", "content":
         f"[{tag}-16] " + words(13200, tag + 1) + "\nShrň to jednou větou."}], 32))

    def agent():
        msgs = [{"role": "system", "content": f"[{tag}-a] Jsi programátorský agent. Odpovídej stručně česky."}]
        turns = []
        for i in range(5):
            msgs.append({"role": "user", "content": f"Soubor part{i}.txt:\n{words(1500, tag + 10 + i)}\n"
                                                    "Co je v něm nejčastější slovo? Odpověz krátce."})
            r = stream_chat(url, model, msgs, 64, tools=TOOLS)
            turns.append(r)
            msgs.append({"role": "assistant", "content": r["text"] or "OK"})
        return {"turns": turns,
                "ttft_s_median": statistics.median(t["ttft_s"] for t in turns[1:]),
                "gen_tok_s_median": statistics.median(t["gen_tok_s"] or 0 for t in turns),
                "total_s": round(sum(t["total_s"] for t in turns), 2)}

    case("agent", agent)
    case("tool", lambda: stream_chat(url, model, [{"role": "user", "content":
         f"[{tag}-t] Přečti soubor README.md. Použij nástroj."}], 128, tools=TOOLS,
         chat_template_kwargs={"enable_thinking": False, "reasoning_effort": "off"}, temperature=0.3))
    return res


ENGINES = ("llama-server", "bel-server", "qwen4_fast", "magnitude-inference", "strata")


def check_clean(url: str) -> tuple[list[str], str | None]:
    """Zapomenutá kopie enginu bere VRAM a zkreslí časy. Vrátí běžící enginy a případný důvod, proč neměřit."""
    if os.name != "nt":
        return [], None

    def lines(*cmd: str) -> list[str]:
        return subprocess.run(cmd, capture_output=True, text=True, errors="replace").stdout.splitlines()

    found = [(row[0], row[1]) for row in csv.reader(lines("tasklist", "/FO", "CSV", "/NH"))
             if len(row) > 1 and row[0].lower().startswith(ENGINES)]
    shown = [f"{name} (PID {pid})" for name, pid in found]
    port = url.rstrip("/").rsplit(":", 1)[-1]
    cols = [line.split() for line in lines("netstat", "-ano", "-p", "TCP")]
    listeners = {c[4] for c in cols if len(c) >= 5 and c[1].endswith(f":{port}") and c[2].endswith(":0")}
    if len(listeners) > 1:
        return shown, f"na portu {port} poslouchá víc procesů (PID {', '.join(sorted(listeners))})"
    # Magnitude má vždy řídicí a pracovní proces, ostatní enginy jeden
    names = [name for name, _ in found if not name.startswith("magnitude")]
    kinds = len(names) + (len(names) < len(found))
    return shown, "běží víc enginů naráz" if kinds > 1 else None


def summary(folder: Path) -> None:
    rows = []
    for f in sorted(folder.glob("*.json")):
        r = json.loads(f.read_text(encoding="utf-8"))
        c = r["cases"]
        g = lambda k, f2: (c.get(k) or {}).get(f2)  # noqa: E731
        p4 = c.get("p4k") or {}
        p16 = c.get("p16k") or {}
        pre = lambda p: round(p["prompt_tokens"] / p["ttft_s"]) if p.get("prompt_tokens") and p.get("ttft_s") else None  # noqa: E731
        rows.append((r["label"], g("chat", "gen_tok_s"), g("code", "gen_tok_s"), g("p4k", "ttft_s"), pre(p4), g("p16k", "ttft_s"), pre(p16),
                     g("agent", "ttft_s_median"), g("agent", "gen_tok_s_median"), g("agent", "total_s"),
                     "ano" if g("tool", "tool_call_chunks") else "ne"))
    head = ("běh", "chat gen tok/s", "kód gen tok/s", "4K TTFT s", "4K prefill tok/s", "16K TTFT s", "16K prefill tok/s",
            "agent TTFT s (med.)", "agent gen tok/s", "agent 5 tahů s", "tool call")
    print("| " + " | ".join(head) + " |")
    print("|" + "---|" * len(head))
    for row in rows:
        print("| " + " | ".join("–" if v is None else str(v) for v in row) + " |")


def main() -> int:
    utf8_console()
    ap = argparse.ArgumentParser()
    ap.add_argument("--label")
    ap.add_argument("--out")
    ap.add_argument("--url")
    ap.add_argument("--summary")
    ap.add_argument("--model", help="id modelu (výchozí: první z /v1/models)")
    ap.add_argument("--allow-others", action="store_true",
                    help="měřit, i když vedle běží další engine (např. embedding model)")
    ap.add_argument("--key", help="klíč do hlavičky Authorization")
    a = ap.parse_args()
    if a.summary:
        summary(Path(a.summary))
        return 0
    cfg = load_config()
    url = a.url or main_llm_url(cfg)
    engines, problem = check_clean(url)
    print(f"běžící enginy: {', '.join(engines) or 'žádný známý'}")
    if problem and not a.allow_others:
        print(f"NEMĚŘÍM: {problem}. Zapomenutou kopii ukonči; když tam patří, přidej --allow-others.")
        return 2
    if a.key:
        AUTH["Authorization"] = f"Bearer {a.key}"
    model = a.model
    if not model:
        with urllib.request.urlopen(urllib.request.Request(f"{url}/v1/models", headers=AUTH), timeout=30) as r:
            ids = [m["id"] for m in json.load(r).get("data", [])]
        model = ids[0] if ids else "golem-main"
    print(f"{a.label}: {url} model={model}")
    res = run(url, model, a.label)
    res["engines"] = engines
    out = Path(a.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(res, ensure_ascii=False, indent=2), encoding="utf-8")
    print(f"→ {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
