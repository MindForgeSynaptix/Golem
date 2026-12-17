# F2 – endpoint kompatibilní s OpenAI API (15. 12. 2026)

Windows 11 Pro, RTX 4060 8 GB; Qwen4-35B-A3B UD-Q2_K_XL na llama.cpp (kontext 64K).
Klient pro ověření: oficiální Python SDK `openai` 3.69 (v dočasném venv, mimo projekt).

## Co je hotové

docs/13 kap. 3: „`POST /v1/chat/completions`, `GET /v1/models` – OpenAI-kompatibilní: GOLEM
jako ‚model‘ (s nástroji a pamětí)“. Kód je v `crates/golem-server/src/openai.rs` a běží
v démonovi na `http://127.0.0.1:7700/v1`.

- **Klíč API = token démona** (`data/auth.token`) v `Authorization: Bearer`, porovnává se
  v konstantním čase. Bez klíče nebo se špatným klíčem vrací 401 ve formátu chyb OpenAI.
- **`GET /v1/models`**: `golem` (agent) a modely llama-serveru (`golem-main`), pokud je
  zapnutý průchod.
- **Model `golem` = celý agent GOLEMu.** Běží přes hub relací stejně jako desktop, tedy se
  stejnými nástroji, policy, hooky a auditem.
  - **Projekt**: hlavička `X-Golem-Project`, jinak `[api] project`. Bez projektu vrací 400.
  - **Režim**: hlavička `X-Golem-Mode`, jinak `[api] mode` (výchozí `ask`). Povolené jsou
    jen režimy z `[api] modes`, výchozí `ask`, `plan` a `accept-edits`. Na jiný režim
    (`auto`, `sandbox-yolo`) vrací 403.
  - **Schvalování** jde do připojeného UI. Bez UI se akce zamítne, agent to v odpovědi uvede.
  - **Fronta**: agent pracuje jen v jednom běhu naráz. Další požadavek počká nejvýš
    `[api] queue_timeout_s` (600 s), pak vrátí 503.
- **Historie**: klient OpenAI posílá celou konverzaci.
  - Když navazuje na předchozí odpověď GOLEMu, pozná se to podle otisku projektu, pokynů
    a dosavadních zpráv. Pokračuje se pak ve stejné relaci s teplou KV cache.
  - Jinak vznikne nová relace a historie klienta se do ní vloží. První zpráva uživatele
    dostane blok prostředí jako v desktopu.
  - Zprávy `system`/`developer` se přidají jako blok `<pokyny_klienta>`. Systémový prompt
    GOLEMu (pravidla, nástroje) zůstává.
- **Odpověď**:
  - `content` = text agenta ze všech tahů běhu.
  - `reasoning_content` = přemýšlení a kroky nástrojů, např. `[read calc.py]` nebo
    `[zamítnuto: …]`; vypíná se v `[api] show_tools`.
  - `usage` včetně `cached_tokens`.
  - `finish_reason`: `stop`, nebo `length` po limitu tahů.
  - Rozšíření `golem` (`session_id`, `stop`, `turns`, `tool_calls`, `final_text`) a hlavička
    `X-Golem-Session`.
- **Stream (SSE)**: `chat.completion.chunk` s `role` v prvním chunku, `finish_reason`,
  volitelně `usage` (`stream_options.include_usage`) a nakonec `[DONE]`. Keep-alive je
  každých 15 s. **Když klient odejde, běh se zastaví** stejně jako Esc v UI.
- **Omezení vstupu**: přijímá se jen text. Obrázky, `tools` a historie s `tool_calls` nebo
  rolí `tool` vrací 400 s vysvětlením.
- **Jiný model = průchod na llama-server** (`[api] passthrough = true`): tělo i odpověď
  (i SSE) projdou beze změny, včetně klientských nástrojů. GOLEM tu nic nespouští, takže
  jeho policy se neuplatní, protože akce vykonává klient. Každý požadavek se zapíše do auditu
  jako `api.passthrough`. Je to základ pro `golem connect` (docs/04 kap. 13).
- **Audit**: `api.chat` (projekt, režim, relace, stream, počet zpráv, navázání) a samotný běh
  agenta jako obvykle.

## Ověření

| Test | Výsledek |
|---|---|
| `cargo test --workspace` | 156/156 ✅ (+3: parsování konverzace, otisk navázání, blok pokynů), clippy `-D warnings` čistý |
| SDK `models.list()` | `golem`, `golem-main` ✅ |
| SDK se špatným klíčem | `AuthenticationError` 401 ✅ |
| `golem` bez streamu: „Co dělá add v calc.py? Je tam chyba?“ | správně (`a - b` místo `a + b`), 2 nástroje, 3 tahy, 43 s ✅ |
| navázání: historie + odpověď + nová otázka | **stejná relace**, 3 s (teplá KV cache) ✅ |
| stream v `accept-edits`: „Oprav chybu v add“ | `read` → `write`, soubor opraven, `finish=stop`, usage v posledním chunku ✅; `python -c` zamítnut (žádné UI) a agent to uvedl ✅ |
| `X-Golem-Mode: sandbox-yolo` | 403 ✅ |
| průchod `golem-main` s nástrojem `get_weather` | `tool_calls: get_weather {"city":"Praha"}` ✅ |
| surové SSE (urllib) | `text/event-stream`, `role` v 1. chunku, `finish_reason`, `[DONE]` ✅ |
| klient odejde po 5 chuncích (dlouhá báseň) | v logu „klient API odešel – zastavuji běh“; další požadavek odpověděl za 9 s ✅ |
| 2 souběžné požadavky | oba 200 (2 s a 4 s): druhý počkal ve frontě ✅ |
| obrázek v `content` / bez projektu | 400 se srozumitelnou zprávou ✅ |

## Co zbývá

- **`golem connect`** (docs/04 kap. 13): Anthropic `/v1/messages` a OpenAI `/v1/responses`
  pro Claude Code a Codex, s `--check`. Chat Completions přes průchod už funguje.
- Obrázky pro model `golem` (multimodální vstup přijde s mmproj, F2/F3).
- Navázání relace se pamatuje jen v paměti démona. Po restartu vznikne nová relace
  s historií klienta: funguje to, jen bez teplé cache.
