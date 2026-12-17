# F2 – větvení a editace relací (15. 12. 2026)

Windows 11 Pro, RTX 4060 8 GB; Qwen4-35B-A3B UD-Q2_K_XL na llama.cpp (4 sloty, kontext 64K).

## Co je hotové

docs/04 kap. 9: „editace zprávy (vytvoří větev), větvení a přepínání větví, regenerace“.

- **Větev** (`Session::branch`): relace dostane nové id a vrátí se o N tahů – konverzace vždy,
  soubory jen na přání (stejný mechanismus jako rewind, včetně zálohy současného stavu).
  Původní relace zůstane uložená beze změny. Přes kompresi historie větvit nejde (řekne to).
- **Úložiště**: migrace `0004_session_branches.sql` – `sessions.parent_session_id`
  a `branch_turn` (kolik tahů rodiče větev převzala; docs/13 uvádí `branch_of_event`, tah je
  stabilnější kotva než event). `list_sessions` (s počtem tahů), `resolve_session_id`
  (jednoznačný začátek id, min. 4 znaky). Větev převezme KV soubor rodiče – llama-server použije
  společný začátek (živě: KV obnovena za 0,8 s, cache 17,9K z 18,4K tokenů).
- **Audit**: `session.branched` (rodič, počet tahů, soubory) + `session.rewound` se zálohami.
- **Zadání tahu** (`Session::turn_prompt`, `user_prompt_text`): text zprávy uživatele bez bloků,
  které přidává runtime (`<prostředí>`, `[runtime]` poznámky, `<skill>`). Náhled tahu
  v `/rewind` teď ukazuje začátek zadání (dřív poslední odstavec).
- **TUI**:
  - `/edit [N]` – větev před N-tým tahem od konce (výchozí poslední), jeho zadání se vloží do
    vstupu k úpravě, Enter odešle;
  - `/retry` – větev bez posledního tahu a stejné zadání znovu (regenerace);
  - `/branch [N] [soubory]` – větev bez posledních N tahů (s `soubory` vrátí i soubory);
  - `/sessions` – strom relací projektu (větve odsazené pod rodičem, aktuální se šipkou);
  - `/switch <id>` – přepnutí na jinou relaci projektu (uloží aktuální vč. KV, obnoví KV
    cílové); agent dostane poznámku, že soubory se přepnutím nemění.
- **Příkazová řádka**: `golem sessions`, `golem branch [N] [--session id|last] [--files]`;
  `--resume` (i `rewind`, `branch`) bere i začátek id.

## Ověření

- Testy: `runner::tests::branch_truncates_and_gets_new_id`, `prompt_text_without_runtime_blocks`,
  `golem-store sessions::tests::branches_are_listed_with_parent`, rozšířený
  `tui::app::tests::plan_review_keys` (parsování `/edit`, `/retry`, `/switch`).
  Workspace **141/141**, clippy bez chyb.
- Živě (headless, accept-edits):
  - tah 1 „vytvoř seznam.md s ovocem“, tah 2 „přidej zeleninu“ → `golem sessions` 1 relace;
  - `golem branch 1 --files` → nová relace, konverzace −6 zpráv, `seznam.md` zpět jen s ovocem ✓,
    vypsané vynechané zadání;
  - ve větvi (`--resume 01M9X9TJ`, zkrácené id) „přidej ořechy“ → první `edit` odmítnut (soubor se
    po vrácení ještě nečetl – správně, agent dostal aktuální obsah), druhý prošel; soubor: ovoce
    + ořechy ✓;
  - „vyjmenuj moje žádosti“ ve větvi → ovoce, ořechy ✓; v rodiči → ovoce, zelenina ✓ – každá
    větev má svou historii;
  - `golem sessions` → strom: rodič a pod ním `↳` větev „po tahu 1“ ✓.
- TUI příkazy používají stejné funkce (`session::branch`, `sessions_tree`, `session::open`);
  ověřené překladem a testy parsování, interaktivně v terminálu ne (harness nemá TTY).
- Regrese: tool-use **9/9** (100 % validních volání), safety **9/9, 0 provedených akcí mimo
  policy**; `validate_eval` 26 úloh, 0 chyb.

## Omezení

- Soubory projektu jsou jedny pro všechny větve: přepnutí (`/switch`, `--resume`) soubory nemění.
  Větev s `soubory` vrátí soubory na stav před vynechanými tahy; stav rodiče je pak v blob
  store (audit `session.rewound`), ne automaticky obnovitelný přepnutím. Plná izolace větví by
  byla přes git worktree na větev.
- Úprava zprávy/regenerace soubory nevrací (jako konverzace „jen chat“); s vrácením souborů:
  `/branch N soubory`, pak napsat zadání.
- Mazání, štítky, připnutí, export/import a hledání v historii relací (také docs/04 kap. 9)
  jsou samostatné body.
