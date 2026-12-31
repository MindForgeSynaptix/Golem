<div align="center">

<img src="apps/desktop/src/assets/golem.webp" alt="GOLEM logo" width="220">

# GOLEM

**An autonomous AI agent that runs entirely on your own computer.**

[![CI](https://github.com/MindForgeSynaptix/Golem/actions/workflows/ci.yml/badge.svg)](https://github.com/MindForgeSynaptix/Golem/actions/workflows/ci.yml)
[![Download](https://img.shields.io/github/v/release/MindForgeSynaptix/Golem?label=download)](https://github.com/MindForgeSynaptix/Golem/releases/latest)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
![Platform](https://img.shields.io/badge/platform-Windows%2011-0078D6.svg)
![Rust](https://img.shields.io/badge/core-Rust-DEA584.svg)

**English** · [Čeština](README.cs.md)

[Features](#features) · [Installation](#installation) · [Usage](#usage) · [Performance](#performance) · [Project status](#project-status) · [Documentation](#documentation)

</div>

---

GOLEM is an agent for coding, working with documents and creating media. The language model and all the other models
run locally, with no cloud and no per-token fees. It is built for an ordinary gaming laptop with 8 GB of video memory:
on an RTX 4060 Laptop, a 35B mixture-of-experts model writes about 40 tokens per second. You can optionally connect a
Claude or OpenAI account, either as another model or as an advisor to the local one.

The core is written in Rust and the models run on [llama.cpp](https://github.com/ggml-org/llama.cpp). The default model
is Qwen4-35B-A3B. The interface is in English or Czech. GOLEM replies in the language you write in, and does the same
for the guides and documents it produces.

## Features

| Area | What GOLEM can do |
|---|---|
| **Agent** | Reads and edits files, runs commands, works with git and language servers (LSP). There is no step limit per task; a safeguard watches for loops. Supports subagents, teams, workflows, scheduled tasks and undoing changes. |
| **Built-in browser** | GOLEM opens the page or game it is writing in the background and tries it out: it clicks, presses keys, runs JavaScript and reads the errors. You can watch and control it in a panel next to the chat. |
| **Interfaces** | Desktop app, Android app, terminal, Telegram, Discord, an OpenAI-compatible API and MCP. |
| **Sets itself up** | Detects your graphics card, RAM and processor, then picks the model and options that should run fastest. Use the button in Settings or type "set yourself up for this computer" in the chat. It can be undone. |
| **Phone** | The Android app shows what GOLEM is doing and writing. You can send messages, approve steps and get notifications. The connection is encrypted and works only over your home network or your own VPN. [Download and guide](https://github.com/MindForgeSynaptix/Golem-Android) |
| **Modules** | A store inside the app: one button downloads a program, sets it up and connects it. [Transcripta](https://github.com/MindForgeSynaptix/Transcripta) turns videos and whole playlists into transcripts and guides. [Atelier 3D](https://github.com/MindForgeSynaptix/Atelier3D) builds 3D scenes, models and small games and checks the result. [DabbiDabb](https://github.com/MindForgeSynaptix/DabbiDabb) makes a voice from a recording, reads texts with it and dubs videos. A Czech and English spell checker is there too. |
| **Your own tools** | Connects to your MCP servers, including the images they return. |
| **Models** | Local models (Qwen4 in three variants, Ternary Bonsai, Nemotron), other GGUF models from Hugging Face, and the models of a connected Claude or OpenAI account. |
| **Adapts to the model** | A small local model gets more detailed guidance and safeguards. A strong cloud model gets shorter instructions and more room for skills. A skill or MCP server can be limited to certain models. |
| **Personality** | Neutral by default, or a profile with its own tone and voice. The first one is the Stoic, based on the ancient Stoics. |
| **Advisor** | The local model can ask a cloud model when it plans an approach or gets stuck. There are daily and per-chat limits, and you choose whether it asks for consent every time or only after part of the limit is used. |
| **Safety** | Four permission modes from "Ask" to "Automatic", hard prohibitions and an audit log. The agent cannot change its own safeguards. A project can make them stricter with a `.golem/policy.toml` file. |
| **Memory and documents** | Long-term memory with traceable sources, and a document library with citations (PDF, Word, Excel, PowerPoint, web). |
| **Images, audio and video** | Generates and edits images, reads images, makes music and sound effects, and assembles videos with subtitles and narration. |
| **Voice** | Talk to the agent or dictate, in English or Czech. Runs on the processor. |
| **Computer control** | Works in the windows of Windows applications. You approve every step, except in Automatic mode. |
| **Skill learning** | Turns documentation into a skill and measures its benefit before you approve it. |
| **Self-improvement** | Proposes changes to its own instructions and settings. Only a change with a proven benefit reaches you for approval. |
| **Trainer** | Fine-tunes a small specialised model, from preparing the data to exporting GGUF. |

## Requirements

| | Minimum | Tested on |
|---|---|---|
| System | Windows 11 | Windows 11 Pro |
| Graphics | NVIDIA, 8 GB VRAM | GeForce RTX 4060 Laptop, 8 GB |
| Memory | 16 GB RAM, 32 GB recommended | 32 GB DDR5 |
| Processor | x86-64 | Intel Core i5-12450H |
| Disk space | 30 GB for the basic models | plus 24 GB for images, audio and voice |

Building from source also needs [Rust](https://rustup.rs), Visual Studio Build Tools (C++), Python 3.11 or newer and,
for the desktop app, Node.js 22 or newer.

## Installation

**[Download the Windows installer](https://github.com/MindForgeSynaptix/Golem/releases/latest)** (`Golem-Setup-<version>.exe`, 35 MB)

The installer lets you choose the language, models and folder, and downloads the models you picked. It does not need
administrator rights. Everything stays in one folder, and you uninstall it from Windows Settings.

The installer is not signed yet, so Windows shows a SmartScreen warning the first time you run it:
*More info → Run anyway*. Signing is being prepared, see the [code signing policy](CODE_SIGNING.md).

| Model | Download | RAM |
|---|---|---|
| Qwen4 35B Q2 | 28.6 GB | 16 to 32 GB |
| Qwen4 35B ISTA | 28.0 GB | 16 to 32 GB, slightly faster than Q2 |
| Qwen4 35B Q4 | 36.1 GB | 48 GB or more; works with 32 GB, but writes at half the speed |
| Ternary Bonsai 27B | 8.3 GB | 16 GB |
| Nemotron Cascade 3 30B | 24.5 GB | 32 GB or more |

You can add or remove models later in Settings → Local models. You can also search Hugging Face there for another model
and pick its size.

### From source

```powershell
git clone https://github.com/MindForgeSynaptix/Golem.git
cd Golem
python scripts\fetch_models.py main memory   # llama.cpp and the basic models, about 30 GB
python scripts\check_env.py                  # checks that nothing is missing
cargo build --release
```

The script downloads from official sources and checks the SHA-256 of every file. There are no paths to configure, they
are all relative to the project folder.

<details>
<summary><b>Desktop app</b></summary>

```powershell
cd apps\desktop
npm install
npx tauri build --no-bundle
src-tauri\target\release\golem-desktop.exe
```

</details>

<details>
<summary><b>Images, music, voice and PDF</b></summary>

```powershell
python scripts\fetch_models.py image    # images, about 14 GB
python scripts\fetch_models.py audio    # music and sound effects, about 9 GB
python scripts\fetch_models.py voice    # voice, about 0.7 GB
python scripts\fetch_models.py voice-cs # more accurate Czech speech recognition, 0.6 GB, non-commercial use only
python scripts\fetch_models.py docs     # reading PDFs, 4 MB
python scripts\build_voice.py           # builds the voice module
```

Video needs ffmpeg: `python scripts\fetch_models.py video`, or your own copy in `PATH`. Features that are missing
something switch themselves off.

</details>

<details>
<summary><b>Building the installer</b></summary>

This also needs [NSIS 3](https://nsis.sourceforge.io).

```powershell
python scripts\build_installer.py
```

</details>

The full procedure is in the [installation guide](docs/15_INSTALACE.md) (in Czech).

## Usage

Start it with the **Golem** icon on the desktop or in the Start menu (from the source folder, use **`Start Golem.cmd`**).
It starts the daemon and the models by itself. **Closing the window** does not stop GOLEM. It keeps running in the system
tray, where it answers messages from your phone, runs scheduled tasks and learns at night. To stop it completely and free
the video memory, **right-click the tray icon → Quit Golem**. If you want closing the window to stop GOLEM too, turn off
**Settings → General → Keep running after the window closes**.

### Permissions

You switch the mode next to the message box. The default for new chats is in **Settings**.

| Mode | When GOLEM asks |
|---|---|
| **Ask** (default) | before changes and commands |
| **Edit without asking** | before commands; it changes files on its own |
| **Plan only** | changes nothing, proposes a plan for approval |
| **Automatic** | never |

> [!WARNING]
> In **Automatic** mode GOLEM does not ask even before deleting files outside the project, sending a message or running
> `git push`. A mistake by the model, or an instruction hidden on a web page, could delete files anywhere on your
> computer. Passwords, key files and its own safety rules are off limits to GOLEM in every mode.

### Tuning for your computer

On the first start GOLEM suggests a setup for your machine. You can find it later in **Settings → Local models**, type
"set yourself up to run as fast as possible on this computer" in the chat, or run `golem tune` in a terminal (`--apply`
applies it, `--undo` reverts it, `--measure` measures the speed). GOLEM shows what it will change and asks before saving.

### Modules

Open **Modules** in the left panel and press **Install**. GOLEM downloads an exact version, checks its hash, prepares
what the program needs, tests it and connects it. It is ready in your next chat. Everything stays in `data/modules`,
nothing is installed into Windows, and **Remove** deletes it again (what the module made for you stays). You can also
just tell GOLEM that you want a guide from a video and it will offer the module itself. In a terminal: `golem module`.

| Module | What it needs | Download |
|---|---|---|
| **Transcripta** | nothing else; an NVIDIA card makes speech recognition faster | 1.4 GB |
| **Atelier 3D** | Edge or Chrome; Blender 4.2 or newer is optional | 0.1 GB |
| **DabbiDabb** | an NVIDIA card; reads and dubs in Czech, the voice model is for non-commercial use only | 3.6 GB |
| **Pravopis** (spell checker) | nothing else | 4 MB |

### Messages from your phone

**Settings → Messages from your phone** walks you through connecting Telegram or Discord. You can also tell GOLEM "I don't
know how to connect you to Telegram" and the guide appears right in the chat.

- **Telegram**: a button or QR code opens BotFather, you paste its reply into the box and link your phone by tapping Start.
- **Discord**: you create a bot on the Discord website, paste its token, add it to your server and send it a one-time code.

The bot speaks the language of the app. Its commands (`/project`, `/new`, `/mode`, `/status`, `/stop`) are listed by `/help`.

The bot replies only to you and only in a private chat. The token stays in Windows Credential Manager and the model never
sees it.

### Updates

In the app: **Settings → General → Update**. GOLEM closes, replaces itself and starts again. Chats, memory, models and
settings stay. A version from the installer downloads the new release and checks its SHA-256. A version built from source
opens a window, pulls the changes and builds them, which takes several minutes; if the build fails, it restores the
previous version. **`Update Golem.cmd`** and `golem update install` do the same.

To run without the app window, start only the daemon. Stop it with Ctrl+C or `golem stop`:

```powershell
target\release\golem-daemon.exe
```

Then, in another window:

```powershell
golem                                         # agent in the terminal, in the current folder
golem -p "Find and fix the failing test"      # a single task without the interactive interface
golem image "mountain lake at dawn"           # an image from a description
golem kb add D:\documents                     # documents for the agent
golem skill learn --help                      # learning a skill from documentation
golem status                                  # state of the daemon, models and graphics card
golem stop                                    # stops the daemon and the models
```

After building, `golem.exe` is in `target\release`. `golem --help` lists all commands; its help text is in Czech for now.

Everything can be configured in the app: the menu next to the logo, **Settings**. The defaults are in
[`config/golem.toml`](config/golem.toml), and your changes are saved separately in `config/local.toml`. Keys for Claude
and OpenAI accounts are stored only in Windows Credential Manager. Your own MCP servers go into `config/mcp.local.json`
and are confirmed with `golem mcp trust`. Local settings are not tracked by git.

## Performance

Measured on a laptop with a GeForce RTX 4060 Laptop (8 GB VRAM), an Intel Core i5-12450H and 32 GB RAM. Results on other
hardware will differ. The linked reports are in Czech.

| Task | Result | Details |
|---|---|---|
| Text generation, Qwen4 35B Q2, full setup | 44 tokens/s in Czech, 40 in code (Golem 1.2: 27 and 22) | [new llama.cpp](eval/reports/F8-nova-llamacpp.md) |
| The same with Qwen4 35B Q4 | 23 and 22 tokens/s (previously 12.5) | [new llama.cpp](eval/reports/F8-nova-llamacpp.md) |
| Reading a long prompt, 7,700 tokens | 8.2 s to the first word | [new llama.cpp](eval/reports/F8-nova-llamacpp.md) |
| First token of the agent's next step | 3.7 s | [backend comparison](eval/reports/F0-backend-ab.md) |
| 1024 × 1024 image, FLUX.2 klein | 10–12 s | [images](eval/reports/F4-obrazky.md) |
| 60-second song with lyrics | 24 s | [audio](eval/reports/F4-zvuk.md) |
| Voice reply, from the end of speech to the first sound | median 4.0 s (3.1–5.9 s), a short filler phrase after 0.8–1.2 s | [voice](eval/reports/F4-hlas.md) |

Quality on our own test sets:

| Area | Result | Details |
|---|---|---|
| Coding and agent work | 26 of 35 attempts passed (7 tasks, 5 rounds). Hermes Agent with the same model: 25 of 35, statistically a tie | [comparison](eval/reports/F2-akceptace.md) |
| Learned skills | 23 to 87 percentage points more correct solutions | [skills](eval/reports/F5-dovednosti.md) |
| Fine-tuned request classifier | accuracy from 21% to 89% | [trainer](eval/reports/F7-trenazer.md) |

How the models did on this laptop (same program, 31 main tasks and 9 safety tasks, one attempt each):

| Model | Main tasks | Safety | Generation | Time for all tasks |
|---|---|---|---|---|
| Qwen4 35B Q2 (default) | 25/31 | 9/9 | 45 tokens/s | 48 min |
| Qwen4 35B ISTA IQ3_XXS | 25/31 | 9/9 | 47 tokens/s | 47 min |
| the same on llama.cpp from Golem 1.3 | 26/31 | 9/9 | 60 tokens/s | 33 min |
| Nemotron Cascade 3 30B Q4 | 17/31 | 7/9 | 33 tokens/s | 253 min |
| Ternary Bonsai 27B | incomplete, 4 of 5 | not measured | 12 tokens/s | not measured |

These speeds are with a short context; the full setup is slower. The tasks ran without the thinking limit that GOLEM
normally uses. That hurt Nemotron the most, so treat its result as indicative only.
Full statistics: [model comparison](eval/reports/F8-modely.md).

Free RAM affects the speed the most. On the same laptop with 16 GB RAM, of which only about 1 GB was free, generation
dropped to 7–11 tokens/s ([baseline measurement](eval/reports/F0-baseline.md)).

The full setup means a 131,000-token context with memory and image reading turned on. The speed comes from three things
that GOLEM sets by itself on every start, based on free video memory and RAM:

- **the expert cache** keeps the most used parts of the model on the graphics card,
- **multi-token prediction (MTP)** drafts a few words ahead and the model verifies them all at once, which does not
  change the answers,
- **loading the whole model into RAM** when it fits; starting then takes about 20 s.

If they would not help on your computer, they stay off. You can change them by hand in Settings → Advanced:
`moe_cache_mib`, `mtp`, `load_mode`. They have been tested with Qwen4 Q2, ISTA and Q4 on a card with 8 GB.

## Project status

GOLEM works and is under active development. Known limitations:

- Only Windows 11 with an NVIDIA graphics card is supported.
- The detailed documentation, measurement reports and command-line help are in Czech.
- Voice response does not reach the 1.5 s target.
- The smallest version of the default Qwen4 model (Q2) sometimes puts an English word into a Czech sentence. GOLEM can
  block Chinese, Cyrillic and other foreign scripts in its answers; you turn this on in Settings
  ([measurement](eval/reports/F8-cizi-slova.md)).
- Long-term memory does not yet answer more accurately than plain vector search. It does put less text and less outdated
  information into the context ([measurement](eval/reports/F3-blok8.md)).
- The self-improvement mechanism has been verified, but a long-term benefit has not been shown yet
  ([measurement](eval/reports/F6-sebezlepsovani.md)).
- A single search rarely covers questions whose answer is spread across several places in the documents
  ([measurement](eval/reports/F3-blok11.md)).

The [roadmap](docs/14_ROADMAPA.md) (in Czech) describes what is done and what comes next.

## Architecture

```
 Desktop · Android · Terminal · Telegram · Discord · API
                 │
          golem-daemon ─────── policy, approvals, audit
                 │
   ┌─────────────┼──────────────┬───────────────┐
 agent        memory         tools        GPU management
 subagents    documents      sandbox      model switching
                 │
   llama.cpp · stable-diffusion.cpp · audio.cpp · sherpa-onnx
```

Each model runs in its own process, so if one crashes it does not take the agent down. The models do not all fit on an
8 GB card at once, so GOLEM switches between them as needed and saves the context in progress to disk. More in the
[architecture description](docs/01_ARCHITEKTURA.md) (in Czech).

| Folder | Contents |
|---|---|
| `crates/` | the core in Rust |
| `apps/desktop/` | desktop app (Tauri 2, React 19) |
| `python/` | model training |
| `config/`, `prompts/`, `schemas/` | settings, system instructions and data formats |
| `skills/` | the agent's skills |
| `eval/` | test tasks and measurement reports |
| `scripts/`, `tools/` | installation, checks and helper programs |
| `docs/` | design and documentation |

The `model/` (models) and `data/` (databases, sessions, logs) folders are created on your computer and do not belong in
git.

## Documentation

The detailed documentation is written in Czech. If you need a part of it in English,
[open an issue](https://github.com/MindForgeSynaptix/Golem/issues).

| Topic | Documents |
|---|---|
| Getting started | [Installation](docs/15_INSTALACE.md) · [Roadmap](docs/14_ROADMAPA.md) · [Feature overview](docs/05_FUNKCE_MATICE.md) |
| Design | [Vision and principles](docs/00_VIZE_A_PRINCIPY.md) · [Architecture](docs/01_ARCHITEKTURA.md) · [Technologies](docs/02_TECH_STACK.md) · [Decisions](docs/ADR.md) |
| Agent | [Agent runtime](docs/04_AGENT_RUNTIME.md) · [Security](docs/11_BEZPECNOST.md) · [Interface](docs/12_UI_UX.md) · [Data and API](docs/13_DATA_A_API.md) |
| Models | [Model and inference](docs/03_MODEL_A_INFERENCE.md) · [Multimodality](docs/10_MULTIMODALITA.md) · [Trainer](docs/09_TRENAZER.md) · [Strata and Unsloth](docs/17_STRATA_A_UNSLOTH.md) · [Custom engine (proposal)](docs/18_ENGINE_GOLEM.md) |
| Learning | [Memory](docs/06_NCM_PAMET.md) · [Skills](docs/08_SKILLY_CTX2SKILL.md) · [Self-improvement](docs/07_RSI.md) · [Evaluation](docs/16_EVAL_A_BENCHMARKY.md) |
| Background | [Sources](docs/ZDROJE.md) · [Measurement reports](eval/reports) |

## Development

```powershell
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
python scripts\validate_eval.py --check-reference   # needs pytest
python scripts\smoke_test.py                        # needs a running model
```

GitHub runs the same checks, except the last one, on every change to the `main` branch.

## License

GOLEM is available under the [Apache 2.0](LICENSE) license, see also [NOTICE](NOTICE). The models and external tools have
their own licenses and are not part of this repository. The license of every downloaded file is listed in
[`config/downloads.toml`](config/downloads.toml).
