"""Sestaví pomocný program pro hlas `golem-voice` (tools/golem-voice).

Potřebuje knihovnu sherpa-onnx: python scripts/fetch_models.py voice
"""

from __future__ import annotations

import os
import subprocess
import sys

from golem_common import ROOT, utf8_console


def main() -> int:
    utf8_console()
    libs = sorted((ROOT / "model" / "bin" / "sherpa").glob("sherpa-onnx-*-lib/lib"))
    if not libs:
        print("chybí knihovna sherpa-onnx, stáhni ji: python scripts/fetch_models.py voice")
        return 1
    env = dict(os.environ, SHERPA_ONNX_LIB_DIR=str(libs[-1]))
    cmd = ["cargo", "build", "--release", "--manifest-path", str(ROOT / "tools" / "golem-voice" / "Cargo.toml")]
    code = subprocess.call([*cmd, "--target-dir", str(ROOT / "target" / "voice")], env=env)
    if code == 0:
        print(f"hotovo: {ROOT / 'target' / 'voice' / 'release' / 'golem-voice'}")
    return code


if __name__ == "__main__":
    sys.exit(main())
