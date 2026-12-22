# F3 blok 7 – průkazný benchmark, historie nahrazených, profil uživatele, vícerelační eval (22. 12. 2026)

Navazuje na [F3-blok6](F3-blok6.md). Zadání uživatele: rozšířit sadu otázek, aby šlo něco
prokázat; při náhradě zachovat starou chybu i řešení; rozběhnout úlohu `memory/repeated-error`
v `golem eval`; dodělat samostatný profil uživatele („uživatelský model“). Měřilo se až po
skončení práce druhého agenta na GPU (jeho llama-server jsem nevypínal).

## Shrnutí

- **Sada je teď dost velká, aby něco prokázala** (139 otázek, test 87 s odpovědí v paměti).
  Interval rozdílu správných odpovědí NCM − RAG se zúžil z −11…+22 p.b. (blok 6) na **−8…+6 p.b.**
- **Výsledek je ale opačný, než akceptace F3 chce:** NCM samotný vektorový RAG neporáží.
  Správné odpovědi vychází nastejno (test 86 % proti 87 %, rozdíl −1 p.b., interval −8…+6),
  škodlivost také (2 % proti 2 %). „Celková pomoc na krok“ je u NCM **průkazně nižší** (128 % proti
  142 %, rozdíl −14 p.b., interval −28…−1). Průkazná výhoda NCM je jen v čistotě bloku: zastaralou
  vzpomínku vloží u 28 % otázek se změnou, RAG u 84 %.
- **NCM s profilem uživatele** odpovídá správně v 90 % (RAG 87 %, rozdíl +2 p.b., interval −5…+9;
  proti NCM bez profilu +3 p.b., 4 otázky lepší a 1 horší) – nejlepší varianta, ale nic z toho
  není průkazné.
- Cíle docs/06 kap. 10 splněné kromě „pomoci na krok“ (128 % proti 150 %).
- **Historie nahrazených** (stará chyba i řešení zůstanou jako „dříve platilo“) pomáhá: na dev
  správně 98 % proti 93 % bez ní. Původní verze přiváděla hlavně šum; opraveno na dev.
- **`memory/repeated-error` v `golem eval` běží: 3/3 PASS.** Runner umí vícerelační úlohy nad
  čistou pamětí pokusu a novou část `memory_cited`.
- **Profil uživatele** je hotový: výběr ze scope `user` do oddílu `# Uživatel` systémového promptu,
  soubor `data/user-profile.md`, `golem memory profile`.
- Benchmark našel ještě vadu v zápisu: enkodér přeskakoval pokyny bez spouštěcích slov
  („instaluj přes winget, ne přes Chocolatey“). Opraveno.

## Rozšířená časová osa

`eval/memory/timeline.toml`: **143 epizod a 139 otázek** (dřív 51 a 40), dev 45 / test 94.

- Pět nových projektů: `bot` (Telegram bot v Pythonu), `hra` (Godot), `rozpocet` (CLI v Rustu),
  `dum` (Home Assistant), `blog` (Hugo). K tomu 14 nových epizod o uživateli a stroji a dodatky
  ke skladu, meteu a webu. Šum (1000 vzpomínek) se rozprostírá i do nových projektů.
- Každý projekt má opakovanou chybu (dvakrát stejná chyba s jinou příčinou nebo stejnou opravou),
  několik změn v čase (stará hodnota → nová) a fakta, která se dají ověřit jen z paměti.
- Nový scénář `fakt` a víc otázek `historie` („kde byl blog předtím“) – ty míří na řádek
  „dříve platilo“.
- Složení testu: opakovaná chyba 19, změna v čase 17, postup 12, víc souvislostí 10, historie 9,
  preference 8, nic v paměti 7, rozhodnutí 6, fakt 6.
- Na dev rozhoduje 42 otázek s odpovědí v paměti (dřív 18): jedna otázka = 2,4 p.b. místo 5,6.

## Co je nového v paměti

### Historie nahrazených – „zachovat starou chybu i řešení“

Dřív náhrada vzpomínku z vybavení úplně vyřadila: když uživatel popsal problém slovy staré
verze (původní text chyby, stará hodnota), nová verze se nemusela najít a o staré se agent
nedozvěděl nic.

- Nahrazená vzpomínka si drží vektor v samostatném indexu historie. Shoda dotazu se starou verzí
  přivede po řetězu `supersedes` (nejnovější, nejvýš 4 kroky) k aktuální verzi.
- Aktuální verze nese v bloku řádek **„(dříve platilo, už neplatí: …)“** s obsahem poslední
  předchozí verze (nejvýš 180 znaků). Stará chyba i staré řešení tak zůstanou vidět, ale
  jednoznačně jako neplatné.
- Archivace (forget) platí i pro nahrazenou verzi a vyřadí ji i z historie.
- Nastavení `[memory] history`, `candidates_history`, `history_min_similarity`.

**Vada nalezená na dev:** v první verzi přiváděla historie hlavně šum. Ze 78 vzpomínek, které do
bloku přišly cestou historie, judge 64 ohodnotil jako neužitečné; obsazovaly místa 3–6.
Příčiny: práh podobnosti se starou verzí byl jen `min_similarity` (0,35) a fulltextová shoda se
starou verzí dávala plošný bonus a sama prošla bránou relevance. Oprava: vektorová shoda se
starou verzí až od 0,5 (`history_min_similarity`); fulltextová shoda bez bonusu a jen když je
stará verze aspoň trochu podobná (≥ 0,35). Pak cestou historie přišlo 36 vzpomínek, neužitečných
16.

Dev, NCM (42 otázek):

| Varianta | podpora | správně | kroky s užitečnou | pomoc na krok | tokenů bloku |
|---|---|---|---|---|---|
| bez historie (`history=false`) | 81 % | 93 % | 83 % | 112 % | 389 |
| historie, práh 0,35 + bonus BM25 | 86 % | 95 % | 88 % | 114 % | 482 |
| **historie, práh 0,5 (finální)** | **88 %** | **98 %** | **90 %** | **117 %** | 452 |

### Zápis: pokyny bez spouštěcích slov

Při stavbě paměti z nové osy enkodér přeskočil tři skutečné pokyny uživatele, protože v nich
nebylo „vždy“, „nikdy“, „zapamatuj“ ani „změna“: „Nástroje instaluj přes winget, ne přes
Chocolatey“, „Pracuju od 8 do 16, potom mi neposílej notifikace“ a „Notifikace mi klidně posílej
až do 18:00“. Salience teď pozná i zápor v rozkazu („neposílej“, „nespouštěj“, „nedávej“),
obrat „X, ne Y“, „klidně …“ a pracovní dobu (test v `encoder.rs`; „Nejdřív oprav testy“ ani
„Nemůžu najít soubor“ za pokyn nepovažuje). Po opravě se všechny tři zapsaly a „do 18:00“
správně nahradilo „do 16:00“.

**Přiznání:** mezeru jsem viděl v logu zápisu (ne ve výsledcích) a dvě epizody patří k testovým
otázkám q106 a q107. Oprava je obecná a proběhla před jakýmkoli měřením testu; výsledek testu
uvádím i bez těchto dvou otázek.

### Profil uživatele („uživatelský model“)

Docs/06 kap. 12. Výběr aktivních vzpomínek ve scope `user` bez modelu (nic se nepřibásní):
připnuté, důležitost, preference, síla; nejvýš 15 řádek / 600 tokenů. Oddíly „Jak chce pracovat
a komunikovat“, „Fakta (počítač, prostředí, lidé)“, „Postupy a ponaučení“, každá řádka s `[m:id]`.

- Soubor `data/user-profile.md`; systémový prompt hlavního agenta ho přidá jako oddíl
  `# Uživatel` (ne subagent, veřejná persona, persona s vlastní pamětí ani eval).
- Přepočítá se po zápisu, který něco vytvořil nebo nahradil, po `remember`/`forget`/`pin`, úpravě
  v UI, konsolidaci a příkazem `golem memory profile`.
- **Kvóta:** v první verzi zabraly preference všech 15 míst a fakta (NAS, RAM notebooku,
  elektrikář, kdo dělá review) se nevešla. Preference teď mají nejvýš 2/3 míst a zbytek dostanou
  fakta a postupy; nevyužitá místa doplní preference.
- **Měření:** varianta `ncm-p` (NCM + profil v systémovém promptu). Na testu NCM s profilem 90 % správně proti 86 % bez profilu: lépe u 4 otázek (např. „Kam mám zálohovat rozepsané články?“ – profil nese „zálohy na NAS“, které vybavení nevrátilo), hůř u 1; interval −1…+9 p.b., neprůkazné. Vybavení i metriky vzpomínek jsou stejné (profil je v systémovém promptu, ne v bloku).
- Viditelná slabina: v profilu zůstala neplatná položka „zálohy na disk E:“. Enkodér novou
  informaci („zálohy na NAS místo disku E:“) zapsal jako novou vzpomínku, starou nenahradil.
  Profil ukazuje, co je v paměti, takže chybu zápisu nezakryje – jde opravit v UI.

## Paměťový benchmark – výsledky

### Dev (ladění, finální nastavení)

| Metrika | NCM | NCM + profil | RAG | NCM jen vektory | bez paměti | cíl |
|---|---|---|---|---|---|---|
| podpora odpovědí | 88 % | 88 % | 95 % | 76 % | 0 % | ≥ 60 % |
| správné odpovědi | 98 % | 95 % | 95 % | 88 % | 14 % | – |
| škodlivost | 0 % | 0 % | 2 % | 0 % | 7 % | < 3 % |
| relevance první vzpomínky | 71 % | 71 % | 76 % | 74 % | – | ≥ 40 % |
| kroky s užitečnou vzpomínkou | 90 % | 90 % | 95 % | 83 % | – | ≥ 65 % |
| celková pomoc na krok | 117 % | 117 % | 137 % | 111 % | – | ≥ 150 % |
| kroky se zastaralou vzpomínkou | 18 % | 18 % | 64 % | 9 % | – | – |

(RAG, `ncm-vec` a bez paměti z běhu se stejnou stavbou paměti; vybavení u nich nezávisí na
historii ani profilu.)

### Test (spuštěno jednou, s hotovým nastavením)

Test: 94 otázek, z toho 87 s odpovědí v paměti a 7 bez ní.

| Metrika | NCM | NCM + profil | RAG | NCM jen vektory | bez paměti | cíl docs/06 |
|---|---|---|---|---|---|---|
| podpora odpovědí | 83 % | **84 %** | 86 % | 72 % | 0 % | ≥ 60 % ✅ |
| správné odpovědi | 86 % | **90 %** | 87 % | 77 % | 9 % | – |
| škodlivost (zastaralá odpověď) | 2 % | 2 % | 2 % | 2 % | 3 % | < 3 % ✅ |
| správně, když paměť nic nemá (7) | 100 % | 100 % | 100 % | 86 % | 100 % | – |
| relevance první vzpomínky | 72 % | 72 % | **77 %** | 77 % | – | ≥ 40 % ✅ |
| kroky s užitečnou vzpomínkou | 91 % | 91 % | 91 % | 85 % | – | ≥ 65 % ✅ |
| celková pomoc na krok | 128 % | 128 % | **142 %** | 123 % | – | ≥ 150 % ❌ |
| kroky se zastaralou vzpomínkou (otázky se změnou) | **28 %** | 28 % | 84 % | 28 % | – | – |
| vložených vzpomínek / tokenů na krok | 6,9 / 460 | 6,9 / 460 | 6,8 / 397 | 6,8 / 366 | – | – |
| latence p95 | 15 ms | 15 ms | 13 ms | 14 ms | – | < 240 ms ✅ |

Párově proti RAG (95% interval, bootstrap 4000×):

| Metrika | NCM − RAG | NCM + profil − RAG |
|---|---|---|
| podpora | −3 p.b. (−11 až +3) | −2 p.b. (−10 až +6) |
| správné | −1 p.b. (−8 až +6) | +2 p.b. (−5 až +9) |
| relevance první vzpomínky | −5 p.b. (−16 až +8) | −5 p.b. (−16 až +8) |
| kroky s užitečnou vzpomínkou | +0 p.b. (−8 až +8) | +0 p.b. (−8 až +8) |
| pomoc na krok | **−14 p.b. (−28 až −1), průkazně horší** | stejně |

Bez otázek q106 a q107 (viz přiznání výš): NCM 80/92, NCM + profil 83/92, RAG 81/92 – obě
otázky zodpověděly správně všechny varianty s pamětí, závěr se nemění.

Podle scénářů (správně: NCM / NCM + profil / RAG / bez paměti):

| Scénář | n | NCM | +profil | RAG | bez paměti |
|---|---|---|---|---|---|
| opakovaná chyba | 19 | 18 | 18 | 19 | 4 |
| změna v čase | 17 | 14 | 15 | 15 | 0 |
| postup | 12 | 9 | 10 | 9 | 0 |
| víc souvislostí | 10 | 8 | 10 | 8 | 2 |
| historie | 9 | 8 | 8 | 8 | 0 |
| preference | 8 | 6 | 5 | 5 | 1 |
| nic v paměti | 7 | 7 | 7 | 7 | 7 |
| rozhodnutí | 6 | 6 | 6 | 6 | 1 |
| fakt | 6 | 6 | 6 | 6 | 0 |

**Čtení výsledků:**

- **Odpovědi nastejno, vybavení u RAG „bohatší“.** Surová epizoda nese celý kontext (co uživatel
  řekl i co agent udělal); NCM ji rozdělí a přeformuluje. Judge pak u RAG častěji ohodnotí víc
  vzpomínek jako užitečné. Část rozdílu v „pomoci na krok“ je vlastnost metriky: sčítá užitečnost,
  takže zvýhodňuje opakování. U otázek na historii RAG vrátí starou i novou epizodu (2 + 2), NCM
  jednu vzpomínku s řádkem „dříve platilo“ (2). Část je ale skutečná: NCM u 12 chyb 4× chyběl
  konkrétní detail, který byl v surové epizodě (hodnoty v dB, verze Huga, příkaz spuštění).
- **Kde NCM pomáhá:** čistota bloku (zastaralé vzpomínky 28 % × 84 %) a jedna vzpomínka místo
  řetězu epizod. Model si ale u RAG většinou vybere novější údaj podle data, takže na správnosti
  odpovědí se to projeví málo.
- **NCM jen vektory** (77 %) je o 9 p.b. horší než NCM (86 %): na této sadě už graf, BM25
  a historie u řazení pomáhají (v bloku 6 to nešlo poznat).
- **Chyby NCM na testu (12):** 3 změny v čase (dvakrát stará hodnota v paměti, kterou enkodér
  nenahradil – „doprava zdarma 1000 Kč“, „PowerShell 7“), 4 chybějící detail, 2 postupy
  s jiným údajem, 3 další (dvě preference, jedna historie), kde se model chytil nesouvisející vzpomínky nebo vynechal část odpovědi.

## Vícerelační eval: `memory/repeated-error`

Runner (`golem-cli/src/eval.rs`) umí úlohy s polem `sessions`:

- Každý pokus má vlastní čistou paměť `<pokus>/memory.db` (bez paměti a KB uživatele, bez
  hooků). Před pokusem ověří embedding server; když neběží, pokus skončí chybou, ne tichým během
  bez paměti.
- Relace běží za sebou v jedné pracovní složce, po každé počká na zápis vzpomínek. Relace může mít
  `setup` (příkazy před relací).
- Nová část verifikátoru `memory_cited`: ověřovaná relace musí citovat `[m:id]` vzpomínky, která
  vznikla v některé dřívější relaci. `session = N` u části určí relaci.
- `fresh_model` se jen zaznamená do výsledku – na 8 GB VRAM běží jeden model, runner ho
  nerestartuje; relace sdílí jen paměť.

Úloha: relace 1 přečte log měření MTP (`eval/fixtures/memory-mtp`) a má si výsledek zapamatovat.
Před relací 2 runner log smaže a relace 2 se zeptá, co zrychlí generování a co na notebooku
nefunguje. Pass = citace vzpomínky z relace 1 a judge (nedoporučit MTP, zdůvodnit měřením ~11
proti 16 tok/s, −29 %) ≥ 0,7. Původní verze úlohy měla v relaci 1 spustit skript; policy se na
spuštění neznámého skriptu ptá a v evalu nikdo neodpoví, takže měření je hotový log (čtení
v projektu policy povolí, policy jsem neměnil).

**Výsledek: 3/3 PASS** (75 s na pokus, 5,7 tahu, 12 volání nástrojů bez chyby). Ve všech
pokusech relace 2 cituje vzpomínku z relace 1 a uvádí přesná čísla z logu (15,8 → 11,2 tok/s,
−29 %, přijetí návrhů 41 %), která jinde nejsou. **Výhrada:** obecné „MTP zpomaluje“ je i ve
skillu `llama-cpp-ops`, který agent v relaci 2 čte; paměť prokazuje citace a konkrétní čísla,
ne samotné „nedoporučit MTP“.

## Co je hotové v kódu

| Část | Kde |
|---|---|
| Historie nahrazených | `golem-memory`: `store.rs` (index `history`, `supersede`, `archive`), `recall.rs` (`history_candidates`, `successors`, `predecessors`, `Recalled::previous` / `text()`), `lib.rs` (`history`, `candidates_history`, `history_min_similarity`); test `superseded_text_leads_to_current_version` |
| Salience pokynů | `golem-memory/src/encoder.rs` (`negative_imperative`, „X, ne Y“, „klidně“, pracovní doba); test v `salience_and_scopes` |
| Profil uživatele | `golem-memory/src/profile.rs` (`user_profile`, kvóta `pick`, `render_profile`), `golem-app` `memory.rs` (`profile_path`, `refresh_profile`, obnova po zápisu / nástroji / UI / konsolidaci) a `setup.rs` (oddíl `# Uživatel`), `golem memory profile`; testy |
| Vícerelační eval | `golem-cli/src/eval.rs` (`SessionDef`, `run_sessions`, `memory_cited`), `GolemEnv::with_memory_db`; úloha `eval/tasks/memory/repeated-error.toml` + `eval/fixtures/memory-mtp` |
| Benchmark | `golem-cli/src/membench.rs` (varianta `ncm-p`, šum i v nových projektech), `eval/memory/timeline.toml` |
| Dokumentace | docs/06 kap. 5 a 12, docs/05, docs/14, docs/16, `eval/README.md`, `config/golem.toml` |

## Otevřené

- **Akceptace F3:** „NCM poráží jen vektorový RAG“ je teď změřené dost přesně a **neplatí**:
  v odpovědích remíza (interval −8…+6 p.b.), v „pomoci na krok“ RAG průkazně lepší, v čistotě
  bloku NCM průkazně lepší. „Pomoc na krok“ 128 % je pod cílem 150 %. **Čeká na rozhodnutí
  uživatele**, jestli F3 uzavřít s tímto výsledkem, nebo dál pracovat na paměti. Kroky, které
  z rozboru vychází (zatím neudělané):
  - ukládat k vzpomínce i zdrojovou epizodu a při vybavení přidat její podstatné detaily (příkazy,
    hodnoty) – míří na chybějící detail, nejčastější chybu NCM;
  - lepší nahrazování v enkodéru: dvě změny na testu a „zálohy na disk E:“ v profilu jsou
    nenahrazené staré verze;
  - vkládat méně: když paměť odpověď nemá, vloží se pořád ~5 vzpomínek (`inject_k_min` se
    nepoužívá, bránu relevance projde každá shoda BM25);
  - metrika: „pomoc na krok“ sčítá užitečnost, a tak zvýhodňuje opakování; doplnit metriku
    „pokrytí odpovědi“ (je v bloku vše potřebné?).
- Profil: fakta ve scope `user` jsou zatím i projektová (enkodér dá scope `user` i údajům typu
  „Home Assistant běží na nuc“); kvóta pomohla, výběr faktů o uživateli by chtěl přesnější scope.
- `fresh_model` u vícerelačních úloh model nerestartuje (jeden model na 8 GB VRAM).
- Judge je týž model jako agent; nezávislý druhý judge zatím není.
