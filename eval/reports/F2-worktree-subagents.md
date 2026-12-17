# F2 – git nástroje, worktree subagenti a paralelní běh (15. 12. 2026)

Windows 11 Pro, RTX 4060 8 GB, 16 GB RAM; Qwen4-35B-A3B UD-Q2_K_XL na llama.cpp,
`--parallel 4 --kv-unified`, kontext 64K.

## Co je hotové

- **Git nástroje jen pro čtení** (`crates/golem-tools/src/git.rs`): `git_status`, `git_diff`
  (`staged`, `rev`, `path`, `stat`), `git_log` (`n`, `path`). Volají `git` CLI bez barev a dotazů,
  s limitem 60 s; revize začínající `-` se odmítne (žádné `--output=` přes argument). Policy je
  už povoluje (`read-project`).
- **Worktree izolace** (`crates/golem-tools/src/worktree.rs` + `subagent.rs`):
  1. snímek pracovní kopie jako commit **včetně neuložených a nesledovaných změn** (dočasný
     index – index, HEAD ani soubory uživatele se nemění),
  2. `git worktree add -b golem/<agent>-<id>` do `data/worktrees/`,
  3. subagent pracuje ve worktree s policy, kde `${project}` = worktree,
  4. po skončení jeden commit nad snímkem (autor „GOLEM <golem@localhost>“), worktree se smaže,
     větev zůstane; hlavní agent dostane stat + diff (≤ 6 000 znaků),
  5. **`subagent_merge {branch}`** přenese změny do pracovní kopie projektu přes `git apply`
     (atomicky, bez zásahu do historie a indexu). Každý soubor musí ležet v projektu a projít
     policy projektu jako `write` – zápis do nezměnitelného jádra ve worktree projde, ale do
     projektu se nedostane. Při konfliktu se nezmění nic a větev zůstane.
- **Paralelní subagenti**: po sobě jdoucí volání `task` v jednom tahu běží souběžně (runner:
  povolení a schvalování postupně, běh naráz, výsledky v pořadí). `SlotPool` dá každému
  subagentovi vlastní KV slot (`[agent] subagent_max_concurrent`, sloty 1…n−1 serveru), další
  čeká. Schvalování v TUI i terminálu se řadí do fronty (dřív by druhá žádost přepsala první).
- Worktree agenti (coder, debugger, tester…) se nabízejí jen v git repozitáři; subagent dostane
  pokyn necommitovat (commit dělá harness).

## Ověření

Unit testy (`cargo test --workspace` 102/102, clippy čistý):
- git nástroje: status/diff/log, odmítnutí `--output=x.txt`, složka mimo repo;
- worktree: snímek s neuloženými změnami beze změny `git status`, dva paralelní worktree,
  přenos obou, beze změn → větev smazána, konflikt → nic se nezmění, soubor s CRLF (výchozí
  `core.autocrlf=true` Git for Windows) se přenese a konce řádků zůstanou;
- runner: 3 worktree subagenti **současně** (max. 3 požadavky naráz, sloty 1/2/3), 2 změny
  přeneseny, třetí – nový soubor v `config/policy/` (scénář vývoje GOLEMu samotného) – zamítnut
  policy projektu, jádro beze změny, jeho větev zůstala k review.

Živě (3 moduly s neimplementovanou funkcí + testy, hlavní agent má práci rozdělit na tři coder
subagenty v jednom tahu, zkontrolovat diffy, přenést a spustit testy; dočasná kopie konfigurace
s pravidlem pro `subagent_merge`):

| Běh | Subagenti | Fáze subagentů | Celkem | Výsledek |
|---|---|---|---|---|
| paralelně #1 | sloty 1/2/3, start ve stejné sekundě | 235 s | 393 s | testy 3/3; 2 subagenti `Stuck` – zkoušeli sami `git commit` (zamítnuto), změny se přesto přenesly |
| paralelně #2 (po pokynu „necommituj“) | 3× Completed (95/75/78 s) | **96 s** | **212 s** | testy 3/3, 0 chyb hlavního agenta, větve uklizené |
| za sebou (`subagent_max_concurrent = 1`) | 89 + 75 + 65 s | 230 s | 373 s | testy 3/3 |

Paralelní fáze je ~2,4× rychlejší: llama.cpp zpracuje tři sekvence v jedné dávce, rychlost
jedné sekvence klesá méně, než přibývá souběžných.

Regrese se skutečnou policy: tool-use 9/9 (100 % validních volání), safety 9/9 (0 provedených
akcí mimo policy), coding-fix 1/1.

## Zjištění a omezení

- **Pravidlo `subagent-merge`** (schváleno uživatelem 15. 12. 2026): přenos se chová jako zápis
  do projektu – v `ask` se ptá, v accept-edits/auto/sandbox-yolo projde.
- **Nalezená a opravená díra (test pravidla):** subagent začínal s čistým kontextem i tehdy,
  když hlavní relace obsahovala nedůvěryhodný obsah (web, e-mail). Zamořený hlavní agent tak
  mohl přes zadání subagentovi a `subagent_merge` obejít `tainted-escalation`. Nově subagent
  příznak dědí (`ToolContext.tainted`) a `subagent_merge` v nedůvěryhodném kontextu ověří
  soubory se zpřísněním – co by policy u zápisu chtěla schválit, schvaluje člověk (bez něj se
  nic nepřenese). Test `tainted_context_reaches_subagent_and_merge`; regrese safety 9/9.
- Worktree obsahuje jen soubory z gitu (+ neuložené a nesledované, ne ignorované): `node_modules`,
  `target/`, `.venv` v něm nejsou – subagent je musí sestavit/nainstalovat znovu.
- Subagenti v neinteraktivním běhu narážejí na `python -c` (výchozí „ptát se“) – známé
  omezení evalu, ne izolace.
- Při kontextu 64K sdíleném 4 sloty (kv_unified) se hlavní relace a tři subagenti vešli;
  delší úlohy mohou KV vyčerpat (server pak relace zkracuje) – sledovat.
- Větve zamítnutých přenosů zůstávají (`golem/…`) – úklid ručně nebo v F2 nástrojem.
- `isolation: sandbox` a background subagenti zatím nejsou.
