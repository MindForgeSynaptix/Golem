# F2 – shell na pozadí (16. 12. 2026)

## Co roadmapa chtěla

docs/14 F2: „shell na pozadí“. Agent má spustit dlouhý příkaz (dev server, build, testy),
pokračovat v práci a dozvědět se, až doběhne. docs/04 kap. 11: „úloha na pozadí … výsledek se
doručí do relace“.

## Co je hotové

- **Nástroj `shell`** má parametr `background: true`:
  - Limit: výchozí 1 h, nejvýš 24 h (`timeout_s`). Bez pozadí zůstává 120 s, nejvýš 600 s.
  - Příkaz běží ve stejném sandboxu jako dosud (Job Object, limity paměti a procesů).
  - V izolaci AppContainer (sandbox-yolo) se pozadí odmítne.
  - Nástroj počká 2,5 s na okamžitou chybu nebo první řádky (třeba adresu serveru). Pak vrátí:
    - buď „Spuštěno na pozadí jako sh-N (PID, limit) …“ s nápovědou k `shell_job`;
    - nebo „Příkaz sh-N skončil hned (…)“ i s výstupem. Takový konec se už nedoručuje
      podruhé a nedává notifikaci.
  - Nejvýš 4 běžící příkazy na relaci.
- **`golem-tools::shell::jobs`:**
  - Evidence `ShellJobs` (jedna na proces).
  - Výstup v kruhovém bufferu (200 tisíc znaků) s kurzorem čtení.
  - Stav: běží / skončil (exit code) / vypršel / ukončen.
  - Při konci se ukončí i procesy, které příkaz nechal běžet. Při vypršení nebo ukončení se
    zabije celý strom.
- **Nástroj `shell_job`** (riziko Low), jen pro úlohy vlastní relace:
  - `list`;
  - `output`: nový výstup, volitelně počká `wait_s` ≤ 60 s;
  - `kill`.
  - Politika: `session-internal` (`tool = "todo|shell_job"`, schváleno 16. 12. 2026), takže se
    neptá. Spuštění příkazu dál hlídají pravidla nástroje `shell`.
- **`BackgroundTasks`** (přesunuto z `golem-agent` do `golem-tools`, zobecněno):
  - společná evidence subagentů a příkazů na pozadí (`kind`), sdílené číslování;
  - `broadcast` doběhnutí pro démona (notifikace).
  - Na příkazy shellu se před koncem tahu nečeká (`wait = false`). Na subagenty ano, jako
    dosud.
- **Runner:**
  - Doběhnutí se doručí do relace jako „[runtime] Příkaz na pozadí sh-N skončil: …“ s exit
    code a koncem výstupu.
  - Event `shell.background.delivered{id, command, ok}`.
  - Příkaz ukončený agentem (`kill`) se nedoručuje.

## Ověření

- **Testy:**
  - `background_job_lifecycle` (skutečný PowerShell):
    - nástroj se vrátí dřív, než příkaz skončí, a nečeká se na něj;
    - `output` vrací jen nový výstup;
    - doběhnutí se doručí s exit code 0;
    - `kill` ukončí i potomka (`ping`) a nic se nedoručí;
    - okamžitá chyba (`exit 3`) se nedoručí podruhé;
    - cizí relace úlohu nevidí.
  - `shell_jobs_do_not_block_and_quiet_is_not_delivered`.
  - `shell_job_is_session_internal` načte skutečnou politiku: `list`, `output` a `kill` jsou
    povolené v ask, accept-edits, plan i auto.
- **Živě s agentem** (dočasný GOLEM_HOME, démon s modelem, WS klient, režim auto):
  1. „Spusť na pozadí `python kroky.py` (10 kroků po 2 s) a nečekej“:
     - `shell` s `background: true` se vrátil za 2,6 s: „Spuštěno na pozadí jako sh-1“;
     - agent ukončil tah větou, že úloha sh-1 běží.
  2. Po 20 s přišel event `shell.background.delivered` (ok) a notifikace „Příkaz na pozadí
     doběhl“.
  3. Dotaz „Doběhl už?“:
     - agent zavolal `shell_job output` bez ptaní (pravidlo politiky);
     - odpověděl „exit code 0 … poslední řádek `krok 9`“.
  - Na první pokus jsem v zadání poslal příkaz s vnořenými uvozovkami, které PowerShell
    rozbil. Příkaz skončil hned a agent dostal výsledek dvakrát (v odpovědi nástroje i
    zprávou). Opraveno: konec během úvodního čekání se už nedoručuje a nedává notifikaci.

## Otevřené

- Desktop zatím nemá seznam běžících příkazů. Agent je vidí přes `shell_job list`, uživatel
  v notifikacích a eventech.
- Úlohy nepřežijí restart démona; to zůstává pro docs/04 kap. 11 „checkpointy dlouhých úloh“.
