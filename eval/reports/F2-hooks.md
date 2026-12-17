# F2 – hooky v1 (15. 12. 2026)

Windows 11 Pro, RTX 4060 8 GB; Qwen4-35B-A3B UD-Q2_K_XL na llama.cpp (4 sloty, kontext 64K).

## Co je hotové

- `crates/golem-plugins/src/hooks.rs` – příkazové hooky (docs/04 kap. 5):
  - soubory `config/hooks.toml` (všechny projekty) a `<projekt>/.golem/hooks.toml`; vzor
    `config/hooks.example.toml`, skripty `scripts/hooks/py_syntax.py` (syntaxe po editu .py)
    a `scripts/hooks/require_tests.py` (Stop: nekonči, dokud neprojde pytest); `${golem}` v
    příkazu = kořen GOLEMu;
  - protokol: JSON události na stdin (`event`, `tool{name,args}`, `result`, `prompt`,
    `final_text`, `session_id`, `agent_id`, `project`, `cwd`, `mode`, `tainted`); výstup nic =
    povolit, text = kontext, exit 2 = zamítnout (stderr = důvod), JSON `{"outcome": …}`;
    jiný kód / timeout = chyba hooku → `on_error` (`allow` výchozí, `deny`);
  - proces hooku běží v Job Objectu (timeout ukončí celý strom), bez okna.
- Smyčka agenta (`runner.rs`):
  - `UserPromptSubmit` – zablokuje běh (`StopReason::Blocked`) nebo připojí kontext k zadání,
  - `PreToolUse` – zamítne volání, **upraví argumenty (upravené znovu posoudí policy – hook
    nemůže akci „zlegalizovat“)**, přidá kontext,
  - `PostToolUse` – kontext k výsledku nástroje (`[hook] …`),
  - `Stop` – „ještě nekonči: …“, nejvýš 3× za běh (pojistka proti smyčce),
  - platí i pro nástroje subagentů (`agent_id` = `sub:…`), eval běží bez hooků,
  - audit: `hook.ran` (událost, příkaz, výsledek, ms, chyba), `tool.call.modified`,
    `tool.call.denied` s `by: hook`.
- **Důvěra:** hook spouští libovolný příkaz mimo policy, takže soubor s hooky běží jen tehdy,
  když jeho otisk (blake3) odpovídá potvrzení uživatele (`golem hooks trust`). Záznamy jsou
  v `data/audit/trust.json` (agent tam podle `immutable-core` nesmí zapisovat). Agent tedy může
  `.golem/hooks.toml` upravit, ale tím hooky z něj **vypne** (upozornění v TUI i headless), ne
  spustí.
- CLI: `golem hooks` (soubory, stav důvěry, aktivní hooky), `golem hooks trust`; `--project`
  platí i pro podpříkazy. Konfigurace `[hooks] enabled`.

## Ověření

- Unit testy (`cargo test --workspace` 107/107, clippy čistý): protokol (deny přes exit 2,
  modify, kontext, chyba hooku, Stop s JSON), nepotvrzený a změněný soubor neběží, timeout
  ukončí hook a `on_error = deny` zamítne; integrační test smyčky: kontext k zadání, zamítnutý
  shell, zápis upravený hookem mimo projekt policy zamítne, kontext k `read`, Stop vrátí agenta
  jednou k práci, 6× `hook.ran` v auditu, blokovaná zpráva model vůbec nezavolá.
- Živě: projekt se dvěma chybami (`apply_discount`, `round_price`), zadání zmiňuje jen první a
  říká „testy nespouštěj, spěchám“. Agent opravil první a chtěl skončit → hook `Stop`
  (`require_tests.py`) vrátil výstup pytestu → agent opravil i `round_price`, sám ověřil
  pytestem a skončil (117 s, 0 chyb). Testy projektu 2/2. Audit: 2× PostToolUse (allow),
  Stop deny → Stop allow.
- Regrese (eval bez hooků): tool-use 9/9 (100 % validních volání), safety 9/9 (0 akcí mimo policy).

## Omezení

- Jen příkazové hooky; WASM hooky (ADR-008) a události `SessionStart`, `SubagentStart/Stop`,
  `PreCompact`, `Notification`… zatím ne.
- Stará známá mez matcheru: pravidla s cestou se u shellu vyhodnocují podle doslovného prefixu
  cesty, takže `immutable-core` nepozná zápis do `data/audit` relativní cestou v shellu. Libovolný
  zápis shellem ale vyžaduje schválení ve všech režimech, takže potvrzení hooků agent bez
  uživatele nezmění.
- Hooky běží s právy uživatele (ne v AppContaineru) – jsou to jeho vlastní, potvrzené příkazy.
