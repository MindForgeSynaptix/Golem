# F1 – supervisor llama-serveru v démonu a obnova KV pro 40K (14. 12. 2026)

`golem-daemon` teď spouští a hlídá hlavní LLM (`crates/golem-daemon/src/supervisor.rs`,
nastavení `[supervisor]` v `config/golem.toml`):

- příkaz z `[llm.main]` stejně jako `scripts/start_llm.py` – volby, které build nezná (podle
  `--help`), se přeskočí; `golem-daemon --dry-run --ctx 32768 --no-mmproj` dává **token po tokenu
  stejný příkaz** (53 argumentů) jako `start_llm.py --dry-run` se stejnými volbami,
- čeká na `/health`, pak hlídá: pád procesu nebo 3× neodpovídající `/health` → restart
  s backoffem (2, 4, 8 … s, strop 60 s); víc než 5 restartů za 10 min → stav `failed`,
- už běžící zdravý server (např. ze `start_llm.py`) převezme jen k hlídání; když zmizí, spustí vlastní,
- llama-server běží v Job Objectu → skončí i při pádu nebo zavření démona,
- Ctrl+C, Ctrl+Break i zavření okna konzole: korektní ukončení modelu,
- eventy `system.llm.*` do auditu, stav na `GET /status` (port 7700), `golem status` ho vypíše.

Spuštění: `golem-daemon` (volby `--ctx N`, `--no-mmproj`, `--no-llm`, `--dry-run`).

## Živé ověření (okno 65 536, bez mmproj)

| Krok | Výsledek |
|---|---|
| Start démona → model připraven | 18 s (načtení modelu 15 s) |
| `golem status` | démon, LLM „běží (PID …)“, model odpovídá, okno 65536, 2 sloty |
| Simulovaný pád (`taskkill /F` na llama-server) | zachyceno za 1,1 s → restart po 2 s → znovu připraven za 20 s, nový PID |
| Ctrl+Break | démon skončil za 0,8 s (rc 0), llama-server ukončen, eventy `system.llm.stopped`, `system.process.stopped` |
| Zavření konzole (PTY) | démon i llama-server skončily (Job Object) |

Pozn.: Ctrl+C přes testovací pseudoterminál (pywinpty) se nedoručí ani programu `ping` – proto
ověřeno přes Ctrl+Break, který vede do stejné ukončovací cesty.

Unit testy (falešný server v Pythonu): restart po pádu → nový PID → po limitu `failed`;
převzetí cizího serveru → po jeho zániku vlastní start → zastavení bez osiřelého procesu.

## Akceptace F1: návrat do relace bez re-prefillu pro 40K

1. Relace přečetla 6 zdrojových souborů po částech → **39 618 tokenů** kontextu, KV slot uložen
   (936 MB, 3,7 s).
2. Jiná relace mezitím použila slot 0.
3. `golem -p … --resume <id>`:

| | Výsledek |
|---|---|
| Obnova KV slotu | **1,2 s** (kritérium < 10 s ✓) |
| První tah po obnově | 38 954 z 39 618 tokenů z cache (98,3 %), odpověď za **4 s** |
| Bez obnovy (odhad, prefill ~475 tok/s) | ~80 s jen přepočet historie |
