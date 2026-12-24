"""Minimální MCP server bez SDK (JSON-RPC přes stdio, protokol 2025-06-18) pro testy klienta.

Nástroje: `echo {text, image}` vrátí text (a obrázek), `fail {}` vrátí isError, `slow {s}` čeká s sekund.
Na stderr píše řádek při startu (klient ho zachytí, nesmí jít do protokolu).
"""
import json
import sys
import time

# protokol je UTF-8 nezávisle na kódové stránce konzole (s -I se PYTHONUTF8 ignoruje)
sys.stdin.reconfigure(encoding="utf-8")
sys.stdout.reconfigure(encoding="utf-8", newline="\n")

sys.stderr.write("echo server startuje\n")
sys.stderr.flush()

TOOLS = [
    {
        "name": "echo",
        "description": "Vrátí zadaný text.",
        "inputSchema": {
            "type": "object",
            "properties": {"text": {"type": "string"}},
            "required": ["text"],
        },
        "annotations": {"readOnlyHint": True},
    },
    {"name": "fail", "description": "Vždy chyba.", "inputSchema": {"type": "object"}},
    {
        "name": "slow",
        "description": "Čeká.",
        "inputSchema": {"type": "object", "properties": {"s": {"type": "number"}}},
    },
]


def reply(msg_id, result=None, error=None):
    out = {"jsonrpc": "2.0", "id": msg_id}
    if error is not None:
        out["error"] = error
    else:
        out["result"] = result
    sys.stdout.write(json.dumps(out, ensure_ascii=False) + "\n")
    sys.stdout.flush()


for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    msg_id = msg.get("id")
    if msg_id is None:
        continue  # notifikace
    if method == "initialize":
        reply(msg_id, {
            "protocolVersion": "2025-06-18",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "echo-test", "version": "0.1"},
        })
    elif method == "ping":
        reply(msg_id, {})
    elif method == "tools/list":
        reply(msg_id, {"tools": TOOLS})
    elif method == "tools/call":
        p = msg.get("params", {})
        args = p.get("arguments") or {}
        name = p.get("name")
        if name == "echo":
            content = [{"type": "text", "text": "echo: " + args.get("text", "")}]
            if args.get("image"):
                content.append({"type": "image", "mimeType": "image/png", "data": "cG5n"})
            reply(msg_id, {"content": content})
        elif name == "fail":
            reply(msg_id, {"content": [{"type": "text", "text": "něco selhalo"}], "isError": True})
        elif name == "slow":
            time.sleep(float(args.get("s", 1)))
            reply(msg_id, {"content": [{"type": "text", "text": "hotovo"}]})
        else:
            reply(msg_id, error={"code": -32602, "message": "neznámý nástroj " + str(name)})
    else:
        reply(msg_id, error={"code": -32601, "message": "Method not found: " + str(method)})
