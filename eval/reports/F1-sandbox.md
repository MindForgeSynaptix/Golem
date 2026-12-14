# F1 – sandbox nástroje `shell` (Job Object) a nástroj `todo` (14. 12. 2026)

## Sandbox

Každý příkaz nástroje `shell` běží v samostatném Windows Job Objectu
(`crates/golem-tools/src/sandbox.rs`, limity v `[sandbox]` v `config/golem.toml`):

- konec příkazu, timeout i přerušení (Esc v TUI) ukončí **celý strom procesů**,
- limit paměti celého stromu (výchozí 4 GB) – skript bez kontroly neshodí model ani systém,
- UI omezení: žádné čtení/zápis schránky, plocha, globální atomy, systémová nastavení, odhlášení,
- fail closed: když se proces nepodaří přiřadit do jobu, příkaz se nespustí.

**Nález při živém testu:** agent spustil `Start-Process python -m http.server 8765` a server
**přežil**. Příčina: `python` na tomto počítači je alias aplikace z Microsoft Storu (Python Install
Manager, MSIX ve `WindowsApps`); takové procesy vytváří systémová služba, takže v jobu nejsou.
Totéž platí pro každou aplikaci spuštěnou přes alias. Oprava: sandbox během příkazu sleduje strom
potomků podle rodičovského PID (sken každých 200 ms, čas vzniku proti recyklaci PID) a na konci
uniklé procesy ukončí. Agent dostane hlášku, kolik procesů bylo ukončeno.

| Test | Výsledek |
|---|---|
| Unit: zavření jobu zabije potomka (`ping` přes `Start-Process`) | ✓ |
| Unit: alokace 600 MB při limitu 200 MB selže, `shell` agentovi ohlásí limit paměti | ✓ |
| Unit: timeout 2 s ukončí `ping -n 30` i se stromem | ✓ |
| Unit: python ze Storu (`WindowsApps`) unikne z jobu → hlídač ho ukončí | ✓ (bez Store pythonu se přeskočí) |
| Živě v TUI: server na pozadí před opravou | ✗ přežil (port 8765 naslouchal) |
| Živě v TUI: po opravě | ✓ „ukončeno 3 procesů mimo izolaci“, port volný, agent správně vysvětlil proč |
| Regrese `golem eval --suite dev` | ✓ 5/5, validní tool calls 100 % (22/22) |

Důsledek: servery a jiné procesy na pozadí přes agenta nepřežijí příkaz (běh na pozadí je F2).
Zatím chybí izolace souborů a sítě (AppContainer / MXC).

Pozn.: `PeakJobMemoryUsed` započítá i odmítnutý pokus o alokaci (600 MB při limitu 200 MB → špička
660 MB), proto se hláška „narazil na limit“ řídí špičkou ≥ 95 % limitu.

## Nástroj `todo`

Seznam úkolů relace (`crates/golem-tools/src/todo.rs`): agent posílá vždy celý seznam
(`pending` / `in_progress` / `done`), ukládá se s relací (`--resume`), v TUI se zobrazuje jako
karta. Nástroj se registruje, jen když ho policy povoluje bez ptaní (jinak by se agent ptal při
každé aktualizaci seznamu). Pravidlo `session-internal` **schválil uživatel 14. 12. 2026** a je
v `config/policy/default.toml`:

```toml
# ---- interní stav relace ---------------------------------------------------------------
[[rule]]
id = "session-internal"
tool = "todo"
action = "allow"
```

Živé ověření (TUI, režim accept-edits, profil fast): úloha „přidej `variance`, test, spusť pytest“
s pokynem použít `todo` – agent si napsal 3 kroky, průběžně je odškrtával (karty „Úkoly 2/3“,
„Úkoly 3/3“), bez jediného dotazu na schválení, 13 testů prošlo, seznam se uložil s relací.
Bez výslovného pokynu agent na podobné tříkrokové úloze `todo` nepoužil (prompt ho doporučuje
u úloh na víc kroků) – úlohu i tak vyřešil správně.

Systémový prompt teď zmiňuje jen nástroje, které agent opravdu má (`todo`, `task`, `tool_search`,
`skill`, `memory` jsou podmíněné) – dřív model mohl volat neexistující nástroje. Šablony promptů
se normalizují z CRLF na LF (git `autocrlf` na Windows).
