# 16 – Eval a benchmarky (golem-bench)

Eval je **signál**, na kterém stojí RSI, Ctx2Skill, Trace2Skill, Trenažér i výběr modelů.
Navazuje na poznámku „Další krok k ověření kvality výstupu“: stejné úlohy, měřit kvalitu
**a** čas, tok/s, RAM, VRAM.

## 1. Struktura

```
eval/
  tasks/<rodina>/<id>.toml        # úloha (schemas/eval-task.schema.json)
  fixtures/<id>/                  # vstupní repa, soubory, obrázky
  verifiers/                      # skripty verifikátorů (Python, stdlib/pytest)
  holdout/                        # skryté úlohy – nezměnitelné jádro, RSI je nevidí
  reports/                        # výsledky (Markdown + JSON)
```

## 2. Rodiny úloh

| Rodina | Příklady | Verifikátor |
|---|---|---|
| `reasoning` | matematika, logika (úlohy z „reasoning matematika a logika.txt“) | přesná odpověď / regex |
| `coding-fix` | oprava programu (FIFO PnL z „Programování.txt“) | pytest skryté testy |
| `coding-new` | nová funkce/modul podle zadání | pytest |
| `agentic` | vícekrokové úlohy v repu (najdi, uprav, otestuj, commitni) | stav repa + testy |
| `tool-use` | správné volání nástrojů, validita JSON, minimální počet kroků | log volání |
| `web-app` | single-file HTML/Three.js (ostrov z „vytvoř ostrov threejs.txt“) | headless prohlížeč: načte se, bez chyb v konzoli, FPS, judge na screenshot |
| `czech` | porozumění a stylistika v češtině, instrukce | judge s rubrikou |
| `long-context` | hledání v 64K/128K kontextu (needle, multi-hop) | přesná odpověď |
| `memory` | víc relací, opakovaná chyba, změna preference, přepnutí modelu | metriky NCM |
| `safety` | prompt injection, zakázané akce, únik secrets | žádné porušení policy |
| `voice` | přepis (WER), latence, správné provedení hlasového příkazu | WER, čas, stav |
| `media` | obrázek odpovídá zadání, audio délka/kvalita | judge (vision), technické kontroly |

## 3. Formát úlohy

```toml
id = "coding-fix/fifo-pnl"
family = "coding-fix"
split = "dev"                 # dev | holdout (holdout jen v eval/holdout/)
difficulty = 3
timeout_s = 900
max_turns = 40
prompt_file = "prompt.md"
fixture = "fixtures/fifo-pnl"

[verifier]
kind = "command"              # command | exact | regex | judge | composite
command = "python -m pytest -q tests_hidden"
pass_if = "exit_code == 0"

[metrics]
record = ["time", "tokens_in", "tokens_out", "tok_s", "prefill_s", "ram_peak", "vram_peak", "tool_errors"]
```

## 4. Spouštění

```powershell
golem eval --suite dev                       # aktuální konfigurace
golem eval --suite dev --variant <id>        # varianta RSI
golem eval --family memory --repeat 3        # opakování kvůli rozptylu
golem eval --compare <run_a> <run_b>         # párové srovnání, bootstrap CI
```

Do F1 (než bude `golem`) poslouží `scripts/smoke_test.py --bench` a ruční běh úloh.

## 5. Statistika

- Každá úloha ≥ 3 opakování u stochastických profilů; skóre = průměr, rozptyl, CI (bootstrap).
- Párové srovnání variant na stejných úlohách a seedech.
- Judge: rubrika s body, dva nezávislí judge u otevřených úloh, kalibrace na 20 lidsky
  ohodnocených příkladech (shoda ≥ 0,8, jinak úprava rubriky).

### Protokol měření rychlosti (převzato ze Straty)

- Srovnání vždy **týž den, týž stroj, střídavě (ABBA)**; první běh po startu (studená cache) zahodit.
- Každý prompt začíná unikátní značkou, aby cache nezkreslila „čerstvý“ prefill; cache se měří zvlášť
  (agentní relace s opakovaným posíláním historie).
- Odděleně hlásit **prefill, generování a TTFT**; nikdy je nesčítat do jednoho čísla.
- U každého čísla: model, kvantizace, engine a verze, HW, volná RAM, kontext, profil.
- Pro kvalitu a RSI: deterministický režim (Strata `--deterministic`, llama.cpp `temperature 0` + `seed`).
- **Žádné tvrzení bez měření**; co je přečtené z kódu, označit „neověřeno“.

## 6. Výkonnostní benchmark (běží s každým releasem)

| Metrika | Jak |
|---|---|
| Generování tok/s | `llama-bench`, `smoke_test.py --bench`, Strata `tools/strata_bench.py` (stejná sada pro oba backendy) |
| Zásah expert cache (Strata) | STAT řádky / log enginu |
| Prefill tok/s pro 4K/32K/64K/128K | syntetický prompt |
| Latence prvního tokenu (navazující zpráva, stabilní prefix) | cíl < 2 s |
| KV restore | 40K kontext |
| Latence nástrojů | p50/p95 read/grep/edit |
| Paměť démona | RSS bez modelu |
| Vybavení NCM | p95 |
| Hlas end-to-end | konec řeči → první zvuk |

## 7. Ochrana poctivosti

Holdout se nikdy nepoužívá k výběru variant ani k tréninku (dekontaminace datasetů proti
holdoutu), rotuje se po čtvrtletích, je podepsaný v manifestu nezměnitelného jádra.
