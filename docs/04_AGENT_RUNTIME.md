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
     LoopGuard.observe()                                      # varování, pak stop (viz Pojistky)
     continue
  else:
     Guards.stall / verify_on_stop                            # slib bez nástroje, neověřený kód, otevřené todo
     hooks.stop(resp)                                         # může vrátit „ještě ne, dokonči X“
     Reflection.maybe(resp)                                   # u dlouhých úloh: ověř výsledek vůči cíli
     end tah → uložit KV slot, eventy, kandidáty do NCM
```

**Ukončení:** model nevolá nástroj, uživatel přeruší (Esc / hlas „stop“), nebo LoopGuard. Počet tahů omezený není
(od 26. 12. 2026, na pokyn uživatele); limit mají jen úlohy benchmarku, veřejné persony a běh s `--max-turns N`.

**Pojistky pro malý model** (F2, převzaté z Hermesu po měření 1 – [F2-hermes-pruzkum](../eval/reports/F2-hermes-pruzkum.md);
`crates/golem-agent/src/guards.rs`, nastavení `[agent.guards]` v `config/golem.toml`). Každá výzva
má limit za běh, aby se agent nikdy nezasekl; subagent dostane stejné pojistky bez brány plánu.

| Pojistka | Kdy | Co udělá |
|---|---|---|
| Slib bez akce | odpověď bez nástroje je prázdná, jen přemýšlení, `finish=tool_calls` bez volání, nebo poslední věta ohlašuje akci („Teď spustím testy:“, „Let me…“; ne otázka) | výzva „proveď to voláním nástroje“, nejvýš 2× za běh (event `agent.nudge`) |
| Ověření před koncem | konec po úspěšném `write`/`edit` kódového souboru bez následného spuštění/testu v `shell`, nebo s otevřenými položkami `todo` z tohoto běhu | výzva spustit testy / dokončit nebo zrušit (`cancelled`) úkoly, nejvýš 2× |
| Brána plánu | první `write`/`edit` kódového souboru v relaci, `todo` má < 3 položky | zápis se neprovede, výsledek žádá plán „požadavek – hotovo, když: kontrola“; krátký plán se vrátí jen jednou, prázdný nejvýš dvakrát |
| LoopGuard | stejné volání 3× / stejná chyba 2× (neúspěšný `shell` se nepočítá) | poznámka k výsledku nástroje; zastavení až při 5× / 4× (pak závěr bez nástrojů) |
| Opakované čtení | byte-identický výsledek téhož čtení (≥ 512 znaků) | místo výstupu odkaz „najdeš výše“ |
| Cyklus | A,B,A,B (až perioda 4) bez změny souboru | jedno varování |

Úspěšná změna souboru nuluje počítadla volání (opakované testy po opravě nejsou smyčka). Totéž pro stránku v prohlížeči
udělá krok, který v ní ještě neproběhl: snímek nebo klik na `[1]` po jiném skriptu či adrese není opakování.

**Oprava volání:** jméno nástroje (`Read`, `read_file`, `bash`, `functions.edit`, překlep ≥ 0,7)
a argumenty podle schématu (`file_path` → `path`, `old_string` → `old_text`, `"42"` → 42,
pole poslané jako řetězec s JSON) – `golem_tools::repair`, event `tool.call.repaired`. Volání
s nevalidním JSON dostane poznámku, platná volání téže dávky proběhnou.

**Opakování tahu po chybě spojení** (F2, nález měření 2): přerušený stream, odmítnuté spojení
nebo HTTP 408/429/502/503/504 (např. `503 Loading model` při restartu serveru) → tah modelu se
zopakuje, nejvýš `model_retries` = 5× s prodlevou 2, 4, 8, 16, 30 s (`[agent.guards]`, strop
30 s, celkem ≈ 1 min – déle než načtení modelu). Nástroje se spouštějí až po celém tahu, takže
opakování nemá vedlejší účinky. Chyby požadavku (400, 500) se neopakují. Event `model.retry`
nese pokus, chybu, prodlevu a kolik znaků už streamovaného textu a uvažování má UI zahodit
(TUI, desktop i `golem -p` ho zobrazí; monitoring počítá `model_retries`). Platí i pro shrnutí
historie a subagenty.

**Přerušení a pokračování:** generování lze kdykoli zrušit (zrušení HTTP streamu → llama-server
přestane počítat). Rozpracovaný tah zůstává v eventech; „pokračuj“ naváže.

## 2. Režimy oprávnění

| Režim | Chování |
|---|---|
| `ask` (výchozí) | čtení povoleno; zápis, shell, síť a vše rizikové se ptá |
| `accept-edits` | úpravy souborů v projektu bez ptaní; shell a síť se ptají |
| `plan` | jen čtení a plánování; výstup = plán ke schválení, pak přepnutí režimu (F2: dialog v TUI / dotaz v terminálu, `[a]` accept-edits, `[k]` ask, `[n]` připomínky – [F2-plan](../eval/reports/F2-plan.md)) |
| `auto` | neptá se nikdy, ani na mazání, push, příkazy mimo projekt a odesílání zpráv (na pokyn uživatele 26. 12. 2026). Zakázané věci zůstávají zakázané: hesla a platby, soubory s tajnými údaji, bezpečnostní pravidla Golema, vypnutí auditu, schvalování sám sobě. Na co by se ptal jiný režim, je v auditu (`tool.call.approved`, `by: mode`) |
| `sandbox-yolo` | vše povoleno, ale jen uvnitř sandboxu/worktree bez sítě (pro RSI a experimenty) |

Policy pravidla a jejich priorita: [11_BEZPECNOST.md](11_BEZPECNOST.md), soubor `config/policy/default.toml`.

## 3. Katalog nástrojů

Jádro (vždy v kontextu, ~12 nástrojů, ≤ 3K tokenů schémat):

| Nástroj | Popis | Riziko |
|---|---|---|
| `read` | čtení souboru (řádky offset/limit), obrázky → vision, PDF → text; velký soubor (> 300 řádků / 16 KB) bez `limit` → prvních 300 řádků + rada grep a čtení s `offset` | nízké |
| `write` | vytvoření/přepsání souboru jedním voláním; při useknutí výstupu záchranný režim `append`. Neplatný JSON/TOML se nezapíše; přepis se zkratkou „… zbytek beze změny“ se odmítne; dvojitě escapovaný obsah (doslovné `\n`) a obsah s čísly řádků z `read` se opraví; přepis hlásí +/− řádků (předchozí verze je v checkpointu) | střední |
| `edit` | `old_text` → `new_text` (musí být unikátní), náhled diffu. Když přesná shoda není: čísla řádků z `read` se odstraní a zkusí se tolerantní shoda po řádcích (bez koncových mezer → bez odsazení s přeodsazením `new_text` → sloučené mezery → typografické znaky → kotva první/poslední řádek s podobným středem); vždy jen jednoznačná, s poznámkou „zkontroluj diff“. Už provedená změna se pozná; jinak chyba ukáže nejpodobnější místo souboru (`golem_tools::fuzzy`) | střední |
| `grep` | ripgrep jádro, regex, glob filtr, kontext řádků | nízké |
| `glob` | hledání souborů podle vzoru, respektuje `.gitignore` | nízké |
| `shell` | PowerShell / bash přes PTY, timeout, běh na pozadí (F2 ✅ `background: true` + `shell_job` list/output/kill), stream výstupu | vysoké |
| `todo` | seznam úkolů tahu (viditelný v UI) | žádné |
| `task` | spuštění subagenta (typ, zadání, izolace) | dle subagenta |
| `skill` | načtení těla skillu do kontextu | nízké |
| `memory` | `op`: `search` / `remember` / `forget` / `pin` / `list` v NCM (F3 ✅; pravidlo `memory-use` povoluje search/list/remember/pin, `memory-forget` = ask; registruje se jen když ho policy povolí bez ptaní; `remember` v relaci s nedůvěryhodným obsahem zamítne) | nízké–střední |
| `web` | `search` + `fetch` (HTML → Markdown, citace) | střední (taint) |
| `tool_search` | najde a zpřístupní další nástroje (progresivní odhalování) | žádné |

Rozšířené (načítají se přes `tool_search` nebo podle projektu): `git_*`, `lsp_diagnostics`,
`lsp_symbols`, `repo_map`, `browser_*` (CDP), `screen_*` (computer use), `image_generate`
(i úpravy), `tts_speak`, `music_generate`, `sfx_generate`, `video_look`, `video_make`,
`notebook_*`, `schedule_*`, `notify`, `train_*`, MCP nástroje.

Kromě schématu má nástroj dvě nepovinné metody (F4): `check` vrátí chybné volání modelu dřív, než se
kdo na cokoli zeptá, a `explain` popíše akci lidskou větou pro schvalovací kartu a určí, na co se
vztahuje „povolit v tomto chatu“ (u `screen_*` jeden program).

Argumenty volání se drží v pořadí, v jakém je model napsal, i v historii. Ve vnořených objektech schématu
mají být klíče povinné: llama.cpp v nich vynucuje pořadí a k vynechanému klíči se model nevrátí.

Knowledge base (F3 blok 5) je jeden nástroj `kb` s `op` search/read/list (jako `memory`, místo
skupiny `kb_*`), jen čtení; v sadě je od začátku, pokud policy povolí `kb search` bez ptaní.

MCP nástroje (F2, `crates/golem-mcp`): servery z `config/mcp.json`, `config/mcp.local.json` (místní, mimo git) a `<projekt>/.golem/mcp.json`
(formát `mcpServers`) se spustí přes stdio, jen když je soubor potvrzený (`golem mcp trust`, otisk
obsahu jako u hooků), a jejich nástroje dostane hlavní agent jako `mcp__<server>__<nástroj>`.
Volání hodnotí policy (bez pravidla „ptát se“, povolení např. `tool = "mcp__docs__*"`), výstup je
nedůvěryhodný (taint), anotace serveru (`readOnlyHint`) se ignorují. Proces serveru běží v Job
Objectu (skončí s GOLEMem i se svými podprocesy). Obráceně `golem mcp serve` vystaví nástroje
projektu jiným agentům – každé volání přes policy GOLEMu, „ptát se“ = zamítnuto, audit
`mcp.server.call` ([F2-mcp](../eval/reports/F2-mcp.md)).
Obrázky z výsledku (PNG a JPEG, nejvýš 10 z jednoho volání) dostane model, který vidí;
jinak se mu napíše, že je nevidí a nemá hádat. Do kontextu jde nejvýš
24 000 znaků z jednoho výsledku nástroje, aby se vešla celá stránka webu nebo přepisu; delší výstup se zkrátí uprostřed.

**Obchod s moduly** (25. 12. 2026, `golem-app/src/modules.rs`): nabídka je v `config/modules.toml`, další modul se přidá
záznamem bez programování. Instalace stáhne soubory s pevným otiskem do `data/modules`, spustí kroky přípravy (Python a
knihovny přes přibalené `uv`), zkusmo spustí server a zapíše ho do `data/modules/mcp.json`, který se čte jako další
soubor se servery; dovednosti modulu se přidají ke zdrojům dovedností. První je
[Transcripta](https://github.com/MindForgeSynaptix/Transcripta), přepisy a návody z videí i celé seznamy videí do složky. Kdo si ji zapojil sám
(`config/mcp.local.json` a `[skills] external_dirs`), tomu platí dál jeho zapojení a obchod ji ukáže jako připojenou.
[DabbiDabb](https://github.com/MindForgeSynaptix/DabbiDabb) (vlastní hlasy, čtení, dabing) si od Golema půjčuje grafickou kartu
přes `golem gpu run`: model se na dobu namlouvání odloží a pak vrátí. Souhlas s hlasem potvrzuje jen člověk v terminálu.
[Atelier 3D](https://github.com/MindForgeSynaptix/Atelier3D) (scény, modely a malé hry; přidaný 31. 12. 2026) běží na přibaleném Node.js,
k prohlížení výsledku použije Edge nebo Chrome ze systému a projekty ukládá do `data/atelier3d`; Blender je volitelný.
Modul nemusí mít server: Pravopis jsou jen data pro funkci, kterou má Golem v sobě.

**Kontrola pravopisu** (28. 12. 2026, `golem-tools/src/spell.rs`, `golem-agent/src/spelling.rs`): čeština a angličtina podle
slovníků Hunspell přímo v procesu Golema (knihovna `spellbook`), bez modelu a bez dalšího programu. Slovníky stáhne modul
Pravopis (4,4 MB; český je pod GNU GPL, proto není součástí programu). Bez modulu nebo po jeho vypnutí se nekontroluje nic.

| Kde | Kdy |
|---|---|
| `write`, `edit` | textový soubor (md, txt, html, tex, titulky…), ještě před zápisem |
| odeslání zprávy (MCP nástroje se `send`, `mail`, `post`, `draft`… v názvu; `browser_type`, když jde o veřejný text) | před odesláním i před případným dotazem na schválení |
| uložení návodu nebo poznámky (MCP nástroje jako `save_guide`) | před uložením, jen slova jiným písmem; odborné názvy se nechají být |
| odpověď v chatu | uživatel chce text pro ostatní (e-mail, web, článek, kniha…) |
| `read` | uživatel chce zkontrolovat pravopis; model dostane seznam slov k přečtenému textu a opravuje sám |

Bezchybný text nestojí nic navíc (kontrola stránky trvá milisekundy). Když slovník něco najde, model dostane krátký dotaz
mimo konverzaci jen s podezřelými slovy a kouskem věty, napíše dvojice `špatně → správně` a Golem je do textu dosadí. Přijme
jen opravu, kterou slovník zná a která je původnímu slovu blízko; slovo, které model nechal být, se v relaci znovu neřeší.
Od 29. 12. 2026 opravuje i zatoulaná slova jiného jazyka, která malý model občas vloží do české věty: jiné písmo („неудобství“ →
„nepříjemnosti“) i v běžné odpovědi v chatu, osamocené anglické slovo („request na posun“ → „žádost“) a nesmysl, který se ničemu
nepodobá, jen v textu pro ostatní. Citát, výčet jazyků a rozhovor o cizím jazyce nechá být. Seznam slov je číslovaný; na 37
příkladech nový pokyn trefil 27–30 a žádné správné slovo nezkazil, původní cizí písmo většinou nechal.
Původní postup (seznam chyb k výsledku nástroje) neobstál: model opravoval slovo po slovu a u článku na to spotřeboval 19 tahů.
Událost `spelling.checked` má slova, opravy a čas; text v okně a v Telegramu nahradí `message.assistant.corrected`.

Měření 28. 12. 2026 (ISTA, RTX 4060): načtení obou slovníků 0,06 s, 32 000 znaků 0,25 s, dotaz na osm slov 2 s; ze
37 skutečných chyb v příkladech pro třídič model opravil 30. S modulem i bez něj dokončil model článek ve dvou tazích.

Běžný chat a kód se nekontrolují. Přeskakuje se kód, adresy, značky, názvy souborů, jména uprostřed věty, zkratky a anglická
slova s českou koncovkou; o každé opravě rozhoduje model, ne slovník. Vlastní slova patří do `[spelling] words`. Slovník
nepozná shodu podmětu s přísudkem (y/i), čárky ani správné slovo na špatném místě.

Nástroj `web` (F2): `search` přes vyhledávač z `[web]` (DuckDuckGo bez klíče, vlastní SearXNG
nebo Brave API s klíčem z proměnné prostředí) a `fetch` (readability + HTML → Markdown, „Zdroj:“
pro citaci, pokračování přes `offset`). Výstup je taint; `fetch` smí jen na veřejné adresy
(kontrola URL, přesměrování i DNS) – [F2-web](../eval/reports/F2-web.md).

Prohlížeč (F2, `browser_*` přes CDP): Chrome/Edge s vlastním dočasným profilem, výpis = text
stránky + očíslované prvky (`browser_click`/`browser_type` podle čísla); hesla a platební údaje
nevyplňuje, stahování zakázané. Běží skrytě; `browser_open` s `show=true` otevře viditelné okno
(„otevři mi…“) a výpis vždy říká, jestli uživatel stránku vidí. Fakta pro policy (`local`, `url_origin`, `target` link/control)
dodává nástroj přes `Tool::policy_facts` – [F2-browser](../eval/reports/F2-browser.md).
Kontrola vlastní stránky (26. 12. 2026): `browser_open` otevře i `.html` a `.svg` z projektu, server není potřeba.
K vlastní stránce (soubor z projektu, localhost) přidá chyby z konzole a snímek pro model, který vidí obrázky;
`browser_snapshot` umí snímek (`image`) a čekání (`wait_s`). Mezi kontrolami jsou animace skryté stránky zastavené,
aby nebraly grafickou kartu modelu. Stránku, kterou Golem v úkolu upravuje, otvírá skrytě a po úkolu ji zavře;
okno zůstane, jen když si o ukázání řekl uživatel. Skrytá cizí stránka se zavře pět minut po úkolu (`Tool::task_over`).
Zamčení myši (hry v první osobě) dostane skrytá stránka jen jako: skutečné by uživateli zavřelo myš do obdélníku
v rohu obrazovky, i když pracuje jinde. Ve viditelném okně to platí pro kliknutí Golema, uživatel si myš zamkne normálně.
V aplikaci je prohlížeč vestavěný: vlastní stránka (soubor z projektu, localhost) běží vždy na pozadí a uživatel ji vidí
v panelu Prohlížeč vedle chatu, kde ji může i ovládat (`BrowserHub::view` a `input`). Panel se otevře, když si o stránku řekl;
jinak nic nevyskočí. Po úkolu se zavře, pokud se na ni nikdo nedívá, a v panelu zůstane poslední obraz. Cizí stránka
na přání dál otevře okno na ploše. Nástroje `browser_key` (klávesy, i držené), `browser_eval` (JavaScript jen ve vlastní
stránce), klik na místo snímku a `skip_s` v `browser_snapshot` (posune čas animace, `setTimeout` běží dál normálně).
Klik nebo klávesa v panelu rozběhne pozastavené animace. Otevření vlastní stránky po změně jejího souboru platí jako ověření.

Jazyk: odpověď jde v `[app] language` nebo v jazyce osobnosti; když uživatel napíše prosbu česky nebo anglicky a výchozí jazyk
je jiný, přidá se ke zprávě poznámka `<jazyk>` (`golem_context::language_note`). Samotné pravidlo v promptu malému modelu nestačilo.

LSP (F2): `lsp_diagnostics`, `lsp_symbols` (soubor / hledání v projektu), `lsp_definition`
(definice a reference podle řádku a jména symbolu); `edit`/`write` připojí nové chyby z běžícího
serveru. Servery jen nainstalované, nástroje jen v projektu jejich jazyka; build skripty
a proc-makra rust-analyzeru vypnuté (`[lsp] allow_build`) – [F2-lsp](../eval/reports/F2-lsp.md).

**Poradce (`advisor`, ✅):** lokální model se zeptá připojeného cloudového, jen když navrhuje postup či architekturu
(`plan`), nebo když se zasekl (`stuck`). Před zastavením kvůli smyčce dostane jednou pokyn poradce zavolat. S otázkou jde
zkrácený přepis práce bez tajných údajů. Limity a vypínače jsou
v `[advisor]`. Poradce nástroje nemá, radu provádí lokální model.

Souhlas s dotazem řídí `advisor.approval`: `always` (výchozí, schvaluje se každý dotaz), `limit` (bez ptaní až do denního
limitu) nebo `percent` (bez ptaní do `approval_percent` % limitu, dál se schvaluje). Bez denního limitu se ptá vždy.
Volba nahrazuje jen výchozí dotaz: výslovné pravidlo `ask` nebo `deny` v policy má přednost. Do auditu se dotaz zapíše
jako schválený nastavením. Poslední dotaz před hranicí ji může mírně překročit, denní limit ne.

**Pravidlo „přečti než přepíšeš“ s auto-obnovou:** `edit`/`write` nad existujícím souborem
vyžaduje, aby agent viděl jeho aktuální verzi (hash). Pokud se soubor mezitím změnil, nástroj
**neodmítne slepě**, ale vrátí diff změn a nabídne `edit` (zkušenost z Hermesu: tvrdé odmítnutí
bez návodu malý model zasekávalo). Když je upravované místo i ve změněném souboru doslova a jen jednou, `edit` rovnou
projde (26. 12. 2026); přepsat celý soubor jde dál až po přečtení nové verze.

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

**Stav F2 (15. 12. 2026):** izolace `worktree` – subagent pracuje v `git worktree` ze snímku
pracovní kopie (včetně neuložených změn) na větvi `golem/<agent>-<id>`, s policy, kde
`${project}` = worktree. Hlavní agent dostane diff a změny přenese nástrojem `subagent_merge`
(`git apply` do pracovní kopie; každý soubor znovu projde policy projektu – jádro tak worktree
neobejde). Víc volání `task` v jednom tahu běží paralelně, každý subagent má vlastní KV slot
(`[agent] subagent_max_concurrent`). Git nástroje `git_status`, `git_diff`, `git_log`.
Subagent dědí příznak nedůvěryhodného kontextu rodiče; `subagent_merge` (pravidlo
`subagent-merge`, schváleno 15. 12. 2026) v nedůvěryhodném kontextu vyžaduje schválení.
Subagenti na pozadí: `task {…, background: true}` vrátí hned, výsledek runner doručí do relace
na začátku dalšího tahu a před koncem běhu na běžící úlohy počká
([F2-background-subagents](../eval/reports/F2-background-subagents.md)).
Týmy: `config/teams/*.toml` (projekt `.golem/teams/` má přednost) = kroky, v kroku jeden nebo víc
paralelních agentů. Nástroj `team {team, prompt}` je spouští deterministicky (řídí harness, ne
model); každý agent dostane úkol a shrnutí předchozích kroků (`agent.message`). Tým s agentem
`worktree` pracuje v jednom sdíleném worktree a jeho změny přenese `subagent_merge`. Výchozí týmy
`feature` (planner → coder → tester → reviewer) a `bugfix` (debugger → tester → reviewer)
([F2-teams](../eval/reports/F2-teams.md)).
Viz [F2-worktree-subagents](../eval/reports/F2-worktree-subagents.md).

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

**Stav F2 (15. 12. 2026):** příkazové hooky (`crates/golem-plugins/src/hooks.rs`) pro
`UserPromptSubmit` (zablokuje / doplní kontext), `PreToolUse` (zamítne, upraví argumenty – ty pak
znovu posoudí policy –, kontext), `PostToolUse` (kontext k výsledku) a `Stop` (vrátí agenta
k práci, nejvýš 3× za běh). Soubory `config/hooks.toml` a `<projekt>/.golem/hooks.toml`
(vzor `config/hooks.example.toml`, skripty `scripts/hooks/`). **Běží jen potvrzené soubory**
(`golem hooks trust`, otisk blake3 v `data/audit/trust.json`) – změna souboru hooky vypne, takže
agent si zápisem do konfigurace neobstará spouštění příkazů mimo policy. Hooky platí i pro
nástroje subagentů, eval běží bez hooků, každý běh je v auditu (`hook.ran`). WASM hooky a
události `SubagentStart/Stop`, `PreCompact` a další přijdou později.
[F2-hooks](../eval/reports/F2-hooks.md).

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
| Komprese | průběžná (pozadí) + vynucená při 75 % okna; `PreCompact` hook; zachovat cíl, rozhodnutí, otevřené úkoly, cesty souborů; **celý přepis větve se uloží do souboru a souhrn na něj odkazuje**. F2: nejdřív levné ořezání – výstupy nástrojů mimo posledních 12 zpráv a delší než 1 500 znaků nahradí jeden řádek (nástroj, argument, první a poslední řádek; event `session.pruned`); když to neuvolní aspoň 8 % okna, chat se rovnou shrne (28. 12. 2026: po každém ořezání čte model skoro celý chat znovu, drobná ořezání tak stála 1–2 minuty a za chvíli se opakovala). Souhrn (profil `summary`) má oddíly Hotové akce, Aktivní stav, Chyby a opravy, Neověřené hypotézy |
| Připnuté instrukce | stálé pokyny uživatele se drží v pracovní paměti a přežijí kompresi i rolling kontext |
| Profil `lean` | pro malý kontext / slabší model: kratší systémový prompt, jen `read/edit/write/shell`, bez webu, obrázků a delegování (jako `unsloth start … --lean`) |
| Měřič kontextu | UI ukazuje obsazení po sekcích |
| KV sloty | přidělení slotu relaci, save/restore při přepnutí, invalidace při změně prefixu; úklid uložených slotů (F2 ✅ `[kv_slots]`, `golem kv`, démon) – [F2-kv-slots](../eval/reports/F2-kv-slots.md) |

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
| Checkpointy / rewind | před každou editací snapshot dotčených souborů (bloby); „vrať o N tahů“ obnoví soubory i konverzaci – F2 hotovo: `write`/`edit`/`subagent_merge`, `/rewind`, `golem rewind`; změny přes shell se nesledují ([F2-checkpoints](../eval/reports/F2-checkpoints.md)) |
| Git | status/diff/commit/branch/worktree/PR (přes `gh`, pokud je); commit zprávy generované s konvencí projektu |
| LSP | diagnostiky po editu (rust-analyzer, pyright, tsserver…) – jen nové chyby oproti minulé změně souboru, go-to-definition, symboly |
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

F2 hotovo: větvení (`/branch`, `golem branch`), editace zprávy (`/edit` → větev), regenerace
(`/retry`), strom a přepínání větví (`/sessions`, `/switch`, `golem sessions`, `--resume <začátek id>`);
soubory projektu jsou společné všem větvím ([F2-branches](../eval/reports/F2-branches.md)).

## 10. Chatboti a persony

Persona = `config/personas/<jméno>.toml`: systémový prompt, hlas TTS, avatar, výchozí profil,
nástroje, paměťový scope, jazyk. Příklady: `golem` (základ bez zvláštní povahy), `stoik`, `koder`, `ucitel`,
`vyzkumnik`, `vypravec` (příběhy + TTS + hudba). Persona může být vystavena jako chatbot přes
Telegram/web s omezenými nástroji (policy profil `public-bot`).

F2 hotovo ([F2-persony](../eval/reports/F2-persony.md)):
- **Výběr persony:** `golem --persona <id>`, `golem personas`, výběr nové relace v desktopu,
  model `golem/<id>` v OpenAI API, `/persona` na Telegramu; výchozí `[agent] default_persona`.
  Uložená relace si personu pamatuje (`sessions.state.persona`).
- **Co persona mění:** jméno, pravidla a jazyk v promptu, profil modelu (hub/Telegram/API),
  `max_turns` a seznam nástrojů. Eval personu nepoužívá.
- **Policy profil** (`config/policy/<profil>.toml`) jen zpřísňuje: runner vyhodnotí výchozí
  policy i profil a platí přísnější rozhodnutí (`AgentRuntime::policy_profile`).
- **Persona s policy profilem je „veřejná“:**
  - na nic se neptá (co by se ptalo, se zamítne);
  - nemá subagenty;
  - nevidí instrukce projektu ani skilly;
  - dostane blok „Veřejný chat“;
  - v hubu/API/Telegramu běží v `data/personas/<id>/workspace`.
- `[connectors.telegram.public]` ji vystaví cizím lidem: zprávy bez detailů nástrojů a chyb,
  limit zpráv za hodinu a délky zprávy. Persona bez policy profilu se nezapne.
- **Osobnosti:** persona bez policy profilu, která mění tón, přístup k problémům a hlas. Volí se v Nastavení, Osobnost
  (platí hned pro nové chaty), nebo u pole pro zprávu pro jeden chat. První je `stoik`: stejné nástroje, oprávnění,
  paměť a profil jako `golem` (hlídá test `repo_personas_load`), vlastní hlas a hlášky v hovoru.
  Pravidla drží pořadí práce → tón → míra: silná stylizace zhoršuje dodržování pokynů, proto se povaha u kódu
  a příkazů neprojeví, cituje se nejvýš jednou a jen s jistotou a při ohrožení života jde filozofie stranou.

## 11. Plánování, úlohy na pozadí, automatizace

- **Hierarchické plánování:** cíl → milníky → úkoly → kroky; plán je artefakt (Markdown + JSON),
  sleduje se plnění, přeplánování při selhání.
- **Background úlohy:** dlouhé příkazy a subagenti běží asynchronně, výsledek jako notifikace.
  F2 hotovo: `shell {…, background: true}` vrátí po 2,5 s (okamžitá chyba nebo první řádky),
  příkaz běží dál v sandboxu (limit až 24 h, nejvýš 4 na relaci); `shell_job` vypíše, čte
  nový výstup a ukončuje úlohy vlastní relace; doběhnutí runner doručí do relace jako
  „[runtime] Příkaz na pozadí … skončil“ (na příkazy se před koncem tahu nečeká, na subagenty
  ano) ([F2-shell-background](../eval/reports/F2-shell-background.md)).
- **Cron / plánovač:** „každé ráno shrň novinky z…“, noční učení (konsolidace, Trace2Skill, RSI).
  F2 hotovo: `golem cron add "0 7 * * *" "zadání" --project … --mode ask`, spouští golem-daemon
  jako headless běh bez terminálu (dotazy policy se zamítnou), výsledky v `data/tasks/<id>/`
  ([F2-cron](../eval/reports/F2-cron.md)).
- **Workflow:** uložitelné postupy (YAML) složené z nástrojů a agentů, spouštěné ručně, cronem
  nebo hookem; trvalé (durable) – stav po každém kroku v event store, pokračování po restartu.
  F2 hotovo: `config/workflows/*.yaml`, `<projekt>/.golem/workflows/*.yaml`; kroky `tool` (přes
  policy jako volání modelu) a `agent`, šablony, `if`, `continue_on_error`; `golem workflow
  run/resume/show/list`, `golem cron add … --workflow` ([F2-workflow](../eval/reports/F2-workflow.md)).
- **Notifikace:** desktop toast, Telegram, zvuk/TTS. Oznámení i texty botů jsou v jazyce aplikace (`[app] language`). F2 hotovo: `golem-app::notify` v démonu –
  konec úlohy agenta delší než `min_run_s`, čekající schválení, doběhnutí na pozadí, cron
  úloha, selhaná záloha, aktualizace, pád modelu; do UI vždy (WS `notification`), systémová
  notifikace Windows (PowerShell + WinRT, se zvukem) jen když žádné okno nemá fokus
  (`ui_focus`), Telegram volitelně; bez duplicit do 60 s, nejvýš 10 za minutu
  ([F2-notifikace](../eval/reports/F2-notifikace.md)). TTS až s hlasem (F4).

## 12. Headless režim a SDK

```powershell
golem -p "oprav padající testy v crates/golem-tools" --project . --json
golem workflow run nightly-learning
golem eval --suite dev --variant current
```

Stejné API používá RSI a eval harness (agent se testuje přes stejné rozhraní jako uživatel).

**Stav F1 (14. 12. 2026):** funguje `golem -p "úloha" --project <složka> --mode <režim>
--profile <profil> [--max-turns N] [--thinking] [--json] [--llm-url URL] [--resume <id|last>]`.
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

F2 hotovo ([F2-connect](../eval/reports/F2-connect.md)):
- `/v1/messages`, `/v1/messages/count_tokens`, `/v1/responses`, `/v1/responses/input_tokens`
  jsou průchod na nativní endpointy llama-serveru (build 13141 je umí). Klíč = token démona
  v `Authorization: Bearer` nebo `x-api-key`; chyby ve formátu daného API; audit `api.connect`
  (endpoint, model, počty, bez obsahu); `[api] passthrough = false` je vypne.
- Brána doplňuje pole, která llama-server ve streamu vynechává (`response.created` bez
  `output`, chybějící `sequence_number`, `tool_use` bez `input`); jinak stream nemění.
- Model `golem`/`golem/<persona>` (agent GOLEMu) je jen na `/v1/chat/completions` – cizí harness
  má vlastní smyčku a nástroje.
- `golem connect <app>` vypíše nastavení (token se čte ze souboru, nevypisuje se);
  `--check` pošle požadavek ve tvaru dané aplikace (stream + nástroj) a ověří volání nástroje;
  návratový kód 1 při selhání.
- Zatím bez paměti a policy GOLEMu jako vrstvy: nástroje cizího harnessu běží v něm, GOLEM vidí
  jen požadavky na model (paměť přijde s F3).
