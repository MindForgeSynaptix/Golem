# F2 – týmy agentů (15. 12. 2026)

Windows 11 Pro, RTX 4060 8 GB; Qwen4-35B-A3B UD-Q2_K_XL na llama.cpp (4 sloty, kontext 64K).

## Co je hotové

- Definice týmů `config/teams/*.toml` (projekt `.golem/teams/` má přednost): popis a kroky, v kroku
  jeden nebo víc agentů (ti běží paralelně). Výchozí týmy:
  - `feature`: planner → coder → tester → reviewer,
  - `bugfix`: debugger → tester → reviewer.
- Nástroj `team {team, prompt}` (`crates/golem-agent/src/team.rs`) spouští kroky **deterministicky**
  (postup řídí harness, ne model – na lokálním modelu spolehlivější než orchestrace supervisorem).
  Každý agent dostane úkol týmu, postup a shrnutí všech předchozích kroků (předání = event
  `agent.message {from, to, stage, ok}`), plus `team.started` / `team.finished` v auditu.
- Tým s agentem `worktree` pracuje v **jednom sdíleném worktree** (`golem/team-<jméno>-<id>`):
  tester a reviewer vidí změny codera; na konci jeden commit, diff pro hlavního agenta a přenos
  přes `subagent_merge` (s kontrolou policy po souborech). Tým bez worktree agentů pracuje
  přímo v projektu.
- Běh subagenta je jedna funkce (`run_subagent` + `Placement::Own|Shared`) pro `task`,
  pozadí i týmy – stejné sloty, policy, hooky, dědění nedůvěryhodnosti.
- Nástroj se nabídne jen s týmy, jejichž agenty lze v projektu všechny spustit; headless a TUI
  ukazují start týmu a dokončené kroky.

## Ověření

- Unit/integrační testy (`cargo test --workspace` 111/111, clippy čistý): načtení týmů z repa;
  tým coder → (reviewer ∥ planner) ve sdíleném worktree – reviewer přečte soubor, který zapsal
  coder, a dostane jeho shrnutí, krok 2 běží paralelně, projekt se nezmění, změny na jedné větvi
  týmu, 3× `agent.message`.
- Živě (dočasná kopie konfigurace s pravidlem pro `team`): „přidej do textutil.py
  `word_count`, použij tým feature, pak zkontroluj diff a přenes“.

  | čas | událost |
  |---|---|
  | 11:38:59 | hlavní agent volá `team feature` |
  | 11:40:18 | planner hotov (plán) |
  | 11:41:33 | coder hotov (funkce + testy, pytest ve worktree) |
  | 11:44:01 | tester skončil zacyklením (zamítnuté `python -c` v neinteraktivním běhu), ale testy zapsal |
  | 11:47:10 | reviewer hotov (zkontroloval kód, testy i diff) |
  | 11:49:32 | hlavní agent zkontroloval diff a změny přenesl `subagent_merge` |

  Výsledek: `word_count` + 5 nových testů, **pytest 6/6** v projektu; tým 492 s, celkem 752 s.

## Zjištění a omezení

- **Pomocný skript testera (`_probe_split.py`) se přenesl s ostatními změnami** – hlavní agent ho
  v diffu viděl a ohlásil, smazat ho nesměl (destruktivní shell). Příště: výběr souborů při
  přenosu (`subagent_merge` jen s vybranými soubory) nebo pokyn „pomocné soubory piš mimo
  projekt“.
- Subagenti v neinteraktivním běhu narážejí na `python -c` (výchozí „ptát se“) – známá mez evalu
  a headless běhu bez schválení, ne týmů.
- Kroky běží i po neúspěchu předchozího (další agent vidí, že předchozí selhal); opakování kroku
  („review našel chybu → zpět ke coderovi“) zatím není.
- Pravidlo `teams` (nástroj `team` allow, schváleno uživatelem 15. 12. 2026); akce členů týmu
  policy hodnotí zvlášť, v režimu `plan` je `team` zakázaný (není jen pro čtení).
- Agenti paralelního kroku ve sdíleném worktree mohou kolidovat, pokud oba zapisují stejné
  soubory – výchozí týmy mají paralelně jen čtenáře.
