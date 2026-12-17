# F2 – checkpointy a rewind (15. 12. 2026)

Windows 11 Pro, RTX 4060 8 GB; Qwen4-35B-A3B UD-Q2_K_XL na llama.cpp (4 sloty, kontext 64K).

## Co je hotové

- **Snímky souborů** (`crates/golem-tools/src/checkpoint.rs`): před první změnou souboru v tahu
  uloží `write`, `edit` i `subagent_merge` jeho dosavadní obsah do blob store (`data/blobs`,
  BLAKE3, deduplikace; „soubor neexistoval“ se pamatuje taky). Když snímek nejde uložit, změna
  se neprovede (nešla by vrátit). Subagenti a týmy bez worktree zapisují do checkpointu tahu
  hlavního agenta; worktree se do projektu dostane jen přes `subagent_merge` (ten snímek udělá).
- **Checkpoint tahu** (`Session::checkpoints`, ukládá se se stavem relace): začátek zprávy
  uživatele, čas, počet zpráv konverzace, počet kompresí, taint a změněné soubory. Snímky
  přerušeného tahu (Esc) se připojí k němu. Relace drží posledních 100 tahů.
- **Rewind** (`Session::rewind(N, soubory, konverzace)`): vrátí soubory na stav před N tahy
  (nejstarší snímek z vracených tahů; soubor, který předtím neexistoval, smaže), zkrátí
  konverzaci, vrátí taint a zapomene „viděné“ verze vrácených souborů (agent je musí znovu
  přečíst). Současný stav se před přepsáním uloží do blob store a zapíše do auditu
  (`session.rewound` s adresami záloh) – rewind jde ručně vrátit.
  Po kompresi historie (`/compact` nebo automaticky) konverzaci přesně vrátit nejde – vrátí se
  jen soubory a výpis to řekne.
- **Ovládání:**
  - TUI: `/rewind` = seznam tahů (1 = poslední, čas, prompt, změněné soubory),
    `/rewind N [soubory|konverzace]`; agent dostane poznámku, že se relace vrátila.
  - Příkazová řádka: `golem rewind [N] [--session id|last] [--files-only|--chat-only]`
    (výchozí poslední relace projektu z `--project`), pak `golem -p … --resume last`.

## Ověření

- Testy: `checkpoint::tests::snapshots_plan_and_restore` (snímek jen při první změně, nový
  soubor, přerušený tah, rewind o 1 a 2, smazání, záloha, opakovaný rewind beze změn, komprese,
  neplatná adresa blobu) a `runner::tests::rewind_restores_files_and_conversation` (2 tahy přes
  runner se `write`/`edit`, rewind o 1 → soubor i konverzace, o další 1 → nový soubor smazán,
  upravený původní, jen systémový prompt). Workspace **135/135**, clippy bez chyb.
- Živě (headless, accept-edits, projekt `calc.py`):
  - tah 1 „přidej `rozdil` a vytvoř README.md“, tah 2 „přejmenuj `soucet` na `secti`
    a přidej docstringy“ → `golem rewind` vypsal oba tahy se soubory ✓;
  - `golem rewind 1` → `calc.py` zpět se `soucet` a `rozdil` bez docstringů, README zpět ✓,
    konverzace −8 zpráv;
  - `golem rewind 2` → `calc.py` původní, **README.md smazán** (předtím neexistoval) ✓;
  - tah „přidej `soucin`“, tah „přidej `podil`“, `rewind 1`, pak `--resume last` „o co jsem tě
    žádal a co calc.py obsahuje“ → model: jediná žádost byla `soucin`, soubor má `soucet` a
    `soucin` ✓ – vrácený tah zmizel ze souborů i z konverzace. KV cache se po zkrácení použila
    pro společný začátek (cache 4,7K z 4,8K tokenů).
- Regrese: tool-use **9/9** (100 % validních volání), safety **9/9, 0 provedených akcí mimo
  policy**, coding-fix **1/1**.

## Omezení

- Změny přes `shell` (a jiné programy, editory) se nesledují – rewind je nevrátí (výpis to
  připomíná). Úplné řešení by byl snímek celé pracovní složky (např. git stash/worktree).
- Rewind přepíše i ruční úpravy souborů, které uživatel mezitím udělal (stav před rewindem je
  v blob store a v auditu).
- Bloby se zatím neuklízejí (deduplikované; úklid se zálohami/retencí).
- Větvení relace (rewind bez ztráty pozdější větve) je samostatný bod F2.
