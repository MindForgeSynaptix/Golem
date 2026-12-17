# F2 – zálohy a obnova (15. 12. 2026)

Windows 11 Pro, RTX 4060 Laptop 8 GB. Živé ověření běželo na kopii `data/` v dočasném
`GOLEM_HOME`. Skutečná data se nezálohovala ani neobnovovala.

## Zadání

- docs/11 kap. 6:
  - „denní snapshot `data/` (SQLite backup API, LanceDB, bloby) s rotací“;
  - „obnova ze zálohy + replay event logu“.
- docs/05: „zálohování, obnova dat“, volitelně sync složky.
- docs/13: event `system.backup.done`.
- `config/golem.toml` už obsahoval `[backup] enabled, cron, keep_days`.

## Co je hotové

- **Snímek databází** (`golem-store::snapshot`):
  - Každá `*.db` v `data/` (`golem.db`, `eval/eval.db`) se kopíruje přes `VACUUM INTO`.
    - Kopie je konzistentní i za běhu démona: čte se v jedné transakci a zdroj se nemění.
    - Je to rovnocenná náhrada „SQLite backup API“ bez nové závislosti.
  - Kopie musí projít `PRAGMA integrity_check`.
  - U `golem.db` se navíc ověří celý hash řetěz eventů. Konec řetězu (`seq`, `hash`) se zapíše
    do manifestu.
- **Ostatní soubory:**
  - Kopírují se, každý s BLAKE3 a velikostí v `manifest.json`.
  - Bloby (`blobs/`, obsahově adresované a neměnné) se při shodě s minulou zálohou
    hard-linkují, takže zabírají místo jen jednou.
  - Ostatní soubory se hard-linkovat nesmí: sdílený soubor by poškození přeneslo do všech
    záloh. Test to odhalil, viz níže.
- **Co se nezálohuje:**
  - `kv-slots` – cache KV modelu, regenerovatelná, teď 47 GB;
  - `logs` – lze zapnout `include_logs`;
  - `auth.token` – tajný, démon si vytvoří nový;
  - `-wal`/`-shm`/`-journal` – jejich obsah je ve snímku;
  - samotné zálohy a odsunutá data `.pre-restore-*`.
  - LanceDB zatím neexistuje (F3). Až vznikne, zálohuje se jako soubory.
- **Bezpečný zápis:**
  - Záloha vzniká v `<id>.partial` a teprve celá se přejmenuje. Zbytky přerušených záloh se
    uklidí při příští záloze.
  - Zámek `.lock` brání dvěma zálohám naráz (démon + CLI). Zámek starší než 6 h se považuje za
    zámek spadlého procesu.
- **Rotace:** maže zálohy starší než `keep_days` (14), ale vždy nechá `keep_min` (3)
  nejnovějších. Maže jen adresáře `golem-*` s platným manifestem, nic cizího.
- **`sync_dir`:** volitelná kopie každé zálohy jinam (jiný disk, OneDrive…), se stejnou rotací.
  `golem backup list` na ni upozorní, když jsou zálohy na stejném disku jako data.
- **Plán v démonu:**
  - Démon kontroluje 2 min po startu a pak každých 10 min, jestli další termín cronu
    (`30 2 * * *`) po poslední záloze už minul.
  - Zálohu, kterou zmeškal vypnutý notebook, tak dožene po startu a nedělá jich víc.
  - Zapisuje `system.backup.done` (id, soubory, bajty, sdílené bloby, `events_seq`, trvání,
    rotace, varování) nebo `system.backup.failed`.
- **Ověření** (`golem backup verify`): kontroluje BLAKE3 každého souboru, integritu databází,
  hash řetěz a jeho shodu s manifestem.
- **Obnova** (`golem backup restore <id|latest>`):
  1. Nejdřív ověří zálohu. Odmítne ji, když běží démon.
  2. Současná data **odsune** (nemaže) do `data/.pre-restore-<čas>`. Když něco nejde odsunout
     (otevřený soubor), vrátí už odsunuté zpět a nic se nezmění.
  3. Nakopíruje zálohu. `kv-slots`, `logs` a `auth.token` zůstávají.
  4. **Replay:** eventy novější než záloha se z odsunuté `golem.db` připojí do obnoveného logu.
     - Připojí se jen tehdy, když navazují na řetěz zálohy (`seq`, `prev_hash`, hash každého
       eventu), přes nové `SqliteStore::import_events`.
     - Replay doplní audit log. Relace a úlohy zůstanou ve stavu zálohy, což výpis říká.
     - Vypnout jde přes `--no-replay`.
  5. Nakonec znovu ověří celý řetěz.
- **CLI:** `golem backup [list|now|verify [id]|restore <id> [--no-replay] [--yes]]`. Bez
  `--yes` se ptá. `verify` a `restore` vracejí při chybě kód 1.
- **Desktop:**
  - Sekce Zálohy v panelu Monitoring: poslední záloha, počet, další termín a varování u
    zálohy starší než 3 dny nebo s porušeným řetězem.
  - Tlačítko „Zálohovat teď“ posílá WS `backup_now`. Výsledek přijde všem oknům jako
    `backup_finished`.
  - Obnova je záměrně jen z příkazové řádky se zastaveným démonem.
  - `/api/monitor` a WS `monitor` nově obsahují `backup`.
- **Konfigurace** `[backup]`: `enabled`, `cron`, `keep_days`, `keep_min`, `dir` (výchozí
  `data/backups`), `sync_dir`, `include_logs`.

## Ověření

- **Testy:** `cargo test --workspace` 182/182 (2 nové). `cargo clippy --workspace
  --all-targets -D warnings` je čistý, `tsc` OK.
  - `backup_verify_restore_replay`:
    - záloha za „běhu“ (otevřená databáze): obsah bez cache, logů, tokenu a WAL, kopie do
      `sync_dir`;
    - druhá záloha sdílí blob;
    - poškozený soubor `verify` odhalí;
    - obnova s otevřenou databází selže a nic nezmění;
    - po zavření obnova odsune data, replay připojí 2 eventy, řetěz sedí;
    - další záloha odsunutá data nezahrne.
  - `due_and_rotation`: dohnání zmeškané zálohy, vypnuté zálohy, rotace s `keep_min` a to, že
    se nemaže cizí ani rozdělaný adresář.
- **Chyba nalezená testem:** v první verzi se hard-linkovaly všechny nezměněné soubory. Test
  poškodil soubor ve druhé záloze a obnova té první pak selhala na kontrole, protože soubor
  byl sdílený. Hard link je proto jen pro neměnné bloby.
- **Živě** na kopii dat (22 MB bez `kv-slots`):
  - `golem backup now`: 1 595 souborů, 9,2 MB za 3,4 s, eventy do #1215. Databáze se
    zmenšily, protože snímek vynechá WAL a volné stránky.
  - Druhá záloha: 12 blobů sdíleno. `verify`: v pořádku.
  - Démon (cron v kopii konfigurace „každou minutu“):
    - plánovaná záloha proběhla při první kontrole, 2 min po startu;
    - `/api/monitor` vrací `backup` s dalším termínem;
    - `restore` s běžícím démonem odmítne s exit 1.
  - Desktop (browser pane): sekce Zálohy a tlačítko „Zálohovat teď“ fungují. Výsledek „Záloha
    golem-20261215-235524 hotová: 1595 souborů, 9,2 MB za 3,2 s“ a údaje se obnovily.
  - Obnova nejstarší zálohy po zastavení démona:
    - odpověď „n“ obnovu zruší a nic nezmění;
    - s `--yes` se obnovilo 1 595 souborů;
    - replay připojil 3 eventy (`system.process.started` a dva `system.backup.done`), řetěz
      do #1218 je v pořádku;
    - původní data zůstala v `.pre-restore-20261215-235750`.

## Omezení a další kroky

- Obnova vyžaduje zastavený démon. Obnova za běhu (pozastavení démona přes API) by
  potřebovala řízené odpojení všech spojení k databázi.
- Prázdné adresáře se nezálohují. Démon si je vytvoří znovu.
- Zálohy nejsou šifrované. Obsahují relace a audit log, ale žádné tajné údaje (tokeny jsou
  v Credential Manageru, `auth.token` se vynechává). Do `sync_dir` v cloudu proto jen
  s vědomím, že tam jsou konverzace.
- `data/kv-slots` naroste bez úklidu (teď 47 GB). Zálohy ho vynechávají, ale potřebuje vlastní
  úklid (GC slotů) – samostatný úkol.
