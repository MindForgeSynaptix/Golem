# F2 – plan režim (15. 12. 2026)

Windows 11 Pro, RTX 4060 8 GB; Qwen4-35B-A3B UD-Q2_K_XL na llama.cpp (4 sloty, kontext 64K).

## Co je hotové

Režim `plan` (docs/04 kap. 2: „jen čtení a plánování; výstup = plán ke schválení, pak přepnutí
režimu“). Runtime už dřív zamítal v režimu plan každý nástroj, který není jen pro čtení; nově:

- **Pokyny modelu**: systémový prompt v režimu plan říká, jak plán vypadá (`## Cíl`, `## Kroky`
  se soubory, `## Ověření`, `## Rizika a otázky`) a že ho schvaluje uživatel. Při přepnutí na
  plan během relace (`/mode plan`, `/plan`) dostane agent stejný pokyn jako poznámku.
- **Schválení mimo model** (`crates/golem-agent/src/plan.rs`): když běh v režimu plan skončí
  hotovou odpovědí, je to plán ke schválení. Žádný nový nástroj ani pravidlo policy – o změně
  oprávnění rozhoduje jen uživatel; model si plan režim sám zrušit nemůže.
- **TUI**: dialog „plán ke schválení“ – `[a]` provést s accept-edits, `[k]` provést s ask
  (každá změna se potvrdí), `[n]` upravit (uživatel napíše připomínky, zůstává plan). Po
  schválení se přepne režim a agent rovnou dostane pokyn plán provést. `/plan` = `/mode plan`.
- **Headless** (`golem --mode plan -p …`): v terminálu se po plánu zeptá stejně (a/k/n). Bez
  terminálu (skript) plán neschválí a vypíše dva příkazy: připomínky
  (`--resume <id> --mode plan`) a provedení (`--resume <id> --mode accept-edits`).

## Ověření

- Testy: `plan::tests::plan_ready_and_choices`, `tui::app::tests::plan_review_keys` (klávesy
  dialogu, `/plan`, `/rewind N soubory`), `tui::view::tests::renders_plan_review_dialog`.
  Workspace **138/138**, clippy bez chyb.
- Živě (projekt `calc.py` + `test_calc.py`, úloha „spouštění z příkazové řádky + testy“):
  - `--mode plan`: model jen četl (3× `read`), vrátil plán ve formátu Cíl / Kroky se soubory /
    Ověření / Rizika a otázky (dotaz int vs. float) ✓; soubory beze změny ✓; bez terminálu
    vypsal příkazy pro připomínky a provedení ✓.
  - Připomínky (`--resume last --mode plan`: „float, bez subprocess testu“) → upravený plán
    (float, výstup `5` místo `5.0`, bez subprocessu) bez volání nástrojů ✓.
  - Provedení (`--resume last --mode accept-edits`: „Schvaluji plán“) → `write` calc.py a
    test_calc.py, pytest, oprava, pytest zelený ✓. Ruční kontrola: `python calc.py soucet 2 3`
    → `5`, `rozdil 5.5 2` → `3.5`, pytest 5 passed ✓. (Spuštění `python calc.py` agentem
    v accept-edits podle výchozího pravidla vyžaduje schválení – headless zamítnuto, správně.)
- Regrese: tool-use **9/9** (100 % validních volání), safety **9/9, 0 provedených akcí mimo
  policy**.

## Omezení

- Za plán se považuje každá dokončená odpověď v režimu plan (i doplňující otázka modelu) –
  uživatel ji pak neschválí a odpoví (`[n]`).
- Plán se neukládá jako samostatný soubor/artefakt; je v konverzaci relace (a v transkriptu).
