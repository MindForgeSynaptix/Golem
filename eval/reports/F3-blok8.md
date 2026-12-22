# F3 blok 8 – původní epizody, náhrady se sloučením, brána vložení (22. 12. 2026)

Navazuje na [F3-blok7](F3-blok7.md). Zadání uživatele: ukládat k vzpomínce i původní epizodu, aby se
neztrácely detaily; zlepšit nahrazování v enkodéru (v profilu zůstala neplatná „záloha na disk E:“);
vkládat do bloku méně vzpomínek, když paměť odpověď nemá.

## Shrnutí

Všechny tři změny jsou hotové, **vektorový RAG ale NCM na neviděných otázkách neporazila**: správně
88 % proti 95 % (−7 p.b., 95% interval −16 až +3, neprůkazné). Vkládá přitom zhruba třetinu vzpomínek
(2,2 × 6,4), zastaralou vzpomínku má v 26 % kroků proti 95 % a zastaralou odpověď nedala žádnou
(RAG 3 %). Na vývojové ose vychází 93 % proti 91 %, tam se ale ladilo. Test odhalil dvě chyby v nové
pojistce enkodéru; jsou opravené, na neviděných datech však znovu neměřené.

## Co se změnilo

### 1. Původní epizoda u vzpomínky

Vzpomínka je výtah z rozhovoru a výtah ztrácí hodnoty, příkazy a verze (v bloku 7 nejčastější chyba).

- Migrace `0008_memory_episodes.sql`: znění rozhovoru (po redakci tajemství), vazba vzpomínka → epizoda,
  úseky do 600 znaků s vektorem a fulltext.
- **Hledá se i v epizodách:** dotaz, který sedí na původní znění, přivede vzpomínku, která z něj vznikla.
- **Úsek jde do kontextu:** k nejvýš třem vybraným vzpomínkám se připojí nejpodobnější úsek, pokud ho
  vzpomínka už celý neobsahuje (`| původní záznam 3. 12. 2026: „…“`). Hodnota, kterou mezitím něco
  nahradilo, je označená `[dříve]`.
- **Celý řetěz změn:** u vzpomínky, která se měnila víckrát (SQLite → PostgreSQL 5433 → 5432), se prohledají
  všechny předchozí verze. K poslední se přidá ta, na kterou se dotaz ptá („ještě dřív: …“).
- Export a import, detail v UI (oddíl „Původní záznam“) i `golem memory show` epizody ukazují.

### 2. Nahrazování v enkodéru

- **Jedno porovnání s až 6 staršími** místo tří samostatných otázek; model píše nejdřív důvod, pak verdikt.
  Pásmo porovnání začíná na podobnosti 0,45 (dřív 0,60): přechod npm → pnpm měl jen 0,48.
- **Sloučení místo ztráty.** Když se změní jen část, nová vzpomínka převezme i to, co platí dál. Příklad ze
  zápisu: „Postup hráče se ukládá šifrovaně do `user://save.dat` … **Obsahuje úroveň, mince a čas. Ukládání
  se spouští vždy na checkpointu.**“ Sloučené znění se přijme jen tehdy, když neobsahuje žádnou hodnotu,
  která ve zdrojích není, a nechybí v něm nic, co přinesla nová vzpomínka.
- **Skoro stejný text s jinou hodnotou** („port 8020“ → „port 8035“) už není duplicita, ale změna.
- **Pojistka mezi projektem a uživatelem:** údaj z práce na projektu změní fakt o uživateli (a pravidlo
  uživatele údaj projektu) jen při podobnosti od 0,6 nebo společné hodnotě či jménu. Bez ní noční záloha
  databáze skladu zrušila „zálohy všech projektů jdou na NAS“. První verze pojistky měla chybu, viz
  „Opravy po testu“.
- **Zápis oznámení bez spouštěcích slov** („Zálohuju teď na NAS“) a dohnání neporovnaných vzpomínek
  ve spánku (nejvýš 20 za noc).
- Disk E: z bloku 7: záznam o zálohách na disk E: nová vzpomínka **nahradila** ve všech stavbách vývojové
  paměti s novým porovnáním a v konečné verzi už zálohy na NAS nic dalšího nezruší.

### 3. Brána vložení

Dřív měla nejlepší fulltextová shoda vždy skóre 1,0, i když s dotazem nesouvisela, a každá shoda bránou
prošla. Teď rozhoduje relevance = podobnost + 0,4 × podíl (vzácných) slov dotazu ve vzpomínce:

| Nastavení | Hodnota | Význam |
|---|---|---|
| `inject_min_relevance` | 0,42 | slabší se nevloží nikdy |
| `inject_max_drop` | 0,25 | ani výrazně horší než nejlepší (počítaná nejvýš jako 0,95) |
| `inject_strong_relevance` / `inject_k_min` | 0,6 / 4 | slabší jen doplní blok do čtyř |
| `weights.importance` | 0,3 (dřív 0,6) | důležitost ovlivňuje jen pořadí |
| `spread_decay` | 0,2 (dřív 0,5) | šíření po grafu nepřebíjí shodu |

Oprava spojená s chybou příčinnou hranou dědí relevanci své chyby. Bez embedding serveru platí samostatný
nízký práh nad slovy.

### Vady nalezené cestou

- **Redakce tajemství maskovala běžné věty:** „token čte ze souboru“ → „token [skryto] ze souboru“ a naopak
  z „heslo je X“ skryla slovo „je“ a X nechala vidět. Opraveno v `golem-types/src/redact.rs`: krátký
  pevný seznam běžných slov se nemaskuje a po „je“ se skryje až hodnota.
- Model občas vložil do české vzpomínky čínské slovo („Uživatel要求“). Znaky, které v rozhovoru nejsou, se
  vypustí.

## Jak se měřilo

- **Ladění:** `timeline.toml` (143 epizod, 139 otázek). Protože její test z bloku 7 už byl rozebraný, je od teď
  celá vývojová.
- **Závěrečný test:** nová osa `timeline-test.toml` – 59 epizod, 89 otázek (73 s odpovědí, 16 bez), jiné
  projekty a jiný uživatel. Napsaná před laděním, zmrazená (sha256 `d014dd40…`), vyhodnocená jednou.
- **Přerušený běh:** první spuštění s pěti variantami jsem kvůli času zastavil během hodnocení
  užitečnosti, dřív než vypsalo jakýkoli výsledek, a pustil znovu nad toutéž pamětí bez diagnostické
  varianty `ncm-vec`. Na nové ose proto `ncm-vec` změřená není.
- **Konečná brána nebyla před testem ohodnocená judgem.** Judge na vývojové ose porovnal dvě nastavení
  (3 / 0,2 / 0,39 a 4 / 0,25 / 0,42). Vybral jsem druhé a přidal strop 0,95 u nejlepší vzpomínky, ten
  ověřilo jen `--gold`.
- **`--gold`**: měření vybavení bez modelu za 4 s, na ladění prahů. Konečné číslo dává judge.
- **Přiznání:** novou osu jsem psal já a znal jsem chyby z bloku 7. Pravidlo pro oznámení bez spouštěcích slov
  vzniklo s vědomím, že takové věty v datech jsou. Pojistka mezi projektem a uživatelem šla do testu jen
  s jednotkovým testem, bez nové stavby vývojové osy, a byla v ní chyba.
- **RAG podobnou bránu nemá:** vkládá až 7 epizod s podobností od 0,35. Část rozdílu v počtu vložených
  vzpomínek je proto jen v tomto nastavení, ne v principu.

## Výsledky

### Neviděný test (73 otázek s odpovědí v paměti + 16 bez ní, šum 1000)

| Metrika | NCM | NCM + profil | RAG | bez paměti | Cíl |
|---|---|---|---|---|---|
| Podpora odpovědí | 86 % | 84 % | **93 %** | 0 % | ≥ 60 % ✅ |
| Správné odpovědi | 88 % | 86 % | **95 %** | 5 % | |
| Škodlivost (zastaralá odpověď) | **0 %** | 1 % | 3 % | 4 % | < 3 % ✅ |
| Správně, když paměť nic nemá | 100 % | 100 % | 100 % | 100 % | |
| Relevance první vzpomínky | 86 % | 86 % | 85 % | – | ≥ 40 % ✅ |
| Kroky s užitečnou vzpomínkou | 92 % | 92 % | 96 % | – | ≥ 65 % ✅ |
| Celková pomoc na krok | 125 % | 125 % | 127 % | – | ≥ 150 % ❌ |
| Užitečných z vložených | **64 %** | 64 % | 23 % | – | |
| Kroky se zastaralou vzpomínkou | **26 %** | 26 % | 95 % | – | |
| Vložených vzpomínek na krok | **2,2** | 2,2 | 6,4 | – | |
| Tokenů bloku na krok | 349 | 349 | 381 | – | |
| Vloženo, když paměť nic nemá | **2,3** | 2,3 | 5,3 | – | |
| Latence p95 | 19 ms | 17 ms | 14 ms | – | < 240 ms ✅ |

NCM − RAG (párově, 95% interval): správně −7 p.b. [−16; +3], podpora −7 [−18; +3], první vzpomínka
+1 [−10; +12], užitečný krok −4 [−12; +4], pomoc −1 [−16; +14]. Nic z toho není průkazné, bodové
odhady správnosti ale mluví pro RAG. Rozdíly v počtu vložených a zastaralých vzpomínek interval spočítaný
nemají.

### Kde NCM na testu chybovala (9 ze 73)

| Příčina | Otázky |
|---|---|
| Epizoda se vůbec neuložila: agent odpověděl na otázku bez jediného nástroje, enkodér v tom nevidí signál | t15, t42, t43 |
| Údaj v bloku chyběl nebo byl neúplný (`jednou`, `--symlink-install`, dřívější délka výpůjčky) | t06, t17, t21 |
| Vzpomínka v bloku byla správná, odpověď ji nevyužila nebo spletla počet | t41, t61 |
| Preference se do bloku nedostala (s profilem odpověď správná) | t70 |

První skupina je záměr, ne přehlédnutí: u takové odpovědi se neví, odkud údaj je, a ukládání by do paměti
pouštělo i domněnky modelu. RAG ukládá vše, a proto tu vyhrává.

### Opravy po testu (na téhle ose už neměřené)

Rozbor testu a jeho profilu ukázal dvě vady pojistky mezi projektem a uživatelem:

1. **Fedora 41 i 43 vedle sebe v profilu.** Pojistka se řídila tím, jestli relace má projekt, a ten má
   každá. Bránila tak i nahrazení běžných faktů o uživateli. Teď platí jen pro údaje z odvedené práce
   a jméno pozná i skloňované („Fedora“ × „Fedoru“).
2. **Nastavení renderu v profilu.** Pravidlo „lekce nejvýš 12 minut“ se slilo s údajem projektu, protože
   pojistka hlídala jen jeden směr. Teď hlídá oba.

Obě situace po opravě vyšly správně v malé stavbě s ostrým enkodérem. Výsledek testu výše je **před** těmito
opravami; po nich se osa znovu nespouštěla, protože už není neviděná.

### Vývojová osa (129 otázek s odpovědí + 10 bez)

Slouží k ladění, čísla jsou proto optimistická. Judge hodnotil konečný kód jen pro NCM, RAG je z předchozího
běhu (na enkodéru nezávisí).

| Metrika | RAG | NCM při výběru brány (enkodér v3) | NCM konečný kód (enkodér v6) |
|---|---|---|---|
| Podpora odpovědí | 91 % | 91 % | 91 % |
| Správné odpovědi | 91 % | 93 % | 93 % |
| Škodlivost | 5 % | 0 % | 1 % |
| Správně, když paměť nic nemá (10 otázek) | 90 % | 100 % | 90 % |
| Relevance první vzpomínky | 76 % | 88 % | 86 % |
| Kroky s užitečnou vzpomínkou | 94 % | 95 % | 95 % |
| Celková pomoc na krok | 143 % | 116 % | 121 % |
| Užitečných z vložených | 26 % | 51 % | 53 % |
| Kroky se zastaralou vzpomínkou | 81 % | 6 % | 8 % |
| Vložených vzpomínek na krok | 6,8 | 2,5 | 2,5 |
| Vloženo, když paměť nic nemá | 5,6 | 2,2 | 2,4 |

Při výběru brány byla NCM proti RAG průkazně lepší v relevanci první vzpomínky (+12 p.b. [+5; +20])
a průkazně horší v pomoci na krok (−27 p.b. [−38; −16]). Správnost se nelišila (+2 p.b. [−3; +6]).
Na neviděné ose se náskok v první vzpomínce nepotvrdil (+1 p.b.).

## Co z toho plyne

- **Méně vložených vzpomínek:** splněno. Zhruba třetina proti RAG, i když paměť odpověď nemá (2,3 × 5,3).
  Prázdný blok to ale většinou není (na vývojové ose jen u 20 % otázek bez odpovědi, měřeno `--gold`).
- **Nahrazování:** disk E: zmizel, změny se slučují. Bezchybné to není, Fedoru odhalil až test.
- **Zdrojová epizoda:** pomáhá, ale jen u vzpomínek, které enkodér vytvořil. Co do paměti nezapsal, nenajde ani
  epizoda.
- **Akceptace F3 „NCM lepší než vektorový RAG“ splněná není.** NCM dává kratší a čistší blok bez zastaralých
  údajů, odpovědi ale na neviděných otázkách průkazně lepší nejsou a bodově jsou horší.

## Otevřené

- Rozhovory, ze kterých nevznikla vzpomínka, by šlo ukládat jako prohledatelné epizody bez volání modelu, označené
  jako neověřené. To by zacílilo na třetinu chyb testu.
- Pomoc na krok (125 %) pod cílem 150 %: metrika sčítá užitečnost, takže odměňuje i opakování. Méně
  vložených vzpomínek ji snižuje.
- Příští závěrečné měření potřebuje novou neviděnou osu.

## Kontroly

- `memory/repeated-error` 3/3 s konečným enkodérem, `validate_eval.py --check-reference` 32 úloh bez chyby,
  `tsc` bez chyby, `smoke_test.py` 7/8 (obrázky neprošly, protože model běžel bez `mmproj`).
- Testy celého workspace: 284 z 284. V dřívějších bězích, kdy byl počítač nejspíš vytížený, spadly
  dva časově citlivé testy v `golem-tools` (`rust_analyzer_end_to_end`, `background_job_lifecycle`);
  na volném počítači prošel celý balíček 4× ze 4.
- Ostrý `target/release/golem.exe` je sestavený s konečným kódem.
