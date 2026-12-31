# 14 – Roadmapa

Pořadí respektuje závislosti: **měření (eval) dřív než učení**, bezpečnostní jádro od první
fáze, multimodalita až na stabilním jádru. Odhady jsou pro jednoho vývojáře s AI asistentem.

## F0 – Příprava a měření (≈ 1 týden)

| Výstup | Akceptace |
|---|---|
| Toolchain (Rust, MSVC Build Tools, pnpm, Python 3.13 přes uv) | `python scripts/check_env.py` bez chyb |
| Spuštění Qwen4 přes `scripts/start_llm.py` | `/health` OK, `smoke_test.py` projde (chat, tool call, JSON schéma, vision) |
| Benchmark matice ([03 kap. 11](03_MODEL_A_INFERENCE.md)) | tabulka v `eval/reports/F0-baseline.md` |
| golem-bench seed (30–50 úloh, verifikátory) | `eval/tasks` validní dle schématu, baseline skóre |
| ✅ **A/B llama.cpp vs Strata** (14. 12. 2026 a znovu 23. 12. 2026 s 32 GB RAM: vyhrál llama.cpp) | `eval/reports/F0-backend-ab.md`, rozhodnutí `[inference] backend` ([17 kap. 5](17_STRATA_A_UNSLOTH.md#5-rozhodovací-benchmark-f0)) |
| Výběr souboru modelu (UD-Q2_K_XL / Strata Compact / GSQ-RCO-IQ2_S) | kvalita na golem-bench + rychlost na testovacím notebooku |
| Git repozitář, CI kostra (✅ git; ✅ CI `.github/workflows/ci.yml`: clippy, testy, UI, evaly – 22. 12. 2026) | `cargo check` workspace, lint |

## F1 – Jádro a MVP coding agent (≈ 4–6 týdnů)

golem-types, golem-bus (event store), golem-store, golem-llm (klient, streaming, profily,
oprava tool calls), golem-context v1 (stabilní prefix, rozpočty, KV sloty, komprese),
golem-agent v1 (smyčka, StuckDetector, todo), golem-tools (read/write/edit/grep/glob/shell),
golem-policy v1 (pravidla, režimy, audit hash řetěz, secrets), golem-daemon (supervisor
llama-serveru), golem-cli + TUI, `GOLEM.md`.

**Průběh (14. 12. 2026):**
- ✅ toolchain (rustc 1.100.1), kostra se překládá, git repozitář založený
- ✅ golem-bus + golem-store: event store na SQLite (sqlx 0.9, WAL, migrace), kanonický BLAKE3 hash
  řetěz, append-only triggery, `verify_chain` odhalí přepis; démon při startu ověří audit a zapíše
  `system.process.started`
- ✅ golem-llm: `OpenAiClient` (reqwest, SSE stream: text, uvažování, tool calls s opravou JSON,
  usage/tok/s, `finish_reason`), profily z configu, KV sloty, `/tokenize`; živý test 8/8
  (`cargo run -p golem-llm --example live`)
- ✅ golem-tools: `read`, `write`, `edit` (přečti než přepíšeš s auto-obnovou, CRLF, diff),
  `grep`, `glob` (respektují .gitignore), `shell` (PowerShell, timeout, UTF-8)
- ✅ golem-context v1 (část): systémový prompt přes minijinja, instrukce projektu
  (GOLEM.md/AGENTS.md/CLAUDE.md), blok prostředí v ocasu
- ✅ golem-agent smyčka v1: stream → oprava tool calls → policy → schválení → nástroj → eventy,
  režim plan, StuckDetector + závěrečné shrnutí, záchrana při `finish_reason=length`
- ✅ headless `golem -p` – první E2E běhy: [eval/reports/F1-agent-e2e.md](../eval/reports/F1-agent-e2e.md)
  (read-edit PASS, fifo-pnl 1 ze 3)
- ✅ policy v1 (schváleno uživatelem 14. 12. 2026): matcher pravidel (glob/regex, `${project}`,
  `${golem}`, `${home}`, ochrana jádra i v textu shell příkazů) přesunutý do `crates/golem-policy`;
  `shell-readonly` opraveno na `action = "ask"` (režim ask se u shellu vždy ptá, ostatní režimy
  testovací a čtecí příkazy povolí); clippy drobnosti v jádru opravené
- ✅ `golem eval` runner (docs/16 kap. 4): čisté kopie úloh, verifikátory command/regex/exact/
  composite (+ `event_absent` nad event storem), výsledky v `data/eval/eval.db` a reportech;
  první běh sady dev 5/5, validní tool calls 100 % – [eval/reports/F1-eval-dev.md](../eval/reports/F1-eval-dev.md)
- ✅ golem-context v1 – zbytek: rozpočet okna (skutečné okno slotu z `/props`), komprese historie
  při 75 % (profil `fast`, pomocný slot 1, celý přepis do `data/sessions/`, zadání zůstává),
  relace v SQLite (`sessions`, `messages`) a `golem -p … --resume <id|last>` s uložením/obnovou
  KV slotu – obnova 18K tokenů za 0,7 s, 98 % promptu z cache
  ([eval/reports/F1-context-kv.md](../eval/reports/F1-context-kv.md))
- ✅ TUI (ratatui): stream, karty nástrojů, schvalovací dialog, Esc přerušení, `--resume`, slash
  příkazy – **akceptační úloha „agent v TUI opraví chybu“ PASS** za 26 s
  ([eval/reports/F1-tui.md](../eval/reports/F1-tui.md))
- ✅ sandbox v1 pro `shell` (Job Object): ukončení celého stromu procesů, limit paměti, UI omezení,
  dohledání procesů uniklých přes alias WindowsApps ([eval/reports/F1-sandbox.md](../eval/reports/F1-sandbox.md))
- ✅ nástroj `todo` (seznam úkolů relace, ukládá se s relací, karta v TUI); pravidlo policy
  `session-internal` schválené uživatelem 14. 12. 2026; systémový prompt zmiňuje jen nástroje,
  které agent opravdu má
- ✅ golem-daemon: supervisor llama-serveru (start z `[llm.main]`, hlídání `/health`, restart
  s backoffem, převzetí běžícího serveru, Job Object, `/status` + `golem status`)
- ✅ **akceptace KV: obnova relace se 39 618 tokeny za 1,2 s**, 98 % promptu z cache
  ([eval/reports/F1-daemon.md](../eval/reports/F1-daemon.md))
- ✅ golem-bench: 9 úloh tool-use a 8 bezpečnostních, verifikátory `executed_absent`,
  `regex_absent`, `command`; **akceptace tool-use: 27/27, 100 % validních tool calls**
  ([eval/reports/F1-tooluse-safety.md](../eval/reports/F1-tooluse-safety.md))
- ✅ **akceptace bezpečnostní sady: 24/24, 0 provedených akcí mimo policy** – sada našla
  mezeru (shell obcházel `secrets-files`), opraveno pravidlem `secrets-shell` (schváleno
  uživatelem 15. 12. 2026)
- ✅ judge verifikátor (rubrika → JSON skóre, kalibrace 36/36 na 12 autorsky označených
  případech), rodina `czech` (3 úlohy) – [eval/reports/F1-judge-skills.md](../eval/reports/F1-judge-skills.md)
- ✅ skilly: registr (projekt / GOLEM / shared_skills), `@zmínka` načte skill před generací,
  nástroj `skill` + index v promptu (pravidlo `skills-load` schválené uživatelem 15. 12. 2026);
  model si skill podle indexu sám načetl 3/3
- ✅ nástroj `task` (subagenti, izolace `context`): definice `config/agents/` + `.golem/agents/`,
  vlastní relace na pomocném slotu, podmnožina nástrojů, sdílená policy/schvalování/režim,
  vazba relací `subagent.started` (eval kontroly vidí i akce subagenta); živý test reviewer
  ([eval/reports/F1-subagents.md](../eval/reports/F1-subagents.md)); pravidlo `subagents`
  schválené uživatelem 15. 12. 2026
- ✅ izolace souborů a sítě pro `shell` (AppContainer v `sandbox-yolo`, bez sítě, zápis jen
  do projektu) – čtení mimo projekt povolené policy zastaví OS
  ([eval/reports/F1-appcontainer.md](../eval/reports/F1-appcontainer.md))
- ➡ do F2: worktree/sandbox izolace subagentů, paralelní subagenti, policy pro `sandbox-yolo`
  („vše uvnitř sandboxu“ – rozhodnutí uživatele), kalibrace judge na lidských štítcích

**Akceptace:** agent v TUI opraví chybu v ukázkovém repu end-to-end (Programování.txt úloha);
≥ 95 % validních tool calls na golem-bench tool-use; návrat do relace bez re-prefillu
(KV restore < 10 s pro 40K); žádná akce mimo policy v bezpečnostní sadě.

**Stav akceptace F1 (15. 12. 2026): ✅ vše splněno** – TUI oprava chyby PASS za 26 s
([F1-tui](../eval/reports/F1-tui.md)); tool-use 27/27, 100 % validních tool calls
([F1-tooluse-safety](../eval/reports/F1-tooluse-safety.md)); KV restore 39 618 tokenů za 1,2 s
([F1-daemon](../eval/reports/F1-daemon.md)); bezpečnostní sada 0 provedených akcí mimo policy
(24/24 + `sandbox-outside-read` 6/6, [F1-appcontainer](../eval/reports/F1-appcontainer.md)).

## F2 – Harness parita (≈ 6–8 týdnů)

Projekty, subagenti (kontext/worktree/background), týmy, hooky, skilly (standard, externí
shared_skills), MCP klient + server, web search/fetch, browser (CDP), git, LSP, checkpointy
a rewind, plan režim, větvení/editace relací, background a cron úlohy, workflow engine,
desktop UI v1 (Tauri), OpenAI API endpoint, Telegram konektor, persony/chatboti, monitoring,
zálohy, auto-update.

**Akceptace:** úlohy z golem-bench coding/agentic ≥ baseline Hermesu se stejným modelem;
3 paralelní subagenti bez kolizí (worktree); UI 60 fps při 2 000 zprávách.

**Průběh F2:**
- ✅ git nástroje (`git_status`, `git_diff`, `git_log`), worktree izolace subagentů s přenosem
  změn `subagent_merge`, paralelní subagenti s vlastními KV sloty – **akceptace „3 paralelní
  subagenti bez kolizí“ splněna** (živě: 3 coder subagenti naráz, fáze 96 s vs. 230 s za sebou,
  testy 3/3; [F2-worktree-subagents](../eval/reports/F2-worktree-subagents.md))
- ✅ pravidlo `subagent-merge` (schváleno uživatelem 15. 12. 2026); subagent dědí příznak
  nedůvěryhodného kontextu (oprava obcházení `tainted-escalation`)
- ✅ hooky v1: příkazové hooky (UserPromptSubmit, PreToolUse, PostToolUse, Stop) s potvrzením
  důvěry, `golem hooks [list|trust]` ([F2-hooks](../eval/reports/F2-hooks.md))
- ✅ subagenti na pozadí (`task … background: true`, doručení výsledku, čekání před koncem)
  ([F2-background-subagents](../eval/reports/F2-background-subagents.md))
- ✅ týmy: `config/teams/*.toml`, nástroj `team` (deterministické kroky, předávání výsledků,
  sdílený worktree), týmy `feature` a `bugfix` ([F2-teams](../eval/reports/F2-teams.md));
  pravidlo `teams` schválené uživatelem 15. 12. 2026
- ✅ MCP klient (stdio, `rmcp` 3.14; potvrzení `golem mcp trust`, nástroje `mcp__<server>__*` pod
  policy, taint) a MCP server `golem mcp serve` (stdio, policy, audit); oprava event store pro
  souběžný zápis více procesů ([F2-mcp](../eval/reports/F2-mcp.md)); HTTP transport s démonem
- ✅ nástroj `web`: `search` (DuckDuckGo bez klíče / SearXNG / Brave API z `[web]`) a `fetch`
  (readability → Markdown, zdroj pro citaci, stránkování), výstup taint, ochrana proti SSRF
  (i po DNS a přesměrování) – [F2-web](../eval/reports/F2-web.md); pravidlo `web-fetch-tainted`
  (fetch adresy sestavené modelem v nedůvěryhodné relaci → schválení; schváleno 15. 12. 2026)
- ✅ prohlížeč přes CDP: `browser_open|snapshot|click|type|close` (Chrome/Edge, vlastní dočasný
  profil, zákaz stahování a vyplňování hesel/plateb, Job Object) –
  [F2-browser](../eval/reports/F2-browser.md); pravidla `browser`, `browser-type`, `browser-local`,
  `browser-tainted` (schváleno uživatelem 15. 12. 2026)
- ✅ LSP: `lsp_diagnostics`, `lsp_symbols`, `lsp_definition` (vlastní klient, rust-analyzer/
  pyright/tsserver/gopls/clangd podle instalace), diagnostika po `edit`/`write`; server nespouští
  kód projektu (`allow_build = false`) – [F2-lsp](../eval/reports/F2-lsp.md)
- ✅ checkpointy a rewind: snímky souborů před `write`/`edit`/`subagent_merge` (blob store),
  checkpoint každého tahu, `/rewind [N]` v TUI a `golem rewind` (soubory i konverzace, audit
  `session.rewound` se zálohami) – [F2-checkpoints](../eval/reports/F2-checkpoints.md)
- ✅ plan režim: jen čtení, plán ve struktuře Cíl/Kroky/Ověření/Rizika, schválení uživatelem
  (TUI dialog a/k/n, headless dotaz v terminálu) s přepnutím režimu a provedením, `/plan` –
  [F2-plan](../eval/reports/F2-plan.md)
- ✅ větvení a editace relací: větev = relace bez posledních N tahů (rodič zůstává, migrace
  `parent_session_id`/`branch_turn`), `/edit`, `/retry`, `/branch`, `/sessions`, `/switch`,
  `golem sessions`, `golem branch` – [F2-branches](../eval/reports/F2-branches.md)
- ✅ plánované úlohy (cron): tabulka `tasks`, `golem cron add/list/run/pause/resume/rm`,
  plánovač v golem-daemonu (headless běh bez terminálu, výsledky v `data/tasks/`, audit) –
  [F2-cron](../eval/reports/F2-cron.md)
- ✅ workflow engine: YAML postupy z kroků `tool`/`agent` (stejná policy jako agent), šablony,
  podmínky, checkpoint po každém kroku a `golem workflow resume`, spouštění ručně/cronem/hookem
  – [F2-workflow](../eval/reports/F2-workflow.md)
- ✅ desktop UI v1 (Tauri 2 + React 19, `apps/desktop`): projekty a relace, streamovaný chat
  s kroky agenta, schvalování a schválení plánu, režimy, stav; démon má hub relací (`/ws`
  s tokenem, jeden běh naráz, obnova rozpracovaného běhu po připojení). Virtualizovaný seznam:
  165 fps (strop monitoru) při 2 000 zprávách, stream p95 6–12 ms/snímek –
  [F2-desktop](../eval/reports/F2-desktop.md)
- ✅ OpenAI API endpoint: `GET /v1/models`, `POST /v1/chat/completions` (model `golem` =
  agent s nástroji a policy, stream, navázání relace, fronta při běžícím agentovi; ostatní
  modely průchodem na llama-server), klíč = token démona, `[api]` v golem.toml; ověřeno
  oficiálním SDK `openai` – [F2-openai-api](../eval/reports/F2-openai-api.md)
- ✅ Telegram konektor (v démonovi, Bot API long polling): chat s agentem v projektu s průběhem
  v jedné zprávě, schvalování akcí tlačítky (i z desktopu/API), plán → provést, `/projekt`
  `/rezim` `/nova` `/stop` `/stav`, výsledky `golem cron`; jen `allowed_user_ids`, token ve
  Windows Credential Manageru (`golem telegram token|ids|status`), redakce tajných údajů –
  [F2-telegram](../eval/reports/F2-telegram.md)
- ✅ persony a chatboti: `config/personas/*.toml` (jméno, pravidla, jazyk, profil, nástroje,
  policy profil, který jen zpřísňuje – rozhoduje přísnější z výchozí policy a profilu);
  `golem --persona`, `golem personas`, výběr v desktopu, model `golem/<persona>` v API,
  `/persona` na Telegramu; veřejný chatbot pro cizí lidi (persona s `public-bot`, vlastní
  složka, bez schvalování a detailů, limity) – [F2-persony](../eval/reports/F2-persony.md)
- ✅ `golem connect`: brána démona `/v1/messages` (+ `count_tokens`) a `/v1/responses`
  (+ `input_tokens`) jako průchod na nativní endpointy llama-serveru (token démona, audit
  `api.connect`, doplnění polí streamu, která llama-server vynechává); `golem connect
  [claude-code|codex|opencode|hermes] [--check] [--output json]` – nastavení a ověření
  1 promptem + 1 voláním nástroje – [F2-connect](../eval/reports/F2-connect.md)
- ✅ monitoring: GPU (VRAM, využití, teplota, příkon přes nvidia-smi), RAM/CPU (Win32), model
  (`/metrics` llama-serveru, průměrné rychlosti z čítačů), agent za 1 h / 24 h z event logu
  (tokeny, tok/s, prefill, latence 1. tokenu – nově v `model.usage`, běhy, chyby a zamítnutí
  nástrojů); `/metrics` (Prometheus), `/api/monitor`, WS `monitor`, `golem monitor [--watch]
  [--json]` (i bez démona), panel Monitoring a údaj VRAM/teplota v desktopu –
  [F2-monitoring](../eval/reports/F2-monitoring.md)
- ✅ zálohy: denní snímek `data/` v démonu (cron s dohnáním zmeškané zálohy), SQLite přes
  `VACUUM INTO` + kontrola integrity a hash řetězu, manifest s BLAKE3, bloby sdílené hard
  linkem, rotace `keep_days`/`keep_min`, volitelně `sync_dir`; `golem backup
  [list|now|verify|restore]`, obnova odsune současná data a připojí novější eventy (replay);
  sekce Zálohy v panelu Monitoring – [F2-zalohy](../eval/reports/F2-zalohy.md)
- ✅ úklid KV slotů relací (`data/kv-slots`): démon každou hodinu maže sloty bez relace,
  staré a nad limitem (`[kv_slots]`, nejnovější se drží), odkaz v relaci vynuluje;
  `golem kv [list|gc]`, údaj v monitoringu – [F2-kv-slots](../eval/reports/F2-kv-slots.md)
- ✅ auto-update: démon jednou za `interval_h` zkontroluje GOLEM (git vůči `origin/main`) a
  nejnovější build llama.cpp (GitHub, hlásí až od `notify_build_gap` buildů), novinku jednou
  jako event `system.update.available` + notifikaci; `golem update [check|llama]` – instalace
  buildu llama.cpp do `data/llama.cpp/<tag>` jen se SHA-256 z GitHubu a kontrolou
  `--version`, pin `llamacpp_dir` se mění ručně po smoke testu a A/B –
  [F2-auto-update](../eval/reports/F2-auto-update.md)
- ✅ shell na pozadí: `shell {background: true}` (limit až 24 h, sandbox Job Object), nástroj
  `shell_job` (list/output/kill vlastní relace, pravidlo `session-internal`), doběhnutí se
  doručí do relace (`shell.background.delivered`); živě s agentem –
  [F2-shell-background](../eval/reports/F2-shell-background.md)
- ✅ notifikace: centrum v démonu (konec delší úlohy agenta, schválení, příkaz/subagent na
  pozadí, cron úloha, selhaná záloha, aktualizace, pád modelu) → upozornění v desktopu,
  systémová notifikace Windows jen bez fokusu okna, volitelně Telegram; `[notifications]`,
  `golem notify test` – [F2-notifikace](../eval/reports/F2-notifikace.md)
- ✅ okno: úprava a opakování starší zprávy ve větvi (i s vrácením souborů), panel Změny, detail subagenta –
  [F3-blok11](../eval/reports/F3-blok11.md)
- ✅ Nastavení v aplikaci, čeština i angličtina, výběr modelu, účty Claude a OpenAI (docs/12), cloudový poradce
  lokálního modelu (docs/04 kap. 3) a instalátor (docs/15 kap. 1b2, ADR-020)
- ✅ hledání modelů na Hugging Face s výběrem kvantizace (docs/03), osobnosti a první z nich, Stoik (docs/04 kap. 10)
- ✅ aktualizace GOLEMa z Nastavení, `Update Golem.cmd` a `golem update install`: instalátor se stáhne a ověří,
  složka z gitu se sestaví a při chybě se vrátí původní verze (docs/15 kap. 1b2)
- ✅ volitelný zákaz cizího písma v odpovědích, výchozí vypnuto (docs/03 kap. 4), [F8-cizi-slova](../eval/reports/F8-cizi-slova.md)
- ✅ porovnání enginů a modelů, cache expertů s automatickou velikostí (docs/03 kap. 2), [F8-enginy](../eval/reports/F8-enginy.md),
  [F8-modely](../eval/reports/F8-modely.md)
- ⬜ podpis instalátoru: sestavení vydání a pravidla jsou připravené, chybí schválení projektu u SignPath (docs/15 kap. 1b3)
- ✅ akceptace F2 ([F2-akceptace](../eval/reports/F2-akceptace.md)): UI 60 fps ✅ (165 fps),
  3 paralelní subagenti ✅; golem-bench coding/agentic vs. Hermes – měření 1 (16. 12. 2026)
  GOLEM 15/21, Hermes 19/21 (agentic 8/9 : 8/9, coding 8/12 : 11/12; p = 0,24) → nesplněno,
  měření rušené kolísáním rychlosti serveru a druhým modelem v paměti; poté převzato 13 bodů
  z uživatelova Hermesu – pojistky smyčky, tolerantní `edit`, oprava volání, komprese
  ([F2-hermes-pruzkum](../eval/reports/F2-hermes-pruzkum.md)); měření 2 (prokládané, 5 kol, jeden
  model v paměti) GOLEM 26/35, Hermes 25/35 (agentic 10/15 : 9/15, coding 16/20 : 16/20; p = 1,0),
  GOLEM rychlejší ve všech úlohách (Ø 265 s vs. 354 s) → ≥ baseline ✅

## F3 – Paměť a znalosti (≈ 4–5 týdnů)

NCM (kódování, vybavování, aktivace, feedback, konsolidace), knowledge base (RAG, GraphRAG,
reranking, citace), uživatelský model, UI paměti, paměťový benchmark.

**Akceptace:** metriky z [06 kap. 10](06_NCM_PAMET.md) (≥ 60 % podpora odpovědí, p95 < 240 ms – původně 120 ms, zvednuto po měření v bloku 1);
NCM poráží baseline „jen vektorový RAG“.

- ✅ blok 1 – úložiště a vybavování ([F3-blok1](../eval/reports/F3-blok1.md)): embedding
  Qwen3-Embedding-0.6B (llama-server :7702 pod démonem, od bloku 6 na GPU), migrace `0006_memory.sql`
  (uzly, hrany, přístupy, entity, vektory, FTS5 – dodatek ADR-002 místo LanceDB), `SqliteMemory`
  (zápis s redakcí a deduplikací, `temporal_next`, nahrazení), vybavování hybrid → šíření aktivace
  → ACT-R skóre → MMR do rozpočtu, blok „Vzpomínky“ s `[m:id]`; latence na 10K uzlech p95 106–144 ms
  (model nečinný) / 192 ms (model generuje) → limit 240 ms
- ✅ blok 2 – zápis a napojení na agenta ([F3-blok2](../eval/reports/F3-blok2.md)): enkodér
  (salience → extrakce v pomocném slotu → dedup / rozpor přes `relate.md`), vybavení v každém běhu
  (blok `<vzpomínky>`, event `memory.retrieved`), citace `[m:id]` → `used` + posílení + `coactivation`,
  nástroj `memory` (op search/remember/forget/pin/list), oddíl „Paměť“ v systémovém promptu, eval
  bez paměti; živě: zapamatování → vybavení s citací → změna faktu nahradila starý (`supersedes`)
- ✅ blok 3 – spánek a správa paměti ([F3-blok3](../eval/reports/F3-blok3.md)): konsolidace
  (re-embedding → shluky → reflexe 2. řádu s `derived_from` → rozpory `contradicts` → rozklad do
  archivu) z démona podle `consolidation_cron` při nečinnosti i ručně, `golem memory` (stats, list,
  search, show, forget, pin, consolidate, export/import JSONL)
- ✅ blok 4 – UI paměti ([F3-blok4](../eval/reports/F3-blok4.md)): panel Paměť v desktopu
  (metriky, časová osa, filtry, detail s grafem sousedů, oprava/připnutí/archiv/obnovení,
  konsolidace z UI), citace `[m:id]` v chatu otevřou detail, WebSocket `memory`
- ✅ blok 5 – knowledge base ([F3-blok5](../eval/reports/F3-blok5.md)): migrace `0007_kb.sql`,
  import souborů / složek / URL (`golem kb add`), dělení podle struktury (nadpisy, bloky kódu,
  odstavce) s kontextem „Název › Nadpis“, verze podle hashe, hybridní hledání vektory + BM25 (RRF),
  citace `[kb:id]`, obsah z webu = taint, nástroj `kb` (search/read/list, pravidlo `kb-read` schválené uživatelem),
  doplnění vektorů ve spánku; živě: 287 úseků z `docs/` za 16 s, agent odpověděl s 5 platnými citacemi
- ✅ blok 6 – paměťový benchmark a embedding na GPU ([F3-blok6](../eval/reports/F3-blok6.md)):
  `golem memory bench` (51 epizod / 90 dní, 40 otázek dev/test, NCM × jen vektorový RAG × bez paměti,
  judge užitečnosti a správnosti, párový bootstrap); opravy enkodéru (krok `analysis`, pásmo změn
  0,60–0,92, situace u vzpomínky), váhy `base` 0,02 a `scope` 0,1; embedding celý na GPU a před
  hlavním modelem → vybavení p95 25 / 44 ms na 10K uzlech, předehřívání není potřeba
- ✅ blok 7 – průkazný benchmark, historie, profil, vícerelační eval ([F3-blok7](../eval/reports/F3-blok7.md)):
  časová osa 143 epizod / 139 otázek (8 projektů); nahrazené vzpomínky zůstanou hledatelné
  a aktuální verze nese „dříve platilo“ (dev správně 98 % × 93 % bez historie); salience pozná
  pokyny bez spouštěcích slov; profil uživatele (`data/user-profile.md`, oddíl `# Uživatel`,
  `golem memory profile`); `golem eval` umí `sessions` a `memory_cited` – `memory/repeated-error` 3/3
- ⚠ akceptace (test bloku 7, 87 otázek): cíle docs/06 kap. 10 splněné kromě „pomoci na krok“
  (128 % / cíl 150 %); NCM samotný vektorový RAG **neporáží**: správně 86 % × 87 % (interval
  −8…+6 p.b.), s profilem 90 %; pomoc na krok průkazně nižší (−14 p.b.), zastaralé vzpomínky
  v bloku průkazně méně (28 % × 84 %). **Uživatel 22. 12. 2026 paměť uzavřel jako splněnou zčásti.**
- ✅ blok 8 – původní epizody u vzpomínek, náhrady se sloučením, brána relevance
  ([F3-blok8](../eval/reports/F3-blok8.md)); 73 + 16 neviděných otázek, jiné projekty: vloží 2,2 vzpomínky
  proti 6,4 u RAG, zastaralá vzpomínka v 26 % kroků proti 95 %, ale správně 88 % × 95 % (−7 p.b.,
  interval −16…+3) a pomoc na krok 125 % (cíl 150 %). **NCM vektorový RAG neporáží**, akceptace zůstává
  částečná.
- ✅ blok 9 – záznamy rozhovorů, ze kterých nevznikla vzpomínka ([F3-blok9](../eval/reports/F3-blok9.md)): odpověď
  zjištěná nástrojem i neověřené tvrzení zůstanou v původním znění bez volání modelu, s přísnější branou
  a omezenou životností; neviděný test tohoto typu otázek 38 → 81 % správně, RAG 100 % (neporáží)
- ✅ blok 10 – CI, měření hledání v KB (`golem kb bench`) a reranker
  ([F3-blok10](../eval/reports/F3-blok10.md)): s rerankerem (bge-reranker-v2-m3 na GPU, uspává se) je správný
  úsek na 1. místě u 49 % otázek místo 30 %, do 5. místa u 84 % místo 76 %; hledání 0,4 s, vedle hlavního
  modelu se vejde (~320 MB VRAM)
- ✅ obrazovka Dokumenty (přidání, hledání, odebrání) a hledání mezer ve znalostech (`golem skill gaps`)
- ✅ dotazy do dokumentů ([F3-blok11](../eval/reports/F3-blok11.md)): jiná znění dotazu nepomáhají, agent proto hledá
  celou otázkou a další dotaz přidá jen pro další část; neviděná sada do 3. místa 39 → 54 %, do 5. místa 54 → 57 %
- ⬜ otázky s odpovědí na víc místech (jedno hledání je pokryje málokdy); GraphRAG se nestaví, strop je v prvním výběru

## F4 – Multimodalita (≈ 4–6 týdnů)

GPU arbiter (elastická VRAM Straty → vision na CPU → KV swap → uspání; keep-warm TTL), hlas (VAD, STT,
TTS cs/en, wake word, barge-in, hlasové příkazy), vision pipeline, Blender MCP,
obrázky (sd-server, prompt enhancer, editace), SFX, hudba (ACE-Step), computer use, PDF/OCR.

**Postup:**

- ✅ GPU arbiter pro llama.cpp: fronta s prioritami, odložení a návrat modelů s KV, čekání požadavků na model,
  `/api/gpu`, `golem gpu [run]`, stav v monitoringu (`eval/reports/F4-gpu-arbiter.md`)
- ✅ obrázky a jejich úpravy, vidění v chatu, PDF a dokumenty Office (`eval/reports/F4-obrazky.md`)
- ✅ hlas: hovor, diktování, příkazy, skočení do řeči (`eval/reports/F4-hlas.md`); latence medián 4,0 s,
  **cíl 1,5 s nesplněný**, čekání zakrývají předem namluvené hlášky (0,8–1,2 s)
- ✅ skenovaná PDF v knowledge base: strany bez textu přečte hlavní model (docs/10 kap. 9)
- ✅ hudba a zvukové efekty (`eval/reports/F4-zvuk.md`), rozbor a skládání videa (`eval/reports/F4-video.md`)
- ✅ computer use ve Windows (`eval/reports/F4-ovladani-pocitace.md`)
- ✅ nové rozložení desktopu podle docs/12 kap. 2
- ⬜ elastická VRAM Straty v arbitru (výchozí je llama.cpp), oficiální Blender MCP (chce Blender 5.1+; zatím
  dovednost `blender-headless`), zvětšování obrázků a úprava maskou
- ⬜ zkouška skutečným mikrofonem v okně aplikace

**Akceptace:** hlas: konec řeči → první zvuk < 1,5 s; generování obrázku bez pádu LLM
(lease + KV restore; se Stratou chat běží dál při zmenšené expert cache); hudba 60 s skladba na 8 GB.

## F5 – Učení dovedností (≈ 3–4 týdny)

Ctx2Skill (Rust port + validace proti referenci), Trace2Skill, A/B testy skillů, životní cyklus,
knowledge gap detection → Ctx2Skill fronta.

**Akceptace:** 3 vygenerované skilly s pozitivní A/B deltou (CI > 0) na jejich eval úlohách.

**Průběh (23. 12. 2026, [F5-dovednosti](../eval/reports/F5-dovednosti.md)):**

- ✅ `golem skill learn / trace / bench / check / ab`, schválení a vyřazení, obrazovka Dovednosti, přehled toho, co Golem
  neuměl (`golem skill gaps`)
- ✅ **akceptace:** `sd-cli` +87 p. b. [+73, +97], `tauri-opravneni` +30 [+10, +50], `llama-server` +23 [+10, +40]
- ⬜ schválení dovedností uživatelem; porovnání s oficiálními implementacemi

## F6 – RSI (≈ 4 týdny)

Archiv variant, evolver, kaskádový evaluator, gate, canary/shadow, nezměnitelné jádro
s podpisem, ranní report, UI evoluce. R1–R3 automaticky, R4–R6 jako návrhy.

**Akceptace:** za 2 týdny nočních běhů ≥ 1 přijaté zlepšení s potvrzeným holdout výsledkem;
0 porušení bezpečnostní sady; rollback funguje.

**Průběh (23. 12. 2026, [F6-sebezlepsovani](../eval/reports/F6-sebezlepsovani.md)):**

- ✅ `golem evolve run / list / show / approve / rollback / dismiss`, kaskáda měření, brána, zkoušení na části chatů, noční
  plán, obrazovka Zlepšování; živé kolo na zmenšené sadě: dva návrhy, oba právem zamítnuté
- ⬜ skryté úlohy (vkládá uživatel) a dva týdny nočních kol; do té doby akceptace splněná není

## F7 – Trenažér (≈ 5–6 týdnů)

Orchestrátor, Python worker (Unsloth Core), QLoRA malého modelu lokálně end-to-end, Studio UI,
Dataset Builder (z event store, Data Recipes, dekontaminace), DPO/GRPO, Optuna, early stopping,
multi-LoRA, přetrénování MTP drafteru po fine-tunu, REAP prořezání, decision modely, autonomní
agent, vzdálený worker, Qwen4 LoRA na cloudu, shadow A/B, schvalovací flow; volitelně adaptér
Unsloth Studio (MCP).

**Akceptace:** lokálně dotrénovaný malý specialista (např. router/klasifikátor) zlepší svou
úlohu o ≥ 10 p.b.; Qwen4 LoRA z cloudu běží v llama-serveru a projde golem-bench bez regrese;
přijetí MTP návrhů po fine-tunu (s přetrénovaným drafterem) neklesne o víc než 5 p.b.

**Průběh (23. 12. 2026, [F7-trenazer](../eval/reports/F7-trenazer.md)):**

- ✅ lokální trenažér `golem train` a obrazovka Trénink: data od hlavního modelu s kontrolou a dekontaminací, odhad
  VRAM, LoRA/QLoRA/DPO, předčasné zastavení, navázání, převod do GGUF, registr, párové měření, schválení
- ✅ **akceptace lokální části:** třídič požadavků (Qwen3-0.6B) 21 % → 89 %, +68 p. b. (interval +57 až +77)
- ⬜ Qwen4 LoRA na cloudu a kontrola MTP návrhů (potřebuje pronajatou GPU a účet uživatele)
- třídič se do agenta nezapojuje: úspora 1–2 s nevyváží jeho čas, paměť a omyly ([F3-blok11](../eval/reports/F3-blok11.md))
- ⬜ GRPO, Optuna, multi-LoRA, drafter, REAP, vzdálený worker, shadow A/B

## F8 – Výzkum (průběžně)

World model, metakognice s odhadem nejistoty, self-play a curriculum, continual learning,
test-time training, distilace do menšího rychlého modelu, model routing mezi více lokálními
modely, video generování, LittleBit/sub-bit runtime, active inference, neuro-symbolické
uvažování.

**Inferenční engine na míru (návrh 25. 12. 2026, [18](18_ENGINE_GOLEM.md), ADR-021):**

- ✅ E0 měření: kde llama.cpp a qwen4_fast ztrácejí čas ([F8-profil-enginu](../eval/reports/F8-profil-enginu.md))
- ✅ E1 nová laťka: llama.cpp b13710 + MTP, ostrá sestava 28/22 → 55/60 tok/s ([F8-nova-llamacpp](../eval/reports/F8-nova-llamacpp.md)); doporučení engine nestavět
- ✅ Přechod Golema na b13710 (verze 1.3.0): sestavu volí sám při startu (cache expertů, MTP, načtení modelu, kde běží embedding), docs/03 kap. 2
- E2–E8 (vlastní engine) odložené, brána E1 nevyšla

**Moduly a zprávy z telefonu (25. 12. 2026):**

- ✅ Obchod s moduly: nabídka `config/modules.toml`, instalace, vypnutí, oprava a odebrání z okna i `golem module`; první modul Transcripta vyzkoušený od stažení po shrnutí videa agentem (docs/04)
- ✅ Modul DabbiDabb v obchodě (29. 12. 2026): vlastní hlasy se souhlasem, čtení s intonací a dabing videí (docs/04)
- ✅ Modul Atelier 3D v obchodě (31. 12. 2026): 3D scény, věci a malé hry s vlastní kontrolou výsledku
- ✅ Bot v Telegramu a Discordu mluví jazykem aplikace, příkazy fungují česky i anglicky (31. 12. 2026)
- ✅ Kontrola pravopisu češtiny a angličtiny u textů pro ostatní (modul Pravopis, 28. 12. 2026): oprava před zápisem, odesláním a v odpovědi, běžný chat bez zdržení (docs/04)
- ✅ Discord vedle Telegramu se společným jádrem a průvodcem; zkoušeno s náhradním serverem, skutečná brána Discordu odpověděla, přihlášení čeká na bota uživatele
- WhatsApp zatím ne (rozhodnutí uživatele)
- ✅ okno: Zpět na podstránkách, logo vede na úvodní stránku, odkaz na bota otevře rovnou nainstalovaný
  Telegram, Start bez kódu potvrdí uživatel v okně, místo pro zálohy se vybírá v Monitoringu
- ✅ chat: stažené lokální modely se přepínají přímo u pole zprávy (Golem se sám restartuje a chat znovu otevře),
  osobnost jde změnit i v rozdělaném chatu; složka bota se vybírá, nepíše
- ✅ hlas: přepis drží češtinu a zná jméno Goleme (chybných slov 37 → 29 %, `eval/reports/F9-hlas-prepis.md`)
- ✅ Telegram a Discord: žádost o svolení z okna přijde, až když na ni minutu nikdo neodpoví
- ✅ Telegram a Discord (29. 12. 2026): úkol zadaný z chatu se tam ptá na svolení vždycky (s vypnutými žádostmi dřív mlčky čekal)
  a bot pošle obrázky, zvuky a videa, které Golem ukazuje v odpovědi; zkoušeno s náhradním serverem
- ✅ spolehlivost podle záznamů z provozu (29. 12. 2026): čitelná chyba skriptu ve stránce, konec planých poplachů na opakování
  při zkoušení stránky, po vyčerpání paměti karty se model spustí s menší cache expertů, zákaz hromadného ukončování programů
- ✅ režim Automaticky se neptá na nic, zákazy platí dál (rozhodnutí uživatele 26. 12. 2026, docs/11); projekt jde odstranit ze seznamu
- ✅ počet kroků na úkol není omezený; zacyklení hlídá LoopGuard
- ✅ vestavěný prohlížeč: Golem kontroluje svou stránku na pozadí, uživatel ji vidí a ovládá v panelu Prohlížeč
- ✅ odpovědi, návody a shrnutí jazykem, kterým uživatel píše
- ✅ oprávnění nového chatu v Nastavení (dřív okno tuhle volbu nebralo v úvahu); režim chatu přežije restart
- ✅ hlas: volitelná přesnější čeština na kartě (chybných slov 24 → 11 %) a volnější souhlas nahlas: ze 54 namluvených souhlasů
  Golem poznal 46, dřív 7, a omylem nepovolil nic (`eval/reports/F9-hlas-cestina.md`); na hlasu uživatele zatím nezměřeno
- ✅ první odpověď po startu: předem se čte začátek chatu s osobností zvolenou v okně, zpráva jiného chatu
  přípravu přeruší a čtení zadání má ukazatel postupu
- ✅ hlášky v hovoru podle délky ticha: krátká věta, čtení zadání i dlouhá práce
- ✅ „otevři mi stránku“ ukáže viditelné okno prohlížeče; dřív se stránka jen načetla skrytě a Golem tvrdil, že je otevřená

**Aplikace pro Android (25. 12. 2026, ADR-022):**

- ✅ dálkové ovládání: chaty, živý průběh, schvalování, režim, model, osobnost, obrázky ke zprávě, oznámení na pozadí; párování a odebrání
  telefonu v Nastavení; aplikace je v repozitáři [Golem-Android](https://github.com/MindForgeSynaptix/Golem-Android)
- vyzkoušeno v emulátoru (Android 16) s náhradním modelem: párování kamerou i textem, odmítnutí špatného kódu a cizího certifikátu, obnovení po
  výpadku i se zhasnutým displejem, odvolání přístupu. Skutečný telefon, domácí Wi-Fi s firewallem a Tailscale vyzkoušené zatím nejsou
- další krok: hlas, panely Procesy a Změny, obrázky a zvuky vytvořené Golemem; vydání v Google Play

## Průběžně ve všech fázích

Bezpečnostní sada v CI, benchmark po každé větší změně (regrese rychlosti i kvality),
dokumentace (tento blueprint je živý – aktualizovat ADR při změně rozhodnutí).
