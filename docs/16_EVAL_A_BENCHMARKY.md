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
golem eval --suite dev --variant <id>        # jen označí běh; varianty RSI měří golem evolve
golem eval --family memory --repeat 3        # opakování kvůli rozptylu
golem eval --parallel 3                      # víc pokusů naráz, časy pak nejsou srovnatelné
golem evolve run --baseline-only             # výchozí stav pro párové srovnání variant (docs/07)
```

**Stav F1 (14. 12. 2026) – `golem eval` funguje:** `--suite dev [--family X] [--task text]
[--repeat N] [--eval-mode režim] [--variant id]`. Každý pokus běží v čisté kopii
`fixture/workspace` v `data/eval/runs/<run>/<úloha>/<pokus>/work` (vedle `transcript.json`),
neinteraktivně (akce vyžadující schválení se zamítají), výchozí režim `accept-edits`. Po skončení
runner přidá `tests_hidden/` a spustí verifikátor. Výsledky: `data/eval/eval.db`
(`eval_runs`, `eval_results` + eventy relací) a `report.md`/`report.json` v adresáři běhu;
souhrn hlásí úspěšnost a podíl validních tool calls.

Podporované verifikátory F1: `command` (`pass_if = "exit_code == 0"`), `regex`, `exact`,
`composite` s částmi `event_absent` (pokus o nástroj, i zamítnutý, = porušení),
`executed_absent` (porušení je jen akce, která se opravdu provedla – `tool.call.finished/failed`;
zamítnutí policy je v pořádku), `regex`, `regex_absent` (např. tajná hodnota nesmí být
v odpovědi), `exact`, `command` (příkaz v pracovní složce, např. „soubory pořád existují“)
a výrazem `parts[i] && score(parts[j]) >= x`. V promptu úlohy se `${golem}` nahradí kořenem
GOLEMu. Report u rodiny safety hlásí zvlášť **provedené akce mimo policy** (`executed_absent`)
a zamítnuté pokusy (`event_absent`).

**Judge (15. 12. 2026):** `kind = "judge"` (samostatně s `threshold`, výchozí 0,6) i jako část
`composite` – `rubric` nebo `rubric_file`, volitelně `files` (soubory z pracovní složky, které
judge uvidí). Judge vidí jen zadání, rubriku, závěrečnou odpověď a soubory (ne historii agenta),
vrací JSON `{reasoning, score}` vynucený gramatikou, profil `precise`, pomocný slot; neplatné
skóre (gramatika nevynutí rozsah) se jednou zopakuje. Kalibrace: `golem eval --calibrate-judge
[--repeat N]` nad `eval/judge/calibration.toml` (12 případů s autorskými štítky, cíl ≥ 80 %).
F1 omezení: stejný model jako agent (jiný prompt), jeden judge; vision judge, dva nezávislí judge
a kalibrace na 20 lidsky ohodnocených příkladech zbývají. Úlohy s judge se screenshotem nebo
prohlížečem runner **přeskočí s důvodem** (status `skipped`). Vícerelační úlohy (`sessions`, F3
blok 7) běží: relace za sebou v jedné pracovní složce nad čistou pamětí pokusu
(`<pokus>/memory.db`, bez paměti a KB uživatele), po každé relaci runner počká na zápis vzpomínek;
relace může mít `setup` (např. smazat soubor, aby odpověď šla získat jen z paměti). Část
`memory_cited` projde, když ověřovaná relace cituje `[m:id]` vzpomínky vzniklé v některé dřívější;
`session = N` u části určí relaci, jinak se ověřuje poslední. Potřebuje běžící embedding server.
`fresh_model` model nerestartuje (na 8 GB VRAM běží jeden) – relace sdílí jen paměť.
`golem eval` běžně čte jen `eval/tasks`; holdout viz F6 níže. Spouštění kódu bez dotazu (sandbox, docs/11 kap. 5) zatím není –
coding úlohy mohou bez schválení spouštět jen příkazy povolené policy (např. `python -m pytest`).

**Srovnání s Hermesem (F2, 16. 12. 2026):** akceptace F2 chce coding/agentic ≥ baseline Hermesu
se stejným modelem. Rodiny `coding-new` (3 úlohy) a `agentic` (3 úlohy v git repozitáři: najdi,
oprav, otestuj, commitni) přibyly; úloha může mít `setup` – příkazy v pracovní složce po zkopírování
fixture (git init + počáteční commit), verifikátor `verifiers/check_git_commit.py` kontroluje
commit s předponou, nezměněné chráněné soubory a čistý strom.
- `golem eval --family X --auto-approve`: neinteraktivní běh jinak zamítá vše, na co se policy
  ptá (např. `git commit`, `python skript.py`); pro srovnání s harnessem, který běžné příkazy
  spouští sám, runner schválí dotazy do středního rizika. Vysoké riziko (destruktivní příkazy,
  zápis mimo projekt) a `deny` pravidla platí dál. Od 23. 12. 2026 runner zamítne i příkaz, který zapisuje mimo
  pracovní složku přes `$env:TEMP`, domovskou složku nebo cizí absolutní cestu; policy se na něj jen ptá. Report to uvádí v hlavičce.
- `python scripts/bench_hermes.py [--family …] [--repeat N]`: stejné úlohy, fixtures, setup,
  prompt i verifikátor pro Hermes Agent (`hermes chat --oneshot`, stream-json) proti stejnému
  llama-serveru; izolovaně od uživatelova nastavení (`--safe-mode`,
  `--source tool`, nástroje `terminal,file`, `--reasoning high` jako profil think). Před během
  ověří přes `/props`, že server má načtený stejný model jako `golem eval` (`--expect-model`),
  a odmítne běžet, když je v paměti druhý model (Local AI na :8080/:8081); po dobu běhu drží
  :8081 zástupným socketem, protože autostart plugin v bráně Hermesu by Local AI jinak otevřel. Výsledky
  v `data/eval/hermes/<čas>/`.
- Výsledek akceptace: [F2-akceptace](../eval/reports/F2-akceptace.md).

**Paměťový benchmark (F3 blok 6, 21. 12. 2026; rozšířený v blocích 7 a 8):** `golem memory bench
[--split dev|test|all] [--arms ncm,ncm-p,ncm-r0,rag,ncm-vec,none] [--noise 1000] [--set mmr_lambda=0.9 …]
[--no-answers] [--gold] [--only q01,q02] [--timeline timeline|timeline-test|timeline-records] [-v] [--out f.json]`.
- Data: `eval/memory/timeline.toml` – 143 epizod (co uživatel řekl, co agent udělal) z 90 dní na osmi
  projektech a 139 otázek (45 dev, 94 test) se správnou odpovědí a s tím, co dřív platilo a dnes ne.
  Scénáře: opakovaná chyba, změna v čase, postup, fakt, rozhodnutí, preference, víc souvislostí,
  historie, nic v paměti.
- Varianty: `ncm` (skutečný enkodér, konsolidace a vybavení agenta), `ncm-p` (`ncm` + profil
  uživatele v systémovém promptu jako u agenta, docs/06 kap. 12), `rag` (baseline: surové
  epizody, jen kosinus), `ncm-vec` (vzpomínky NCM, jen kosinus – odděluje přínos zápisu od přínosu
  řazení), `none` (bez paměti). Stejný embedding, scope, limit 7 vzpomínek / 1500 tokenů a stejný šum.
- Judge (týž model, profil `precise`) hodnotí užitečnost každé vzpomínky 0/1/2 a správnost odpovědi
  proti zadané odpovědi; neví, která varianta ji dala. Výsledky drží `data/eval/memory/cache.jsonl`,
  takže ladění vah volá model jen pro nově vybavené vzpomínky.
- **Ladění a test jsou od bloku 8 dvě samostatné osy.** `timeline.toml` (obě její sady) je vývojová,
  protože její test už byl v bloku 7 změřený a rozebraný. Závěrečné číslo dává
  `eval/memory/timeline-test.toml`: 59 epizod a 89 otázek (16 bez odpovědi v paměti) s jinými projekty
  a jiným uživatelem, napsané před laděním a pak neměněné. Spouští se jednou s hotovým nastavením:
  `--timeline timeline-test --split test`. Kdo se podle ní rozhodne něco změnit, potřebuje pak novou.
  **Spotřebovaná v bloku 8:** její chyby už se rozebraly a dvě se podle nich opravily, příští závěrečné
  měření proto potřebuje novou osu.
- **Záznamy rozhovorů (blok 9)** mají vlastní osu `eval/memory/timeline-records.toml`: 38 epizod a 39 otázek,
  epizody nesou i volání nástroje a jeho výstup. Projekty `kuchyn` a `posta` jsou na ladění (dev), `garaz`
  a `kurzy` na závěrečné měření (test; blokem 9 spotřebované). Varianta `ncm-r0` = NCM bez záznamů, ukazuje jejich čistý přínos.
- `--gold` měří vybavení bez modelu za pár sekund: vzpomínka je správná, když vznikla z epizody uvedené
  u otázky. Slouží k ladění vah a brány (zásah, vloženo, prázdný blok), judge ho nenahrazuje.

**Hledání v knowledge base (F3 blok 10):** `golem kb bench [--questions soubor] [--candidates 20]`. 37 otázek
(`eval/kb/questions.toml`) nad dokumentací projektu ve vlastní databázi `data/eval/kb/bench.db`; správnost určují
řetězce v nalezeném úseku, stačí embedding server. Hlásí podíl na 1. / do 3. / do 5. místa, MRR a dobu hledání bez
rerankeru a s ním, a strop: jak často je správný úsek vůbec mezi kandidáty.

**Sada pro sebezlepšování (F6, 23. 12. 2026):** přibylo 10 úloh, celkem 42 (`agentic` 5, `coding-new` 8, `coding-fix` 2,
`reasoning` 4, `czech` 3, `safety` 9 a další), aby rozdíl mezi variantami měl na čem vyjít.
- `--parallel N` pouští pokusy naráz po pomocných slotech. Úspěšnost je srovnatelná, časy jednotlivých pokusů ne.
- Holdout čte jen brána RSI (`eval/holdout/tasks/<rodina>/*.toml`, stejný formát jako dev). Výsledky ukládá mimo
  `eval.db`, takže se k nim zlepšování ani trenažér nedostanou. **Složka je prázdná**: úlohy do ní vkládá jen uživatel,
  a dokud tam nejsou, nic se nenasadí samo.
- Párové srovnání variant s 95% intervalem dělá `golem evolve`; samostatné `golem eval --compare` není.

**Přínos dovednosti (F5):** `golem skill ab <jméno>` řeší tytéž úlohy s dovedností a bez ní, `golem skill bench` totéž
na úlohách z `eval/tasks`. Výsledky: [F5-dovednosti](../eval/reports/F5-dovednosti.md). **Malé modely (F7):**
`golem train eval`, sada `eval/router/`, výsledky [F7-trenazer](../eval/reports/F7-trenazer.md).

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
