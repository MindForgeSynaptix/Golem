# 13 – Data, kontrakty a API

## 1. SQLite (`data/golem.db`, WAL) – hlavní tabulky

| Tabulka | Klíčové sloupce | Poznámka |
|---|---|---|
| `events` | `seq` (PK, monotónní), `id` (ULID), `ts`, `session_id`, `agent_id`, `kind`, `payload` (JSON), `prev_hash`, `hash` | append-only, hash řetěz; zdroj pravdy |
| `sessions` | `id`, `project_id`, `title`, `persona`, `parent_session_id`, `branch_of_event`, `kv_slot_file`, `created_at`, `status` | větve = odkaz na event, od kterého se větví (F2: kotvou je `branch_turn` = počet převzatých tahů rodiče; checkpointy tahů nesou délku konverzace) |
| `messages` | `id`, `session_id`, `role`, `content` (JSON parts), `event_seq` | projekce z eventů (rychlé čtení) |
| `projects` | `id`, `path`, `name`, `settings` (JSON) | |
| `tasks` | `id`, `kind` (background/cron/workflow), `spec`, `state`, `checkpoint`, `next_run` | durable úlohy |
| `approvals` | `id`, `event_seq`, `tool`, `args_hash`, `decision`, `scope`, `decided_by` | |
| `memory_nodes`, `memory_edges`, `memory_access` | viz [06](06_NCM_PAMET.md) | |
| `kb_documents`, `kb_chunks` | `id`, `source`, `version`, `hash` | vektory v LanceDB |
| `skills` | `name`, `version`, `origin`, `path`, `metrics` (JSON), `status` | index knihovny |
| `models` | `id`, `kind`, `path`, `hash`, `base_id`, `license`, `metrics`, `status` | registry |
| `training_jobs`, `training_metrics`, `datasets` | viz [09](09_TRENAZER.md) | |
| `eval_runs`, `eval_results` | `run_id`, `variant_id`, `task_id`, `pass`, `score`, `tokens`, `time_ms` | golem-bench |
| `variants` | `id`, `parent_id`, `level` (R1–R6), `diff_ref`, `scores`, `status` | RSI archiv |
| `blobs` | `hash` (BLAKE3), `size`, `mime`, `refcount` | data v `data/blobs/` |

Migrace: `sqlx migrate` (složka `crates/golem-store/migrations`).

## 2. Eventy

Obálka (`schemas/event.schema.json`):

```json
{ "seq": 1042, "id": "01JF…", "ts": "2026-12-12T14:03:11.512Z",
  "session_id": "…", "agent_id": "main", "kind": "tool.call.finished",
  "payload": { … }, "hash": "b3:…", "prev_hash": "b3:…" }
```

| Rodina | Druhy |
|---|---|
| `session.*` | `created`, `branched`, `renamed`, `compacted`, `closed` |
| `message.*` | `user`, `assistant.delta`, `assistant.done`, `reasoning.delta`, `edited` |
| `tool.*` | `call.requested`, `call.approved`, `call.denied`, `call.started`, `call.output`, `call.finished`, `call.failed` |
| `agent.*` | `spawned`, `message`, `finished`, `stuck` |
| `memory.*` | `retrieved`, `written`, `reinforced`, `consolidated`, `forgotten` |
| `skill.*` | `loaded`, `proposed`, `approved`, `retired` |
| `model.*` | `request`, `usage` (tokeny, tok/s, prefill), `switched`, `error` |
| `gpu.*` | `lease.requested`, `lease.granted`, `lease.released`, `stats` |
| `media.*` | `image.done`, `audio.done`, `stt.partial`, `stt.final`, `tts.started` |
| `train.*` | `job.queued`, `progress`, `checkpoint`, `finished`, `failed` |
| `evolve.*` | `variant.created`, `eval.finished`, `promoted`, `rolled_back` |
| `system.*` | `process.started`, `process.crashed`, `backup.done`, `backup.failed`, `kv_slots.gc`, `update.available`, `integrity.failed` |
| `shell.*` | `background.delivered` (doběhnutí příkazu na pozadí doručené do relace) |

Delta eventy (`assistant.delta`, `stt.partial`, `gpu.stats`) jdou jen busem do UI a do DB se
ukládají sloučené (šetří zápisy).

## 3. API démona (port 7700)

| Endpoint | Popis |
|---|---|
| `GET /health`, `GET /metrics` | zdraví, Prometheus metriky (F2 ✅: `golem_gpu_*`, `golem_ram_*`, `golem_cpu_percent`, `golem_llm_*` z llama-serveru, `golem_agent_*{window="1h"\|"24h"}`; bez tokenu jako `/health`, jen čísla; `[server] metrics = false` vypne) |
| `GET /api/monitor` | snímek monitoringu jako JSON (token): `system`, `gpus`, `gpu_processes`, `llm`, `agent.1h/24h`, `backup`, `kv_slots`, `daemon` – `golem monitor`, desktop (také WS `monitor`) |
| `WS /ws?token=…` | obousměrný kanál UI (F2 ✅, `golem-server/src/hub.rs`): příkazy `list_projects`, `list_personas`, `monitor`, `backup_now`, `ui_focus` (`focused`), `list_sessions`, `open_session` (volitelně `persona`), `send_message`, `set_mode`, `cancel`, `approve`, `approve_plan`; démon posílá `hello` (+ čekající schválení), `projects`, `personas`, `monitor`, `backup_started`/`backup_finished`, `notification` (`kind`, `level`, `title`, `body`, `session_id`), `sessions`, `session` (u běžící relace i `live_events` od začátku běhu), `event`, `approval_request`/`approval_resolved`, `run_started`/`run_finished`, `error`. Jeden běh agenta naráz (jedno GPU, slot 0) |
| `POST /api/sessions`, `GET /api/sessions/:id`, `POST /api/sessions/:id/messages` | relace (REST alternativa k WS) |
| `GET /api/sessions/:id/events?after=seq` (SSE) | stream eventů od daného seq (obnova po výpadku) |
| `/api/projects`, `/api/memory`, `/api/skills`, `/api/models`, `/api/train`, `/api/evolve`, `/api/tasks`, `/api/media` | správa modulů |
| `POST /v1/chat/completions`, `GET /v1/models` | OpenAI-kompatibilní (F2 ✅, `golem-server/src/openai.rs`): model `golem` = agent GOLEMu v projektu, `golem/<persona>` = s personou (veřejná persona vždy ve své složce) (`X-Golem-Project` / `[api] project`, režim `X-Golem-Mode` jen z `[api] modes`), navázání na předchozí odpověď ve stejné relaci, stream SSE (`reasoning_content` = přemýšlení a kroky nástrojů), odchod klienta = zastavení běhu; jiné modely = průchod na llama-server (i klientské nástroje) s auditem `api.passthrough` |
| `POST /v1/responses`, `/v1/responses/input_tokens` | OpenAI Responses (Codex a novější klienti) – F2 ✅ průchod na llama-server, doplnění streamu (`output`, `sequence_number`) |
| `POST /v1/messages`, `/v1/messages/count_tokens` | Anthropic Messages – Claude Code a další na lokálním modelu (`golem connect`, docs/04 kap. 13) – F2 ✅ průchod, klíč i v `x-api-key`, chyby ve formátu Anthropicu |
| `/mcp` | MCP server (streamable HTTP): vystaví vybrané nástroje GOLEMu jiným agentům (F2: zatím stdio `golem mcp serve`, HTTP s démonem) |

Autentizace: lokální token v `data/auth.token` (32 náhodných bajtů hex, démon ho vytvoří při startu,
porovnání v konstantním čase; `Authorization: Bearer` nebo `?token=` – desktop ho čte automaticky);
schvalování bez připojeného UI = zamítnuto, bez odpovědi do 10 min = zamítnuto; web/LAN jen s tokenem
a TLS (self-signed) nebo přes reverse proxy.

## 4. Kontrakty souborů

| Soubor | Formát | Schéma |
|---|---|---|
| `config/golem.toml` | TOML | sekce v souboru, validace při startu |
| `config/policy/*.toml` | TOML | `[[rule]]` – viz [11](11_BEZPECNOST.md) |
| `config/agents/*.md` | Markdown + YAML frontmatter | `schemas/agent.schema.json` |
| `config/personas/*.toml` | TOML | |
| `config/mcp.json` | JSON (Cursor/Claude kompatibilní `mcpServers`) | |
| `skills/**/SKILL.md` | Markdown + YAML frontmatter | `schemas/skill.schema.json` |
| definice nástroje | JSON | `schemas/tool.schema.json` |
| paměť export | JSONL | `schemas/memory.schema.json` |
| trénovací job | JSON | `schemas/training-job.schema.json` |
| eval úloha | TOML | `schemas/eval-task.schema.json` |
| `GOLEM.md` / `AGENTS.md` | Markdown | volný text, hierarchie globální → projekt → podsložka |

## 4a. API inferenčních backendů, které GOLEM používá

| Volání | llama.cpp | Strata | Použití |
|---|---|---|---|
| `POST /v1/chat/completions` (stream, tools, `chat_template_kwargs`, `reasoning_effort`) | ✅ | ✅ | agentní smyčka |
| `response_format: json_schema` vynucený gramatikou | ✅ | ❌ (prompt + validace) | judge, paměť, extrakce |
| `POST /slots/{id}?action=save\|restore` | ✅ | ✅ | KV relací na disk |
| `POST /v1/vram {"reserve_mib": N}` | ❌ | ✅ (opt-in `vram_elastic`) | GPU arbiter |
| `GET /health`, `/metrics` | ✅ | ✅ | supervisor, monitoring |
| `/tokenize`, `/v1/embeddings`, `/rerank` | ✅ | ❌ | počítání tokenů, NCM, RAG |
| LoRA per-request (`lora: [{id, scale}]`) | ✅ | ❌ | LoRA profily |

Schopnosti zná router jako `BackendCaps` (`crates/golem-llm`) a podle nich směruje požadavky.

## 5. Interní protokol Rust ↔ Python workery

- **MCP** (stdio lokálně, streamable HTTP vzdáleně): každý worker je MCP server s nástroji
  (`music.generate`, `train.start`, `train.status`, …).
- Dlouhé úlohy: nástroj vrátí `job_id` okamžitě; průběh přes MCP progress notifikace →
  převod na eventy `train.progress` / `media.*`.
- Velká data se nepřenáší v JSON: worker zapisuje do blob store (sdílená cesta) a vrací hash.

## 6. Konfigurační priority

`výchozí v kódu` < `config/golem.toml` < `%APPDATA%/golem/user.toml` < `<projekt>/.golem/config.toml`
< proměnné prostředí `GOLEM_*` < argumenty CLI. Policy výjimka: projekt smí jen zpřísnit.
