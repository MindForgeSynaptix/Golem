# F1 – TUI: oprava chyby end-to-end (14. 12. 2026)

`golem` bez `-p` spustí TUI (ratatui + crossterm). Ověřeno v pseudoterminálu Windows (ConPTY,
120×40, obrazovka čtená emulátorem `pyte`); model Qwen4-35B-A3B UD-Q2_K_XL na llama.cpp, okno 32K.

## Akceptační úloha F1: agent v TUI opraví chybu

Ukázkový projekt: `calc.py` s chybou v `median` (sudý počet prvků bere `s[mid]` a `s[mid + 1]`),
`test_calc.py` se 3 testy (2 padají). Zadání v TUI, režim `ask`, profil `think`:

> V tomto projektu neprochází testy (python -m pytest -q). Najdi chybu v calc.py, oprav ji a ověř testy.

| Krok | Výsledek |
|---|---|
| `python -m pytest -q` | dialog „Schválení akce“ → **[s] povolit v této relaci**; 2 testy padají |
| `read calc.py` | bez dotazu (čtení) |
| `edit calc.py` → `(s[mid - 1] + s[mid]) / 2` | dialog → **[a] povolit jednou** |
| `python -m pytest -q` | schváleno automaticky (stejný příkaz povolen v relaci) → 3 passed |
| Celkem | **PASS**, 4 tahy, 4 nástroje, **26 s**; relace uložena, KV 0,7 s |

(Předchozí běh téže úlohy – přerušený pádem testovacího ovladače – postupoval stejně.)

## Pokračování, přerušení, ukončení

| Krok | Výsledek |
|---|---|
| `golem --resume last` | načteno 10 zpráv, poslední odpověď zobrazena, **KV obnovena za 0,7 s** |
| „Jakou chybu jsi opravil?“ | správná odpověď z historie, nic nespouštěl |
| Esej → po 4 s **Esc** | „⏹ přerušeno“, stream zavřen (další odpověď hned, server negeneroval dál) |
| „Odpověz slovem OK.“ | `OK` za 1 s – relace po přerušení konzistentní |
| Ctrl+C | relace uložena i s KV (1,3 s), vypsán příkaz pro pokračování |

## Co TUI umí (F1)

Streamovaný text, sbalené přemýšlení (Ctrl+T), karty nástrojů (stav, čas, náhled, cesty relativně
k projektu), schvalovací dialog (jednou / v této relaci / zamítnout; „v relaci“ u shellu jen pro
stejný příkaz), Esc přeruší běh (nedokončená volání dostanou výsledek „přerušeno“), měřič kontextu
v záhlaví, PgUp/PgDn, historie vstupu ↑/↓, Alt+Enter / Ctrl+J nový řádek, příkazy `/help`, `/mode`,
`/profile`, `/compact`, `/clear`, `/quit`.

Zatím ne: vykreslení Markdownu (tučné písmo, bloky kódu se zobrazují jako text), myš, vkládání
víceřádkového textu ze schránky (Enter v něm odešle zprávu), přepínání relací uvnitř TUI.
