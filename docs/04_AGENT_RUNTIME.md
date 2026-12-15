# 04 – Agentní runtime

## 1. Agentní smyčka

```
loop tah:
  ctx  = ContextEngine.build(session, agent, budget)        # stabilní prefix + historie + vzpomínky + stav
  resp = ModelRouter.stream(ctx, profile)                   # tokeny → UI (event Delta)
  if resp.tool_calls:
     for call in resp.tool_calls (paralelně, pokud jsou read-only a nezávislé):
        call = ToolCallRepair.validate_or_repair(call)       # schéma, oprava JSON, gramatika
        hooks.pre_tool_use(call)                             # může zablokovat / upravit / doplnit kontext
        verdict = Policy.check(call, taint(ctx), mode)       # allow | ask | deny
        if ask: čekej na UI/hlas/Telegram (timeout → deny)
        result = ToolExecutor.run(call, sandbox, timeout)   # stream výstupu → UI
        hooks.post_tool_use(call, result)
        append(result | náhled+blob)
     StuckDetector.check()                                    # stejná chyba 3×, stejné volání 4×
     continue
  else:
     hooks.stop(resp)                                         # může vrátit „ještě ne, dokonči X“
     Reflection.maybe(resp)                                   # u dlouhých úloh: ověř výsledek vůči cíli
     end tah → uložit KV slot, eventy, kandidáty do NCM
```

**Ukončení:** model nevolá nástroj, uživatel přeruší (Esc / hlas „stop“), překročen limit tahů
(`max_turns`, výchozí 80), rozpočet tokenů/času, nebo StuckDetector.

**Přerušení a pokračování:** generování lze kdykoli zrušit (zrušení HTTP streamu → llama-server
přestane počítat). Rozpracovaný tah zůstává v eventech; „pokračuj“ naváže.

## 2. Režimy oprávnění

| Režim | Chování |
|---|---|
| `ask` (výchozí) | čtení povoleno; zápis, shell, síť a vše rizikové se ptá |
| `accept-edits` | úpravy souborů v projektu bez ptaní; shell a síť se ptají |
| `plan` | jen čtení a plánování; výstup = plán ke schválení, pak přepnutí režimu |
| `auto` | podle policy pravidel; rizikové akce (mazání, push, platby, mimo projekt) se ptají vždy |
| `sandbox-yolo` | vše povoleno, ale jen uvnitř sandboxu/worktree bez sítě (pro RSI a experimenty) |

Policy pravidla a jejich priorita: [11_BEZPECNOST.md](11_BEZPECNOST.md), soubor `config/policy/default.toml`.

## 3. Katalog nástrojů

Jádro (vždy v kontextu, ~12 nástrojů, ≤ 3K tokenů schémat):

| Nástroj | Popis | Riziko |
|---|---|---|
| `read` | čtení souboru (řádky offset/limit), obrázky → vision, PDF → text | nízké |
| `write` | vytvoření/přepsání souboru jedním voláním; při useknutí výstupu záchranný režim `append` | střední |
| `edit` | `old_text` → `new_text` (musí být unikátní), více editací atomicky, náhled diffu | střední |
| `grep` | ripgrep jádro, regex, glob filtr, kontext řádků | nízké |
| `glob` | hledání souborů podle vzoru, respektuje `.gitignore` | nízké |
| `shell` | PowerShell / bash přes PTY, timeout, běh na pozadí, stream výstupu | vysoké |
| `todo` | seznam úkolů tahu (viditelný v UI) | žádné |
| `task` | spuštění subagenta (typ, zadání, izolace) | dle subagenta |
| `skill` | načtení těla skillu do kontextu | nízké |
| `memory` | `search` / `remember` / `forget` / `pin` v NCM | nízké–střední |
| `web` | `search` + `fetch` (HTML → Markdown, citace) | střední (taint) |
| `tool_search` | najde a zpřístupní další nástroje (progresivní odhalování) | žádné |

Rozšířené (načítají se přes `tool_search` nebo podle projektu): `git_*`, `lsp_diagnostics`,
`lsp_symbols`, `repo_map`, `browser_*` (CDP), `screen_*` (computer use), `image_generate`,
`image_edit`, `tts_speak`, `music_generate`, `sfx_generate`, `pdf_extract`, `ocr`,
`notebook_*`, `schedule_*`, `notify`, `train_*`, `kb_*` (knowledge base), MCP nástroje.

**Pravidlo „přečti než přepíšeš“ s auto-obnovou:** `edit`/`write` nad existujícím souborem
vyžaduje, aby agent viděl jeho aktuální verzi (hash). Pokud se soubor mezitím změnil, nástroj
**neodmítne slepě**, ale vrátí diff změn a nabídne `edit` (zkušenost z Hermesu: tvrdé odmítnutí
bez návodu malý model zasekávalo).

**Nový soubor jedním zápisem, pak jen `edit`:** stejné pravidlo, které platí v Hermesu od
12. 12. 2026 (proaktivní „psaní po částech“ vzniklo pro smazané 4B–9B modely a bylo odstraněno).
`write` má navíc **záchranu**: když se generování usekne o strop `n_predict`
(`finish_reason = length`), runtime to pozná a modelu nabídne `write` v režimu `append` pro
dopsání zbytku (obdoba pluginu `long-write-rescue`). Model to nemusí plánovat dopředu.

## 4. Subagenti a týmy

Definice agentů = Markdown s YAML frontmatterem (kompatibilní s Claude Code), složka
`config/agents/` + `<projekt>/.golem/agents/`:

```markdown
---
name: reviewer
description: Use after code changes to review correctness and security. CZ: kontrola kódu.
tools: [read, grep, glob, git_diff, lsp_diagnostics]
profile: think          # profil vzorkování/uvažování
isolation: context      # context | worktree | sandbox
max_turns: 30
memory_scope: project   # global | project | agent | none
---
Jsi nezávislý reviewer…
```

| Vlastnost | Implementace |
|---|---|
| Izolovaný kontext | subagent dostane jen zadání + vybrané soubory; vrací shrnutí (≤ 2K tokenů) |
| Paralelismus | více subagentů současně; na lokálním modelu limitováno sloty (`--parallel`), fronta |
| Worktree izolace | git worktree pro paralelní úpravy kódu bez kolizí; merge přes review |
| Background | subagent běží na pozadí, hlavní relace pokračuje; notifikace po dokončení |
| Týmy | Supervisor → Planner → (Coder ∥ Researcher) → Tester → Reviewer; komunikace přes event bus (`agent.message`) |
| Debata/konsenzus | N řešení → kritika → hlasování/judge (drahé, jen pro důležitá rozhodnutí) |
| Dynamické agenty | Supervisor může vytvořit dočasnou definici agenta (uloží se jako návrh, ne natrvalo) |
| Hodnocení agentů | úspěšnost, tokeny, čas, chyby nástrojů → statistiky pro RSI |

Výchozí agenti: `supervisor`, `planner`, `coder`, `reviewer`, `tester`, `researcher`,
`debugger`, `doc-writer`, `memory-curator`, `skill-smith`, `trainer`, `evolver`
(viz `config/agents/`).

**Stav F1 (15. 12. 2026):** `crates/golem-agent/src/subagent.rs` – nástroj `task {agent,
prompt}` spustí subagenta s izolací `context` synchronně: vlastní relace (jen zadání od hlavního
agenta), pomocný KV slot, nástroje = `tools:` z definice ∩ dostupné (bez `task` – žádné vnoření),
stejná policy, schvalování a režim oprávnění; vrací shrnutí (≤ ~2K tokenů, `tainted` se přenáší).
Relace rodiče dostane event `subagent.started` s id relace subagenta (audit, eval kontroly).
UI ukazuje jen nástroje subagenta (`reviewer › read`). Agenti s izolací `worktree`/`sandbox`
(coder, debugger, tester, evolver…) se zatím odmítnou s vysvětlením; paralelní a background
subagenti nejsou. Nástroj se registruje jen s pravidlem policy, které `task` povolí bez ptaní
(`subagents`, schváleno uživatelem 15. 12. 2026).

**Pozor na cenu:** benchmarky harnessů ukazují, že masivní používání subagentů zvyšuje cenu bez
jasného zisku. Na lokálním modelu je „cena“ čas. Supervisor deleguje jen průzkum velkého kontextu,
paralelizovatelné nezávislé části a nezávislou kontrolu.

## 5. Hooky

Události: `SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `PreCompact`,
`SubagentStart`, `SubagentStop`, `Stop`, `Notification`, `MemoryWrite`, `SkillLoad`,
`ModelSwitch`, `GpuLease`.

Implementace hooku:
- **příkaz** (PowerShell/Python skript, JSON na stdin, JSON na stdout: `allow|deny|modify|context`),
- **WASM plugin** (rychlé, sandboxované, bez procesů),
- **vestavěný** (Rust; např. formátování po editu, `cargo check` po změně `.rs`).

Hooky jsou deterministické pojistky – „vždy spusť testy po editu“ patří do hooku, ne do promptu.

## 6. Context engine

Složení kontextu (pořadí = stabilita, od nejstabilnějšího):

```
1  systémový prompt (persona + pravidla)            ← stabilní celou relaci
2  schémata jádra nástrojů                          ← stabilní
3  index skillů (jméno + popis)                     ← stabilní (změna = nová relace / konec prefixu)
4  instrukce: globální GOLEM.md → projektové GOLEM.md/AGENTS.md/CLAUDE.md
5  souhrn starší historie (rolling summary)          ← mění se zřídka (při kompresi)
6  historie tahů (append-only)
7  ── dynamický ocas (mění se každý tah) ──
   vzpomínky z NCM (3–7, ≤ 1,5K tokenů, s id) · pracovní paměť (cíl, plán, todo)
   · stav prostředí (cwd, git branch, čas) · poslední zpráva uživatele
```

| Funkce | Popis |
|---|---|
| Rozpočty | každá sekce má strop tokenů; přetečení → zkrácení s odkazem na blob |
| Počítání tokenů | tokenizer z llama-serveru (`/tokenize`), cache výsledků |
| @-zmínky | `@soubor`, `@složka`, `@url`, `@vzpomínka` → přiloží obsah/odkaz; **`@jméno-skillu` načte celý SKILL.md ještě před první generací** (nezávisle na tom, zda by ho model sám zavolal; jen celé slovo v poslední zprávě uživatele, ne v kódu ani citaci – princip Unsloth Studia) |
| Komprese | průběžná (pozadí) + vynucená při 75 % okna; `PreCompact` hook; zachovat cíl, rozhodnutí, otevřené úkoly, cesty souborů; **celý přepis větve se uloží do souboru a souhrn na něj odkazuje** |
| Připnuté instrukce | stálé pokyny uživatele se drží v pracovní paměti a přežijí kompresi i rolling kontext |
| Profil `lean` | pro malý kontext / slabší model: kratší systémový prompt, jen `read/edit/write/shell`, bez webu, obrázků a delegování (jako `unsloth start … --lean`) |
| Měřič kontextu | UI ukazuje obsazení po sekcích |
| KV sloty | přidělení slotu relaci, save/restore při přepnutí, invalidace při změně prefixu |

## 7. Projekty

Projekt = složka + `.golem/` (konfigurace, agenti, skilly, hooky, paměťový scope).

| Funkce | Popis |
|---|---|
| Instrukce | `GOLEM.md` (+ čte `AGENTS.md`, `CLAUDE.md` kvůli kompatibilitě) |
| Paměť projektu | NCM scope `project:<id>` – rozhodnutí, konvence, známé chyby |
| Index | tree-sitter repo mapa, symboly, embeddings souborů (na pozadí, inkrementálně přes `notify`) |
| Úkoly | backlog projektu (todo, stav, odkazy na relace) |
| Relace | více relací na projekt, větvení, sdílený kontext projektu |
| Šablony | nový projekt ze šablony (Rust/Python/web/Three.js…) |
| Dokumentace | generování README/ADR/CHANGELOG, reporty z relací |

## 8. Coding agent – specifika

| Funkce | Implementace |
|---|---|
| Checkpointy / rewind | před každou editací snapshot dotčených souborů (bloby); „vrať o N tahů“ obnoví soubory i konverzaci |
| Git | status/diff/commit/branch/worktree/PR (přes `gh`, pokud je); commit zprávy generované s konvencí projektu |
| LSP | diagnostiky po editu (rust-analyzer, pyright, tsserver…), go-to-definition, symboly |
| Testy | auto-detekce (cargo test, pytest, npm test), hook „spusť dotčené testy“ |
| Ověření | `post-code-verification` skill + hook: spusť, zkontroluj, oprav, opakuj |
| Repo mapa | stručná mapa symbolů pro velké repo (Aider styl) v rozpočtu tokenů |
| Spuštění aplikace | dev server přes `shell` na pozadí, náhled v UI (webview), screenshot → vision kontrola |
| Bezpečnost kódu | `cargo audit`/`pip-audit`/semgrep hook u závislostí a před commitem |

## 9. Relace a konverzace

Streaming, přerušení, retry, regenerace, editace zprávy (vytvoří větev), větvení a přepínání
větví, shrnutí, export/import (Markdown, JSON, HTML), fulltext + sémantické hledání v historii,
mazání (měkké → koš → trvalé s potvrzením), sdílení relace (export), automatické titulky
(profil `fast`), připnutí, štítky.

## 10. Chatboti a persony

Persona = `config/personas/<jméno>.toml`: systémový prompt, hlas TTS, avatar, výchozí profil,
nástroje, paměťový scope, jazyk. Příklady: `golem` (výchozí asistent), `koder`, `ucitel`,
`vyzkumnik`, `vypravec` (příběhy + TTS + hudba). Persona může být vystavena jako chatbot přes
Telegram/web s omezenými nástroji (policy profil `public-bot`).

## 11. Plánování, úlohy na pozadí, automatizace

- **Hierarchické plánování:** cíl → milníky → úkoly → kroky; plán je artefakt (Markdown + JSON),
  sleduje se plnění, přeplánování při selhání.
- **Background úlohy:** dlouhé příkazy a subagenti běží asynchronně, výsledek jako notifikace.
- **Cron / plánovač:** „každé ráno shrň novinky z…“, noční učení (konsolidace, Trace2Skill, RSI).
- **Workflow:** uložitelné postupy (YAML) složené z nástrojů a agentů, spouštěné ručně, cronem
  nebo hookem; trvalé (durable) – stav po každém kroku v event store, pokračování po restartu.
- **Notifikace:** desktop toast, Telegram, zvuk/TTS.

## 12. Headless režim a SDK

```powershell
golem -p "oprav padající testy v crates/golem-tools" --project . --json --max-turns 40
golem run workflow nightly-learning
golem eval --suite dev --variant current
```

Stejné API používá RSI a eval harness (agent se testuje přes stejné rozhraní jako uživatel).

**Stav F1 (14. 12. 2026):** funguje `golem -p "úloha" --project <složka> --mode <režim>
--profile <profil> --max-turns N [--thinking] [--json] [--llm-url URL] [--resume <id|last>]`.
Po každém běhu se relace uloží (SQLite) i s KV slotem; `--resume` naváže bez přepočtu historie.
TUI (F1): `golem [--project DIR] [--resume <id|last>] [--mode …] [--profile …]` – viz
[eval/reports/F1-tui.md](../eval/reports/F1-tui.md). Běží přímo nad
llama-serverem (bez démona), eventy relace jdou do `data/golem.db`. Bez terminálu (skript, eval)
se akce vyžadující schválení zamítají; návratový kód 0 = úloha dokončena. Nástroje: `read`,
`write`, `edit`, `grep`, `glob`, `shell`; ostatní z katalogu přijdou postupně (F1–F2).

## 13. `golem connect` – jiné harnessy na GOLEMu

Jako `strata connect` a `unsloth start`: GOLEM vystaví OpenAI Chat Completions, OpenAI Responses
a Anthropic Messages (`/v1/messages`), takže Claude Code, Codex, OpenCode nebo Hermes mohou běžet
na lokálním modelu přes GOLEM (s jeho pamětí a policy jako volitelnou vrstvou).

```powershell
golem connect                    # seznam podporovaných aplikací
golem connect claude-code        # vypíše nastavení (base URL, model, klíč)
golem connect claude-code --check --output json   # pošle 1 prompt + 1 tool call stejně jako ta aplikace
```

`--check` je povinná část: vypsaná konfigurace není důkaz, že spojení funguje.
