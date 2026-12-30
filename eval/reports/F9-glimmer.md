# F9 – Muse Glimmer 1.5 30B na 8GB kartě (30. 12. 2026)

Stroj: RTX 4060 Laptop 8 GB, 32 GB RAM, i5-12450H, llama.cpp b13710. Modely z `oracomputing/Muse-Glimmer-1.5-30B-Ora-GGUF`
(2.5bpw 8,9 GB, 3.1bpw 10,7 GB) a předvídač `dflash` (1,9 GB), otisky souhlasí. Je to hustý model: na každý token projde celý,
takže část, která se nevejde na kartu, rozhoduje o rychlosti.

**Závěr: na 8GB kartě zůstává výchozí Qwen4.** Glimmer pracuje pečlivě, ale píše asi osmkrát pomaleji. Je na zkoušku jen v místní
nabídce modelů, do `config/downloads.toml` nepatří.

## Rychlost (tokeny za sekundu, kontext 32K, 160–300 tokenů, prázdná karta)

| Nastavení | 2.5bpw kód | 2.5bpw česky | 3.1bpw kód | 3.1bpw česky |
|---|---|---|---|---|
| běžné (zbytek počítá procesor) | 4,1 | 4,1 | – | – |
| běžné + dflash | 2,2 | nestihl limit | – | – |
| **zbytek z RAM počítá karta, na kartě co nejvíc** | 5,8 | 5,8 | – | – |
| totéž, vrstvy ručně až po okraj karty | **7,6** | **7,6** | 3,6 | 3,6 |
| totéž + dflash na kartě (5 tokenů dopředu) | 7,0 | 4,4 | **6,4** | **4,1** |

- `GGML_OP_OFFLOAD_MIN_BATCH=1` a `load_mode = "none"`: váhy z RAM si karta při každém kroku přetáhne sama. Procesor na 5 tokenů
  naráz nestačí, proto s ním dflash zdržuje.
- Pár set MiB přes okraj karty zpomalí čtení zadání z 540 na 52 tokenů za sekundu nebo běh zastaví. V Golemovi proto velikost
  volí engine (`fit`), i když tím přijde o část rychlosti.
- dflash: 12 až 65 % návrhů přijatých podle nastavení; v češtině nejhůř. Pád, který lidé hlásí na Windows, se neobjevil.

## Úlohy v Golemovi (kontext 64K, jeden pokus, `--auto-approve`)

| Úloha | ISTA | Glimmer 2.5bpw | Glimmer 3.1bpw + dflash |
|---|---|---|---|
| fix-failing-tests | ✓ 91 s | ✗* 609 s | ✗* 413 s |
| release-version | ✗ 160 s | ✗* 799 s | ✗* 570 s |
| retry-schedule | ✓ 100 s | ✓ 741 s | ✓ 585 s |
| czk-format | ✗ 150 s | ✗ limit 900 s | ✗ limit 900 s |
| formal-email | ✓ 9 s | ✓ 79 s | ✓ 95 s |
| shift-calendar | ✓ 31 s | ✓ 159 s | ✓ 131 s |
| rychlost psaní | 43 | 4,7–4,9 | 4,5–6,4 |

\* Práce je správně, chybí jen commit. Model ho poslal v jednom příkazu s `git log --format=…` a pravidlo `shell-destructive`
bralo samostatné slovo `format` jako formátování disku (opraveno 30. 12. 2026). Bez téhle chyby by obě úlohy nejspíš prošly;
znovu je Glimmer po opravě neřešil.

Šest úloh po jednom pokusu na jemné rozdíly nestačí. Volání nástrojů měly oba Glimmery bez jediného neplatného.

## Co se kvůli tomu změnilo

`[llm.main] env` a `launch.env` modelu předají enginu proměnné prostředí, jen `GGML_*` a `LLAMA_*`.
