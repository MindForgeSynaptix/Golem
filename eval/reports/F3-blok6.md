# F3 blok 6 – paměťový benchmark a embedding na GPU (21. 12. 2026)

Navazuje na [F3-blok5](F3-blok5.md). Cíl podle docs/14 (akceptace F3) a docs/06 kap. 10–11:
změřit NCM proti baseline „jen vektorový RAG“, vyladit váhy a vyřešit pomalý první dotaz na
embedding po pauze (blok 2).

## Shrnutí

- **Akceptace F3 splněná jen zčásti.** Absolutní cíle z docs/06 kap. 10 NCM splňuje kromě
  „celkové pomoci na krok“ (142 % proti cíli 150 %). Že **NCM poráží** samotný vektorový RAG,
  benchmark neprokázal: na testovací sadě vychází nerozhodně (správné odpovědi 94 % proti 89 %,
  žádný rozdíl není průkazný při 18 otázkách).
- Benchmark našel a pomohl opravit tři vady v zápisu a řazení, které platily i pro skutečnou
  paměť: enkodér zahazoval zhruba polovinu užitečných epizod, nikdy nenahradil zastaralou
  vzpomínku a ACT-R složka skóre přebíjela podobnost.
- Embedding běží celý na GPU: vybavení na 10 000 vzpomínkách p95 25 ms (model nečinný) / 44 ms
  (model generuje); dřív 144 / 192 ms a po pauze až 530 ms. Předehřívání proto není potřeba.

## Embedding: GPU místo „CPU“

Měření z bloku 1 a 2 vycházelo z chybného předpokladu. CUDA build llama.cpp s
`--n-gpu-layers 0` **nepočítá na CPU**: přesouvá výpočty na GPU (op-offload). Karta po pár
sekundách klidu přejde do úsporného stavu a dotaz pak čeká, až se probudí. Hypotézy „probouzení
CPU“, E-jádra, page faulty ani rychlost RAM se nepotvrdily.

Embedding dotazu (~30 tokenů); hlavní model Qwen4-35B-A3B Q2 načtený, střídavě
gpu → dosud → gpu, stejné spuštění hlavního modelu (`start_llm.py --detach`):

| Varianta | Hlavní model: generování | Embedding při generování (p50 / max) | Po 3 s klidu | VRAM navíc |
|---|---|---|---|---|
| dosavadní (`--n-gpu-layers 0`, ctx 8192) | 14,5–15,8 tok/s | 162 / 361 ms | 370–527 ms | +234 MiB |
| **GPU, malé buffery** (`--n-gpu-layers 99 --ctx-size 2048 --ubatch-size 512 --parallel 1`) | 15,0–16,2 tok/s | 19–20 / 65–76 ms | 63–98 ms | +962 MiB |
| čisté CPU (`--device none`, 4–8 vláken, samostatně) | – | – | 186–276 ms | 0 |

GPU varianta hlavní model nezpomalila: `--fit` mu přidělí o to méně vrstev ve VRAM, ale rozdíl se
v rychlosti neprojevil. První dotaz po delším klidu: po 10 s 17 ms, po 30 s 131 ms.

**Změny:**

- `config/golem.toml` `[llm.embed]`: GPU s malými buffery, komentář s měřením a záložní CPU
  variantou (`--device none`).
- `golem-daemon`: embedding server startuje **před** hlavním modelem. Supervisor hlavního modelu
  počká, až embedding naběhne (nejvýš 30 s), aby s jeho pamětí počítal `--fit`. Živě ověřeno
  v izolovaném `GOLEM_HOME`: embedding připraven za 5 s, hlavní model startoval až po něm, oba
  odpovídají, VRAM 7,1 GB z 8 GB.
- `golem-llm` `HttpEmbedder`: kontext 2048 tokenů nestačí na dlouhé texty (server vrátí 400
  `exceed_context_size_error`). Text se pro vektor uřízne na 5000 znaků (téma nese začátek) a při
  odmítnutí ještě jednou na čtvrtinu (texty s hodně tokeny na znak). Úseky KB mají nejvýš 350 tokenů.
- Opraveny chybné údaje o „CPU 4 vláknech“ v docs/01, 02, 03, 06, 14 a poznámky v reportech
  F3-blok1 a F3-blok2.

**Latence vybavení** (`examples/recall_bench`, 10 000 uzlů, 100 dotazů, release):

| Stav hlavního modelu | celkem p50 | **p95** | embedding p95 | hledání p95 | graf p95 | skóre + MMR p95 |
|---|---|---|---|---|---|---|
| načtený, nečinný | 21 ms | **25 ms** | 14 ms | 8,5 ms | 2,0 ms | 1,5 ms |
| generuje ve 2 slotech | 39 ms | **44 ms** | 23 ms | 18 ms | 4,7 ms | 4,0 ms |

Limit 240 ms drží s velkou rezervou i pro první dotaz po pauze (~95–130 ms).

## Paměťový benchmark

`golem memory bench` (`golem-cli/src/membench.rs`) nad `eval/memory/timeline.toml`. Mimo
`eval/holdout`: holdout je nezměnitelné jádro.

- **Časová osa:** 51 epizod za 90 dní ve třech projektech (sklad – Python/FastAPI, meteo –
  Rust/ESP32, web – React) a relace mimo projekt. Obsahuje 13 epizod o uživateli a stroji
  a 3 epizody bez trvalé hodnoty. Jména, cesty a adresy jsou smyšlené.
- **Otázky:** 40 otázek „z dneška“, 20 dev (ladění) a 20 test (jen závěrečné měření). Každá má
  správnou odpověď a údaj, co dřív platilo a dnes ne. Scénáře: opakovaná chyba (14), změna v čase
  (9), postup (5), rozhodnutí (2), preference (2), víc souvislostí (3), historie (1), nic v paměti
  (4, z toho 2 obecné znalosti a 2 neznámé údaje).
- **Stavba (cache v `data/eval/memory/`):** epizody se přehrají od nejstarší s posunutým časem
  (`SqliteMemory::backdate_since`).
  - NCM zapisuje skutečný enkodér (model, pomocný slot) a na konci proběhne jedna konsolidace.
  - RAG uloží surové epizody („Uživatel: … Agent: …“) bez deduplikace; relace mimo projekt má
    scope `global`, takže je RAG vidí všude (výhoda baseline).
  - Obě paměti dostanou stejných 1000 šumových vzpomínek z jiných modulů a projektů se stejnými
    vektory.
- **Varianty:**
  - `ncm`: vybavení agenta.
  - `rag`: baseline, jen kosinus nad surovými epizodami.
  - `ncm-vec`: paměť NCM, jen kosinus; odděluje přínos zápisu od přínosu řazení.
  - `none`: bez paměti.

  Všechny varianty mají stejný embedding, filtr scope, `min_similarity`, limit 7 vzpomínek /
  1500 tokenů a stejný blok `<vzpomínky>` s datem. Dotaz staví stejná funkce jako v agentovi
  (`MemorySettings::cue`).
- **Judge (týž Qwen4, profil `precise`, JSON schéma):**
  - Užitečnost vzpomínky pro otázku 0/1/2 a příznak „zastaralá“. Hodnotí se každá dvojice zvlášť
    a bez informace o variantě.
  - Správnost odpovědi proti zadané odpovědi a příznak „vydává neplatné za platné“.
  - Pole se zdůvodněním je ve schématu **první**: klíče jdou podle abecedy, takže původní `reason`
    by se generoval až po verdiktu. Chyba se našla před prvním hodnocením.
  - Výsledky drží cache, ladění vah proto volá model jen u nově vybavených vzpomínek.
- **Kontrola judge:** ručně jsem prošel 30 hodnocení užitečnosti (18 kladných, 12 nulových).
  Užitečná / neužitečná: shoda 30/30. Přesný stupeň: shoda 26/30 (87 %). Judge je spíš přísný,
  např. vzpomínku „projekt přešel na pnpm“ u otázky na příkaz `pnpm add` ohodnotil 1, ne 2.
- **Statistika:** párový bootstrap přes otázky (4000 vzorků, 95% interval).

### Vady nalezené na dev a jejich opravy

| Kolo (dev) | Změna | Podpora | Správně | 1. relevantní | Užitečná v kroku | Pomoc / krok | Zastaralá v bloku |
|---|---|---|---|---|---|---|---|
| RAG (baseline) | – | 89–94 % | 89–94 % | 83 % | 94 % | 122 % | 43 % |
| NCM 1 | enkodér po opravě klíčů | 78 % | 94 % | 61 % | 78 % | 94 % | 14 % |
| NCM 2 | + situace u vzpomínky | 83 % | 94 % | 44 % | 89 % | 111 % | 14 % |
| NCM 3 | + váhy `base` 0,02, `scope` 0,1 | 83 % | 94 % | 78 % | 89 % | 111 % | 14 % |

1. **Enkodér zahazoval užitečné epizody.** V původním běhu z 51 epizod nevzniklo nic u 17,
   i u „Zapamatuj si, že…“ a u chyb s příčinou a řešením. Model musel jako první token rozhodnout
   „prázdný seznam, nebo ne“. Oprava: pole `analysis` před `candidates` (krátké „co bude platit
   i za měsíc“) a upřesněný prompt `prompts/memory/extract.md` (ukládat i hotové změny, výslovné
   žádosti vždy, konkrétní hodnoty, `user` pro pravidla práce). Na 14 nezávislých vzorcích uložil
   užitečnou vzpomínku ve 12/12 případech (předtím 5/14) a u 4 epizod bez hodnoty vrátil prázdný
   seznam. Ve finální stavbě vzniklo 42 vzpomínek ze 48 epizod s hodnotou; prázdné zůstaly jen
   3 epizody bez trvalé hodnoty.
2. **Žádná zastaralá vzpomínka se nikdy nenahradila.** O vztahu rozhodoval model jen v pásmu
   podobnosti 0,80–0,92, skutečné změny mají ale 0,63–0,79. Na 18 nezávislých dvojicích
   (9 změn, 9 jiných faktů téhož tématu) model určil vztah 18× správně, jen se k nim nedostal.
   Oprava v `encoder.rs`:
   - pásmo 0,60–0,92 a až 3 nejbližší vzpomínky;
   - širší platnost smí nahradit užší (`ScopePolicy::may_replace`): nové pravidlo uživatele
     nahradí projektové, projektová výjimka obecné nezruší;
   - změnu obecné preference, kterou model označil za projektovou, převezme scope původní
     preference, pokud uživatel nemluví o projektu.

   Ve finální stavbě se nahradilo 8 vzpomínek (HTTP → MQTT, česky → anglicky, skript →
   GitHub Actions, 16 → 32 GB RAM, disk E: → NAS, port 5433 → 5432 …). Dvě náhrady ztratily
   kontext: lekce „dva modely zaplní RAM“ zmizela s upgradem na 32 GB a původní chyba
   „xtensa linker není v PATH“ splynula s pozdějším řešením.
3. **Vzpomínka ztratila slova uživatele.** Dotaz „háčky a čárky se rozsypaly“ nenašel vzpomínku
   „Excel otevřel CSV jako cp1250“, surová epizoda ano. Oprava („contextual retrieval“):
   - začátek zprávy uživatele jde do `summary`, do vektoru (`store::embed_text`) a díky FTS
     triggerům i do fulltextu;
   - duplicity a změny se porovnávají jen podle obsahu (`similar_by_content`), aby dvě věci
     z jedné zprávy nesplynuly;
   - re-embedding a ruční oprava situaci zachovají.

   Průměrná podobnost dotazu ke správné vzpomínce na dev vzrostla z 0,498 na 0,526 (surová
   epizoda 0,537).
4. **ACT-R složka přebíjela podobnost.** `base` má rozsah −12…3, takže i s vahou 0,1 posunula
   skóre o desetiny, víc než rozdíl mezi relevantní vzpomínkou a šumem. Bonus `scope` 0,4 zase
   dával přednost šumu z téhož projektu před vzpomínkami `user`/`global`. Ablace na dev:
   - samotné vektory nad pamětí NCM: první vzpomínka relevantní v 83 % případů;
   - plné skóre: 44 %;
   - plošina 78 % při `base` ≤ 0,02 a `scope` ≤ 0,1, bez ohledu na `bm25`, `importance`
     a `valence`.

   Zvolena nejmenší změna: `base` 0,1 → 0,02, `scope` 0,4 → 0,1 (config i výchozí hodnoty v kódu).

### Výsledek – test (spuštěno jednou, s hotovým nastavením)

| Metrika | NCM | RAG | NCM jen vektory | bez paměti | cíl docs/06 |
|---|---|---|---|---|---|
| podpora odpovědí | **89 %** | 89 % | 83 % | 0 % | ≥ 60 % ✅ |
| správné odpovědi | **94 %** | 89 % | 89 % | 11 % | – |
| škodlivost (zastaralá odpověď) | **0 %** | 0 % | 6 % | 6 % | < 3 % ✅ |
| správně, když paměť nic nemá (2 otázky) | 100 % | 100 % | 100 % | 100 % | – |
| relevance první vzpomínky | **72 %** | 72 % | 78 % | – | ≥ 40 % ✅ |
| kroky s užitečnou vzpomínkou | 89 % | **100 %** | 83 % | – | ≥ 65 % ✅ |
| celková pomoc na krok | **142 %** | 128 % | 131 % | – | ≥ 150 % ❌ |
| kroky se zastaralou vzpomínkou (otázky se změnou) | **50 %** | 100 % | 50 % | – | – |
| vložených vzpomínek / tokenů na krok | 6,9 / 394 | 6,2 / 369 | 6,2 / 337 | – | – |
| latence p95 (10K uzlů, viz výš) | 25–44 ms | – | – | – | < 240 ms ✅ |

NCM − RAG párově (95% interval):

| Metrika | Rozdíl | 95% interval |
|---|---|---|
| podpora | +0 p.b. | −22 až +22 |
| správné | +6 p.b. | −11 až +22 |
| relevance první vzpomínky | +0 p.b. | −28 až +28 |
| kroky s užitečnou vzpomínkou | −11 p.b. | −28 až 0 |
| pomoc na krok | +14 p.b. | −17 až +42 |

Žádný rozdíl není průkazný.

Podle scénářů (správné odpovědi NCM / RAG):

| Scénář | NCM | RAG |
|---|---|---|
| opakovaná chyba | 5/6 | 6/6 |
| změna v čase | 5/5 | 4/5 |
| postup | 2/2 | 1/2 |
| víc souvislostí | 2/2 | 2/2 |
| ostatní | 5/5 | 5/5 |

Dev s finálním nastavením: správné odpovědi 94 % proti 89 %, škodlivost 0 % proti 6 % (RAG jednou
poradil neplatný údaj), zastaralá vzpomínka v bloku 14 % proti 43 %. Ve všech metrikách
vybavení je NCM o 6–11 p.b. níž, opět nic průkazně.

**Čtení výsledků:**

- **Kde NCM pomáhá:** u změn v čase. Do bloku dává o polovinu méně zastaralých vzpomínek a na dev
  i testu odpovídá s neplatným údajem méně nebo stejně často. U RAG je zastaralá epizoda v bloku
  u každé otázky se změnou (test 100 %); model si většinou vybere novější podle data, ale ne vždy.
- **Kde NCM zaostává:** u opakovaných chyb. Surová epizoda nese přesná slova chyby a vektor ji
  najde lépe než přeformulovaná vzpomínka i se situací. Část rozdílu dělají dvě ztrátové náhrady
  (bod 2).
- **Graf, aktivace a BM25** k řazení na této sadě nic nepřidaly: `ncm-vec` je stejně dobré nebo
  lepší než `ncm`.
- **Malý vzorek:** 18 otázek s odpovědí na sadu → jedna otázka = 5,6 p.b. Na průkaznost rozdílu
  kolem 10 p.b. by bylo potřeba zhruba 150–200 otázek.

## Co je hotové v kódu

| Část | Kde |
|---|---|
| Benchmark | `golem-cli/src/membench.rs`, `golem memory bench [--split dev\|test\|all] [--arms …] [--noise N] [--set klíč=hodnota] [--no-answers] [--rebuild] [-v] [--out f.json]`; testy: platná časová osa, metriky a bootstrap, `--set` do vnořených vah, stabilní šum |
| Data | `eval/memory/timeline.toml` |
| Baseline a čas | `golem-memory/src/baseline.rs`: `recall_vector_only`, `backdate_since` |
| Sdílený dotaz | `golem-app` `MemorySettings::cue` (agent i benchmark), `embedder()` veřejný |
| Enkodér | `analysis` ve schématu, pásmo 0,60–0,92 a 3 kandidáti, `may_replace`, převzetí scope u změny obecné preference, situace v `summary`, porovnání podle obsahu; test enkodéru ověřuje `summary` |
| Úložiště | `store::embed_text`, `insert_redacted`, `similar_by_content`; re-embedding a `revise` se situací |
| Embedding | `[llm.embed]` na GPU, pořadí startu v démonovi, uříznutí dlouhých textů (test) |

## Otevřené

- **Akceptace F3:** „NCM poráží jen vektorový RAG“ není prokázané a „pomoc na krok“ je pod cílem.
  Další možné kroky (zatím neudělané):
  - rozšířit sadu otázek kvůli průkaznosti;
  - zachovat chybu i řešení při náhradě (náhrada jako nová verze s odkazem, ne přepis);
  - uložit k vzpomínce i původní epizodu jako zdroj;
  - zúžit vkládání: při otázkách bez odpovědi v paměti se pořád vkládá ~1–6 vzpomínek, protože
    bránu relevance projde každá shoda BM25 a `inject_k_min` se nepoužívá.
- Úloha `memory/repeated-error` v `golem eval` se dál přeskakuje: runner neumí víc relací
  (`sessions`) a úloha by spouštěla druhý llama-server (na 8 GB VRAM nejde).
- „Uživatelský model“ (docs/05, Theory of Mind F3/F8): preference a fakta o uživateli se ukládají
  do scope `user` a vybavují se, samostatný vždy přítomný profil uživatele zatím není.
- Judge je týž model jako agent. Kontrola 30 hodnocení ručně, ne druhým nezávislým judge.
