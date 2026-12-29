# 12 – UI/UX

## 1. Rozhraní

| Rozhraní | Technologie | Pro koho / kdy |
|---|---|---|
| **Desktop** | Tauri 2 + React 19 | hlavní rozhraní |
| **TUI** | ratatui | práce v terminálu, SSH, rychlé úkoly |
| **CLI / headless** | clap | skripty, CI, RSI, eval |
| **Web UI** | stejný React build servírovaný démonem | přístup z jiného zařízení v LAN (token) |
| **Android** | React z desktopu v tenké nativní aplikaci ([Golem-Android](https://github.com/MindForgeSynaptix/Golem-Android), ADR-022) | dálkové ovládání: chaty, průběh práce, schvalování, oznámení |
| **Hlas** | overlay okno + globální zkratka | ovládání bez klávesnice |
| **Telegram** | konektor (bot API) | chat s agentem, schvalování akcí, obrázky a nahrávky z odpovědi, výsledky úloh, `/persona`, veřejný chatbot persony (F2 hotovo – [F2-telegram](../eval/reports/F2-telegram.md), [F2-persony](../eval/reports/F2-persony.md)) |
| **Discord** | konektor (Gateway + REST) | totéž jako Telegram kromě veřejného chatbota: soukromé zprávy, tlačítka, příkazy z nabídky po `/` |
| **OpenAI API / MCP** | golem-server | jiné aplikace (VS Code, Hermes…) mohou GOLEM používat jako model/nástroje |

## 2. Rozložení desktopu

> Přepracováno 23. 12. 2026 podle zadání uživatele: rozložením jako Claude Code, česky.

```
┌────────────────────┬──────────────────────────────────────────┬─────────────────────┐
│ ○ Nová relace      │ ≡ Oprava parseru   projekt               │ Postup · Procesy ·  │
│ + Vytvořit       › │                                          │ Kontext · Konektory │
│   ┌──────────────┐ │        Oprav padající test… (uživatel)   │ · Média (tlačítka)  │
│   │ Nový projekt │ │ ● Přemýšlení ›                           ├─────────────────────┤
│   │ Rutina       │ │ ● Hledání  parse_tool                    │ zapnuté panely      │
│   └──────────────┘ │ ● Úprava   src/parser.rs                 │ pod sebou           │
│ Projekty           │ ● Příkaz   cargo test                    │                     │
│ ▸ golem            │ ● Hotovo: …                              │                     │
│     Oprava…    teď │ ┌──────────────────────────────────────┐ │                     │
│     Hudba…    2 h  │ │ Napiš, co dál                        │ │                     │
│                    │ │ Ptát se ▾          kontext 📎 🎤 ⫶ ↑ │ │                     │
│ (logo) Golem v1.0  │ └──────────────────────────────────────┘ │                     │
└────────────────────┴──────────────────────────────────────────┴─────────────────────┘
```

- Nabídka „Vytvořit“ se otevře po najetí myší i z klávesnice. Chaty jsou pod svým projektem.
- Tlačítka vpravo nahoře ukazují a skrývají panely; na úzkém okně panely překryjí chat.
- Schvalovací karta je nad polem pro zprávu, ne v okně přes obrazovku.
- Paměť, monitoring a nastavení se otevírají z nabídky u loga.

## 3. Obrazovky

| Obrazovka | Obsah |
|---|---|
| Chat / relace | streamovaný Markdown, sbalitelné přemýšlení, karty nástrojů (vstup, výstup, čas, stav), inline diffy, přílohy (obrázky, audio přehrávač), větve, editace, regenerace, citace vzpomínek `[m:id]` (klik = detail) – ✅ u zprávy „Upravit“ a „Zkusit znovu“ (nová větev, původní chat zůstane; volitelně se vrátí i soubory), u odpovědi „Pokračovat odsud“, panel „Změny“ se soubory upravenými v chatu Model (lokální i cloudový) a osobnost se mění u pole zprávy i v rozdělaném chatu; rozhovor s cizími lidmi osobnost změnit nedovolí. |
| Schvalovací dialog | co, kde, proč, riziko, diff/příkaz; „povolit jednou / v této relaci / vždy (pravidlo)“ |
| Projekty | seznam, instrukce `GOLEM.md`, backlog, relace, paměť projektu, index |
| Dokumenty | ✅ knowledge base: přidání souborů, složek a stránek, hledání stejné jako u agenta, odebrání |
| Agenti | běžící subagenti, jejich kontext, stav, zrušení; definice agentů (editor) – ✅ subagenti chatu v panelu „Procesy“ a v odpovědi, po kliknutí celý průběh; editor zatím ne |
| Moduly | ✅ obchod s moduly (`config/modules.toml`): instalace s průběhem, volitelné části, příklady do nového chatu, vypnutí, oprava, aktualizace, odebrání; v chatu ho ukáže `golem_setup` |
| Úlohy | background a plánované úlohy, workflow, cron, historie běhů |
| Paměť | graf asociací, časová osa, filtry, editace, metriky paměti – ✅ F3 blok 4 (graf zatím sousedé jedné vzpomínky; docs/06 kap. 9) |
| Skilly | knihovna, metriky (A/B delta, použití), Ctx2Skill běhy, schvalování návrhů – ✅ „Dovednosti“: učení z podkladů, přínos s intervalem, schválení, mezery ve znalostech |
| Studio (Trenažér) | průvodce jobem (výběr metody, kvantizace, REAP, export – inspirace Unsloth Studio), VRAM estimátor, živé grafy loss/lr, porovnání běhů, registry modelů, Data Recipes (dataset z PDF/CSV/DOCX/repozitáře) – ✅ „Trénink“: příprava dat, trénink, křivka učení, srovnání s původním i hlavním modelem, schválení |
| Evoluce (RSI) | strom variant, skóre v čase, fronta ke schválení, ranní report, vypínač – ✅ „Zlepšování“: varianty s výsledkem a diffem, spuštění kola, nasazení, zkouška na části chatů, vrácení |
| Média | galerie obrázků, audio/hudba knihovna, generování s parametry |
| Monitoring | tok/s, prefill, latence, VRAM/RAM/teplota, chyby nástrojů, tokeny; u Straty zásah expert cache a přijetí MTP návrhů (jako terminálový monitor Straty). F2 ✅ panel Monitoring (dlaždice s průběhem, měřáky, tabulky Agent a Nástroje), VRAM/teplota ve stavovém řádku, `golem monitor` – [F2-monitoring](../eval/reports/F2-monitoring.md) |
| Nastavení | ✅ Obecné (jazyk a běžné vypínače), Lokální modely (nastavení podle počítače s návratem a měřením, stažení, volba, smazání), Cloud a poradce (účty, limity, útrata), Aplikace v telefonu (zapnutí, párovací QR kód, spárované telefony a jejich odebrání, rady k firewallu a VPN), Zprávy z telefonu (průvodce připojením Telegramu a Discordu, lidé s přístupem), Pokročilé (všechny volby z `config/golem.toml`, hledání, návrat k výchozí); co potřebuje restart, to řekne. Stejného průvodce i nastavení podle počítače ukáže v chatu nástroj `golem_setup`. Persony, MCP a pluginy zatím v souborech (F2: přehled záloh a „Zálohovat teď“ zatím v panelu Monitoring, nastavení v `[backup]`) |

## 3a. Aplikace v telefonu

| Obrazovka | Obsah |
|---|---|
| Párování | tři kroky, čtečka QR kódu, kód vložený jako text; při neúspěchu důvod a co s ním |
| Chaty | chaty ze všech projektů od nejnovějšího, u každého projekt a čas, nebo „Golem pracuje“ a „Čeká na tvoje povolení“; hledání, výběr projektu, přejmenování, archivace, nová relace |
| Chat | stejné zprávy, přemýšlení, kroky nástrojů, čtení zadání i schvalovací karta jako v okně; režim, model, osobnost a obrázky u pole zprávy; Enter píše nový řádek, posílá tlačítko |
| Nastavení telefonu | stav spojení a adresy, hlídání na pozadí, další adresa počítače, odpojení |

- Stav spojení je pořád vidět. Když počítač neodpovídá, pruh řekne proč a co zkusit; telefon se připojuje sám dál, i po restartu
  démona kvůli jinému modelu.
- Běh spuštěný na počítači se v telefonu ukazuje živě a naopak. Po návratu z pozadí se stav načte znovu.
- S aplikací na pozadí přijde oznámení, když Golem skončí nebo se ptá; klepnutí otevře jeho chat.
- Zpět nejdřív zavře nabídku nebo okno, pak vrátí na seznam chatů.
- Hlas a panely (procesy, změny, paměť) v telefonu zatím nejsou; obrázky a zvuky, které Golem vytvořil, se otevřou jen na počítači.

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
- **Ikona u hodin**: aplikace si démona spustí sama. Křížek okno jen schová a klik na ikonu ho vrátí; „Ukončit Golema“ v nabídce ikony vypne okno, démona i modely, a když agent pracuje, nejdřív se zeptá. S vypnutou volbou „Po zavření okna běžet dál“ (`[app] close_to_tray = false`) dělá totéž i křížek. Na jednu složku Golema běží jen jedna aplikace, další spuštění ukáže okno té první.

## 5. Typově bezpečné propojení

Rust typy → `specta`/`tauri-specta` → TypeScript typy a klient příkazů. Eventy z busu jdou do
UI přes Tauri events (desktop) nebo WebSocket (web) se stejným schématem
(`schemas/event.schema.json`).
