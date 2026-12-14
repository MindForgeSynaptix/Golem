# GOLEM – opakované úkoly (https://github.com/casey/just; `cargo install just`)
set windows-shell := ["powershell.exe", "-NoLogo", "-Command"]

check-env:
    python scripts/check_env.py

llm:
    python scripts/start_llm.py

llm-bg:
    python scripts/start_llm.py --detach

llm-stop:
    python scripts/start_llm.py --stop

smoke:
    python scripts/smoke_test.py --bench

eval-validate:
    python scripts/validate_eval.py --check-reference

check:
    cargo check --workspace

test:
    cargo nextest run --workspace

lint:
    cargo clippy --workspace -- -D warnings
    cargo fmt --all -- --check
