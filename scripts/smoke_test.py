#!/usr/bin/env python3
"""
Kouřový test hlavního modelu GOLEMu (běžící llama-server z scripts/start_llm.py).

    python scripts/smoke_test.py            # funkční testy
    python scripts/smoke_test.py --bench    # + měření prefillu, generování a znovupoužití KV cache
    python scripts/smoke_test.py --no-vision

Ověřuje přesně to, na čem stojí agentní runtime: profily (přemýšlení on/off přes
chat_template_kwargs), nativní tool calling včetně návratu výsledku, strukturovaný výstup
(JSON Schema → gramatika), vision (mmproj) a prefix cache.
"""

from __future__ import annotations

import argparse
import base64
import json
import random
import struct
import sys
import time
import zlib

from golem_common import http_json, load_config, main_llm_url, utf8_console

RESULTS: list[tuple[str, bool, str, float]] = []
MODEL: dict = {"id": None}   # id modelu ze serveru (llama.cpp: alias, Strata: vlastní id)


def profile(cfg: dict, name: str) -> dict:
    p = dict(cfg["llm"]["profiles"][name])
    return p


def chat(url: str, cfg: dict, messages: list, prof: str = "fast", **extra) -> tuple[dict, float]:
    body = {"model": MODEL["id"] or cfg["llm"]["main"].get("alias", "golem-main"), "messages": messages,
            "stream": False, "cache_prompt": True}
    body.update(profile(cfg, prof))
    body.update(extra)
    t0 = time.time()
    status, resp = http_json(f"{url}/v1/chat/completions", body, timeout=900)
    dt_s = time.time() - t0
    if status != 200 or not isinstance(resp, dict):
        raise RuntimeError(f"HTTP {status}: {str(resp)[:400]}")
    return resp, dt_s


def msg(resp: dict) -> dict:
    return resp["choices"][0]["message"]


def prompt_tokens_computed(resp: dict) -> int | None:
    """Kolik tokenů promptu backend skutečně spočítal (llama.cpp: timings.prompt_n;
    OpenAI styl: usage.prompt_tokens − usage.prompt_tokens_details.cached_tokens)."""
    t = resp.get("timings") or {}
    if isinstance(t.get("prompt_n"), int):
        return t["prompt_n"]
    u = resp.get("usage") or {}
    cached = (u.get("prompt_tokens_details") or {}).get("cached_tokens")
    if isinstance(u.get("prompt_tokens"), int) and isinstance(cached, int):
        return u["prompt_tokens"] - cached
    return None


def speed(resp: dict) -> str:
    t = resp.get("timings") or {}
    if not t:
        u = resp.get("usage") or {}
        return f"usage {u.get('prompt_tokens', '?')} → {u.get('completion_tokens', '?')} tokenů" if u else ""
    return (f"prefill {t.get('prompt_n', '?')} tok @ {t.get('prompt_per_second', 0):.0f} tok/s, "
            f"gen {t.get('predicted_n', '?')} tok @ {t.get('predicted_per_second', 0):.1f} tok/s")


def record(name: str, ok: bool, detail: str, secs: float) -> None:
    RESULTS.append((name, ok, detail, secs))
    mark = "PASS" if ok else "FAIL"
    print(f"[{mark}] {name} ({secs:.1f} s) – {detail}")


def run(name: str, fn) -> None:
    t0 = time.time()
    try:
        ok, detail = fn()
    except Exception as e:  # noqa: BLE001 – test má hlásit jakoukoli chybu
        ok, detail = False, f"{type(e).__name__}: {e}"
    record(name, ok, detail, time.time() - t0)


def png_two_colors(w: int = 64, h: int = 64) -> bytes:
    """PNG: levá polovina červená, pravá modrá (bez knihoven)."""
    rows = b""
    for _ in range(h):
        row = b"\x00" + b"".join(b"\xff\x00\x00" if x < w // 2 else b"\x00\x00\xff" for x in range(w))
        rows += row

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b"")


WEATHER_TOOL = {
    "type": "function",
    "function": {
        "name": "get_weather",
        "description": "Vrátí aktuální počasí pro zadané město.",
        "parameters": {
            "type": "object",
            "properties": {"city": {"type": "string", "description": "Název města"}},
            "required": ["city"],
        },
    },
}


def main() -> int:
    utf8_console()
    ap = argparse.ArgumentParser()
    ap.add_argument("--bench", action="store_true")
    ap.add_argument("--no-vision", action="store_true")
    ap.add_argument("--bench-tokens", type=int, default=4000, help="přibližná délka promptu pro měření prefillu")
    args = ap.parse_args()

    cfg = load_config()
    url = main_llm_url(cfg)
    alias = cfg["llm"]["main"].get("alias", "golem-main")
    print(f"Testuji {url} (model {alias})\n")

    def t_health():
        status, body = http_json(f"{url}/health", timeout=10)
        return status == 200, f"HTTP {status} {body if isinstance(body, str) else json.dumps(body)}"

    def t_models():
        status, body = http_json(f"{url}/v1/models", timeout=10)
        ids = [m.get("id") for m in body.get("data", [])] if isinstance(body, dict) else []
        if ids and alias not in ids:
            MODEL["id"] = ids[0]   # jiný backend (např. Strata) má vlastní id modelu
        return status == 200 and bool(ids), f"modely: {ids}"

    def t_fast():
        resp, _ = chat(url, cfg, [{"role": "user", "content": "Odpověz jedním slovem: hlavní město České republiky?"}], "fast")
        text = (msg(resp).get("content") or "").strip()
        reasoning = msg(resp).get("reasoning_content") or ""
        ok = "prah" in text.lower()
        return ok, f"„{text[:60]}“ | přemýšlení: {len(reasoning)} znaků | {speed(resp)}"

    def t_think():
        resp, _ = chat(url, cfg, [{"role": "user", "content": "Kolik je 17 × 23? Na konci napiš jen výsledek číslem."}],
                       "think", chat_template_kwargs={"enable_thinking": True, "reasoning_effort": "low"},
                       max_tokens=4096)
        text = (msg(resp).get("content") or "").strip()
        reasoning = msg(resp).get("reasoning_content") or ""
        ok = "391" in text
        return ok, f"„{text[-60:]}“ | přemýšlení: {len(reasoning)} znaků | {speed(resp)}"

    tool_state: dict = {}

    def t_tool_call():
        messages = [{"role": "user", "content": "Jaké je teď počasí v Brně? Použij nástroj."}]
        resp, _ = chat(url, cfg, messages, "precise", tools=[WEATHER_TOOL], tool_choice="auto")
        m = msg(resp)
        calls = m.get("tool_calls") or []
        if not calls:
            return False, f"žádné tool_calls, odpověď: {(m.get('content') or '')[:120]}"
        fn = calls[0]["function"]
        try:
            argsj = json.loads(fn.get("arguments") or "{}")
        except ValueError:
            return False, f"nevalidní JSON argumentů: {fn.get('arguments')!r}"
        ok = fn.get("name") == "get_weather" and "brn" in str(argsj.get("city", "")).lower()
        tool_state.update(messages=messages, assistant=m, call=calls[0])
        return ok, f"{fn.get('name')}({argsj}) | {speed(resp)}"

    def t_tool_roundtrip():
        if not tool_state:
            return False, "přeskočeno – tool call selhal"
        call = tool_state["call"]
        messages = tool_state["messages"] + [
            {"role": "assistant", "content": tool_state["assistant"].get("content") or "", "tool_calls": [call]},
            {"role": "tool", "tool_call_id": call.get("id", "call_0"),
             "content": json.dumps({"city": "Brno", "temp_c": 3, "sky": "zataženo"}, ensure_ascii=False)},
        ]
        resp, _ = chat(url, cfg, messages, "precise", tools=[WEATHER_TOOL])
        text = msg(resp).get("content") or ""
        ok = "3" in text and ("zataž" in text.lower() or "°" in text or "stup" in text.lower())
        return ok, f"„{text.strip()[:100]}“"

    def t_json_schema():
        schema = {"type": "object", "properties": {"jmeno": {"type": "string"}, "vek": {"type": "integer"}},
                  "required": ["jmeno", "vek"], "additionalProperties": False}
        resp, _ = chat(url, cfg, [{"role": "user", "content": "Vytáhni údaje (jmeno = jméno i příjmení): Jan Novák, 42 let, z Ostravy."}], "precise",
                       response_format={"type": "json_schema", "json_schema": {"name": "osoba", "schema": schema, "strict": True}})
        text = msg(resp).get("content") or ""
        data = json.loads(text)
        ok = isinstance(data.get("vek"), int) and data["vek"] == 42 and "nov" in data.get("jmeno", "").lower()
        return ok, f"{data}"

    def t_vision():
        img = base64.b64encode(png_two_colors()).decode()
        content = [{"type": "text", "text": "Jaké dvě barvy jsou na obrázku? Odpověz česky jednou větou."},
                   {"type": "image_url", "image_url": {"url": f"data:image/png;base64,{img}"}}]
        resp, _ = chat(url, cfg, [{"role": "user", "content": content}], "fast", max_tokens=200)
        text = (msg(resp).get("content") or "").lower()
        ok = ("červ" in text or "red" in text) and ("modr" in text or "blue" in text)
        return ok, f"„{text.strip()[:100]}“ | {speed(resp)}"

    run("health", t_health)
    run("models", t_models)
    run("chat fast (bez přemýšlení)", t_fast)
    run("chat think (přemýšlení low)", t_think)
    run("tool call", t_tool_call)
    run("tool výsledek → odpověď", t_tool_roundtrip)
    run("JSON schéma (gramatika)", t_json_schema)
    if not args.no_vision:
        run("vision (mmproj)", t_vision)

    if args.bench:
        para = ("GOLEM je lokální agentní harness. Jádro v Rustu řídí nástroje, paměť a modely; "
                "Python workery trénují a generují hudbu; llama.cpp počítá inferenci. ")
        reps = max(1, args.bench_tokens // 40)
        nonce = f"[{random.randint(0, 10**9)}] "
        long_prompt = nonce + para * reps

        bench: dict = {}

        def t_prefill():
            resp, secs = chat(url, cfg, [{"role": "user", "content": long_prompt + "\nShrň to jednou větou."}], "fast",
                              max_tokens=96)
            bench["prompt_n"] = prompt_tokens_computed(resp)
            return True, f"{speed(resp)} | celkem {secs:.1f} s"

        def t_cache():
            # Qwen4 je hybridní (Gated DeltaNet = rekurentní stav): llama.cpp neumí stav vrátit na libovolný
            # token, obnovuje ho z checkpointů po ~ubatch blocích. Znovupoužití je proto po blocích
            # (naměřeno: z 4 830 tokenů přepočítáno 1 028). Test chce, aby se většina prefixu NEpočítala znovu.
            resp, secs = chat(url, cfg, [{"role": "user", "content": long_prompt + "\nKolik slov má první věta?"}], "fast",
                              max_tokens=64)
            n, first = prompt_tokens_computed(resp), bench.get("prompt_n")
            if not isinstance(n, int) or not isinstance(first, int):
                return True, f"PŘESKOČENO – backend nevrací počty tokenů promptu; měř nástrojem backendu ({secs:.1f} s)"
            ok = n <= 0.35 * first
            return ok, f"přepočítáno {n} z {first} tokenů promptu (zbytek z KV cache) | celkem {secs:.1f} s"

        run(f"bench prefill ~{args.bench_tokens} tokenů", t_prefill)
        run("bench znovupoužití prefixu (KV cache)", t_cache)

    failed = [r for r in RESULTS if not r[1]]
    print(f"\nVýsledek: {len(RESULTS) - len(failed)}/{len(RESULTS)} testů prošlo.")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
