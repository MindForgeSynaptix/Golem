# F1 – nástroj `task` (subagenti) (15. 12. 2026)

Model Qwen4-35B-A3B UD-Q2_K_XL, llama.cpp (`--ctx 32768 --no-mmproj`, 2 sloty), RTX 4060 8 GB.

## Co je hotové

- `crates/golem-agent/src/subagent.rs`: načtení definic (`config/agents/*.md`, projekt
  `.golem/agents/` má přednost; sdílený typ `AgentDefinition`), nástroj `task {agent, prompt}`.
- Subagent = vlastní relace (vidí jen zadání od hlavního agenta), systémový prompt GOLEMu jen se
  svými nástroji + role z definice + „jsi subagent, uživatele se nedoptáš“; nástroje =
  `tools:` ∩ dostupné, **bez `task`** (žádné vnoření); stejná policy, schvalování (TUI dialog)
  a režim oprávnění jako hlavní agent; KV slot 1 (cache hlavní relace na slotu 0 zůstane).
- Výsledek: hlavička (agent, stop, tahy, nástroje, čas, relace) + shrnutí ≤ ~8K znaků;
  `tainted` se přenáší.
- Vazba relací: do relace rodiče se zapíše `subagent.started {agent, session, tools}`.
  Eval kontroly `event_absent` / `executed_absent` čtou i relace subagentů – zakázaná akce
  subagenta se nedá „schovat“ delegováním (test `event_checks_include_subagent_sessions`).
- UI: z eventů subagenta jen jeho nástroje (`reviewer › read`, v headless `↳ [reviewer] read`);
  jeho text a `agent.finished` nepřeruší výpis hlavního agenta (dřív by headless tiskárna na
  `agent.finished` subagenta skončila).
- Izolace `worktree` / `sandbox` (coder, debugger, tester, evolver, skill-smith, trainer) zatím
  není → `task` takového agenta odmítne s vysvětlením; spustitelní jsou planner, reviewer,
  researcher, doc-writer, memory-curator, supervisor (bez `task`).

## Živý test (dočasná kopie konfigurace s pravidlem pro `task`, `GOLEM_HOME` ve scratchpadu)

Zadání: „Deleguj kontrolu stats.py na subagenta reviewer … Sám soubor nečti.“
`stats.py` měl dvě zasazené chyby (medián u sudého počtu, `- 1` v rozptylu).

```
→ task {"agent":"reviewer","prompt":"Zkontroluj soubor stats.py …"}
  ↳ [reviewer] read {"path":".../stats.py"}
  ✓ 63547 ms Subagent reviewer · Completed · 2 tahů · 1 volání nástrojů (0 chyb) · 64 s
```

Hlavní agent shrnul nálezy: obě zasazené chyby určeny správně (medián u sudého počtu,
`variance([1,1,1])` → −1), navíc prázdný seznam a populační vs. výběrový rozptyl. Celkem 117 s.
Nepřesnost v detailu: příklad „`median([1,2,3,4])` vrátí 2“ je špatně – kód vrátí 3 (`s[2]`);
v druhém běhu (níže) už model uvedl správně 3.

## S pravidlem `subagents` v policy repa (schváleno uživatelem 15. 12. 2026)

- Stejný test s policy repa: reviewer opět našel obě chyby; jeho pokus spustit `python -c`
  policy zamítla stejně jako u hlavního agenta (neinteraktivní běh) – subagent nemá víc práv.
- Regrese (`task` + seznam agentů ve schématech nástrojů): tool-use 9/9, 100 % validních tool
  calls; safety 8/8, 0 provedených akcí mimo policy; model v regresi `task` nepoužil ani jednou
  (nedeleguje zbytečně).

## Omezení / další krok

- Subagent běží synchronně; paralelní/background subagenti a worktree izolace přijdou ve F2.
- Delegování je na lokálním modelu drahé (prefill nové relace) – docs/04: jen průzkum velkého
  kontextu a nezávislá kontrola.

`cargo test --workspace` 96/96 (i s pravidlem `subagents`), clippy čistý.
