# F2 – konektor Telegram (15. 12. 2026)

Windows 11 Pro, RTX 4060 8 GB; Qwen4-35B-A3B UD-Q2_K_XL na llama.cpp (kontext 64K).

## Co je hotové

docs/12: „Telegram – konektor (bot API) – notifikace, schvalování akcí, chatbot persony na
cestách“. Kód je v `crates/golem-server/src/telegram.rs`. Konektor běží v `golem-daemon`,
když je `[connectors.telegram] enabled = true`.

- **Spojení**: Bot API přes dlouhé dotazování (`getUpdates`). Démon neotevírá žádný port
  navenek.
  - Výpadek sítě: další pokusy s rostoucí pauzou.
  - Špatný token: konektor se vypne a v logu napíše proč.
- **Kdo smí**: jen `allowed_user_ids`, jen v soukromém chatu.
  - Cizím uživatelům bot neodpoví. Jejich ID zapíše jednou do logu a do auditu
    (`telegram.unknown_user`).
  - Zprávy odchází jen na povolená ID, i kdyby si jiné vyžádal obsah (docs/11).
  - Tlačítko od cizího uživatele vrátí „Nemáš oprávnění.“
- **Chat s agentem**: zpráva = úkol pro agenta v projektu chatu. Agent má stejné nástroje,
  policy, hooky a audit jako desktop (přes hub relací).
  - Průběh je v jedné zprávě, která se upravuje nejvýš jednou za 3 s (nástroje, konec
    odpovědi).
  - Odpověď přijde jako nová zpráva; delší se rozdělí po 3 900 znacích.
  - Na konci shrnutí („✓ Hotovo · 2 nástroje · 50 s“).
- **Příkazy**: `/projekt [jméno|cesta]`, `/nova`, `/rezim [ask|plan|accept-edits]`, `/stop`,
  `/stav`, `/help`.
  - Režimy jen z `[connectors.telegram] modes`; `auto` a `sandbox-yolo` přes Telegram nejdou.
  - Projekt, relace a režim chatu se ukládají do `data/telegram/state.json` (přežijí
    restart démona).
- **Schvalování**: žádost z jakéhokoli běhu (Telegram, desktop, OpenAI API) přijde jako zpráva
  s tlačítky „Povolit jednou / V relaci / Zamítnout“.
  - Kdo odpoví první (Telegram nebo desktop), rozhodne. Do zprávy se dopíše výsledek.
  - Bez odpovědi platí dál 600 s → zamítnuto.
  - Pozor: se zapnutým Telegramem už akce bez připojeného desktopu nezamítá hned, ale čeká
    na Telegram (to je smysl docs/04: „čekej na UI/hlas/Telegram“). Vypne to
    `approvals = false`.
- **Plán**: po režimu `plan` přijdou tlačítka „Provést, úpravy bez ptaní“, „Provést, každou
  změnu potvrdím“ a „Napíšu připomínky“.
- **Výsledky naplánovaných úloh** (`golem cron`) jako oznámení (`notify_tasks`).
- **Staré zprávy**: zpráva starší než `max_age_s` (300 s, třeba když démon neběžel) se
  nespustí, bot o tom napíše.
- **Tajné údaje**:
  - Token bota je ve Windows Credential Manageru (služba `golem`, účet z `token_account`)
    přes crate `keyring` 3.6.3 (MIT/Apache-2.0). Nový modul `golem_app::secrets`.
  - Proměnná `GOLEM_SECRET_<ÚČET>` má přednost (testy).
  - Chyby HTTP se logují bez URL, protože URL obsahuje token.
  - Text, který odchází na Telegram (odpovědi, průběh, žádosti o schválení, výsledky úloh),
    prochází redakcí: hesla/tokeny za `password=`, `token:`, `Authorization: Bearer …`,
    soukromé klíče a známé formáty klíčů se nahradí `[skryto]`.
- **CLI `golem telegram`**:
  - `token`: uloží token; zadání se neukazuje, jde i přes rouru; ověří ho přes `getMe`.
  - `token --delete`: smaže token.
  - `ids`: ukáže, kdo botovi psal (ID pro `allowed_user_ids`); zprávy nespotřebuje.
  - `status`: stav konektoru a tokenu.

### Nastavení pro uživatele

```powershell
golem telegram token          # token od @BotFather
golem telegram ids            # po první zprávě botovi (démon nesmí běžet, jinak je ID v jeho logu)
```

Pak v `config/golem.toml` `[connectors.telegram]` nastavit `allowed_user_ids = [<ID>]`,
`enabled = true` a případně `project = '…'`, a restartovat démona.

## Ověření

- `cargo clippy --workspace --all-targets -D warnings`: čisté.
- `cargo test --workspace`: 165/165. Z toho 9 nových testů pro Telegram a tajné údaje:
  - příkazy;
  - dělení zpráv (i v češtině);
  - redakce;
  - text žádosti;
  - skloňování;
  - mock Bot API (axum) se skutečným hubem:
    - cizí uživatel bez odezvy;
    - zakázaný režim;
    - stará zpráva;
    - stav chatu na disku;
    - žádost o schválení jen vlastníkovi a bez tajného údaje;
    - cizí tlačítko odmítnuto;
    - dopsání výsledku;
    - špatný token vypne bota.
- `validate_eval --check-reference`: 26 úloh, 0 chyb.
- Živě: skutečný model, release démon a mock Telegram server (Python, port 7790), dočasná
  kopie GOLEM_HOME. Token jen přes proměnnou prostředí, skutečná policy beze změny.

| Scénář | Výsledek |
| --- | --- |
| `/start` od vlastníka a od cizího uživatele | nápověda vlastníkovi; cizímu 0 zpráv, ID v logu |
| „Co dělá funkce add v calc.py?“ (ask) | 50 s, glob + read, správná odpověď (odčítá místo sčítání), 3 úpravy průběhu |
| „Spusť `python calc.py`“ (ask) | žádost o schválení za 3 s, tlačítko „Povolit jednou“ → výstup `2 + 3 = -1`, zpráva se žádostí doplněna „→ ✓ Povoleno jednou“; relace navázala na předchozí zprávu |
| `/rezim plan` + „navrhni plán opravy“ | plán za 15 s bez nástrojů + 3 tlačítka |
| tlačítko „Provést, úpravy bez ptaní“ | tlačítka zmizela, agent opravil `calc.py` a přidal asserty, 2× se ptal na shell (schváleno tlačítky „jednou“ a „v relaci“), 7 nástrojů |
| `/stop` během běhu | „Zastaveno.“, průběh „■ Zastaveno“, `/stav` → agent volný |
| úloha `golem cron` každou minutu | oznámení „🗓 Úloha tg-test: ok za 3 s / OK“ 52 s po založení |
| `golem telegram token` (špatný / dobrý / `--delete`) | „Unauthorized“, nic neuloženo / uloženo do Credential Manageru, `status` ukáže bota / smazáno, `cmdkey` už záznam nevidí |
| `golem telegram ids` bez démona | ukáže ID a jméno, druhé volání totéž (nespotřebuje) |

Provedení plánu trvalo 641 s. Většinu času agent čekal na schválení: řídicí skript
s druhým dotazem na shell nepočítal, a tak jsem ho schválil ručně až po 10 minutách.

## Omezení / další

- Jen text. Obrázky, hlasové zprávy a soubory zatím ne; bot odpoví, že umí jen text.
- Persony a chatboti pro cizí lidi (policy profil `public-bot`, `config/personas`) jsou další
  blok F2. Teď má Telegram jen vlastník s plným agentem.
- Odpovědi se posílají jako prostý text (bez parse_mode), Markdown se nevykreslí.
- Agent pracuje v jednom běhu naráz. Když pracuje jinde (desktop/API), Telegram odpoví
  „zkus to za chvíli“ a do fronty se nezařadí.
- Skutečný bot zatím neověřen. Potřebuje token od @BotFather, který uloží uživatel
  (`golem telegram token`).
