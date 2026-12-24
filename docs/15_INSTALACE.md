# 15 – Instalace a spuštění (Windows 11)

## 0. Testovací notebook, stav k 12. 12. 2026 (`python scripts/check_env.py`)

| Nástroj | Stav | Potřeba pro |
|---|---|---|
| Python 3.14 + uv 0.12 | ✅ | skripty (stdlib), uv spravuje Python 3.13 pro ML |
| Node 24 + npm | ✅ | UI |
| git, ffmpeg | ✅ | verze, média |
| NVIDIA driver 621.47, RTX 4060 8 GB | ✅ | CUDA inference |
| llama.cpp b13141 (CUDA 12.4) v `model/bin/llamacpp` | ✅ | Qwen4 |
| Rust (rustup, cargo) | ✅ 1.100.1 (14. 12. 2026) | jádro – **F1** |
| MSVC Build Tools 2022 (C++) | ✅ | Rust na Windows, Tauri |
| pnpm | ❌ | UI – F2 |
| CMake, LLVM/clang, protoc | ❌ | některé crates (whisper-rs, lancedb) – F3/F4 |
| CUDA Toolkit (nvcc) | ❌ | jen pro vlastní build CUDA crates; předkompilované binárky ho nepotřebují |
| Docker / WSL | ❌ | nepotřeba (sandbox přes Windows API), volitelné |

## 1. Hned teď (bez instalace)

```powershell
python scripts\check_env.py
python scripts\start_llm.py              # Ctrl+C ukončí; --ctx 16384 pro rychlejší test s menší RAM
python scripts\smoke_test.py             # v druhém okně
python scripts\smoke_test.py --bench     # + měření prefill/generování
```

`start_llm.py` čte `config/golem.toml` → `[llm.main]`, používá llama.cpp z `model/bin/llamacpp`
(cesta v configu) a model z `model/`. Port 7701 nekoliduje s Hermes Local AI (8080–8083).
Neběží-li současně Hermes s načteným modelem (16 GB RAM nestačí na dva velké modely).

**Po sestavení Rustu (F1):** model spustí a hlídá démon – `cargo build --release`, pak
`target\release\golem-daemon.exe` (volby `--ctx 32768 --no-mmproj` pro menší RAM; Ctrl+C ukončí
démona i model). Stav: `golem status`. Agent: `golem` (TUI) nebo `golem -p "úloha"`.
I s oknem aplikace na dvojklik: `Spustit Golem.cmd` a `Vypnout Golem.cmd`; výpis démona je pak v `data/logs/golem-daemon.log`.

## 1a. Strata – druhý inferenční backend (F0, A/B benchmark)

Proč a co od ní čekat: [17_STRATA_A_UNSLOTH.md](17_STRATA_A_UNSLOTH.md). Bezpečný postup
(instalátor je vzdálený skript – nespouštět naslepo):

```powershell
# 1+2) skript stáhne install.ps1 v0.2.31, ověří SHA-256 proti zkontrolované verzi a spustí ho
#      (bez admin práv; data do %USERPROFILE%\Strata). Nová verze = přečíst install.ps1 a změnit pin.
powershell -ExecutionPolicy Bypass -File scripts\install_strata.ps1
# 3) nové okno terminálu, pak jen plán – nic nestahuje
strata launch --plan --family qwen4-35b-a3b --model Compact
```

- **Nainstalováno 14. 12. 2026:** Terminal 0.1.80 v `%USERPROFILE%\Strata`, engine `strata-q4-lite` 0.1.79
  (CUDA 13) v `%LOCALAPPDATA%\Strata\components`. Compact v3 = 15,3 GB + vlastní PLE tabulka (celkem ~27 GB,
  při ~1,5 MB/s několik hodin). Náš UD-Q2_K_XL Strata odmítá; naši PLE tabulku znovu použije jen
  u GGUF buildů Unsloth (UD-IQ3_XXS – stačí stáhnout 17,2 GB páteře).
- Před startem zavřít Hermes Local AI a paměťově náročné aplikace (16 GB RAM).
- Start pro GOLEM: `python scripts/start_llm.py --backend strata` (příkaz viz docs/03 kap. 3a).

## 1b. Unsloth Desktop – volitelně (referenční trénink v UI)

```powershell
winget install --id UnslothAI.Unsloth -e
```

Je to nepovinná samostatná aplikace (AGPL-3.0). Trenažér GOLEMa ji nepotřebuje, stačí mu `python/` (kap. 4).

## 1b2. Instalátor

`Golem-Setup-<verze>.exe` sestaví `python scripts/build_installer.py` (NSIS 3, předpis `installer/golem.nsi`). Obsahuje
jen programy a nastavení, asi 40 MB. Modely, llama.cpp a další programy stáhne při instalaci `golem models install`
podle `config/downloads.toml`, s kontrolou SHA-256 a navázáním po přerušení.

- Instaluje se bez práv správce, výchozí složka je `%LOCALAPPDATA%\Programs\Golem`. Modely jsou v podsložce `model`,
  chaty a paměť v `data`, změněné nastavení v `config/local.toml`.
- Nová verze se instaluje do stejné složky přes starou; modely, data a nastavení zůstanou.
- Odinstalace se zeptá zvlášť na modely a zvlášť na chaty a paměť. Obojí ve výchozím stavu nechává.
- Bez obrazovky: `Golem-Setup.exe /S /LANG=cs /GROUPS="qwen4-q2 memory" /D=D:\Golem` (`/GROUPS=none` nestahuje nic).
- Dvě kopie Golema naráz (třeba nainstalovaná a z repozitáře) neběží, dělí se o port 7700.

## 1c. Na jiném počítači (po `git clone`)

Potřebuješ Windows 11, Rust, Build Tools (kap. 2), Python 3.11+ a kartu NVIDIA s 8 GB. V repozitáři nejsou
velké soubory. Stáhne je skript z oficiálních zdrojů a ověří otisky, nic v configu se měnit nemusí:

```powershell
python scripts\fetch_models.py main memory
```

| Co | Kam | Bez toho |
|---|---|---|
| llama.cpp (Windows, CUDA 12.4), hlavní model a mmproj: skupina `main`, 29 GB | `model/bin/llamacpp`, `model/Q2`, `model/` | nespustí se model |
| embedding a reranker: skupina `memory`, 1 GB | `model/embed`, `model/rerank` | paměť a knowledge base hledají jen fulltextem |
| další složky se skilly | `[skills] external_dirs` | volitelné |
| obrázky, hlas, hudba, PDF | kap. 6 | příslušné nástroje jsou vypnuté |

`python scripts\check_env.py` vypíše, co chybí.

## 2. Vývojové prostředí pro F1 (Rust jádro)

```powershell
winget install --id Rustlang.Rustup -e
```

MSVC Build Tools 2022 jsou už nainstalované (kontroluje `check_env.py`); na jiném PC:
`winget install --id Microsoft.VisualStudio.2022.BuildTools -e --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"`.

Po instalaci nové okno terminálu:

```powershell
rustup default stable
rustup component add clippy rustfmt rust-analyzer rust-src
cargo install cargo-nextest cargo-deny just
cargo check --workspace
```

## 3. UI (F2)

```powershell
npm install -g pnpm
cargo install tauri-cli --version "^2"
```

Desktop aplikace se založí ve F2: `pnpm create tauri-app apps/desktop` (React + TypeScript),
pak se napojí na crates workspace.

## 4. Python pro ML workery (F4/F7)

```powershell
uv python install 3.13
cd python
uv sync --python 3.13 --package golem-trainer --extra ml   # stáhne asi 3 GB
.venv/Scripts/python.exe -c "import torch; print(torch.cuda.is_available())"
cd ..
python scripts/fetch_models.py trainer    # převod do GGUF (skripty llama.cpp)
golem train                               # přehled specialistů
```

PyTorch s CUDA se instaluje z indexu PyTorch (nastaveno v `python/pyproject.toml` →
`[tool.uv.sources]`). Python a cache mohou zůstat v projektu: `UV_PYTHON_INSTALL_DIR` a `UV_CACHE_DIR` pod `data/cache/`.
První trénink stáhne základní model do `model/hf/` (Qwen3-0.6B 1,5 GB).

## 5. Nativní knihovny (F3/F4, až budou potřeba)

```powershell
winget install --id Kitware.CMake -e
winget install --id LLVM.LLVM -e
winget install --id Google.Protobuf -e
```

## 6. Modely navíc (stáhnout až ve fázi, která je potřebuje)

| Fáze | Model | Kam |
|---|---|---|
| F3 | embedding: `Qwen3-Embedding-0.6B-Q8_0.gguf` z repa Qwen/Qwen3-Embedding-0.6B-GGUF (639 MB, SHA-256 06507c7b…c3e439) | `model/embed/` |
| F3 | reranker knowledge base (bez něj hledání jen hůř řadí): `bge-reranker-v2-m3-Q4_K_M.gguf` z repa gpustack/bge-reranker-v2-m3-GGUF (438 MB, SHA-256 e186a244…8b3673) | `model/rerank/` |
| F4 | obrázky, hlas, hudba a efekty, čtečka PDF | stáhne je skript, viz níž |

**Média (F4).** Seznam souborů s adresami, otisky a licencemi je v `config/downloads.toml`; skript stahuje jen
z oficiálních zdrojů, naváže přerušené stahování a ověří SHA-256:

```powershell
python scripts\fetch_models.py --list        # jen vypsat, co se stáhne
python scripts\fetch_models.py image         # obrázky, ~14 GB
python scripts\fetch_models.py audio         # hudba a efekty, ~9 GB
python scripts\fetch_models.py voice         # hlas, ~0,7 GB
python scripts\fetch_models.py docs          # čtečka PDF, 4 MB
python scripts\build_voice.py                # sestaví golem-voice
cargo build --release                        # vedle golem.exe vznikne i golem-doc a golem-screen
```

Video potřebuje ffmpeg v PATH (`winget install --id Gyan.FFmpeg -e`), 3D modely nainstalovaný Blender.
Co chybí, to se v aplikaci vypne a panel Konektory napíše proč.

GGUF odjinud než ze seznamu ber jen z oficiálního repozitáře a ověř SHA-256.

## 7. Struktura `data/` (vytvoří se při prvním startu, necommitovat)

```
data/golem.db  data/lance/  data/blobs/  data/kv-slots/  data/logs/  data/evolve/  data/skills-generated/
```
