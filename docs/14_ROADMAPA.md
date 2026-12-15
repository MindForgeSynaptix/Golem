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
| ✅ **A/B llama.cpp vs Strata** (hotovo 14. 12. 2026: vyhrál llama.cpp; opakovat při 32 GB RAM) | `eval/reports/F0-backend-ab.md`, rozhodnutí `[inference] backend` ([17 kap. 5](17_STRATA_A_UNSLOTH.md#5-rozhodovací-benchmark-f0)) |
| Výběr souboru modelu (UD-Q2_K_XL / Strata Compact / GSQ-RCO-IQ2_S) | kvalita na golem-bench + rychlost na tomto notebooku |
| Git repozitář, CI kostra (✅ `cargo check`/`test` OK 14. 12. 2026; git a CI zatím ne) | `cargo check` workspace, lint |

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

## F3 – Paměť a znalosti (≈ 4–5 týdnů)

NCM (kódování, vybavování, aktivace, feedback, konsolidace), knowledge base (RAG, GraphRAG,
reranking, citace), uživatelský model, UI paměti, paměťový benchmark.

**Akceptace:** metriky z [06 kap. 10](06_NCM_PAMET.md) (≥ 60 % podpora odpovědí, p95 < 120 ms);
NCM poráží baseline „jen vektorový RAG“.

## F4 – Multimodalita (≈ 4–6 týdnů)

GPU arbiter (elastická VRAM Straty → vision na CPU → KV swap → uspání; keep-warm TTL), hlas (VAD, STT,
TTS cs/en, wake word, barge-in, hlasové příkazy), vision pipeline, Blender MCP,
obrázky (sd-server, prompt enhancer, editace), SFX, hudba (ACE-Step), computer use, PDF/OCR.

**Akceptace:** hlas: konec řeči → první zvuk < 1,5 s; generování obrázku bez pádu LLM
(lease + KV restore; se Stratou chat běží dál při zmenšené expert cache); hudba 60 s skladba na 8 GB.

## F5 – Učení dovedností (≈ 3–4 týdny)

Ctx2Skill (Rust port + validace proti referenci), Trace2Skill, A/B testy skillů, životní cyklus,
knowledge gap detection → Ctx2Skill fronta.

**Akceptace:** 3 vygenerované skilly s pozitivní A/B deltou (CI > 0) na jejich eval úlohách.

## F6 – RSI (≈ 4 týdny)

Archiv variant, evolver, kaskádový evaluator, gate, canary/shadow, nezměnitelné jádro
s podpisem, ranní report, UI evoluce. R1–R3 automaticky, R4–R6 jako návrhy.

**Akceptace:** za 2 týdny nočních běhů ≥ 1 přijaté zlepšení s potvrzeným holdout výsledkem;
0 porušení bezpečnostní sady; rollback funguje.

## F7 – Trenažér (≈ 5–6 týdnů)

Orchestrátor, Python worker (Unsloth Core), QLoRA malého modelu lokálně end-to-end, Studio UI,
Dataset Builder (z event store, Data Recipes, dekontaminace), DPO/GRPO, Optuna, early stopping,
multi-LoRA, přetrénování MTP drafteru po fine-tunu, REAP prořezání, decision modely, autonomní
agent, vzdálený worker, Qwen4 LoRA na cloudu, shadow A/B, schvalovací flow; volitelně adaptér
Unsloth Studio (MCP).

**Akceptace:** lokálně dotrénovaný malý specialista (např. router/klasifikátor) zlepší svou
úlohu o ≥ 10 p.b.; Qwen4 LoRA z cloudu běží v llama-serveru a projde golem-bench bez regrese;
přijetí MTP návrhů po fine-tunu (s přetrénovaným drafterem) neklesne o víc než 5 p.b.

## F8 – Výzkum (průběžně)

World model, metakognice s odhadem nejistoty, self-play a curriculum, continual learning,
test-time training, distilace do menšího rychlého modelu, model routing mezi více lokálními
modely, video generování, LittleBit/sub-bit runtime, active inference, neuro-symbolické
uvažování.

## Průběžně ve všech fázích

Bezpečnostní sada v CI, benchmark po každé větší změně (regrese rychlosti i kvality),
dokumentace (tento blueprint je živý – aktualizovat ADR při změně rozhodnutí).
