"""Hook Stop: agent nesmí skončit, dokud neprojdou testy (pytest). Bez testů nic nedělá."""
import json
import subprocess
import sys

event = json.load(sys.stdin)
project = event.get("project") or "."
try:
    r = subprocess.run(
        [sys.executable, "-m", "pytest", "-q", "-x", "--no-header", "-p", "no:cacheprovider"],
        cwd=project, capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=150,
    )
except (OSError, subprocess.TimeoutExpired) as e:
    print(f"require_tests: testy nejdou spustit ({e})", file=sys.stderr)
    sys.exit(1)  # chyba hooku → podle on_error (výchozí allow)
if r.returncode in (0, 5):  # 5 = žádné testy
    sys.exit(0)
tail = "\n".join((r.stdout + r.stderr).strip().splitlines()[-25:])
print(json.dumps({"outcome": "deny", "reason": f"testy neprocházejí (pytest):\n{tail}"}, ensure_ascii=False))
