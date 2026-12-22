# F3 blok 9 – záznamy rozhovorů bez vzpomínky (22. 12. 2026)

Navazuje na [F3-blok8](F3-blok8.md), kde tři z devíti chyb NCM měly jednu příčinu: rozhovor se vůbec neuložil.
Zadání uživatele: naprogramovat „neověřené epizody“ podle návrhu.

## Shrnutí

Když se uživatel jen na něco zeptá („kterou verzi Flasku máme?“), enkodér v tom nevidí nic trvalého
a dřív se ztratila i odpověď, kterou agent vyčetl ze souboru. Teď zůstane jako **záznam rozhovoru**:
v původním znění, bez volání modelu a s údajem, jestli ji agent zjistil nástrojem, nebo jen tvrdil.

Na 16 neviděných otázkách tohoto typu stouply správné odpovědi **z 38 % na 81 %** (+44 p.b., 95% interval
+19 až +69, průkazné). Zastaralou odpověď nedal žádnou a na otázky, na které paměť odpověď nemá, si nic
nevymyslel. **Vektorový RAG má na téže sadě 100 %**, takže NCM ho neporáží ani tady; vkládá ale 2,3 vzpomínky
místo 6,1.

## Jak to funguje

| Původ | Kdy vznikne | Co vidí model | Vloží se od relevance | Životnost |
|---|---|---|---|---|
| zjištěno | hodnota z odpovědi stojí ve výstupu nástroje (soubor, příkaz, hledání) | „agent to tehdy zjistil přes read requirements.txt“ | 0,8 | 90 dní |
| neověřeno | agent odpověděl na otázku bez práce nástrojů | „tohle jsi tehdy odpověděl; NEOVĚŘENO, bez podkladu“ | 0,85 a o 0,15 víc než nejlepší vzpomínka | 60 dní |

Životnost běží od vzniku nebo poslední citace, prošlé záznamy maže konsolidace. Nastavení: `record_*`
v `config/golem.toml`, `record_items = 0` všechno vypne.

Pojistky:

- Záznam se vloží, jen když na dotaz sedí líp než nejlepší vzpomínka v bloku. Je-li vzpomínka novější,
  nese poznámku „při rozporu platí ony“.
- Neukládá se odpověď, která jen opakuje vybavenou paměť (agent by si vlastní dohad potvrzoval), ani běh
  s nedůvěryhodným obsahem (web, MCP).
- Tvrzení nikdy nepřepíše zjištěný údaj a vloží se nejvýš jedno.
- Záznam nejde do profilu ani do reflexí a nenahrazuje vzpomínky. Agent ho umí jen skrýt, smazat ho může
  uživatel.

Kde je vidět: panel Paměť (Stav → „rozhovory bez vzpomínky“), `golem memory records`, export a import.

## Měření

Nová osa `eval/memory/timeline-records.toml`: 38 epizod i s výstupy nástrojů, 39 otázek, 1000 vzpomínek šumu.
Prahy se ladily jen na projektech `kuchyn` a `posta` (dev), `garaz` a `kurzy` jsou test. Otázky psal
stejný autor jako kód a cílí právě na tento druh rozhovorů, takže čísla neříkají, o kolik se paměť
zlepší v běžném provozu.

**Test (16 otázek s odpovědí v paměti, 4 bez ní):**

| Metrika | NCM | NCM bez záznamů | vektorový RAG |
|---|---|---|---|
| správné odpovědi | **81 %** | 38 % | 100 % |
| zastaralá odpověď | 0 % | 0 % | 0 % |
| správně, když paměť nic nemá | 100 % | 100 % | 100 % |
| kroky s užitečnou vzpomínkou | 81 % | 38 % | 100 % |
| celková pomoc na krok | 88 % | 44 % | 122 % |
| vložených vzpomínek na krok | 2,3 | 1,8 | 6,1 |
| tokenů bloku na krok | 200 | 163 | 302 |
| latence p95 | 102 ms | 28 ms | 22 ms |

NCM − RAG: správné odpovědi −19 p.b. (interval −38 až 0), pomoc na krok −34 p.b. (průkazně horší).

Tři chyby testu mají stejnou příčinu: záznam existuje, ale přeformulovaná otázka neprošla prahem
(„přes koho jdou platby“, „jaké čidlo jsi navrhoval“, „jak jsi radil vydávat nové lekce“). Podle testu se už
nic neměnilo.

**Dev (15 + 4 otázky):** správně 87 % (bez záznamů 40 %, RAG 100 %), žádná zastaralá odpověď. Na téhle sadě se ladilo.

**Regrese na staré ose** (`timeline.toml`, `--gold`, bez hodnocení modelem): na 139 otázkách bloků 7 a 8 vkládá NCM se záznamy přesně
totéž co bez nich (zásah 95 %, vloženo 2,6). Ze 143 epizod vznikl jen jeden záznam, běžnou paměť tedy
záznamy nezhoršily. Tahle osa ale nemá výstupy nástrojů, takže jejich častý vznik nezkouší.

## Změny během ladění na dev

- Krátké hodnoty se ve výstupu nástroje nepoznaly („7 minut“ proti `0/7`), takže doložený údaj skončil jako
  neověřený. Hodnota teď stačí jako samostatné číslo nebo slovo.
- Štítek „před použitím ověř“ model odradil tak, že existenci záznamu zapřel. Nové znění říká, že jde o jeho
  tehdejší odpověď a že má na chybějící podklad upozornit.
- Poznámka o novější vzpomínce se řídí nejlepší vzpomínkou v bloku, dřív chyběla, když relevance těsně
  nedosáhla 0,6.
- Životnost neověřených 30 → 60 dní: rady se uživatel ptá i po měsíci a půl.

První běh závěrečného testu byl kvůli druhé a třetí změně zastaven na začátku, před prvním výsledkem.

## Zkouška se skutečným agentem

Dočasný domov, Qwen4-35B-A3B Q2, čtyři samostatné relace:

1. „Za kolik hodin se mažou dočasné soubory podle server.toml?“ → agent soubor přečetl (36 hodin), vznikl záznam
   „zjištěno: read server.toml“.
2. „Je lepší gunicorn, nebo waitress?“ → odpověď bez nástrojů, záznam „neověřeno“.
3. Soubor smazaný, nová relace: „vzpomínám si … 36 hodinách [m:3GVCMF]“ a sám dodal, že to teď nemůže ověřit.
4. „Co jsi mi radil za server?“ → waitress s citací a poznámkou, že jde o neověřený záznam.

Z odpovědí 3 a 4, které vycházely z paměti, další záznamy nevznikly.

## Kontroly

293 testů celého workspace, clippy bez nových upozornění, kontrola typů desktopu, `validate_eval` (32 úloh)
a `check_env`. Panel Paměť vyzkoušený v prohlížeči (výpis, hledání, detail, smazání, otevření citace),
ne v sestavené aplikaci Tauri. Smoke test s modelem: 8/8 ve třech běhách, v prvním 7/8 (model do pole `jmeno`
napsal jen „Jan“).

## Otevřené

- Přeformulované otázky pod prahem: možnost je nižší práh, když v bloku není žádná silná vzpomínka. Chce to
  novou sadu, tahle testovací je tímto spotřebovaná.
- „Zjištěno“ znamená, že aspoň jedna hodnota z odpovědi stojí ve výstupu nástroje. Zbytek odpovědi doložený
  být nemusí.
- Akceptace F3 („NCM porazí vektorový RAG“) zůstává nesplněná.
