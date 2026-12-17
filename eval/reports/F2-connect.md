# F2 – `golem connect` (15. 12. 2026)

Windows 11 Pro, RTX 4060 8 GB; Qwen4-35B-A3B UD-Q2_K_XL na llama.cpp build 13141
(kontext 64K).

## Co je hotové

docs/04 kap. 13: Claude Code, Codex, OpenCode a Hermes mají běžet na lokálním modelu přes
GOLEM. Ve výpisu `golem connect --check` musí být důkaz, že spojení funguje.

- **Brána démona** (`crates/golem-server/src/openai.rs`):
  - Nové endpointy: `POST /v1/messages`, `/v1/messages/count_tokens`, `/v1/responses`,
    `/v1/responses/input_tokens`.
  - Llama-server tyto endpointy už umí sám (ověřeno sondou: tool_use, thinking,
    count_tokens). Brána je proto průchod, ne vlastní překladač formátů:
    - tělo jde beze změny, dotaz v cestě (`?beta=true` od Claude Code) zůstane;
    - stream jde zpět průběžně.
  - Klíč je token démona, buď v `Authorization: Bearer` (OpenAI, `ANTHROPIC_AUTH_TOKEN`), nebo
    v `x-api-key` (`ANTHROPIC_API_KEY`).
  - Chyby mají formát daného API (`authentication_error`, `invalid_api_key`…).
  - Audit `api.connect` zapisuje endpoint, model, stream, status a počty zpráv a nástrojů.
    Obsah zpráv se nezapisuje.
  - `[api] passthrough = false` endpointy vypne.
  - Limit těla požadavku je 64 MB (dlouhé relace s obrázky).
  - Model `golem`/`golem/<persona>` tu brána odmítne (400). Agent GOLEMu je jen na
    `/v1/chat/completions`, cizí harness má vlastní smyčku.
- **Doplnění streamu.** Llama-server vynechává pole, bez kterých klienti padají:
  - `/v1/responses`: `response.created`/`in_progress` nemají `output`, `model` ani
    `created_at`, chybí `sequence_number`. Oficiální OpenAI SDK pak spadne na
    `snapshot.output.append` (`'NoneType' object has no attribute 'append'`), ověřeno.
  - `/v1/messages`: `content_block_start` u `tool_use` nemá `input: {}`.
  - Brána tato pole doplní, nic nepřepisuje. Zvládne i událost rozdělenou mezi pakety
    uprostřed UTF-8 znaku.
- **`golem connect`** (`crates/golem-cli/src/connect.rs`):
  - `golem connect`: seznam aplikací, protokol a jestli je aplikace v PATH.
  - `golem connect claude-code|codex|opencode|hermes`: nastavení.
    - Claude Code: proměnné PowerShellu (`ANTHROPIC_BASE_URL`, `ANTHROPIC_AUTH_TOKEN`, modely).
    - Codex: `~/.codex/config.toml` s `wire_api = "responses"`.
    - OpenCode: `opencode.json` s `@ai-sdk/openai-compatible`.
    - Hermes: hodnoty pro průvodce `hermes model`.
    - Token se nevypisuje, příkaz ho čte ze souboru (`Get-Content …\data\auth.token`), takže
      nezůstane v historii terminálu.
  - `--check`:
    - zkontroluje token a démona (`/health`);
    - pošle požadavek ve tvaru dané aplikace: stream, nástroj `read_file`, u Claude Code
      i `anthropic-beta` a `cache_control`;
    - ze streamu složí volání nástroje a ověří jméno a argumenty;
    - `--output json` dává strojový výstup, při selhání vrátí kód 1 a fázi
      (`token`, `daemon`, `http`, `stream`, `tool_call`).

## Ověření

- `cargo clippy --workspace --all-targets -D warnings`: čisté.
- `cargo test --workspace`: 175/175. Z toho 4 nové testy:
  - průchod s falešným llama-serverem: klíč v `x-api-key` i Bearer, formáty chyb, dotaz
    v cestě, `anthropic-version`, stream, odmítnutí `golem/koder`, neplatný JSON, audit;
  - doplnění streamu: rozdělené pakety, UTF-8, nepřepisování, Anthropic;
  - parsování volání nástroje ze tří typů streamu;
  - nastavení neobsahuje token.
- `validate_eval --check-reference`: 26 úloh, 0 chyb.
- Živě: skutečný model, release démon, skutečné `data/`.

| Scénář | Výsledek |
| --- | --- |
| `golem connect` | 4 aplikace, Hermes „nainstalováno“ |
| `golem connect claude-code --check` | ✓ `read_file({"path":"README.md"})`, první bajt 2,1 s, celkem 3,4 s |
| `golem connect codex --check` | ✓ první bajt 1,4 s, celkem 3,2 s |
| `golem connect opencode --check` | ✓ první bajt 1,3 s, celkem 2,8 s |
| `golem connect hermes --check` | ✓ první bajt 0,2 s, celkem 2,1 s |
| `--check` bez démona | ✗ fáze `daemon`, kód 1 |
| Oficiální OpenAI SDK (Python, z venv Hermes): `responses.create` s nástrojem | `get_weather {"city":"Brno"}`, 4,2 s |
| Oficiální OpenAI SDK: `responses.stream`, 2. kolo s `function_call_output` | před opravou pád SDK. Po opravě 65 událostí, `status completed`, česká odpověď s údaji z nástroje, 3,6 s |
| Oficiální OpenAI SDK: špatný klíč | `AuthenticationError` 401 |
| Klient ve tvaru Claude Code (`/v1/messages?beta=true`, thinking, stream), 2 kola | 1) `tool_use` `Read {"file_path":"notes.txt"}` za 1,7 s. 2) po `tool_result`: `thinking` + `text` se správným obsahem souboru za 3,8 s |
| Audit | 17× `api.connect` s endpointem a počty, bez obsahu |

## Omezení / další

- Claude Code, Codex ani OpenCode na tomto počítači nejsou nainstalované. Spojení jsem ověřil
  požadavky v jejich tvaru a oficiálním OpenAI SDK, ne samotnými aplikacemi. Anthropic SDK
  na disku není a nestahoval jsem ho.
- Hermes jsem skutečně nepřepnul, protože by to změnilo jeho uživatelskou konfiguraci (teď má
  `custom:local-llamacpp` na portu 8081). Nastavení je pro jeho průvodce `hermes model`.
- Paměť a policy GOLEMu jako vrstva pro cizí harness zatím nejsou. Nástroje běží v té
  aplikaci, GOLEM vidí jen požadavky na model. Paměť přijde s F3.
- Prompt cache (`cache_control`) llama-server ignoruje. Znovupoužití KV řeší sám podle
  prefixu.
- Jeden llama-server a slot sdílí agent GOLEMu i cizí harness. Souběžné běhy se řadí
  ve frontě llama-serveru.
- Kvalita modelu Q2 se projevuje i tady: jedna odpověď obsahovala čínské slovo
  („此刻“). Je to kvalita modelu, ne brány.
