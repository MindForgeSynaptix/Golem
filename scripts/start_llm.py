#!/usr/bin/env python3
"""
Spustí hlavní model GOLEMu (Qwen4) přes llama-server podle config/golem.toml → [llm.main].

    python scripts/start_llm.py               # popředí, Ctrl+C ukončí
    python scripts/start_llm.py --detach      # na pozadí, vrátí se po /health; PID v data/llama-main.pid
    python scripts/start_llm.py --stop        # ukončí proces spuštěný přes --detach
    python scripts/start_llm.py --dry-run     # jen vypíše příkaz
    python scripts/start_llm.py --ctx 16384   # menší kontext (rychlejší start, méně paměti)
    python scripts/start_llm.py --backend strata --dry-run   # backend Strata ([llm.strata], docs/03 kap. 3a)
    python scripts/start_llm.py --backend strata --stop      # zastaví Stratu (strata launch --stop)

Volby, které daný build llama-serveru nezná, se přeskočí (kontrola přes --help), takže skript
přežije aktualizaci llama.cpp. Později tuto roli převezme supervisor v golem-daemon.
"""

from __future__ import annotations

import argparse
import datetime as dt
import os
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

from check_env import mem_gb
from golem_common import ROOT, exe, http_json, load_config, main_llm_url, port_in_use, resolve, utf8_console

PID_FILE = ROOT / "data" / "llama-main.pid"


def server_help(server: Path) -> str:
    try:
        out = subprocess.run([str(server), "--help"], capture_output=True, text=True,
                             encoding="utf-8", errors="replace", timeout=60)
        return out.stdout + out.stderr
    except (OSError, subprocess.TimeoutExpired):
        return ""


def supports(help_text: str, flag: str) -> bool:
    # Hledáme celé slovo volby (např. "--fit" nesmí chytit "--fit-target").
    for line in help_text.splitlines():
        for token in line.replace(",", " ").split():
            if token == flag:
                return True
    return False


def card_free_mib() -> float | None:
    """Volná paměť karty; `None` = karta není, nebo je jich víc (neověřeno)."""
    try:
        out = subprocess.run(["nvidia-smi", "--query-gpu=memory.total,memory.used", "--format=csv,noheader,nounits"],
                             capture_output=True, text=True, timeout=5).stdout.splitlines()
    except (OSError, subprocess.SubprocessError):
        return None
    if len(out) != 1:
        return None
    total, used = map(float, out[0].split(","))
    return total - used


def embed_on_card(cfg: dict, free: float) -> bool:
    e = cfg["llm"].get("embed", {})
    given = e.get("args", [])
    if not e.get("enabled"):
        return False
    if {"--device", "-dev", "--n-gpu-layers", "--gpu-layers", "-ngl"} & set(given):
        return "none" not in given
    return {"gpu": True, "cpu": False}.get(e.get("device", "auto"), free >= 11_000)


def czech_on_card(cfg: dict) -> bool:
    """Bude hlas přepisovat češtinu na kartě?"""
    v = cfg.get("voice", {})
    on = v.get("enabled") and v.get("czech") and cfg.get("app", {}).get("language", "cs") == "cs"
    return bool(on and v.get("czech_model") and resolve(v["czech_model"]).is_file())


def auto_moe_cache(cfg: dict, need: dict, ctx: int, model: Path, least: int, czech: bool = False) -> int:
    """Velikost cache expertů podle počítače, 0 = nevejde se. Stejný výpočet má golem-daemon (`auto_moe_cache`)."""
    ram, free = mem_gb(), card_free_mib()
    if ram is None or free is None:
        return 0
    room = free - (1060 if embed_on_card(cfg, free) else 0) - (950 if czech else 0)
    need_mib = need["base_mib"] + need["per_1k_ctx_mib"] * ctx / 1024
    size = model.stat().st_size / 2**20
    if room >= need_mib + size or ram[0] * 1024 < size + 6000:
        return 0
    cache = room - need_mib - 400
    return int(cache // 100 * 100) if cache >= least else 0


def build_command(cfg: dict, args: argparse.Namespace) -> tuple[list[str], list[str]]:
    m = cfg["llm"]["main"]
    server = resolve(cfg["paths"]["llamacpp_dir"]) / exe("llama-server")
    if not server.exists():
        sys.exit(f"[CHYBA] llama-server nenalezen: {server}  (stáhni: python scripts/fetch_models.py main, nebo uprav [paths] llamacpp_dir)")
    model = resolve(m["model"])
    if not model.exists():
        sys.exit(f"[CHYBA] model nenalezen: {model}")

    help_text = server_help(server)
    skipped: list[str] = []

    cmd = [str(server), "--model", str(model), "--host", m.get("host", "127.0.0.1"),
           "--port", str(args.port or m["port"])]

    def opt(flag: str, *values) -> None:
        if not help_text or supports(help_text, flag):
            cmd.append(flag)
            cmd.extend(str(v) for v in values)
        else:
            skipped.append(flag)

    ctx = args.ctx or m["ctx_size"]
    opt("--alias", m.get("alias", "golem-main"))
    opt("--ctx-size", ctx)
    opt("--parallel", args.parallel or m.get("parallel", 1))
    if m.get("kv_unified"):
        opt("--kv-unified")
    opt("--threads", m.get("threads", 8))
    opt("--threads-batch", m.get("threads_batch", m.get("threads", 8)))
    opt("--batch-size", m.get("batch_size", 2048))
    opt("--flash-attn", m.get("flash_attn", "on"))
    opt("--cache-type-k", m.get("cache_type_k", "q8_0"))
    opt("--cache-type-v", m.get("cache_type_v", "q8_0"))
    # cache expertů: jen u modelů se změřenou spotřebou karty (`moe_cache`, rychlejší sestava s MTP `moe_fast`,
    # F8-nova-llamacpp.md); předvídání umí využít až llama.cpp b13710
    new_llama = not help_text or supports(help_text, "--moe-cache-fit")
    plain = m.get("moe_cache")
    tuned = m.get("moe_fast", {}) if plain and new_llama and m.get("mtp", True) else {}
    moe_mib = m.get("moe_cache_mib", -1) if plain else 0
    # místo pro přesnější češtinu hlasu, jen když vedle něj zbude na cache
    czech = bool(plain) and czech_on_card(cfg) and auto_moe_cache(cfg, plain, ctx, model, max(moe_mib, 500), True) > 0
    if moe_mib > 0:         # ruční velikost: rychlejší sestava, jen když se vedle ní vejde
        tuned = tuned if tuned and auto_moe_cache(cfg, tuned, ctx, model, moe_mib, czech) else {}
    elif moe_mib < 0:
        moe_mib = auto_moe_cache(cfg, tuned, ctx, model, 1400, czech) if tuned else 0
        if not moe_mib:
            tuned, moe_mib = {}, auto_moe_cache(cfg, plain, ctx, model, 500, czech)
    if moe_mib > 0 and help_text and not supports(help_text, "--moe-cache-mib"):
        skipped.append("--moe-cache-mib")
        moe_mib = 0
    if not moe_mib:
        tuned = {}
    opt("--ubatch-size", tuned.get("ubatch_size", m.get("ubatch_size", 1024)))
    opt("--fit", "off" if moe_mib > 0 else m.get("fit", "on"))
    opt("--fit-target", m.get("fit_target_mib", 1024))
    opt("--fit-ctx", ctx)
    if moe_mib > 0:
        opt("--n-gpu-layers", 99)
        opt("--cpu-moe")
        opt("--moe-cache-mib", moe_mib)
    if tuned.get("mtp"):
        opt("--spec-type", "draft-mtp")
        opt("--spec-draft-n-max", tuned["mtp"])
        opt("--spec-draft-n-ubatch", 64)
    load = m.get("load_mode", "auto")
    if load == "auto":      # experty hledá na kartě jen s modelem celým v RAM; ten se tam musí vejít
        ram = mem_gb()
        fits = ram is not None and ram[1] * 1024 >= model.stat().st_size / 2**20 + 4000
        load = "none" if fits and moe_mib > 0 and new_llama else "mmap"
    opt("--load-mode", load)
    opt("--lazy-mode", m.get("lazy_mode", "auto"))
    if m.get("jinja", True):
        opt("--jinja")
    opt("--reasoning", m.get("reasoning", "auto"))
    if m.get("reasoning_budget") is not None:
        opt("--reasoning-budget", m["reasoning_budget"])
    opt("--cache-reuse", m.get("cache_reuse", 256))
    if m.get("slot_save_path"):
        slot_dir = resolve(m["slot_save_path"])
        slot_dir.mkdir(parents=True, exist_ok=True)
        opt("--slot-save-path", slot_dir)
    opt("--n-predict", m.get("n_predict", 24576))
    opt("--dry-multiplier", m.get("dry_multiplier", 0.0))
    if m.get("metrics", True):
        opt("--metrics")
    if not m.get("webui", False):
        opt("--no-webui")
    if m.get("sleep_idle_seconds", -1) and m.get("sleep_idle_seconds", -1) > 0:
        opt("--sleep-idle-seconds", m["sleep_idle_seconds"])

    mmproj = m.get("mmproj")
    if mmproj and not args.no_mmproj:
        mp = resolve(mmproj)
        if mp.exists():
            opt("--mmproj", mp)
        else:
            print(f"[VAROVÁNÍ] mmproj nenalezen ({mp}) – model poběží bez vidění")

    loras = [resolve(x["path"]) for x in m.get("lora", []) if x.get("path")]
    if loras:
        missing = [str(p) for p in loras if not p.exists()]
        if missing:
            sys.exit(f"[CHYBA] LoRA nenalezena: {missing}")
        opt("--lora", ",".join(str(p) for p in loras))
        opt("--lora-init-without-apply")

    cmd.extend(str(x) for x in m.get("extra_args", []))
    return cmd, skipped


def wait_health(url: str, proc: subprocess.Popen | None, timeout: float) -> bool:
    t0 = time.time()
    last_note = 0.0
    while time.time() - t0 < timeout:
        if proc is not None and proc.poll() is not None:
            return False
        try:
            status, body = http_json(f"{url}/health", timeout=3)
            if status == 200:
                return True
        except OSError:
            pass
        if time.time() - last_note > 15:
            print(f"… načítám model ({int(time.time() - t0)} s)")
            last_note = time.time()
        time.sleep(1)
    return False


def tee(proc: subprocess.Popen, log_path: Path) -> None:
    with open(log_path, "a", encoding="utf-8", errors="replace") as log:
        assert proc.stdout is not None
        for line in proc.stdout:
            sys.stdout.write(line)
            log.write(line)
            log.flush()


def stop() -> int:
    if not PID_FILE.exists():
        print("Žádný PID soubor – server spuštěný přes --detach neběží (nebo byl spuštěn jinak).")
        return 0
    pid = int(PID_FILE.read_text().strip())
    if os.name == "nt":
        subprocess.run(["taskkill", "/PID", str(pid), "/T", "/F"], capture_output=True)
    else:
        try:
            os.kill(pid, 15)
        except ProcessLookupError:
            pass
    PID_FILE.unlink(missing_ok=True)
    print(f"Ukončen llama-server PID {pid}.")
    return 0


# ---------------------------------------------------------------------------------------------
# Backend B: Strata – GOLEM ji neinstaluje ani nekopíruje, jen řídí její CLI (docs/03 kap. 3a)
# ---------------------------------------------------------------------------------------------

def strata_command(cfg: dict, args: argparse.Namespace) -> list[str]:
    s = cfg["llm"]["strata"]
    ctx = f"{args.ctx // 1024}k" if args.ctx else s.get("context", "128k")
    cmd = [s.get("cli", "strata"), "launch", "--family", s["family"], "--model", s["model"]]
    if s.get("model_path"):
        cmd += ["--model-path", str(resolve(s["model_path"]))]
    if s.get("data_dir"):
        cmd += ["--data-dir", str(resolve(s["data_dir"]))]
    cmd += ["--context", ctx, "--parallel", str(args.parallel or s.get("parallel", 1)),
            "--vision", "off" if args.no_mmproj else s.get("vision", "cpu"),
            "--port", str(args.port or s.get("port", 7701)),
            "--effort", s.get("effort", "high")]
    if s.get("deterministic"):
        cmd.append("--deterministic")
    cmd += [str(x) for x in s.get("extra_args", [])]
    cmd += ["--tune", "skip", "--access", "local", "--yes", "--no-tui"]
    return cmd


def run_strata(cfg: dict, args: argparse.Namespace) -> int:
    s = cfg["llm"]["strata"]
    cli = shutil.which(s.get("cli", "strata"))
    if args.stop:
        if not cli:
            print("Strata není nainstalovaná – nic k zastavení.")
            return 0
        return subprocess.run([cli, "launch", "--stop"]).returncode
    cmd = strata_command(cfg, args)
    print("Příkaz (Strata):\n  " + " ".join(f'"{c}"' if " " in c else c for c in cmd))
    if s.get("vram_elastic"):
        print('[INFO] vram_elastic: v run configu Straty zapnout "vram_elastic": true (POST /v1/vram pro GPU arbiter)')
    if args.dry_run:
        return 0
    if not cli:
        print("[CHYBA] příkaz 'strata' nenalezen. Instalace (bezpečný postup): docs/15_INSTALACE.md kap. 1a")
        return 1
    host, port = "127.0.0.1", args.port or s.get("port", 7701)
    if port_in_use("127.0.0.1", 8080):
        print("[VAROVÁNÍ] Port 8080 je obsazený – běží Hermes Local AI? Dva velké modely se do 16 GB RAM nevejdou.")
    cmd[0] = cli
    # `strata launch` server spustí na pozadí a vrátí se; my pak hlídáme /health
    proc = subprocess.run(cmd, text=True, encoding="utf-8", errors="replace")
    if proc.returncode != 0:
        print(f"[CHYBA] strata launch skončil kódem {proc.returncode}")
        return proc.returncode
    url = f"http://{host}:{port}"
    if wait_health(url, None, args.timeout):
        print(f"✓ Strata připravena: {url}  (OpenAI API: {url}/v1, Anthropic: {url}/v1/messages)")
        return 0
    print(f"[CHYBA] Strata neodpovídá na {url}/health – `strata launch --status`, logy Straty")
    return 1


def main() -> int:
    utf8_console()
    ap = argparse.ArgumentParser(description="Spustí hlavní LLM GOLEMu (llama-server).")
    ap.add_argument("--detach", action="store_true", help="běh na pozadí, návrat po /health")
    ap.add_argument("--stop", action="store_true", help="ukončit server spuštěný přes --detach")
    ap.add_argument("--dry-run", action="store_true", help="jen vypsat příkaz")
    ap.add_argument("--ctx", type=int, help="přepsat ctx_size")
    ap.add_argument("--port", type=int, help="přepsat port")
    ap.add_argument("--parallel", type=int, help="přepsat počet slotů")
    ap.add_argument("--no-mmproj", action="store_true", help="bez vision projektoru")
    ap.add_argument("--timeout", type=float, default=900, help="max. čekání na načtení (s)")
    ap.add_argument("--backend", choices=["llama.cpp", "strata"],
                    help="inferenční backend (výchozí: [inference] backend v config/golem.toml)")
    args = ap.parse_args()

    backend = args.backend or load_config().get("inference", {}).get("backend", "llama.cpp")
    if backend == "strata":
        return run_strata(load_config(), args)

    if args.stop:
        return stop()

    cfg = load_config()
    url = main_llm_url(cfg)
    if args.port:
        url = url.rsplit(":", 1)[0] + f":{args.port}"
    cmd, skipped = build_command(cfg, args)

    print("Příkaz:\n  " + " ".join(f'"{c}"' if " " in c else c for c in cmd))
    if skipped:
        print(f"[INFO] tento build nezná volby (přeskočeny): {', '.join(skipped)}")
    if args.dry_run:
        return 0

    host = cfg["llm"]["main"].get("host", "127.0.0.1")
    port = args.port or cfg["llm"]["main"]["port"]
    if port_in_use(host, port):
        status, _ = http_json(f"{url}/health", timeout=3)
        if status == 200:
            print(f"Server už běží na {url} – nic nespouštím.")
            return 0
        sys.exit(f"[CHYBA] port {port} je obsazený jiným procesem.")

    if port_in_use("127.0.0.1", 8080):
        print("[VAROVÁNÍ] Port 8080 je obsazený – běží Hermes Local AI? Dva velké modely se do 16 GB RAM nevejdou.")

    logs = ROOT / "data" / "logs"
    logs.mkdir(parents=True, exist_ok=True)
    log_path = logs / f"llama-main-{dt.date.today().isoformat()}.log"

    if args.detach:
        flags = 0
        if os.name == "nt":
            flags = subprocess.CREATE_NEW_PROCESS_GROUP | subprocess.DETACHED_PROCESS  # type: ignore[attr-defined]
        log = open(log_path, "a", encoding="utf-8", errors="replace")
        proc = subprocess.Popen(cmd, stdout=log, stderr=subprocess.STDOUT, cwd=ROOT, creationflags=flags)
        PID_FILE.parent.mkdir(parents=True, exist_ok=True)
        PID_FILE.write_text(str(proc.pid))
        print(f"Spuštěno na pozadí (PID {proc.pid}), log: {log_path}")
        ok = wait_health(url, proc, args.timeout)
        if not ok:
            print(f"[CHYBA] server nenaběhl – viz log {log_path}")
            return 1
        print(f"✓ Připraveno: {url}  (OpenAI API: {url}/v1, ukončení: python scripts/start_llm.py --stop)")
        return 0

    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, cwd=ROOT,
                            text=True, encoding="utf-8", errors="replace")
    threading.Thread(target=tee, args=(proc, log_path), daemon=True).start()
    try:
        if wait_health(url, proc, args.timeout):
            print(f"\n✓ Připraveno: {url}  (OpenAI API: {url}/v1) – Ctrl+C ukončí\n")
        else:
            print(f"\n[CHYBA] server nenaběhl – viz výpis výše / {log_path}")
        return proc.wait()
    except KeyboardInterrupt:
        print("\nUkončuji llama-server…")
        proc.terminate()
        try:
            proc.wait(timeout=15)
        except subprocess.TimeoutExpired:
            proc.kill()
        return 0


if __name__ == "__main__":
    sys.exit(main())
