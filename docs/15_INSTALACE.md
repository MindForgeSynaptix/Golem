# 15 – Instalace a spuštění (Windows 11, tento notebook)

## 0. Stav k 12. 12. 2026 (`python scripts/check_env.py`)

| Nástroj | Stav | Potřeba pro |
|---|---|---|
| Python 3.14 + uv 0.12 | ✅ | skripty (stdlib), uv spravuje Python 3.13 pro ML |
| Node 24 + npm | ✅ | UI |
| git, ffmpeg | ✅ | verze, média |
| NVIDIA driver 621.47, RTX 4060 8 GB | ✅ | CUDA inference |
| llama.cpp b13141 (CUDA 12.4) v `ProjectHermes/LocalAI/llamacpp` | ✅ | Qwen4 |
| stable-diffusion.cpp (Vulkan) v `LocalAI/imagegen/bin` | ✅ | obrázky |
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

`start_llm.py` čte `config/golem.toml` → `[llm.main]`, používá llama.cpp z `ProjectHermes/LocalAI/llamacpp`
(cesta v configu) a model z `model/`. Port 7701 nekoliduje s Hermes Local AI (8080–8083).
Neběží-li současně Hermes s načteným modelem (16 GB RAM nestačí na dva velké modely).

**Po sestavení Rustu (F1):** model spustí a hlídá démon – `cargo build --release`, pak
`target\release\golem-daemon.exe` (volby `--ctx 32768 --no-mmproj` pro menší RAM; Ctrl+C ukončí
démona i model). Stav: `golem status`. Agent: `golem` (TUI) nebo `golem -p "úloha"`.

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

Používá se jako samostatná aplikace (AGPL-3.0). Pro náš trenažér stačí knihovna Unsloth Core
v `python/` (kap. 4).

## 1c. Na jiném počítači (po `git clone`)

V repozitáři nejsou velké a cizí soubory. Doplň je a cesty uprav v `config/golem.toml`
(relativní ke kořeni repozitáře, u `[llm.strata] data_dir` i `~/…`):

| Co | Kam / nastavení | Bez toho |
|---|---|---|
| llama.cpp (Windows CUDA, build 13141+) | `[paths] llamacpp_dir` – výchozí `../ProjectHermes/…` je složka autora | nespustí se model |
| hlavní model a mmproj (GGUF) | `model/` podle `[llm.main]` | nespustí se model |
| embedding model (GGUF) | `model/embed/` podle `[llm.embed]` | paměť a knowledge base hledají jen fulltextem |
| stable-diffusion.cpp, sdílené skilly, skener modelů | `[paths] sdcpp_dir`, `[skills] external_dirs`, `[paths] security_scanner` | volitelné |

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
rustup component add clippy rustfmt rust-analyzer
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
uv sync --python 3.13                     # podle python/pyproject.toml (workspace)
uv run --package golem-trainer python -c "import torch; print(torch.cuda.is_available())"
```

PyTorch s CUDA se instaluje z indexu PyTorch (nastaveno v `python/pyproject.toml` →
`[tool.uv.sources]`). Unsloth a ACE-Step mají vlastní požadavky – ověřit jejich README při instalaci.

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
| F3 | bge-reranker-v2-m3 Q4_K_M GGUF | `model/rerank/` |
| F4 | Parakeet TDT 0.6B v3 (sherpa-onnx), Silero VAD, Piper cs_CZ, Kokoro | `model/voice/` |
| F4 | Z-Image Turbo nebo FLUX.2 klein (GGUF) + text encoder | `model/image/` (nebo LocalAI/imagegen/models) |
| F4 | ACE-Step 1.5 turbo 2B, Stable Audio Open Small | `model/audio/` (stahuje media worker) |

Každý nový GGUF: `python ..\ProjectHermes\LocalAI\model_security_scanner.py <soubor>`.

## 7. Struktura `data/` (vytvoří se při prvním startu, necommitovat)

```
data/golem.db  data/lance/  data/blobs/  data/kv-slots/  data/logs/  data/evolve/  data/skills-generated/
```
