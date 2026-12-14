---
name: golem-self-dev
description: Use when changing GOLEM's own code, config, prompts or skills. Architecture rules, verification, what is off-limits. CZ: vývoj GOLEMa.
version: 1
origin: human
---
# Práce na kódu GOLEMu

## Než začneš
- Přečti relevantní dokument v `docs/` (mapa v README.md) a ADR v `docs/ADR.md`. Při rozporu kódu
  a dokumentace se zeptej, co platí – neměň architekturu potichu.
- Zjisti fázi roadmapy (`docs/14_ROADMAPA.md`); nepřeskakuj závislosti (eval před RSI, policy od F1).

## Pravidla architektury
- Rust jádro (`crates/`), Python jen workery (`python/`), inference jako samostatné procesy.
- Závislosti mezi crates tečou dolů; `golem-types` nezávisí na ničem.
- Každý nástroj prochází policy enginem; nový nástroj = `ToolSpec` s rizikem a příznaky.
- Kontext: neměnit stabilní prefix za běhu relace (systémový prompt, nástroje, index skillů).
- Nová konfigurace → `config/golem.toml` + dokumentace v příslušném `docs/` souboru.

## Zakázané oblasti (nezměnitelné jádro)
`config/policy/**`, `eval/holdout/**`, `crates/golem-policy/**`, `crates/golem-evolve/src/gate/**`,
auditní log. Změny navrhni uživateli jako text, nikdy je neprováděj.

## Ověření
- Rust: `cargo check --workspace`, `cargo clippy`, `cargo test --workspace` (nextest až bude nainstalovaný).
- Živý test klienta modelu (běžící `start_llm.py --detach`): `cargo run -p golem-llm --example live`.
- Agent end-to-end (běžící model): `golem eval --suite dev` (nebo `--task read-edit`); report v `data/eval/runs/<run>/report.md`.
- sqlx 0.9 odmítá dynamicky skládané SQL (`format!`) – dotazy piš jako literály / `concat!`, hodnoty přes `bind`.
- Skripty: `python scripts/check_env.py`, `python scripts/validate_eval.py --check-reference`,
  s běžícím modelem `python scripts/smoke_test.py`.
- Hotovo = zkompilováno, testy prošly, dokumentace odpovídá kódu. Neověřené věci vyjmenuj.
