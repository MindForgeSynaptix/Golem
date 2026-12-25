# GOLEM Desktop (Tauri 2 + React 19) – UI v1 (F2)

Okno nad démonem: projekty a relace (i větve), chat se streamovanou odpovědí v Markdownu,
kroky agenta na jedné stopě (přemýšlení, nástroje s argumenty a výstupem), schvalování akcí
(klávesy **A** jednou / **S** v relaci / **N** zamítnout), schválení plánu z režimu *Jen plán*,
přepínání režimu a stavový řádek (spojení, kontext, tok/s). Esc zastaví běh.

Veškerou práci dělá démon – aplikace jen mluví s `ws://127.0.0.1:7700/ws` (protokol
v `crates/golem-server/src/hub.rs`, autentizace tokenem z `data/auth.token`, který démon
vytvoří při startu). Tauri obal (`src-tauri`) má jediný příkaz `connection`: přečte
`config/golem.toml` a token; UI nemá přístup k souborům ani shellu.

## Spuštění

```powershell
target\release\golem-daemon.exe            # démon (v kořeni GOLEMu); model zvlášť: python scripts/start_llm.py --detach
cd apps\desktop
npm install
npx tauri dev                                # okno + Vite s HMR
```

Jen v prohlížeči (bez Tauri): `npm run dev` a otevřít http://127.0.0.1:1420 – vývojový server
předá token sám (`/__golem/connection`, poslouchá jen na 127.0.0.1).

Sestavení: `npx tauri build --no-bundle` → `src-tauri/target/release/golem-desktop.exe`
(instalátor NSIS: `npx tauri build`, Tauri si stáhne NSIS). Kořen GOLEMu hledá program
v `GOLEM_HOME`, jinak v nadřazených složkách svého umístění (`config/golem.toml`).

## Výkon

Seznam zpráv je virtualizovaný (`@tanstack/react-virtual`), Markdown se při streamování
parsuje po blocích (hotové bloky jsou memoizované) a eventy se slévají do jedné aktualizace
na snímek. Test: `http://127.0.0.1:1420/?demo=2000` a v konzoli `await golemPerf()`
(výsledky v `eval/reports/F2-desktop.md`).

Stránka aplikace pro Android je `mobile.html` a `src/mobile` ([Golem-Android](https://github.com/MindForgeSynaptix/Golem-Android)).

Rozložení a principy: [docs/12_UI_UX.md](../../docs/12_UI_UX.md).
