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
| `memory_nodes` | `rid` (stabilní rowid pro FTS), `id` (ULID), `kind`, `scope`, `content`, `summary`, `importance`, `confidence`, `strength`, `valence`, `pinned`, `status`, `valid_from/to`, `session_id`, `provenance` (JSON) | NCM, viz [06](06_NCM_PAMET.md); migrace 0006 |
| `memory_edges`, `memory_access`, `memory_entities` | hrany `(src, dst, kind)` + váha; přístupy `(node_id, at, kind)` pro ACT-R; entity (malá písmena) | |
| `memory_vectors` | `node_id`, `model` (+ `@dims`), `dim`, `vec` (f32 LE BLOB, normalizovaný) | vektory v RAM se načtou jen pro aktuální model; jiný = čeká na re-embedding |
| `memory_episodes` (+ `memory_sources`, `memory_episode_chunks`, `memory_episode_fts`) | znění rozhovoru, vazba na vzpomínky, úseky s vektorem; `origin` ≠ NULL = záznam rozhovoru bez vzpomínky (`scope`, `source`, `used_at`, `uses`, `hidden`) | [06](06_NCM_PAMET.md) kap. 5 |
| `memory_fts` | FTS5 nad `content`, `summary` (external content, triggery) | BM25, bez diakritiky |
| `kb_documents` | `id`, `source` (kanonická cesta s `/` nebo URL), `source_kind` (file/url), `scope`, `title`, `format`, `version`, `hash` (BLAKE3 obsahu + verze dělení), `bytes`, `trust` (local/web), `status` | knowledge base, viz [06 kap. 8](06_NCM_PAMET.md); migrace 0007; `UNIQUE(source, scope)` |
| `kb_chunks`, `kb_vectors`, `kb_fts` | úsek: `rid`, `id`, `doc_id`, `ord`, `context` („Název › Nadpis“), `content`, `start_line`/`end_line`, `tokens`; vektory jako u paměti; FTS5 nad `content`, `context` | vektory a fulltext stejně jako paměť (dodatek ADR-002); smazání dokumentu smaže úseky, vektory i fulltext |
| `skills` | `name`, `version`, `origin`, `path`, `metrics` (JSON), `status` | index knihovny |
| `models` | `id`, `kind`, `path`, `hash`, `base_id`, `license`, `metrics`, `status` | registry |
| trénink a varianty RSI | v SQLite nejsou: `data/training/` (`datasets/`, `jobs/<id>/record.json`, `events.jsonl`) a `data/evolve/<id>/variant.json` | [09](09_TRENAZER.md), [07](07_RSI.md) |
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
| `memory.*` | `retrieved` (`ids`, `count`, `candidates`, `ms`), `written` (`signals`, `candidates`, `created`, `reinforced`, `superseded` [[stará, nová]], `skipped`, `llm_calls`; při chybě `error`), `reinforced` (`ids` citovaných, `recalled`), `recorded` (záznam rozhovoru bez vzpomínky: `id`, `origin` tools\|claim), `edited` (ruční úprava z UI: `op` pin\|unpin\|forget\|restore\|revise\|forget_record, `id`, `new_id`, `by`), `consolidated` (report konsolidace: `since`, `reembedded`, `clusters`, `reflections`, `reinforced`, `skipped`, `contradictions`, `archived`, `expired_records`, `llm_calls`, `errors`; čas posledního = začátek další), `forgotten` (agent `memory`) |
| `skill.*` | `loaded`, `proposed`, `approved`, `retired` |
| `model.*` | `request`, `usage` (tokeny, tok/s, prefill), `switched`, `error` |
| `gpu.*` | `lease.requested`, `lease.granted` (`evicted`, `waited_s`), `lease.denied` (`error`), `lease.released` (`held_s`, `reason` released\|expired), `restore.failed`, `stats` |
| `media.*` | `image.done`, `audio.done`, `stt.partial`, `stt.final`, `tts.started` |
| `train.*` | `job.queued`, `progress`, `checkpoint`, `finished`, `failed` |
| `evolve.*` | `round`, `approve`, `canary`, `rollback`, `dismiss` |
| `train.*` | `job`, `approve`, `archive` |
| `kb.*` | `import`, `remove` |
| `system.*` | `process.started`, `process.crashed`, `backup.done`, `backup.failed`, `kv_slots.gc`, `update.available`, `integrity.failed` |
| `shell.*` | `background.delivered` (doběhnutí příkazu na pozadí doručené do relace) |

Delta eventy (`assistant.delta`, `stt.partial`, `gpu.stats`) jdou jen busem do UI a do DB se
ukládají sloučené (šetří zápisy).

## 3. API démona (port 7700)

| Endpoint | Popis |
|---|---|
| `GET /health`, `GET /metrics` | zdraví, Prometheus metriky (F2 ✅: `golem_gpu_*`, `golem_ram_*`, `golem_cpu_percent`, `golem_llm_*` z llama-serveru, `golem_agent_*{window="1h"\|"24h"}`; bez tokenu jako `/health`, jen čísla; `[server] metrics = false` vypne) |
| `POST /api/shutdown` | ukončí démona i s modely (token jen v hlavičce); když agent pracuje, vrátí 409, pokud není `?force=true` – `golem stop`, `Stop Golem.cmd` |
| `GET /api/monitor` | snímek monitoringu jako JSON (token): `system`, `gpus`, `gpu_processes`, `gpu_lease` (stav arbitra), `llm`, `agent.1h/24h`, `backup`, `kv_slots`, `daemon` – `golem monitor`, desktop (také WS `monitor`) |
| `GET /api/gpu`, `POST /api/gpu/leases`, `POST /api/gpu/leases/{id}/renew`, `DELETE /api/gpu/leases/{id}` | GPU arbiter (F4 ✅, token): stav; půjčení (`kind`, `owner`, `vram_mib`, `priority` interactive\|background, `ttl_s`, `wait_s`) čeká na GPU a vrátí `id`; 409 = není místo, 504 = nedočkalo se |
| `WS /ws?token=…` | obousměrný kanál UI (F2 ✅, `golem-server/src/hub.rs`): příkazy `list_projects`, `list_personas`, `monitor`, `backup_now`, `memory` (`req` + `request` s `op`: `overview` {scope, days}, `browse` {filter: text, scope, kind, status active\|archived\|superseded\|all, pinned, before, limit}, `show`/`forget`/`restore` {id}, `pin` {id, pinned}, `revise` {id, content}, `records` {scope, text, before}, `forget_record` {id}; `show` vrátí `node`, u záznamu rozhovoru `record`; F3 ✅), `memory_consolidate` (`dry_run`), `ui_focus` (`focused`), `list_sessions`, `open_session` (volitelně `persona`, `model`), `panel` (`req` + `request` s `op`; pro chat mimo jiné `branch_session` {session_id, at, files}, `changes` {session_id}, `subagents` {session_id}, `subagent` {session}, `set_model` {session_id, model}, `settings`, `setting_set` {path, value}, `models`, `models_install` {ids}, `model_search` {query}, `model_quants` {repo}, `model_add` {repo, quant}, `cloud`, `cloud_connect` {provider, key}, `tune` (sestava, návrh nastavení, co se změní), `tune_apply`, `tune_undo`, `tune_measure`, `modules` (nabídka a průběh instalace), `module_install` {id, options}, `module_stop`, `module_enable` {id, enabled}, `module_remove` {id}, `phone` (stav, spárované telefony, QR kód), `phone_enable` {enabled}, `phone_pair` {on}, `phone_revoke` {id}, `link` {app: telegram\|discord} (stav průvodce), `link_connect` {app, token}, `link_pair` {app}, `link_unpair` {app, id}, `link_disconnect` {app}, `restart`, `update` (verze, co je nového, co běží), `update_check`, `update_install`), `send_message`, `prepare` (co zatím zaznělo v hovoru; model si to přečte předem, nic se neukládá), `set_mode`, `cancel`, `approve`, `approve_plan`, `sync` (znovu pozdrav a čekající schválení), `image` {hash}; démon posílá `hello` (+ čekající schválení), `projects`, `personas`, `monitor`, `backup_started`/`backup_finished`, `memory` (`req`, `result`; při chybě `result.error`), `memory_consolidated` (`ok`, `dry_run`, `report`), `notification` (`kind`, `level`, `title`, `body`, `session_id`), `sessions`, `session` (u běžící relace i `live_events` od začátku běhu), `event`, `approval_request`/`approval_resolved`, `run_started`/`run_finished`, `image` (`hash`, `data` = data URL nebo null), `error`. Jeden běh agenta naráz (jedno GPU, slot 0) |
| `POST /api/sessions`, `GET /api/sessions/:id`, `POST /api/sessions/:id/messages` | relace (REST alternativa k WS) |
| `GET /api/sessions/:id/events?after=seq` (SSE) | stream eventů od daného seq (obnova po výpadku) |
| `/api/projects`, `/api/memory`, `/api/skills`, `/api/models`, `/api/train`, `/api/evolve`, `/api/tasks` | správa modulů |
| `GET /api/media`, `GET`/`DELETE /api/media/{měsíc}/{soubor}` | knihovna médií (F4 ✅): seznam s popisy, soubor (i po částech, `Range`), smazání |
| `GET /api/image/{hash}` | obrázek z chatu nebo projektu, který model viděl (F4 ✅); stačí prvních 12 znaků adresy |
| `WS /api/voice` | hlas (F4 ✅): zvuk z mikrofonu dovnitř, přepis, řeč a události ven; `filler {text, wait}` vrátí hlášku k větě uživatele nebo k delšímu tichu |
| `POST /v1/chat/completions`, `GET /v1/models` | OpenAI-kompatibilní (F2 ✅, `golem-server/src/openai.rs`): model `golem` = agent GOLEMu v projektu, `golem/<persona>` = s personou (veřejná persona vždy ve své složce) (`X-Golem-Project` / `[api] project`, režim `X-Golem-Mode` jen z `[api] modes`), navázání na předchozí odpověď ve stejné relaci, stream SSE (`reasoning_content` = přemýšlení a kroky nástrojů), odchod klienta = zastavení běhu; jiné modely = průchod na llama-server (i klientské nástroje) s auditem `api.passthrough` |
| `POST /v1/responses`, `/v1/responses/input_tokens` | OpenAI Responses (Codex a novější klienti) – F2 ✅ průchod na llama-server, doplnění streamu (`output`, `sequence_number`) |
| `POST /v1/messages`, `/v1/messages/count_tokens` | Anthropic Messages – Claude Code a další na lokálním modelu (`golem connect`, docs/04 kap. 13) – F2 ✅ průchod, klíč i v `x-api-key`, chyby ve formátu Anthropicu |
| `/mcp` | MCP server (streamable HTTP): vystaví vybrané nástroje GOLEMu jiným agentům (F2: zatím stdio `golem mcp serve`, HTTP s démonem) |

Autentizace: lokální token v `data/auth.token` (32 náhodných bajtů hex, démon ho vytvoří při startu,
porovnání v konstantním čase; `Authorization: Bearer` nebo `?token=` – desktop ho čte automaticky);
schvalování bez připojeného UI = zamítnuto, bez odpovědi do 10 min = zamítnuto; web/LAN jen s tokenem
a TLS (self-signed) nebo přes reverse proxy.

## 3a. Spojení aplikace v telefonu (port 7710, ADR-022)

TCP s TLS 1.3 a certifikátem počítače. Rámec je délka (u32, od nejvyššího bajtu) a JSON v UTF-8. Prázdný rámec posílá počítač
každých 40 s a telefon na něj odpoví prázdným; po 120 s ticha počítač spojení zavře.

1. Počítač: `{"type":"challenge","protocol":1,"nonce":"<hex>"}`.
2. Telefon: `{"type":"pair","code","name","key","sig"}` (první spojení, `key` = veřejný klíč SPKI v base64), nebo
   `{"type":"auth","device","sig"}`. Podepisuje se text `golem-phone-1`, výzva, otisk certifikátu (hex) a kód nebo id telefonu,
   každý na vlastním řádku.
3. Počítač: `{"type":"welcome","device","computer","port","addresses"}`, nebo `{"type":"denied","reason"}`, kde důvod je
   `unknown_device`, `bad_signature`, `bad_code`, `code_expired`, `bad_key` nebo `not_saved`.
4. Dál stejné zprávy jako na `/ws`, jen příkazy ze seznamu `phone::allowed`. Dlouhé výstupy nástrojů se zkracují na 4000 znaků.

QR kód: `GOLEM1.` a base64url (bez `=`) z 32 B otisku, 16 B kódu, 2 B portu a nejvýš čtyř adres IPv4 po 4 B.

## 4. Kontrakty souborů

| Soubor | Formát | Schéma |
|---|---|---|
| `config/golem.toml` | TOML | sekce v souboru, validace při startu |
| `config/local.toml` | TOML | nepovinné místní nastavení, git ho nesleduje; přepíše jen hodnoty, které uvádí |
| `config/policy/*.toml` | TOML | `[[rule]]` – viz [11](11_BEZPECNOST.md) |
| `config/agents/*.md` | Markdown + YAML frontmatter | `schemas/agent.schema.json` |
| `config/personas/*.toml` | TOML | |
| `config/models.local.toml` | TOML | modely přidané z Hugging Face, stejný tvar jako `downloads.toml`; píše aplikace, git ho nesleduje |
| `config/modules.toml` | TOML: nabídka modulů (soubory s SHA-256, kroky přípravy, server MCP, dovednosti); nainstalované: `data/modules/state.json`, z něj vzniká `data/modules/mcp.json` | |
| `config/mcp.json`, `config/mcp.local.json` | JSON (Cursor/Claude kompatibilní `mcpServers`); servery s cestami konkrétního počítače patří do `mcp.local.json`, git ho nesleduje | |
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

`výchozí v kódu` < `config/golem.toml` < `launch` zvoleného modelu (`config/downloads.toml`) < `config/local.toml` (zapisuje ho Nastavení) < `<projekt>/.golem/config.toml`
< proměnné prostředí `GOLEM_*` < argumenty CLI. Policy výjimka: projekt smí jen zpřísnit.
