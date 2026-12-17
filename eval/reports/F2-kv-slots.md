# F2 – úklid KV slotů relací (16. 12. 2026)

## Problém

- llama-server ukládá po každém tahu KV cache relace do `data/kv-slots/<id relace>.bin`
  (`--slot-save-path`, docs/04 kap. 13 „Po každém běhu se relace uloží … i s KV slotem“).
- Jeden soubor má 0,3–2 GB podle délky kontextu (q8_0 KV, kontext až 64K).
- Nic je nemazalo. Za dva dny vývoje F2 tak vzniklo 76 souborů, 46,4 GB:
  - 59 navázaných na relace v `golem.db`;
  - 17 bez relace – testovací GOLEM_HOME sdílely stejný llama-server.

Slot je jen cache. Když chybí, `--resume` (CLI, TUI) i desktop relaci otevřou a první tah
přepočítá historii (prefill). CLI a TUI to dosud hlásily varováním.

## Co je hotové

- **`golem-app::kvslots`:**
  - `scan` načte sloty (`*.bin`, nejnovější první) a připojí k nim relaci z `golem.db`.
  - `plan` je čistá funkce, která rozhodne, co smazat:
    1. bez relace a starší než 1 h, aby se nesmazal slot relace, která se právě ukládá;
    2. starší než `max_age_days` (14);
    3. nad `max_total_gb` (20) se maže od nejstaršího.
    - `keep_recent` (3) nejnovějších se nesmaže nikdy, ani nad limitem.
  - `execute` smaže soubory. Soubor, který zrovna drží llama-server, se přeskočí a přijde na
    řadu příště.
  - U relací se odkaz vynuluje (`SqliteStore::clear_kv_slots`), takže pozdější `--resume`
    nevaruje a rovnou přepočítá.
  - Jiné soubory než `*.bin` se nemažou.
- **Démon:**
  - Uklízí 5 min po startu a pak každou hodinu.
  - Když něco smaže nebo narazí na chybu, zapíše event `system.kv_slots.gc` (smazáno,
    uvolněno, zbývá, vynulované relace, chyby).
- **CLI:**
  - `golem kv` vypíše sloty s relací, velikostí, stářím a tím, co by úklid smazal a proč.
  - `golem kv gc [--dry-run] [--yes]` uklízí. Bez `--yes` se ptá.
- **Monitoring:**
  - Snímek (`/api/monitor`, WS `monitor`) má `kv_slots{count, bytes, limit_bytes, gc}`.
  - `golem monitor` má řádek „Disk“.
  - Desktop ukazuje řádek v sekci Zálohy, nad limitem s ▲.
- **Konfigurace** `[kv_slots]`: `gc`, `max_total_gb`, `max_age_days`, `keep_recent`. Adresář
  je `llm.main.slot_save_path`.

## Ověření

- **Testy:** `cargo test --workspace` 184/184 (2 nové). `clippy -D warnings` je čistý, `tsc`
  OK.
  - `plan_rules`:
    - pořadí pravidel a ochrana nejnovějších i nad limitem;
    - hodinová ochrana osiřelých slotů;
    - vypnutý limit stáří (`max_age_days = 0`).
  - `gc_deletes_and_clears_sessions`: skutečné soubory a relace v SQLite. Smaže se nejstarší
    nad limitem, odkaz v relaci se vynuluje, `notes.txt` zůstane, `usage` sedí.
- **Živě, jen čtení skutečných dat** (`golem kv`, `golem kv gc --dry-run`): 76 souborů,
  46,4 GB. Úklid by smazal 45 souborů a uvolnil 26,9 GB:
  - 17 bez relace;
  - zbytek nad limit od nejstarších (testovací relace z 14.–15. 12.).
- **Živě s mazáním** na dočasném GOLEM_HOME s falešnými sloty:
  - odpověď „n“ úklid zruší (exit 1, nic nesmazáno);
  - `--yes` smaže 3 sloty (2 h, 3 h a 20 dní staré, bez relace);
  - nejnovější slot a `readme.txt` zůstanou;
  - `golem monitor` a `--json` ukazují nový stav.
- Smyčku v démonu jsem živě nečekal (5 min). Volá stejnou funkci `gc_recorded` jako test.

## Poznámky

- Při prvním startu démona po této změně úklid smaže skutečné sloty nad limitem (dnes
  ~27 GB). Relace zůstanou, jen se při `--resume` přepočítají.
- Limit 20 GB odpovídá asi 15–30 relacím. Zvýšit nebo vypnout jde v `[kv_slots]`.
