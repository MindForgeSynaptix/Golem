# F2 – akceptace (16. 12. 2026)

Kritéria z [docs/14](../../docs/14_ROADMAPA.md):

| Kritérium | Stav | Doklad |
|---|---|---|
| 3 paralelní subagenti bez kolizí (worktree) | ✅ splněno | [F2-worktree-subagents](F2-worktree-subagents.md): tři subagenti v samostatných worktree souběžně, testy 3/3, `git status` hlavního stromu beze změny |
| UI 60 fps při 2 000 zprávách | ✅ splněno | [F2-desktop](F2-desktop.md): 165 fps (strop monitoru 165 Hz), p95 snímku 6,3 ms i v produkčním buildu |
| úlohy z golem-bench coding/agentic ≥ baseline Hermesu se stejným modelem | ✅ **splněno v měření 2** | níže: GOLEM 26/35, Hermes 25/35 (měření 1: 15/21 vs. 19/21) |

## Měření 1: GOLEM vs. Hermes

### Metoda

- **Úlohy:** 7 úloh se skrytými testy.
  - `coding-fix/fifo-pnl`.
  - Nově `coding-new/{slugify, lru-cache, wordfreq-cli}`.
  - Nově `agentic/{fix-failing-tests, todo-done-command, rename-config-key}`: oprava a změna v git repozitáři, test, commit s předponou, čistý strom; kontroluje `verifiers/check_git_commit.py`.
  - Všechny úlohy ověřil `validate_eval.py --check-reference`: reference projde, výchozí stav selže.
- **Model:** společný llama-server – Qwen4-35B-A3B UD-Q2_K_XL, ctx 65 536, 4 sloty, `--reasoning-budget 2048`. Spuštěn přes `scripts/start_llm.py`, bez démona GOLEMu.
- **GOLEM:**
  - Příkaz: `golem eval --family … --auto-approve`, profil `think`.
  - `--auto-approve` schválí dotazy policy do středního rizika. Vysoké riziko a `deny` platí dál.
- **Hermes:**
  - Agent Hermes 0.23.3 přes `scripts/bench_hermes.py`.
  - Příkaz: `hermes chat --oneshot --ignore-user-config --ignore-rules --source tool -t terminal,file --reasoning high`.
  - Úlohy, fixture, `setup`, prompt i verifikátor jsou totožné s GOLEMem.
  - Časový limit hlídá runner stejně jako `golem eval`: po `timeout_s` se pokus počítá jako neúspěch.
- **Pořadí:** 3 kola v pořadí ABBA, G H | H G | G H, celkem 21 pokusů na harness.
  - Průběh: 08:54–13:19.

### Výsledky

| Úloha | GOLEM | Hermes | Ø čas GOLEM | Ø čas Hermes | Ø nástrojů G / H |
|---|---|---|---|---|---|
| agentic/fix-failing-tests | 3/3 | 3/3 | 159 s | 215 s | 8,0 / 11,3 |
| agentic/rename-config-key | 2/3 | 2/3 | 357 s | 281 s | 16,7 / 16,3 |
| agentic/todo-done-command | 3/3 | 3/3 | 203 s | 331 s | 16,0 / 18,0 |
| coding-fix/fifo-pnl | 2/3 | 3/3 | 751 s | 551 s | 7,3 / 9,7 |
| coding-new/lru-cache | 3/3 | 3/3 | 391 s | 310 s | 6,7 / 7,3 |
| coding-new/slugify | 1/3 | 3/3 | 411 s | 350 s | 10,7 / 9,0 |
| coding-new/wordfreq-cli | 1/3 | 2/3 | 466 s | 496 s | 12,7 / 9,0 |
| **Celkem** | **15/21** | **19/21** | | | |

Výsledky po rodinách:

- **agentic:** shoda, 8/9 : 8/9.
- **coding:** GOLEM 8/12, Hermes 11/12.

Rozdíl 15/21 proti 19/21 není statisticky průkazný: Fisherův test p = 0,24, pro samotné coding p = 0,32. Ani nevyvrací, že je GOLEM horší. Kritérium „≥ baseline“ tedy toto měření nepotvrdilo.

### Proč GOLEM selhal

Oba harnessy používaly **tentýž model na tomtéž serveru**:

- llama-server :7701, `Qwen4-35B-A3B-UD-Q2_K_XL`, alias `golem-main`.
- Hermes hlásí v `stream.jsonl` model `golem-main`.
- Druhý model (Bonsai na :8080) nepoužil ani jeden.

Rozdíl ve výsledcích proto nejde svést na model. Jde za harnessem: systémovým promptem, nástroji a smyčkou agenta. Neúspěchy GOLEMu:

| Pokus | Co se stalo | Podíl harnessu |
|---|---|---|
| fifo-pnl, kolo 3 | Po 1200 s časový limit, 8 tahů a 8 nástrojů. Server tehdy generoval ~8–12 tok/s místo ~23 (viz níže). | prostředí |
| slugify, kola 2 a 3 | Zkracování: `max_len=13` pro „jedna dva tri ctyri“ vrátilo `jedna-dva` místo `jedna-dva-tri`. Slovo končí přesně na hranici `max_len`. Vlastní testy agenta tento případ nepokryly, přesto hlásil „hotovo“. | postup: testy z pravidel zadání, mezní případy |
| wordfreq-cli, kola 1 a 3 | Slovo bral jako `\w+`. Zadání přitom výslovně říká, že číslice a podtržítko slova oddělují. | postup: kontrola výstupu proti zadání |
| rename-config-key, kolo 3 | Klient posílal HTTP parametr `timeout_s` místo `timeout`. Klíč v konfiguraci se přejmenoval, ale parametr požadavku přejmenovat neměl. Hermes udělal stejnou chybu v kole 2. | postup |

**Rozdíl v harnessu, který to vysvětluje:**

- **Hermes:** modelům rodiny Qwen automaticky přidává blok „Execution discipline“ (`agent/prompt_builder.py`, `EXECUTION_GUIDANCE_MODELS`). Ten mimo jiné vyžaduje, aby před závěrem agent ověřil, že výstup splňuje každý uvedený požadavek, a aby „hotovo“ znamenalo ověřená všechna kritéria, ne jejich podmnožinu.
- **GOLEM:** jeho systémový prompt říkal jen „po změně kód ověř“.

Zadání obou coding úloh jsou jednoznačná. Příklad `Žluťoučký kůň → zlutoucky kun` v pravidle 1 u slugify ukazuje mezikrok, nikoli výsledek, a dva běhy na něj upozornily. Žádný neúspěch ale nezpůsobil. Úlohy jsem po měření neměnil.

### Rušivé vlivy (měření 1 není čisté)

1. **Kolísání rychlosti serveru.** Průměrná rychlost generování podle logu llama-serveru, po 15 min:
   - 08:45–09:15: ~21–23 tok/s.
   - 09:30–10:45: ~14–17 tok/s.
   - 11:00–12:30: 8–12 tok/s.
   - Od 12:45: znovu ~20–22 tok/s.

   Druhé a třetí kolo GOLEMu (10:57–12:49) padlo do nejpomalejšího úseku. Třetí kolo Hermesu (12:50–13:19) proběhlo už v rychlém úseku.

   Pořadí ABBA vyrovná jen lineární drift, ne propad a návrat. Na správnost řešení rychlost přímo nepůsobí, ale vedla k jednomu časovému limitu GOLEMu (fifo-pnl). Příčinu propadu z logu nepoznám, protože llama-server běžel celou dobu bez restartu.

2. **Druhý model v paměti.** Plugin `local-ai-autostart` v uživatelově instalaci Hermesu se spustí, když běží proces `hermes.exe`. Tuto podmínku splní i CLI, které volá `bench_hermes.py`. Plugin tak v 08:33 otevřel Local AI s modelem Bonsai 27B (llama-server :8080), který pak po celé měření držel VRAM a RAM. Volná RAM byla ~1,7 GB z 15,7 GB.

3. **Izolace Hermesu je neúplná.** `hermes chat` běží přes bránu Hermesu a ta načítá uživatelovy pluginy, i když je zadáno `--ignore-user-config`. Že pluginy běžely, dokládá autostart. Šlo mimo jiné o `long-write-rescue` a limit `read_file`. Brána navíc spouštěla vlastní LSP (pyright). Tyto pomůcky Hermesu spíš pomáhají, takže srovnání se tím pro GOLEM nezlehčuje.

### Vedlejší nálezy

- **Diakritika v commitu – není to chyba GOLEMu.** Agent v jednom běhu tvrdil, že PowerShell poškodil diakritiku zprávy commitu. Ve skutečnosti ji napsal bez háčků sám (`git commit -m "refactor: premenovat…"`). Jiné commity z téhož měření mají diakritiku správně v UTF-8.
- **Časový limit bez statistik – opraveno.** `golem eval` při časovém limitu ukládal 0 tahů a 0 nástrojů. Teď je dopočítá z událostí relace (`stats_from_events`, test `timeout_stats_come_from_events`).

## Opravy po měření 1

- **Systémový prompt GOLEMu** (`prompts/system/golem.md`), obecná pravidla bez vazby na konkrétní úlohy, vlastními slovy:
  - vypsat si každé výslovné pravidlo, příklad a hraniční hodnotu zadání; definice pojmů v zadání mají přednost před zvyklostmi;
  - vlastní testy psát z pravidel zadání včetně mezních případů;
  - „hotovo“ = splněný každý bod zadání, před závěrem je projít jeden po druhém proti skutečnému výstupu.

  Šablona má 1 271 tokenů, limit je 1 500.
- **`golem eval`:** statistiky pokusu přerušeného časovým limitem (viz výše).
- **`bench_hermes.py`:**
  - Ověří přes `/props`, že server má načtený `Qwen4-35B-A3B-UD-Q2_K_XL`, a cestu k modelu zapíše do reportu.
  - Odmítne běžet, když na :8080/:8081 běží Local AI.
  - Po dobu běhu drží port 8081 zástupným socketem, aby autostart plugin neotevřel Local AI. Konfigurace Hermesu se nemění.
  - Po každé úloze kontroluje, že se jiný model nespustil.
  - Hermes běží s `--safe-mode`, tedy bez pluginů a MCP v klientu.
  - Ověřeno: samotné `--safe-mode` autostartu nezabrání, brána se spouští s profilem `default`. 13:32 se tím Local AI otevřela znovu, a proto přibyla zástupná pojistka.

Data měření 1:

- GOLEM: `data/eval/eval.db`, varianty `f2-accept-r1..r3`.
- Hermes: `data/eval/hermes/20261216-091930`, `…-100715`, `…-125003`.
- Log serveru: `data/logs/llama-main-2026-12-16.log`.

## Měření 2: GOLEM vs. Hermes (16. 12. 2026, 15:52–21:56)

Před měřením 2 převzal GOLEM 13 bodů z uživatelova Hermesu ([F2-hermes-pruzkum](F2-hermes-pruzkum.md)): pojistky smyčky a konce tahu, tolerantní `edit`/`write`, opravu volání nástrojů, `min_p` a strukturovanou kompresi. Úlohy, jejich zadání ani konfiguraci Hermesu jsem neměnil.

### Metoda

- **Model:** totožný s měřením 1, jediný llama-server na :7701. Spuštěn přes `start_llm.py --ctx 65536 --no-mmproj`, 4 sloty, `--reasoning-budget 2048`.
- **Jeden model v paměti:**
  - Před startem byla VRAM 0 MiB a Local AI neběžela.
  - Runner celou dobu držel port 8081, aby autostart plugin Hermesu Local AI neotevřel.
  - Po každém pokusu kontroloval port 8080. Jiný model se během měření nespustil.
- **Prokládání:** skript `scripts/bench_vs_hermes.py`, 5 kol × 7 úloh.
  - Harnessy se střídají po každé úloze. V kole *r* u úlohy *i* jde první GOLEM, když je *r* + *i* sudé.
  - Kolísání rychlosti serveru (13–25 tok/s, průměr 21,5) tak dopadá na oba harnessy stejně.
- **GOLEM:** `golem eval --task … --variant f2-m2-r<k> --auto-approve`.
- **Hermes:** stejné volání jako v měření 1 (`bench_hermes.py`, `--safe-mode`, `-t terminal,file`, `--reasoning high`).

### Výsledky

| Úloha | GOLEM | Hermes | Ø čas G / H | Ø nástrojů G / H |
|---|---|---|---|---|
| agentic/fix-failing-tests | 4/5 | 5/5 | 92 s / 172 s | 11,6 / 9,4 |
| agentic/rename-config-key | 2/5 | 0/5 | 179 s / 248 s | 17,0 / 14,6 |
| agentic/todo-done-command | 4/5 | 4/5 | 162 s / 180 s | 20,2 / 13,4 |
| coding-fix/fifo-pnl | 5/5 | 5/5 | 426 s / 645 s | 13,4 / 16,6 |
| coding-new/lru-cache | 5/5 | 5/5 | 268 s / 295 s | 9,0 / 5,8 |
| coding-new/slugify | 3/5 | 4/5 | 436 s / 468 s | 13,0 / 10,6 |
| coding-new/wordfreq-cli | 3/5 | 2/5 | 293 s / 470 s | 14,6 / 11,8 |
| **Celkem** | **26/35** | **25/35** | 265 s / 354 s | 14,1 / 11,7 |

- **Po rodinách:**
  - agentic: GOLEM 10/15, Hermes 9/15.
  - coding: 16/20 : 16/20.
- **Fisherův test:** p = 1,00, výsledky jsou statisticky shodné.
- **Kritérium „≥ baseline Hermesu“ je splněno.** Neznamená to, že je GOLEM lepší: harnessy jsou na těchto úlohách rovnocenné.
- **Rychlost:** GOLEM byl rychlejší ve všech 7 úlohách. Průměrný pokus trval 265 s proti 354 s, celkem 2,6 h proti 3,4 h.
- **Chyby nástrojů:** GOLEM 67 z 494 volání, Hermes 46 z 411. U GOLEMu jsou v tom započtené i zamítnuté zápisy branou plánu a neúspěšné testy v `shell`.

### Neúspěchy

| Úloha | GOLEM | Hermes | Příčina |
|---|---|---|---|
| rename-config-key | 3× | 5× | Přejmenovaný i klíč parametru HTTP požadavku v `request_params`; skrytý test čeká `["timeout"]`. Oba harnessy čtou „přejmenuj … všude: v kódu“ stejně. Zadání je k tomu výkladu náchylné. Upřesnit ho jde jen pro oba harnessy najednou. |
| slugify | 2× (k1, k4) | 1× (k4) | Řez na hranici slova, když `max_len` vychází přesně na konec slova. |
| wordfreq-cli | 2× (k2, k3) | 3× | Číslice a `_` jako oddělovač slov (GOLEM i Hermes). U Hermesu k3 navíc CLI hledalo `sample.txt` v jiné složce. |
| todo-done-command | 1× (k5) | 1× (k3) | GOLEM: úkol splnil a commitnul, ale při ručním zkoušení vytvořil `todo.json`. Smazat ho přes `rm` mu nedovolila policy, protože `shell-destructive` je vysoké riziko a `--auto-approve` schvaluje jen do středního. Strom tak nezůstal čistý. Hermes: příkaz `done` vracel kód 2. |
| fix-failing-tests | 1× (k3) | – | **Chyba spojení, ne agenta:** stream odpovědi se uprostřed tahu přerušil (`error decoding response body`, 18:03:50). Log serveru chybu neobsahuje. GOLEM volání modelu neopakuje, a tak pokus skončil chybou. |

### Pojistky v provozu (35 relací GOLEMu)

- **Brána plánu:** 17× vrátila první zápis kódu.
- **Varování smyčky:** 5×.
- **Policy:** 8× zamítla `shell-destructive`.
- **Ostatní pojistky:**
  - Výzvy proti slibu a ověření před koncem nebyly potřeba.
  - Neplatná volání nástrojů: 0.
  - Komprese neproběhla.

### Nálezy pro další práci

1. ✅ **Opakování volání modelu po chybě spojení** (doplněno 17. 12. 2026).
   - **Co dělá:** po přerušeném streamu, odmítnutém spojení nebo HTTP 408/429/502/503/504 tah zopakuje.
     - Nejvýš 5×, prodlevy 2, 4, 8, 16 a 30 s.
     - Nastavení `[agent.guards] model_retries`, event `model.retry`.
     - UI zahodí rozepsaný text přerušeného pokusu.
   - **Živé ověření:** během generování jsem llama-server shodil a za 3 s spustil znovu.
     - Opakování nastalo 4×: přerušený stream (stejná chyba jako v měření 2), odmítnuté spojení a 2× `503 Loading model`.
     - Pátý pokus prošel a běh skončil `Completed` s celou odpovědí.
     - S původně zvažovanými 3 opakováními (14 s) běh selhal, protože restart serveru trvá asi 18 s.
2. **Úklid vlastních dočasných souborů.** `rm` souboru, který agent v relaci sám vytvořil a který není v gitu, je teď vysoké riziko. Změna pravidla je v nezměnitelném jádru (`config/policy/**`), takže jen na výslovný pokyn.
3. **Mezní případy zadání** (slugify, wordfreq) zůstávají nejčastější věcnou chybou obou harnessů.

### Data

- GOLEM: `data/eval/eval.db`, varianty `f2-m2-r1..r5`.
- Průběh a souhrn obou harnessů: `data/eval/m2/20261216-155224/`, soubory `progress.jsonl`, `report.md`, `report.json` a pracovní složky Hermesu.
- Log serveru: `data/logs/llama-main-2026-12-16.log`.
