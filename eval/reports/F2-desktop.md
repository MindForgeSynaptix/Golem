# F2 – desktop UI v1 (15. 12. 2026)

Windows 11 Pro, RTX 4060 8 GB; Qwen4-35B-A3B UD-Q2_K_XL na llama.cpp (kontext 64K).
Tauri 2.13 (WebView2), React 19.3, Tailwind 4.3, Vite 7.3.

## Co je hotové

docs/12 + docs/13 kap. 3: desktopová aplikace nad démonem, komunikace přes `WS /ws`.

### Démon: hub relací (`crates/golem-server/src/hub.rs`)

- **Sdílené jádro** `crates/golem-app`: načtení prostředí, runtime a práce s relacemi
  (otevření, uložení, obnova KV slotu). Kód se přesunul z golem-cli, CLI ho používá taky.
  Démon a terminál tak běží nad stejným kódem.
- **Protokol** (JSON, `type` ve snake_case):
  - Klient posílá `list_projects`, `list_sessions`, `open_session` (bez id = nová relace),
    `send_message`, `set_mode`, `cancel`, `approve`, `approve_plan`.
  - Démon posílá `hello`, `projects`, `sessions`, `session`, `event` (eventy runtime
    z busu), `approval_request`/`approval_resolved`, `run_started`/`run_finished`, `error`.
  - Neznámý příkaz je chyba.
- **Jeden běh naráz** (jedno GPU, slot 0). Když slot drží jiná relace, běh před startem
  obnoví KV své relace a po konci ji uloží i s KV. Runtime (policy, nástroje, hooky, MCP)
  se drží zvlášť pro každý projekt; model se připojuje líně, takže démon může startovat
  bez llama-serveru.
- **Režimy z UI**: `ask`, `accept-edits`, `plan`, `auto`. `sandbox-yolo` z UI zvolit nejde,
  je to vědomá volba jen z příkazové řádky.
- **Schvalování**: žádost dostanou všechny připojené klienty. Bez připojeného UI se akce
  zamítne (jako headless bez terminálu), bez odpovědi do 10 min taky. „Povolit v této
  relaci“ si pamatuje dvojici nástroj + příkaz/cesta.
- **Obnova po výpadku klienta**:
  - Nově připojený klient dostane po `hello` i čekající žádosti o schválení.
  - Otevření běžící relace vrátí stav před během a k němu `live_events`, tedy eventy běhu
    od začátku. Souvislé delty textu se slučují do jedné.
  - Zastavený běh zneplatní svoje žádosti o schválení.
- **Autentizace**:
  - Token je `data/auth.token`: 32 bajtů z `getrandom`, zapsaných hexadecimálně. Vytvoří ho
    démon při startu; leží ve složce `data/`, kterou git ignoruje.
  - Klient ho posílá jako `Authorization: Bearer` nebo `?token=`. Porovnání probíhá
    v konstantním čase.
  - Bez tokenu nebo se špatným tokenem vrací `/ws` i `/api/*` kód 401. `/health` a `/status`
    zůstávají veřejné, jen na 127.0.0.1.

### Aplikace (`apps/desktop`)

- **Rozložení**:
  - Vlevo projekty (ze záznamů relací nebo zadané cesty) a relace jako strom s větvemi.
  - Uprostřed chat a pole zprávy.
  - Dole stavový řádek: spojení, režim, kontext (obsazeno z okna), tok/s, stav agenta.
  - Pod 760 px se panel vysouvá.
- **Odpověď agenta = jedna „stopa“**: svislá linka s uzly pro přemýšlení (sbalené, s počtem
  znaků), nástroje (argumenty a výstup po rozkliknutí, doba, stav ok/chyba/zamítnuto)
  a text (Markdown s GFM tabulkami). Jediný nevyžádaný pohyb je „dech“ uzlu, na kterém agent
  právě pracuje; s `prefers-reduced-motion` je vypnutý.
- **Schvalovací dialog**: nástroj, riziko, pravidlo policy a celý příkaz nebo obsah. Klávesy
  A (jednou), S (v relaci), N/Esc (zamítnout) se zachytí dřív, než dojdou do pole zprávy.
- **Režim „Jen plán“**: po plánu lišta „Provést, úpravy bez ptaní / Provést, každou změnu
  potvrdím / Napíšu připomínky“, tedy `approve_plan` se stejným pokynem jako TUI
  (`plan::approved_message`). V historii se pokyn zobrazí jako „✓ Plán schválen“.
- **Další chování**:
  - Esc zastaví běh, UI pak oznámí, že se rozpracovaná odpověď neuložila.
  - Po výpadku se klient znovu připojí (1, 2, 4… s, nejvýš 30 s).
  - Pamatuje si poslední projekt a relaci.
- **Vzhled**:
  - Paleta „říční jíl a měděnka“: tmavá hnědošedá hlína místo černé, pergamenový text,
    měděnka pro agenta a fokus, mosaz pro to, co čeká na člověka, rumělka pro chyby.
  - Písma ze systému Windows: Bahnschrift na nadpisy, Segoe UI Variable na text, Cascadia
    na kód. Nic se nestahuje.
- **Tauri obal** (`src-tauri`, samostatný crate mimo workspace jádra):
  - Jediný příkaz `connection` přečte `[server]` z `config/golem.toml` a token. Kořen
    GOLEMu hledá podle `GOLEM_HOME` nebo `config/golem.toml` v nadřazených složkách.
  - Capability má jen `core:default`: UI nemá přístup k souborům ani shellu.
  - CSP povoluje jen vlastní obsah a `ws://127.0.0.1`.
- **Prohlížeč bez Tauri** (vývoj): vývojový server předá token přes `/__golem/connection`
  a poslouchá jen na 127.0.0.1.

## Ověření

| Test | Výsledek |
|---|---|
| `cargo test --workspace` | 153/153 ✅ (+ protokol `approve_plan`), clippy `-D warnings` čistý¹ |
| `tsc -b`, `vite build` | ✅ (JS 460 kB, gzip 142 kB) |
| WS klient (Node), špatný/žádný token | 401 / 401 ✅ |
| WS: nová relace → úkol se zápisem v `ask` → `approval_request` → „once“ | soubor vytvořen, 2 tahy, 33 s ✅ |
| WS: seznam relací projektu, znovuotevření relace | historie user/assistant/tool/assistant ✅ |
| UI (prohlížeč): úkol → schválení A, pak S → hotovo | stream, kroky, tok/s 24 ✅ |
| UI: obnovení stránky uprostřed čekání na schválení | žádost se vrátí, stopa běhu přehrána (`read` ok, `write` čeká) ✅ |
| UI: režim „Jen plán“ → plán → „Provést, úpravy bez ptaní“ | režim `accept-edits`, plán proveden bez dotazů (4 body abecedně) ✅ |
| UI: Esc během běhu | běh zastaven, relace uložena ✅ |
| Desktop (Tauri, WebView2): `connection` | `ws://127.0.0.1:7700/ws`, token 64 znaků, 21 projektů ✅ |
| `npx tauri build --no-bundle` → `golem-desktop.exe` (6,5 MB) | UI ze zabudovaných souborů (`tauri.localhost`), spojení přes CSP ✅ |

¹ cargo hlásí „unused dependency“ jen u starších kostrových crates (evolve, media, skills,
trainer); nově ho hlásí nový toolchain a s tímto blokem to nesouvisí.

### Výkon (akceptace F2: „UI 60 fps při 2 000 zprávách“)

Měřeno ve WebView2 okna aplikace, vývojový build se StrictMode (horší případ) a produkční build.
Monitor má 165 Hz; prázdná smyčka `requestAnimationFrame` dala 166 fps.

| Scénář | fps | p95 snímku | nejhorší |
|---|---|---|---|
| 2 000 zpráv (1 000 položek), plynulé rolování celou relací za 6 s | **165** | 6,2 ms | 6,8 ms |
| stream do dlouhé relace, 3 delty/snímek, střídání přemýšlení a textu | ≈ 140 | 12,2 ms | 12,4 ms |
| stream jedné odpovědi až do 11 362 znaků, 4 delty/snímek | ≈ 165 | 6,3 ms | 6,8 ms |
| **produkční build**: 2 000 zpráv, rolování | **165** | 6,3 ms | 6,7 ms |

Virtualizace vykresluje 9 položek z 1 000. První verze streamu dávala v průměru 21,7 ms
(p95 42 ms), protože react-markdown parsoval při každé deltě celou odpověď. Oprava:

- Markdown se dělí na bloky u prázdných řádků mimo bloky kódu; hotové bloky jsou memoizované
  a znovu se parsuje jen ten poslední.
- Eventy se slévají do jedné aktualizace na snímek.

## Nalezené a opravené chyby

Všechny se našly až při živém průchodu, ne v testech:

1. **Dvojité zprávy a nástroje**: React StrictMode spouští efekt dvakrát, takže vznikla dvě
   WebSocket spojení. Teď se otevírá jen jedno a přidání kroku nástroje je idempotentní.
2. **Otevření běžící relace viselo**: běh drží zámek relace. Pohled teď použije snímek
   z doby před během a `live_events`.
3. **Čekající schválení se ztratilo** po obnovení stránky. Teď se pošle po `hello`.
4. **„Agent pracuje“ zůstalo po konci běhu**: záznam o běhu se mazal až po `run_finished`.
   Teď se uvolní před ním.
5. **Po schválení plánu UI hlásilo „neběží“**: pohled relace se počítal před spuštěním běhu.
6. **Klávesy dialogu** (a, s) se propsaly do pole zprávy. Teď se zachytí s `preventDefault`.
7. **Vite padal** při sestavování Tauri, protože hlídal `src-tauri/target`. Složka je teď
   vyloučená z hlídání.
8. **Dvojitý fokusový rámeček**: vlastní CSS mimo `@layer` přebíjelo utility Tailwindu 4.
   Styly jsou teď v `@layer base` a `@layer components`.
9. **Seznam relací projektu byl prázdný** při jiném tvaru cesty: cesta se teď normalizuje
   stejně jako při ukládání.

## Závislosti

- **npm (vývoj)**: react, react-dom, zustand, react-markdown + remark-gfm,
  @tanstack/react-virtual, @tauri-apps/api a cli, tailwindcss, vite, typescript. Všechno
  MIT (TypeScript Apache-2.0). Instalace proběhla s `--ignore-scripts`.
- **Rust (`src-tauri`, vlastní `Cargo.lock`)**: tauri 2.13 a wry 0.58, celkem 381 crates.
  Licence MIT/Apache-2.0. `unsafe` je tu nutné kvůli FFI na WebView2, je to standardní
  stack Tauri.
- **Démon**: přibyly axum `ws` a `getrandom` 0.3.

## Co zbývá (mimo v1)

- V UI chybí editace a větvení zpráv (`/edit`, `/branch` jsou zatím v TUI a CLI), náhled
  diffu změněných souborů, detail subagentů a správa paměti, skillů a úloh.
- Titulek nové relace se objeví až po prvním dokončeném běhu.
- Instalátor NSIS (`npx tauri build`) jsem nezkoušel, protože Tauri si NSIS stahuje.
  Ověřen je jen build `--no-bundle`.
