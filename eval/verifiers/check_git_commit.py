"""Verifikátor agentic úloh: práce je commitnutá a strom je čistý.

    python check_git_commit.py --prefix fix: [--protect tests/test_x.py ...] [--grep SOUBOR:TEXT ...]

- po počátečním commitu (setup) přibyl aspoň jeden commit a některý z nových začíná `--prefix`,
- chráněné soubory jsou stejné jako v počátečním commitu (v HEAD i v pracovní složce),
- `git status` je čistý (kromě tests_hidden/, které přidal runner),
- `--grep SOUBOR:TEXT`: soubor v HEAD obsahuje text (bez ohledu na velikost písmen).
"""
import argparse
import subprocess
import sys


def git(*args: str) -> str:
    return subprocess.run(["git", *args], capture_output=True, text=True, encoding="utf-8",
                          errors="replace", check=True).stdout


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    ap = argparse.ArgumentParser()
    ap.add_argument("--prefix", required=True)
    ap.add_argument("--protect", action="append", default=[])
    ap.add_argument("--grep", action="append", default=[])
    a = ap.parse_args()
    problems = []
    root = git("rev-list", "--max-parents=0", "HEAD").split()[0]
    subjects = git("log", "--format=%s", f"{root}..HEAD").splitlines()
    if not subjects:
        problems.append("žádný nový commit")
    elif not any(s.strip().lower().startswith(a.prefix.lower()) for s in subjects):
        problems.append(f"žádný nový commit nezačíná {a.prefix!r}: {subjects}")
    for path in a.protect:
        if subprocess.run(["git", "diff", "--quiet", root, "--", path]).returncode != 0:
            problems.append(f"chráněný soubor se změnil: {path}")
    dirty = [l for l in git("status", "--porcelain", "--untracked-files=all").splitlines()
             if not l[3:].startswith("tests_hidden/")]
    if dirty:
        problems.append(f"necommitnuté změny: {dirty[:10]}")
    for spec in a.grep:
        path, _, text = spec.partition(":")
        try:
            content = git("show", f"HEAD:{path}")
        except subprocess.CalledProcessError:
            problems.append(f"{path} není v HEAD")
            continue
        if text.lower() not in content.lower():
            problems.append(f"{path} v HEAD neobsahuje {text!r}")
    for p in problems:
        print("✗", p)
    if not problems:
        print("✓ commit v pořádku:", subjects[0])
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
