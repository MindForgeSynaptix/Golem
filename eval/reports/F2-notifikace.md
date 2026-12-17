# F2 – notifikace (16. 12. 2026)

## Co roadmapa chtěla

docs/04 kap. 11: „Notifikace: desktop toast, Telegram, zvuk/TTS“. docs/05: „Uživatelské
rozhraní, dashboard, notifikace“. GOLEM má dát vědět, když je něco hotové nebo něco čeká,
a nerušit, když se uživatel zrovna dívá.

## Co je hotové

- **`golem-app::notify`** (jedno centrum v démonu):
  - `Notification{kind, level, title, body, session_id, ts}`.
  - **Druhy:**
    - `run.finished`: konec úlohy agenta delší než `min_run_s` (30 s), předčasný konec nebo
      plán připravený ke schválení;
    - `approval`: čekající schválení;
    - `background.finished`: doběhl příkaz nebo subagent na pozadí (s exit code a posledním
      řádkem);
    - `task.finished`: cron úloha;
    - `backup.failed`: trvalá chyba se hlásí jednou, znovu až při jiné chybě nebo po úspěchu;
    - `update.available`;
    - `llm.failed`: model spadl a restartuje se, nebo se nepodařilo ho spustit.
  - **Kam:**
    - Do UI vždy, jako WS `notification`.
    - **Systémová notifikace Windows** jen když žádné okno desktopu nemá fokus nebo žádné
      neběží. Okno hlásí fokus zprávou `ui_focus`; odpojení se počítá jako ztráta fokusu.
      - Posílá ji PowerShell přes WinRT (`ToastNotificationManager`), bez nové závislosti a bez
        okna (`CREATE_NO_WINDOW`).
      - Text jde přes proměnné prostředí a XML escape, nikdy do skriptu, takže obsah
        notifikace nemůže nic spustit.
    - **Telegram** (`telegram = true`): bot přepošle vlastníkům druhy, které sám neposílá. Bez
      schválení, cron úloh a konce běhu: ty má bot vlastní, nebo patří do okna.
  - **Proti zahlcení:** stejná notifikace se do 60 s nezopakuje a za minutu jich odejde nejvýš
    10. Filtr `kinds` určuje, které druhy chodí.
- **Hub:**
  - notifikace při schválení a na konci běhu, text s názvem relace;
  - zprávy `ui_focus` a `notification`;
  - každé spojení posílá notifikace klientovi.
- **Démon:** zdroje jsou doběhnutí na pozadí (`BackgroundTasks::subscribe`), cron úlohy
  (výsledky plánovače), smyčka záloh, stav supervisoru modelu a kontrola aktualizací.
- **Desktop:**
  - upozornění vpravo dole (barva podle úrovně, klik otevře relaci, ×, samo zmizí po 9 s,
    chyby po 20 s, nejvýš 4 najednou);
  - hlášení fokusu (`focus`, `blur`, `visibilitychange`);
  - schválení se nezdvojuje (má dialog);
  - otevřená relace v okně s fokusem se nehlásí.
- **CLI:** `golem notify test` ukáže zkušební systémovou notifikaci a počká na výsledek.
- **Konfigurace `[notifications]`:** `enabled`, `toast`, `sound`, `telegram`, `min_run_s`,
  `kinds`.

## Ověření

- **Testy:**
  - `routing_dedup_and_filters`:
    - UI dostane vždy;
    - bez fokusu se pošle systémová notifikace, s fokusem ne;
    - duplicita do 60 s;
    - fokus nepodteče;
    - limit za minutu;
    - filtr druhů a vypnutí.
  - `builders`: text doběhnutí na pozadí s posledním řádkem; ukončené agentem se nehlásí;
    cron úloha.
  - `cargo test --workspace` 191/191, `clippy -D warnings` čistý, `tsc` OK.
- **Živě:**
  - `golem notify test`: systémová notifikace odešla (PowerShell skončil bez chyby).
  - Dočasný GOLEM_HOME, démon s modelem, WS klient:
    - **Selhaná záloha** (cíl je soubor, cron každou minutu): 2 min po startu přišlo do UI
      „Záloha selhala“. Bez okna s fokusem šla i systémová notifikace (bez chyby v logu).
    - **Schválení:** „Čeká na schválení – shell: python kroky.py .“ (v nové relaci bez
      názvu jen příkaz).
    - **Příkaz na pozadí:** po 20 s „Příkaz na pozadí doběhl – python kroky.py . (sh-1):
      skončil, exit code 0 po 20 s“.
    - **Konec úlohy agenta** (34 s, pak 6 s při `min_run_s = 5`): „Agent dokončil úlohu“
      s názvem relace a začátkem odpovědi.
    - **Trvalá chyba zálohy:** druhé selhání o 10 min později (08:13:57) je jen v logu,
      WS posluchač (11 min, bez fokusu) žádnou notifikaci nedostal.
    - **Kontrola aktualizací** proběhla 10 min po startu (08:12). V dočasném GOLEM_HOME není
      git, takže skončila jen chybou v logu a bez notifikace.

## Otevřené

- Systémovou notifikaci jsem na obrazovce neviděl, ověřený je jen výsledek volání WinRT. Pokud
  se neukáže, nejspíš je zapnutý režim Nerušit nebo jsou vypnuté notifikace pro Windows
  PowerShell.
- Notifikace se ukazuje pod aplikací Windows PowerShell. Vlastní AppUserModelID (ikona a název
  GOLEM) přijde s instalátorem desktopu (Tauri).
- Zvuk/TTS hlasem až s hlasovým modulem (F4).
