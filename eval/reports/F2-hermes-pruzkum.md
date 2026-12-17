# Průzkum uživatelova Hermesu: co převzít do GOLEMu (16. 12. 2026)

Před měřením 2 jsme prošli lokální instalaci Hermes Agent 0.23.3 a zjišťovali, co v ní pomáhá modelu Qwen4-35B-A3B Q2. Průzkum dělali čtyři subagenti a jen četli. Prošli:

- jádro Hermesu, tedy `hermes-agent` (upstream, git strom bez lokálních změn);
- 9 vlastních pluginů v `%LOCALAPPDATA%\hermes\plugins`;
- `config.yaml`, `SOUL.md` a skilly, včetně `ProjectHermes\shared_skills`;
- launcher Local AI (`local_ai_hermes.py`, `live_monitor.py`, `summary_flatten.py`).

Hermes je pod licencí MIT. Přebíráme principy a vlastní implementaci píšeme sami, v Rustu a česky.

## Co GOLEM už má

- **Komprese bez přemýšlení:** profil `fast`, cíl 2000 tokenů, historie zploštělá do prostého textu.
- **Kontext a model:** kontext 128K, `--reasoning-budget 2048`, DRY 0, KV cache q8_0.
- **Ochrana souborů:** kontrola čerstvosti souboru před zápisem či editací, nápověda „near matches“ u nenalezeného `old_string`, `write` v režimu `append` pro useknutý zápis.
- **Zacyklení:** `StuckDetector` po N stejných voláních nebo chybách zastaví běh a nechá model vše shrnout (16. 12. nahrazen `LoopGuard`, viz bod 9).
- **Stop hooky:** hooky `Stop` (uživatelské), které vrátí agenta k práci.
- **Pomocné bloky:** seznam úkolů (`todo`), LSP jako samostatný nástroj, checkpointy a rewind.

## Zjištěné rozdíly a návrh

### A. Volání modelu

1. **`min_p`.** Hermes neposílá žádné vzorkování, takže v měření 1 běžel s výchozím nastavením serveru: `min_p` 0.05 (llama.cpp) a teplota, top_p a top_k z GGUF (1.0 / 0.95 / 20). GOLEM v profilu `think` posílá `min_p = 0.0`. Při teplotě 1.0 a kvantizaci Q2 tak model častěji vybere nepravděpodobný token, což je chyba, kterou Hermes neměl. → `min_p = 0.05` v profilech `think` a `think-deep`.
2. **Kompresní požadavek.** Přidat stop sekvence `<tool_call>` a `<function=`, protože Qwen4 jinak místo souhrnu začne volat nástroj, a teplotu ≤ 0.3. Zbytek už GOLEM má.

### B. Konec tahu (runner)

3. **Nudge proti „zaseknutí slibem“.**
   - **Spouštěč:** odpověď bez volání nástroje, která končí ohlášením akce („teď spustím…“, „let me…“), je prázdná, obsahuje jen uvažování, nebo má `finish_reason=tool_calls` bez volání.
   - **Reakce:** do historie se vloží „[runtime] Pokračuj – proveď to voláním nástroje.“
   - **Limit:** nejvýš 2× za tah.
4. **Ověření před koncem (verify-on-stop).**
   - **Spouštěč:** agent v běhu změnil kód a po poslední změně neproběhl úspěšný test ani spuštění. Druhý spouštěč: `todo` má otevřené položky.
   - **Reakce:** agent dostane jednu až dvě výzvy „ověř / dokonči / vysvětli, proč nejde“.
   - **Proč:** přímo míří na neúspěchy z měření 1, kde agent hlásil „hotovo“ a neověřil mezní případy.

### C. Nástroje `edit` a `write`

5. **Tolerantní hledání `old_string`.** Kroky jdou po sobě:
   1. přesná shoda;
   2. ořezané řádky;
   3. normalizované mezery;
   4. pružné odsazení;
   5. unicode (uvozovky, pomlčky, nbsp);
   6. „kotva“ podle prvního a posledního řádku s podobností středu.

   Každá shoda musí být jedinečná a u nepřesné se připíše poznámka „zkontroluj diff“. Dále: odstraňovat prefixy čísel řádků z `read` (`  12→`) a poznat už aplikovanou změnu („už je v souboru, neposílej znovu“).
6. **Kontrola po zápisu.**
   - **Odmítnutí:** JSON, TOML a YAML, které nejdou naparsovat, se nezapíšou.
   - **Diagnostika:** LSP diagnostika vrací jen nové chyby, které zavedla tato editace.
   - **Výstup:** výsledek nástroje obsahuje krátký diff.
7. **Záchrana zápisu.**
   - **Dvojí escapování:** dvojitě escapovaný obsah (doslovné `\n` a žádný skutečný konec řádku) se dekóduje.
   - **Výpis místo obsahu:** obsah, který je ve skutečnosti výpisem `read` s čísly řádků, se odmítne.
   - **Přepis souboru:** při přepisu celého existujícího souboru se udělá záloha, protože checkpoint už existuje.

### D. Robustnost volání nástrojů

8. **Oprava argumentů a jmen.**
   - **Argumenty:** oprava JSON (koncové čárky, chybějící uzavírací závorky, řídicí znaky) a převod podle schématu („42“ → číslo, „true“ → bool).
   - **Jméno nástroje:** oprava překlepu nebo CamelCase a nejbližší shoda.
   - **Smíšená dávka:** platná volání proběhnou, chybu dostanou jen neplatná.
   - **Dnes:** GOLEM nevalidní volání jen odmítne s poznámkou.

### E. Smyčky

9. **Postupné zastavení.**
   - **Varování:** nejdřív poznámka k výsledku nástroje („stejné volání selhalo 2× – změň přístup“), teprve potom zastavení.
   - **Výjimka pro shell:** selhávající `shell` (červené testy) není smyčka.
   - **Reset:** úspěšná změna souboru počítadla vynuluje, to už GOLEM má.
   - **Opakovaný výsledek:** byte-identický výsledek čtení se nahradí odkazem a cyklus A,B,A,B se pozná.

### F. Kontext

10. **Strop `read`.** `read` velkého souboru bez `limit` vrátí nejvýš 300 řádků (dnes 2000) s radou: grep a pak `read` s `offset`. Důvod: v Hermesu 11× přečtený celý soubor o 44 KB stál 8 kompresí za 2 h.
11. **Komprese.**
    - **Levné ořezání:** před kompresí modelem se staré velké výstupy nástrojů nahradí jednořádkovým shrnutím (`[shell] cargo test → exit 1, 230 řádků | poslední: …`).
    - **Struktura souhrnu:** Hotové akce, Aktivní stav, Chyby a opravy, Neověřené hypotézy.

### G. Systémový prompt

12. **Doplnit z Hermesu, česky a stručně:**
    - Každá odpověď buď volá nástroj, nebo je finální výsledek. Nikdy nekončit plánem ani slibem.
    - Fakta o souborech a výpočty jen přes nástroje.
    - Pravidla editace:
      - krátký `old_string` zkopírovaný z aktuálního čtení;
      - „Did you mean“ je aktuální stav souboru;
      - dvakrát neúspěšná editace téhož místa → přepsat funkci;
      - neopakovat neúspěšné volání beze změny.
    - Nekreslit celý kód v přemýšlení.

    Prompt má dnes 1 271 tokenů a limit je 1 500 (docs/03). Buď limit zvýšit na ~2 200, nebo dát pravidla pro kód do skillu, který se načte automaticky. Prompt je stabilní prefix v KV cache, takže vyšší limit stojí jen jednorázový prefill.

### H. Brána plánu

13. **První zápis kódového souboru v běhu vyžaduje `todo` s ≥ 3 položkami** ve tvaru „požadavek – hotovo, když: konkrétní kontrola“. Krátký plán se napoprvé vrátí k doplnění, podruhé se přijme, aby se agent nezasekl (v Hermesu kvůli tomu jednou 200 opakování). Navazuje to na bod 4 (otevřené úkoly při konci).

### Nepřebírat

- **Specifické pro jiné prostředí:**
  - kontroly Three.js a `webcheck.py`, generování obrázků;
  - autostart Local AI;
  - `/C:/` → `/c/`: GOLEM na Windows používá PowerShell, ne Git Bash.
- **Pro situace, které v GOLEMu nenastávají:**
  - psaní po částech s markerem `@@CONTINUE@@`: bylo pro malé modely, uživatel ho 12. 12. sám zrušil;
  - progress-keeper: GOLEM relace je perzistentní a navazuje i po restartu;
  - automatická revize skillů lokálním modelem: Hermes ji vypnul, protože dělala rozbité duplikáty.

## Stav implementace (16. 12. 2026)

Uživatel schválil všech 13 bodů („Ano, všech 13“). Hotové, otestované unit testy a testy runneru se skriptovaným modelem, `cargo clippy -D warnings` čistý. Živý běh na modelu: viz níže.

| Bod | Stav | Kde |
|---|---|---|
| 1 `min_p` | ✅ 0,05 v `think` a `think-deep` | `config/golem.toml`, docs/03 kap. 4 |
| 2 Kompresní požadavek | ✅ profil `summary` (t 0,3, bez uvažování, `stop` `<tool_call>` / `<function=`), `compact_profile = "summary"` | `golem-llm` (`SamplingProfile::stop`) |
| 3 Nudge proti slibu | ✅ prázdná odpověď, jen uvažování, `tool_calls` bez volání, poslední věta ohlašuje akci; max 2× za běh, event `agent.nudge` | `crates/golem-agent/src/guards.rs` |
| 4 Verify-on-stop | ✅ změna kódového souboru bez následného spuštění/testu v `shell`, nebo otevřené `todo` z tohoto běhu; max 2×; nový stav `todo` `cancelled` | `guards.rs`, `todo.rs` |
| 5 Tolerantní `edit` | ✅ šest strategií (přesná, bez koncových mezer, bez odsazení s přeodsazením `new_text`, sloučené mezery, typografické znaky, kotva), vždy jen jednoznačně + poznámka; čísla řádků z `read`; „už provedeno“; chyba ukáže nejpodobnější místo | `crates/golem-tools/src/fuzzy.rs`, `fs.rs` |
| 6 Kontrola po zápisu | ✅ JSON a TOML fail-closed (JSON s komentáři – tsconfig, `.vscode` – se nekontroluje); LSP hlásí jen nové chyby; diff ve výsledku `edit`, +/− řádků u přepisu. ⚠️ YAML zatím ne – v závislostech není parser a nový crate by se musel stáhnout | `fuzzy.rs`, `lsp.rs` |
| 7 Záchrana zápisu | ✅ dvojí escapování se dekóduje; výpis s čísly řádků se očistí (místo odmítnutí – číslování jde po sobě, takže omyl je vyloučený); přepis se zkratkou „… zbytek beze změny“ se odmítne; záloha přepisu = checkpoint | `fuzzy.rs`, `fs.rs` |
| 8 Oprava volání | ✅ JSON: řídicí znaky v řetězcích, chybějící `}`/`]` za úplnou hodnotou. Useknutý řetězec se podle docs/03 kap. 8 („opravuje se jen syntaxe, nikdy obsah“) nedoplňuje – zapsal by se poloviční soubor. Jméno nástroje a argumenty podle schématu; smíšenou dávku GOLEM už zvládal | `golem-llm/src/repair.rs`, `golem-tools/src/repair.rs` |
| 9 Postupné zastavení | ✅ `LoopGuard` (nahradil `StuckDetector`): varování 3× stejné volání / 2× stejná chyba, stop 5× / 4×; neúspěšný `shell` se nepočítá; dedup identického čtení; cyklus A,B,A,B | `guards.rs`, `[agent.guards]` |
| 10 Strop `read` | ✅ bez `limit` u souboru > 300 řádků nebo > 16 KB jen prvních 300 řádků + rada | `fs.rs` |
| 11 Komprese | ✅ levné ořezání starých výstupů nástrojů (mimo posledních 12 zpráv, > 1 500 znaků) před voláním modelu; souhrn s oddíly Hotové akce, Aktivní stav, Chyby a opravy, Neověřené hypotézy | `golem-context/src/compact.rs`, `prompts/context/compaction.md` |
| 12 Systémový prompt | ✅ sekce „Každá odpověď“ a „Úpravy souborů“, fakta přes nástroje, plán v `todo`; 1 578 tokenů (`/tokenize`, limit zvýšen na 2 200 v docs/03) | `prompts/system/golem.md` |
| 13 Brána plánu | ✅ první `write`/`edit` kódového souboru v relaci bez `todo` s ≥ 3 položkami se vrátí; krátký plán jen jednou, prázdný nejvýš dvakrát; subagenti bránu nemají | `guards.rs` |

Všechna nastavení pojistek jsou v `[agent.guards]` v `config/golem.toml`.

### Živé ověření (16. 12. 2026, 14:25–14:32)

Stejný llama-server jako v měření 1 (Qwen4-35B-A3B UD-Q2_K_XL, `start_llm.py --ctx 65536 --no-mmproj`), `golem eval --auto-approve --variant f2-guards-smoke`, po 1 pokusu na úlohách, které v měření 1 selhávaly. Nejde o měření, jen o kontrolu, že pojistky běží:

- **`coding-new/slugify` ✗** (222 s, 11 tahů). Brána plánu vrátila první `write`, agent hned založil `todo` se 3 položkami ve tvaru „… – hotovo, když: …“ a zápis zopakoval. Pak napsal testy a spustil `pytest`. Neprošel skrytý test hrany: při `max_len=13` u „jedna dva tri ctyri“ má vyjít `jedna-dva-tri`, protože řez končí přesně na konci slova. Je to stejná chyba jako v měření 1. Vlastní testy agenta tuhle hranu nepokryly, přestože to o sobě tvrdil.
- **`agentic/rename-config-key` ✗** (171 s, 13 tahů). Plán, úpravy, testy i commit `refactor:` proběhly správně. Agent ale přejmenoval i klíč parametru HTTP požadavku v `request_params` a skrytý test čeká `["timeout"]`. Stejná chyba jako v měření 1. Zadání („přejmenuj konfigurační klíč … všude: v kódu“) se dá číst oběma způsoby.
- **Události:** `tool.call.denied` (plan_gate) 1×. Výzvy proti slibu a ověření před koncem nebyly potřeba, protože agent sám spouštěl testy. Oprava volání ani smyčky se neuplatnily, všechna volání byla validní (100 %).
- **Další kontroly:**
  - `smoke_test.py`: 7/8. Vision selže, protože model běží bez mmproj.
  - Požadavek s profilem `summary` vrátil souhrn za 4 s, bez uvažování a bez volání nástroje.
  - System prompt má 1 578 tokenů.

Pojistky tedy řeší průběh práce: zastavení slibem, neověřený konec, chybné editace a smyčky. Věcné chyby v mezních případech zadání neřeší. Ty v měření 1 tvořily většinu neúspěchů GOLEMu.

## Poznámky k měření 2

- Bod 1 (`min_p`) jen srovná vzorkování s tím, s čím Hermes v měření 1 skutečně běžel.
- Prompt Hermesu je jeho součást harnessu. Do měření patří, jak je.
- Model Bonsai spouštěl `model.default` v `config.yaml` Hermesu spolu s pluginem `local-ai-autostart`. Plugin uživatel 16. 12. vypnul. `bench_hermes.py` má navíc vlastní pojistku (zástupný socket na :8081).
