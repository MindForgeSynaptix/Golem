# 12 – UI/UX

## 1. Rozhraní

| Rozhraní | Technologie | Pro koho / kdy |
|---|---|---|
| **Desktop** | Tauri 2 + React 19 | hlavní rozhraní |
| **TUI** | ratatui | práce v terminálu, SSH, rychlé úkoly |
| **CLI / headless** | clap | skripty, CI, RSI, eval |
| **Web UI** | stejný React build servírovaný démonem | přístup z jiného zařízení v LAN (token) |
| **Hlas** | overlay okno + globální zkratka | ovládání bez klávesnice |
| **Telegram** | konektor (bot API) | chat s agentem, schvalování akcí, výsledky úloh, `/persona`, veřejný chatbot persony (F2 hotovo – [F2-telegram](../eval/reports/F2-telegram.md), [F2-persony](../eval/reports/F2-persony.md)) |
| **OpenAI API / MCP** | golem-server | jiné aplikace (VS Code, Hermes…) mohou GOLEM používat jako model/nástroje |

## 2. Rozložení desktopu

```
┌───────────────┬──────────────────────────────────────────┬──────────────────────┐
│ PROJEKTY      │  Relace: „Oprava parseru“   [větev ▾]   │ PRAVÝ PANEL (záložky)│
│ ▸ GOLEM       │                                          │ Soubory · Diff       │
│ ▸ LocalAI     │  👤 Oprav padající test…                 │ Terminál · Náhled    │
│               │  🤖 Přemýšlení ▸ (sbaleno)               │ Paměť · Plán/Todo    │
│ RELACE        │     ⚙ grep "parse_tool" … 12 shod  ✓     │ Agenti · Úlohy       │
│ • Oprava …    │     ✎ edit src/parser.rs  [diff ▾] ✓     │                      │
│ • Hudba …     │     ▶ cargo test … 48/48 ✓               │                      │
│               │  Hotovo: …                               │                      │
│ AGENTI (2)    │                                          │                      │
│ ◷ reviewer    │ ┌──────────────────────────────────────┐ │                      │
│               │ │ Napiš zprávu…  @soubor /příkaz  🎤   │ │                      │
│ ⚙ Nastavení   │ └──────────────────────────────────────┘ │                      │
├───────────────┴──────────────────────────────────────────┴──────────────────────┤
│ Qwen4-35B Q2 · think · 21 tok/s · ctx 38K/128K ▓▓▓░░ · VRAM 6.9/8 GB · RAM 13/16 │
│ GPU: llm-main · paměť: 3 vzpomínky · režim: ask · RSI: nečinné                     │
└──────────────────────────────────────────────────────────────────────────────────┘
```

## 3. Obrazovky

| Obrazovka | Obsah |
|---|---|
| Chat / relace | streamovaný Markdown, sbalitelné přemýšlení, karty nástrojů (vstup, výstup, čas, stav), inline diffy, přílohy (obrázky, audio přehrávač), větve, editace, regenerace, citace vzpomínek `[m:id]` (klik = detail) |
| Schvalovací dialog | co, kde, proč, riziko, diff/příkaz; „povolit jednou / v této relaci / vždy (pravidlo)“ |
| Projekty | seznam, instrukce `GOLEM.md`, backlog, relace, paměť projektu, index |
| Agenti | běžící subagenti, jejich kontext, stav, zrušení; definice agentů (editor) |
| Úlohy | background a plánované úlohy, workflow, cron, historie běhů |
| Paměť | graf asociací, časová osa, filtry, editace, metriky paměti – ✅ F3 blok 4 (graf zatím sousedé jedné vzpomínky; docs/06 kap. 9) |
| Skilly | knihovna, metriky (A/B delta, použití), Ctx2Skill běhy, schvalování návrhů |
| Studio (Trenažér) | průvodce jobem (výběr metody, kvantizace, REAP, export – inspirace Unsloth Studio), VRAM estimátor, živé grafy loss/lr, porovnání běhů, registry modelů, Data Recipes (dataset z PDF/CSV/DOCX/repozitáře) |
| Evoluce (RSI) | strom variant, skóre v čase, fronta ke schválení, ranní report, vypínač |
| Média | galerie obrázků, audio/hudba knihovna, generování s parametry |
| Monitoring | tok/s, prefill, latence, VRAM/RAM/teplota, chyby nástrojů, tokeny; u Straty zásah expert cache a přijetí MTP návrhů (jako terminálový monitor Straty). F2 ✅ panel Monitoring (dlaždice s průběhem, měřáky, tabulky Agent a Nástroje), VRAM/teplota ve stavovém řádku, `golem monitor` – [F2-monitoring](../eval/reports/F2-monitoring.md) |
| Nastavení | modely a profily, oprávnění, hlas, persony, MCP servery, pluginy, zálohy (F2: přehled záloh a „Zálohovat teď“ zatím v panelu Monitoring, nastavení v `[backup]`) |

## 4. Interakční principy

- **Paleta příkazů** (Ctrl+K) a **slash příkazy** (`/plan`, `/compact`, `/agents`, `/memory`,
  `/skill`, `/image`, `/music`, `/voice`, `/rewind`, `/model`, `/mode`).
- **Okamžitá odezva**: UI nikdy nečeká na model – optimistické vykreslení, stream po tokenech,
  virtualizovaný seznam zpráv (dlouhé relace bez sekání).
- **Přerušitelnost**: Esc / „stop“ kdykoli; jasný stav „co právě běží“.
- **Transparentnost**: co je v kontextu (měřič po sekcích), proč agent použil vzpomínku nebo skill.
- **Klávesnice první**, plná přístupnost (ARIA, kontrast, velikost písma), **čeština výchozí** (i18n).
- **Světlý/tmavý motiv**, vlastní motiv přes CSS proměnné.
- **Notifikace** (F2 ✅): upozornění vpravo dole v okně (konec úlohy, příkaz na pozadí, záloha,
  aktualizace…; klik otevře relaci; schválení má vlastní dialog, otevřená relace s fokusem se
  nehlásí). Okno hlásí démonu fokus (`ui_focus`); bez fokusu přijde systémová notifikace
  Windows – [F2-notifikace](../eval/reports/F2-notifikace.md).

## 5. Typově bezpečné propojení

Rust typy → `specta`/`tauri-specta` → TypeScript typy a klient příkazů. Eventy z busu jdou do
UI přes Tauri events (desktop) nebo WebSocket (web) se stejným schématem
(`schemas/event.schema.json`).
