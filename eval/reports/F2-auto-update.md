# F2 – auto-update (16. 12. 2026)

## Co roadmapa chtěla

docs/14 F2: „auto-update“. GOLEM má vědět, že je nová verze jeho samotného nebo llama.cpp, a
nabídnout ji. Nic se nesmí vyměnit samo: nový build llama.cpp může změnit chování modelu a
pin `[paths] llamacpp_dir` je ověřený A/B testem (ADR-003, docs/03).

## Jak vypadají vydání llama.cpp (12/2026)

- Binárky mají jen průběžné buildy `bNNNNN`. GitHub je značí jako prerelease, vychází jich
  desítky denně (nejnovější b13358) a jen ony mají u assetů `digest: sha256:…`.
- `/releases/latest` je stabilní `v1.1.1` bez binárek.
- Pro Windows se stahují dva zipy, dohromady 743 MB:
  - `llama-bNNNNN-bin-win-cuda-12.4-x64.zip` (~388 MB);
  - `cudart-llama-bin-win-cuda-12.4-x64.zip` (~391 MB).
- Nainstalovaný je build 13141 (`llama-server --version`) v
  `../ProjectHermes/LocalAI/llamacpp`.

## Co je hotové

- **`golem-app::update`:**
  - **GOLEM** (`golem_status`):
    - `git fetch`, pak `rev-list --left-right --count HEAD...origin/main`;
    - nové commity (log) a neuložené změny (`status --porcelain`).
  - **llama.cpp:**
    - nainstalovaný build z `--version`;
    - nejnovější build mezi `releases?per_page=30` a stabilní verze.
    - Rozdíl se hlásí až od `notify_build_gap` buildů (300), jinak by to hlásilo každý den.
  - **Stav** v `data/update.json` (`checked_at`, poslední novinky):
    - `check_and_record` vrátí novinku jen jednou;
    - u llama.cpp jednou za nainstalovaný build.
  - **`install_llama`:**
    - vyžaduje hlavní zip a SHA-256 digest u každého assetu, jinak odmítne;
    - stahuje do `data/llama.cpp/<tag>.partial` a ověří SHA-256;
    - rozbalí systémovým `tar.exe` (bsdtar);
    - zkontroluje, že `llama-server --version` běží, a teprve pak přejmenuje na
      `data/llama.cpp/<tag>`.
    - **Pin nemění.** Přepnutí je ruční: zastavit démona, upravit `llamacpp_dir`, spustit
      `smoke_test.py` a A/B (`scripts/ab_bench.py`).
- **Démon:** kontrola 10 min po startu, pak každou hodinu, jestli uplynul `interval_h` (24 h).
  Novinka znamená event `system.update.available` a notifikaci „Jsou k dispozici
  aktualizace“. Nic se nestahuje.
- **CLI:**
  - `golem update` (`check`): stav GOLEMu, llama.cpp a stabilní verze.
  - `golem update llama [--tag bNNNNN] [--yes]`: ukáže velikost stahování, zeptá se,
    nainstaluje a vypíše kroky pro přepnutí.
- **Monitoring:** snímek má `update{checked_at, summary, golem_behind, llama{installed,
  latest, behind}}`.
- **Konfigurace `[update]`:** `check`, `interval_h`, `llama_repo`, `llama_asset`
  (`win-cuda-12.4-x64`), `api_base`, `notify_build_gap`, `git_remote`, `git_branch`.
- **Závislost:** `sha2` (už v `Cargo.lock` jako tranzitivní).

## Ověření

- **Testy:**
  - `versions_and_assets`: parsování `--version`, tagy `bNNNNN`, výběr assetů platformy,
    klíč novinek.
  - `install_verifies_checksum` (mock GitHub na axum):
    - bez digestu odmítne;
    - špatný digest skončí chybou „nesedí“;
    - dobrý digest, ale zip bez `llama-server`, skončí chybou „nespustil“ a nic nezůstane.
- **Živě** (`golem update`):
  - „GOLEM aktuální (main 879aa4a, neuložené změny)“;
  - llama.cpp: nový build 13358 proti nainstalovanému 13141, 217 buildů pozadu. To je pod
    hranicí 300, takže bez notifikace.
  - Stabilní verze v1.1.1; `data/update.json` se zapsal.
- **Živě instalace:** `golem update llama` ukázal 743 MB a odpověď „n“ ho zrušila. Nic se
  nestáhlo, `data/llama.cpp` nevznikl. Skutečné stažení jsem nespouštěl, protože vyžaduje
  tvůj souhlas.
- **Smyčka démonu:** spustila se v dočasném GOLEM_HOME (bez gitu, tedy jen chyba v logu).
  Notifikaci novinky naživo vidět nebylo, protože llama.cpp je pod hranicí.

## Otevřené

- Desktop zatím aktualizace neukazuje, jen snímek monitoringu, notifikace a CLI.
- Samotný GOLEM se neaktualizuje sám (`git pull` a build). Je to vývojový repozitář
  s neuloženými změnami, `golem update` jen hlásí stav.
