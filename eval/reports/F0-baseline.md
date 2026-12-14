# F0 – výchozí měření (12. 12. 2026)

Konfigurace: `config/golem.toml` → `[llm.main]`, llama.cpp b13141 (CUDA 12.4), Qwen4-35B-A3B
UD-Q2_K_XL + mmproj-F16, ctx 131 072, KV q8_0, `--fit on`, mmap. Spuštěno `scripts/start_llm.py`,
testováno `scripts/smoke_test.py --bench`.

## Funkční testy – 10/10

| Test | Výsledek |
|---|---|
| health, models | OK (`golem-main`) |
| chat `fast` (bez přemýšlení) | „Praha“, 0 znaků přemýšlení |
| chat `think` (effort low) | 391 ✔, krátké přemýšlení |
| tool call | `get_weather({"city": "Brno"})` – nativní parser llama.cpp z XML formátu Qwen4 |
| návrat výsledku nástroje → odpověď | „V Brně je teď 3 °C a obloha je zatažená.“ |
| JSON schéma (gramatika) | `{"jmeno": "Jan Novák", "vek": 42}` |
| vision (mmproj) | správně červená + modrá |
| prefill ~4,8K tokenů | OK |
| znovupoužití prefixu | přepočítáno 1 028 z 4 830 tokenů |

## Výkon

| Metrika | `--parallel 2` (studený start) | `--parallel 1` (zahřáté) |
|---|---|---|
| Načtení modelu do `/health` | ~20 s | ~32 s |
| Generování | 4–8 tok/s | 7,5–11 tok/s |
| Prefill 4 830 tokenů | 137 tok/s | 256 tok/s |
| Krátké prompty (prefill) | 4–14 tok/s | 14–22 tok/s |
| VRAM | 6,5 / 8,2 GB | – |

**Podmínky:** volná RAM během testu jen **0,9–2,9 GB** (llama-server 8 GB working set + ostatní
aplikace). Experti modelu se proto čtou z NVMe místo z RAM cache → generování 7–11 tok/s místo
19–24 tok/s naměřených v LocalAI při volnější paměti.

## Zjištění → zapracováno do blueprintu

1. **Přepínače přemýšlení:** llama-server s `--reasoning auto` doplní šabloně `enable_thinking=true`;
   samotné `reasoning_effort: "off"` → HTTP 500. Profily teď posílají oba přepínače konzistentně
   (`config/golem.toml`, docs/03).
2. **Prefix cache po blocích:** Qwen4 je hybridní (rekurentní Gated DeltaNet vrstvy). Stav se
   obnovuje z checkpointů po ~`ubatch` blocích, ne po tokenech → po připojení nové zprávy se
   přepočítá až ~1 ubatch (1 024 tokenů ≈ 4–7 s). Princip stabilního prefixu platí dál; přidávat
   na konec, nikdy neměnit začátek.
3. **2 sloty nezpomalují generování** (7,5 vs 8 tok/s) → `--parallel 2` ponecháno (subagent/pomocné úlohy).
4. **Největší páka na rychlost je volná RAM.** Před prací s GOLEMem zavřít paměťově náročné
   aplikace; dlouhodobě 32 GB RAM (viz docs/03 kap. 10).

## Další měření (zbývá z docs/03 kap. 11)

- tok/s při volné RAM ≥ 6 GB (zopakovat tento report),
- ubatch 512 / 1024 / 2048, MTP `n-max 1`, `ngram-mod` při přepisu souboru,
- KV slot save/restore pro 40K kontext,
- prefill 32K / 64K / 128K, kvalita na golem-bench seed.
