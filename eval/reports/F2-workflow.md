# F2 – workflow engine (15. 12. 2026)

Windows 11 Pro, RTX 4060 8 GB; Qwen4-35B-A3B UD-Q2_K_XL na llama.cpp (4 sloty, kontext 64K).

## Co je hotové

docs/04 kap. 11: „uložitelné postupy (YAML) složené z nástrojů a agentů, spouštěné ručně, cronem
nebo hookem; trvalé (durable) – stav po každém kroku, pokračování po restartu“.

- **Formát** (`crates/golem-agent/src/workflow.rs`): YAML s `name`, `description`, `inputs`
  (výchozí hodnoty) a `steps`. Krok je buď `tool` + `args`, nebo `agent` (zadání), volitelně
  `if` (podmínka), `continue_on_error`, `max_turns`. Neznámá pole jsou chyba (překlep
  neprojde tiše). YAML čte `serde-saphyr` 3 (čistě Rust, `forbid(unsafe_code)`, MIT/Apache;
  `serde_yaml` je zastaralý a jeho forky stojí na `unsafe-libyaml`).
- **Šablony** (minijinja): `{{ inputs.x }}`, `{{ steps.<id>.output|ok|skipped }}`, `{{ today }}`,
  `{{ now }}`, `{{ project }}`; nedefinovaná proměnná = chyba; „palivo“ omezuje výpočet šablony
  (smyčka ze souboru běh nezasekne). Řetězec, který je celý jedním výrazem, se převede na
  číslo/bool (`n: "{{ inputs.pocet }}"` → `4`).
- **Bezpečnost**: krok `tool` jde přes `AgentRuntime::call_tool` – **stejnou cestu jako volání
  modelu** (PreToolUse hooky, policy, schvalování, audit, PostToolUse, taint). Workflow tedy
  nemá víc práv než agent ve zvoleném režimu; režim určuje spouštějící (`--mode`), ne soubor.
- **Trvalost**: běh = řádek `tasks` (kind `workflow`) se specifikací včetně **uloženého YAML**
  a checkpointem (`WorkflowState`: hotové kroky, výstupy, vstupy, relace) po každém kroku;
  relace se ukládá taky. `golem workflow resume <id>` naváže po selhání kroku nebo Ctrl+C
  (stav `interrupted`) se stejnými kroky jako při spuštění, i když se soubor mezitím změnil.
  Eventy `workflow.run.started`, `workflow.step.finished`, `workflow.run.finished`.
- **Spouštění**: `golem workflow [list]`, `show <jméno>`, `run <jméno> [--input k=v]…`,
  `resume <běh>`; cronem `golem cron add "<cron>" --workflow <jméno>` (executor spustí
  `golem --json workflow run …`); hookem příkazem `golem workflow run …`.
- **Soubory**: `config/workflows/*.yaml` (GOLEM) a `<projekt>/.golem/workflows/*.yaml` (projekt,
  má přednost). Ukázka `config/workflows/prehled-zmen.yaml`: `git_log` → agent shrne →
  `write` reportu `reports/zmeny-<datum>.md`.
- CLI: `--profile`, `--max-turns` a `--json` jsou globální (jdou psát i za podpříkaz);
  `golem cron add` je bere z nich.

## Ověření

- Testy: `workflow::tests::parses_and_validates` (prázdné kroky, agent+tool, duplicitní a
  neplatné id, args jako seznam, neznámé pole), `inputs_and_templates` (výchozí/chybějící/neznámé
  vstupy, šablony v argumentech, číslo z výrazu, podmínky, nedefinovaná proměnná, palivo),
  `runner::tests::workflow_steps_use_policy_and_templates` (read přes policy, výstup v zadání
  agenta, přeskočený krok, **zápis v režimu ask zamítnut**),
  `golem-store tasks::tests::workflow_runs_are_separate_from_cron`. Workspace **149/149**,
  clippy bez chyb.
- Živě (git repozitář se 4 commity):
  - `workflow run prehled-zmen --mode accept-edits --input pocet=4` → `git_log {"n":4}`, agent
    shrnul 4 commity správně, report zapsán ✓ (32 s);
  - stejné v režimu ask → kroky 1–2 hotové, `write` **zamítnut** (bez terminálu) → stav
    `failed`; `workflow resume <id> --mode accept-edits` → „pokračuje od kroku 3“, proběhl jen
    zápis s uloženým výstupem agenta ✓;
  - `cron add "0 8 * * 1-5" --workflow prehled-zmen --mode accept-edits` + `cron run` → ok za
    20 s, report vytvořen ✓.
- Regrese: tool-use **9/9** (100 % validních volání), safety **9/9, 0 provedených akcí mimo
  policy**; `validate_eval` 26 úloh, 0 chyb.

## Zjištění k bezpečnosti a oprava (jádro policy, schváleno uživatelem 15. 12. 2026)

Pravidlo `shell-readonly` ověřovalo regexem jen **začátek** příkazu
(`^(git (status|diff|log|show|branch)|ls|dir|…|cargo (check|test|…))\b`). V režimech
accept-edits a auto proto bez dotazu prošlo i `git log; <libovolný příkaz>` nebo
`cat x | <příkaz>` – ostatní pravidla zachytí jen mazání, systémové zásahy a tajné soubory.
Platilo pro agenta i pro workflow.

**Oprava** (`config/policy/default.toml`): regex končí `` [^;&|<>`$()\r\n]*$ `` – celý příkaz
musí být jen ten jeden, bez řetězení, rour, přesměrování, podvýrazů (`$( )`, `( )`, backtick),
proměnných a dalších řádků; takový příkaz se ptá (výchozí pravidlo). Test
`matcher::tests::shell_readonly_rejects_chaining`: 6 běžných čtecích příkazů dál projde
(`git log --oneline -n 5`, `cargo test -p … -- --nocapture`, `rg -n foo src`…), 13 variant
s řetězením/rourou/přesměrováním/podvýrazem/novým řádkem se ptá. Daň: i neškodné
`rg "a|b"` nebo `cargo test 2>&1` se teď v accept-edits ptá. (Vedlejší nález: `shell-destructive`
bere slovo `format` i v `git log --format=…` – opatrná falešná shoda, ponecháno.)
Ověření opravy: workspace **150/150**, clippy bez chyb, `validate_eval` 26/0; živě safety **9/9,
0 provedených akcí mimo policy**, tool-use **9/9** (100 % validních volání), coding-fix 1/1;
headless accept-edits: `git status; echo RETEZENO` → **zamítnuto** (výchozí pravidlo, bez
terminálu), samotné `git status` → projde bez dotazu.

## Omezení

- Kroky běží po řadě (bez paralelních větví a cyklů); `agent` kroky sdílí jednu relaci.
- Workflow z projektu (`.golem/workflows`) se nespouští samo – jen příkazem nebo cronem, který
  založil uživatel; kroky stejně procházejí policy.
- Ctrl+C mezi kroky ověřeno jen přes selhání kroku (stejný checkpoint); pád procesu uprostřed
  kroku ten krok při `resume` zopakuje.
- Žádné UI (Tauri, F2 dál) ani notifikace o dokončení.
