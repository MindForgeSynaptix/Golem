# F2 – monitoring (15. 12. 2026)

Windows 11 Pro, RTX 4060 Laptop 8 GB, 16 GB RAM; Qwen4-35B-A3B UD-Q2_K_XL na llama.cpp
(kontext 64K).

## Co je hotové

docs/12 kap. 3 popisuje panel Monitoring: „tok/s, prefill, latence, VRAM/RAM/teplota, chyby
nástrojů, tokeny“. docs/05 k tomu přidává `/metrics`, golem-gpu a stavový řádek.

- **Telemetrie stroje** (`golem-gpu::telemetry`):
  - GPU přes `nvidia-smi --query-gpu`: VRAM, využití, teplota a příkon. Načte se i seznam
    procesů na GPU.
    - nvidia-smi je součást ovladače, takže nepřibyla žádná závislost ani `unsafe` kód.
    - Bez ovladače se GPU sekce jen nezobrazí.
    - Přímé NVML je podle crate naplánované na F4 spolu s arbiterem.
  - RAM přes `GlobalMemoryStatusEx`.
  - CPU přes `GetSystemTimes`, jako rozdíl dvou vzorků. První vzorek se bere hned při startu,
    takže vytížení je i v prvním snímku.
- **Latence modelu:** runner nově zapisuje do `model.usage` čas prvního tokenu
  (`first_token_ms`) a délku celého volání (`elapsed_ms`). Runner není součástí jádra.
- **Snímek** (`golem-app::monitor`) spojuje tři zdroje:
  - stroj;
  - llama-server: `/health` a `/metrics`;
  - agenta: statistiky z event logu za 1 h a 24 h (`SqliteStore::events_since`, index
    `(kind, seq)`). Obsahují:
    - volání modelu, tokeny promptu, tokeny z cache a vygenerované tokeny;
    - generování, prefill a 1. token (medián/p95);
    - běhy agenta;
    - volání nástrojů, selhání a zamítnutí, i po jednotlivých nástrojích s p95 doby trvání;
    - počty volání API.
  - Snímek se 1,5 s drží v cache, aby víc klientů nespouštělo nvidia-smi pořád dokola.
- **Rychlost modelu se počítá z čítačů:** `*_tokens_seconds` v `/metrics` llama-serveru platí
  jen pro interval od minulého dotazu. Druhý dotaz po sobě proto ukázal 0 tok/s, ověřeno živě.
  Průměr od startu se počítá jako `tokens_predicted_total / tokens_predicted_seconds_total`.
  Rychlost jednotlivých běhů ukazuje statistika agenta.
- **Démon:**
  - `GET /metrics`: Prometheus gauge `golem_gpu_*`, `golem_ram_*`, `golem_cpu_percent`,
    `golem_llm_*`, `golem_agent_*{window="1h"|"24h"}`, `golem_uptime_seconds`,
    `golem_agent_running`, `golem_pending_approvals`.
    - Je bez tokenu jako `/health` a `/status`: obsahuje jen čísla, nic z relací, a démon
      poslouchá na 127.0.0.1.
    - `[server] metrics = false` ho vypne.
  - `GET /api/monitor` (s tokenem): celý snímek a stav démona.
  - WS `monitor` → `monitor`.
- **`golem monitor`:** textový přehled, `--watch N` (obnova), `--json`. S běžícím démonem se ptá
  `/api/monitor`, bez něj měří lokálně. Čísla jsou s oddělovači tisíců, čas je místní.
- **Desktop:**
  - Ve stavovém řádku je vždy „VRAM 6,1/8,0 GB · 55 °C“. Při vysoké hodnotě se zbarví mosazně
    a dostane ▲. Klik otevře panel.
  - Panel Monitoring:
    - dlaždice VRAM, GPU, teplota, RAM a CPU, každá s průběhem za posledních ~5 min (jedna
      řada, pevná osa, poslední bod zvýrazněný, při najetí čas a hodnota, `aria-label` se
      souhrnem);
    - měřáky VRAM/RAM (KV cache, když ji llama-server hlásí), u nichž stav nese i slovo
      „▲ vysoké/kritické“, ne jen barva;
    - tabulka Agent (hodina/den) a tabulka Nástroje.
  - S otevřeným panelem se snímek načítá po 2 s, jinak po 10 s.

## Ověření

- `cargo clippy --workspace --all-targets -D warnings`: čisté.
- `cargo test --workspace`: 180/180. Z toho 5 nových testů:
  - parsování nvidia-smi;
  - RAM/CPU přes skutečné Win32;
  - statistika agenta z eventů (zamítnutí přiřazená nástroji přes `requested`, nulová rychlost
    se nepočítá);
  - parsování Prometheus textu, výpočet rychlosti z čítačů a výstup `/metrics`;
  - textový výstup `golem monitor`.
- Rozšířený test: protokol hubu (`monitor`).
- `validate_eval --check-reference`: 26/0.
- Desktop: `tsc` a `vite build` prošly.
- Živě: skutečný model, release démon, skutečné `data/`.

| Scénář | Výsledek |
| --- | --- |
| `golem monitor` bez démona | GPU 0/8 188 MiB, 54 °C, 17 W; RAM 7,7/15,7 GB; CPU 14 %; model ✗; agent za 24 h: 175 volání, 978 385 tokenů promptu (835 148 z cache), generování p50 22,8 tok/s, 121 nástrojů (6 chyb, 18 zamítnutí) |
| Běh agenta „17×23“ přes API, pak `/metrics` | `golem_agent_first_token_ms_p95{window="1h"} 27782` (studený prompt 4,5K tokenů, prefill 164 tok/s) |
| Běh s nástrojem (`read calc.py`) | 1. token medián 8 790 ms (prompt už v cache), p95 27 782 ms |
| `/metrics` | VRAM 6 247/8 188 MiB, teplota 62 °C, `golem_llm_up 1`, 16 metrik llama-serveru, `gen_tok_s_avg 18.6`, `prefill_tok_s_avg 123.9`, CPU v prvním snímku |
| `golem monitor` s démonem | „démon běží 24 s“, `na GPU: llama-server.exe (9264)`, RAM 14,3/15,7 GB (91 %) |
| `/api/monitor` bez tokenu | 401 |
| Desktop: stavový řádek → panel | dlaždice s průběhem, RAM 91 % s „▲ vysoké“, tooltip „23:34:30 · 6 %“, tabulka 13 nástrojů s p95 (např. `task` 120 444 ms), „Zpět k relaci“ funguje |

Pozorování: s modelem v paměti je RAM na 91–97 % (experti MoE v RAM). Monitoring to teď
ukazuje jako „vysoké“.

## Omezení / další

- Teplotu a příkon dává nvidia-smi. Teplotu CPU Windows bez ovladače výrobce neposkytují.
- Tahle verze llama-serveru v `/metrics` nehlásí využití KV cache
  (`kv_cache_usage_ratio`). Měřák KV se ukáže, až ho backend pošle (Strata, novější
  llama.cpp).
- Starší eventy `model.usage` latenci nemají. Statistika prvního tokenu se plní od teď.
- Historie průběhů je jen v okně desktopu (posledních 150 snímků) a neukládá se. Dlouhodobé
  grafy umí Prometheus nad `/metrics`.
- Ukazatele Straty (zásah expert cache, přijetí MTP) přijdou s backendem Strata.
