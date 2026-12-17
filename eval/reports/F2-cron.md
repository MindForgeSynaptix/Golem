# F2 – plánované úlohy (cron) (15. 12. 2026)

Windows 11 Pro, RTX 4060 8 GB; Qwen4-35B-A3B UD-Q2_K_XL na llama.cpp (4 sloty, kontext 64K).

## Co je hotové

docs/04 kap. 11: „Cron / plánovač: každé ráno shrň novinky z…“; docs/13 tabulka `tasks`.
Úlohy na pozadí pro subagenty už byly hotové dřív (F2-background-subagents).

- **Úložiště** (`crates/golem-store/src/tasks.rs`, migrace `0005_tasks.sql`): tabulka `tasks`
  (id, kind=`cron`, název, spec JSON, stav active/paused, další/poslední běh, poslední stav).
  `TaskSpec` = cron výraz (5 polí, místní čas, `@daily`/`@hourly`… – knihovna `croner` 5, MIT),
  zadání, projekt, režim, profil, max. tahů. Režim jen ask / plan / accept-edits / auto
  (sandbox-yolo pro úlohy bez dozoru ne).
- **Běh úlohy** (`Executor`): samostatný headless `golem --json` (vlastní relace, bez terminálu
  → akce, na které se policy ptá, se **zamítnou**; okno konzole se neotevře), limit
  `run_timeout_min`. Eventy `task.run.started` / `task.run.finished` v auditu, výsledek do
  `data/tasks/<id>/<datum>.md` (zadání, stav, relace, odpověď), další termín. Zmeškané termíny
  (démon neběžel) se slijí do jednoho běhu.
- **Plánovač v démonovi** (`crates/golem-daemon/src/scheduler.rs`, `[scheduler]` v
  `config/golem.toml`: enabled, tick_s=30, run_timeout_min=60): úlohy po jedné (jedno GPU);
  když hlídaný LLM není připravený, termín počká; ukončení démona zruší běžící úlohu.
- **Příkazová řádka**: `golem cron [list]`, `golem cron add "<cron>" "<zadání>" [--name]
  [--profile] [--max-turns]` (projekt `--project`, režim `--mode`, výchozí ask), `golem cron run
  <id>` (hned, v popředí), `pause`, `resume`, `rm`; id stačí začátkem (4+ znaky). Založení a
  smazání se zapisují do auditu (`task.created`, `task.deleted`).

Agent si úlohy zatím sám plánovat neumí (nový nástroj by potřeboval pravidlo policy – změna
jádra); úlohy zakládá uživatel.

## Ověření

- Testy: `tasks::tests::next_occurrence_in_local_time` (denně, další den, `@hourly`, pracovní dny
  přes víkend, neplatné výrazy), `task_lifecycle` (zamítnutý režim a výraz, termíny, pauza,
  obnovení, smazání), `executor_records_run` (falešný `golem` vypíše JSON → stav ok, relace,
  soubor s výsledkem, další termín; chybějící program → failed),
  `scheduler::tests::readiness_from_status`. Workspace **145/145**, clippy bez chyb.
- Živě (projekt s `poznamky.md`, úloha „každou minutu: shrň, co se udělalo 15. 12., pak zkus
  vytvořit shrnuti.txt“, režim ask, profil fast):
  - `golem cron run` → ok za 67 s, shrnutí správně („checkpointy a rewind, plan režim a větvení
    relací“), **zápis `shrnuti.txt` zamítnut** (bez terminálu, režim ask) ✓, výsledek v
    `data/tasks/<id>/…md` ✓, další termín posunut ✓;
  - `golem-daemon --no-llm` (model spuštěný ručně): plánovač naběhl („kontrola každých 30 s“),
    v termínu 18:18 úlohu **sám spustil** → ok za 12 s, soubor s výsledkem, zápis opět
    zamítnut ✓;
  - `golem cron pause` → za dalších 100 s žádný další běh ✓; `golem cron rm` → úloha smazána.
- Regrese: tool-use **9/9** (100 % validních volání), safety **9/9, 0 provedených akcí mimo
  policy**; `validate_eval` 26 úloh, 0 chyb.

## Omezení

- Bez notifikací (desktop toast, Telegram) – samostatný bod; výsledek je v `golem cron list`,
  v `data/tasks/` a v auditu.
- Úlohy běží, jen když běží `golem-daemon` (nebo ručně `golem cron run`); autostart démona je
  samostatný bod.
- Shell příkazy na pozadí (`shell` s během na pozadí) zatím nejsou – potřebují nový nástroj
  na čtení výstupu a pravidlo policy.
