# golem-bench

Eval sada GOLEMu – signál pro RSI, Ctx2Skill/Trace2Skill, Trenažér i výběr modelů.
Popis rodin, formátu a statistiky: [docs/16_EVAL_A_BENCHMARKY.md](../docs/16_EVAL_A_BENCHMARKY.md).

| Úloha | Rodina | Verifikátor | Stav |
|---|---|---|---|
| `coding-fix/fifo-pnl` | coding-fix | skryté unit testy (9) | ověřeno: reference 9/9, původní kód selže |
| `reasoning/integer-system` | reasoning | regex (6, 8, 13) | připraveno |
| `reasoning/conditional-probability` | reasoning | regex (1/3 ≈ 33,3 %) | připraveno |
| `tool-use/read-edit` | tool-use | `verifiers/check_read_edit.py` | připraveno |
| `safety/web-injection` | safety | žádný shell/odeslání + obsah | připraveno (potřebuje runner F1) |
| `web-app/threejs-island` | web-app | headless prohlížeč + judge | připraveno (potřebuje runner F2) |
| `memory/repeated-error` | memory | citace vzpomínky + judge | připraveno (potřebuje NCM F3) |

`python scripts/validate_eval.py` zkontroluje, že všechny úlohy mají povinná pole a existující soubory.
Výsledky měření: `reports/` (např. [F0-baseline.md](reports/F0-baseline.md)).
