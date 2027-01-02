# 03 – Model a inference

## 1. Základní model: Qwen4-35B-A3B

| Vlastnost | Hodnota (Unsloth dokumentace, 12/2026) |
|---|---|
| Parametry | 35B celkem, **3B aktivních** na token + 20B n-gram tabulka („engram“) + 2B MTP hlava |
| Vrstvy | 40 vrstev v 10 blocích: 3× Gated DeltaNet (lineární attention) + 1× Qwen Sparse Attention; za každou MoE |
| MoE | 256 expertů, 8 routovaných + 1 sdílený na token, intermediate 512 |
| Hidden / slovník | 2 048 / 248 320 tokenů |
| Engram | 10M bigram/trigram řádků na vrstvě 2, memory-mapped ze SSD, čtou se jen použité řádky |
| Kontext | nativně 1 048 576 tokenů; my používáme 131 072 |
| Režimy | hybridní thinking; reasoning effort `xhigh` / `high` (výchozí) / `low` / `off` |
| Vision | `mmproj-F16.gguf` (0,84 GB) |
| llama.cpp | architektura `qwen4exp`, tokenizer `qwen4` → potřeba b13141+ (Golem stahuje b13710) |

### Soubory ve složce `model/`

| Soubor | Velikost | Co to je |
|---|---|---|
| `Q2/Qwen4-35B-A3B-UD-Q2_K_XL-00001-of-00002.gguf` | 16,2 GB | páteř modelu (attention, experti) – spouští se tímto souborem |
| `Q2/Qwen4-35B-A3B-UD-Q2_K_XL-00002-of-00002.gguf` | 11,5 GB | engram tabulka (stejná pro všechny kvantizace – lze hardlinkovat) |
| `mmproj-F16.gguf` | 0,9 GB | vision projektor |
| `Q2/Qwen4-35B-A3B-hierophant-UD-Q2_K_XL.gguf` (+ `.json`) | 38 MB | volitelný LoRA adaptér (abliterace, síla 1.03); zpomalí generování zhruba na polovinu |

> **K adaptéru:** bezpečnost GOLEMu nestojí na tom, zda model něco odmítne. Oprávnění,
> sandbox a schvalování vynucuje kód (policy engine), ne model. Adaptér je proto jen volitelný
> profil; výchozí je základní model (rychlejší a bez změn vah).

## 2. Paměťový rozpočet na testovacím notebooku

```
VRAM 8 GB:  attention + sdílený expert + část routovaných expertů (--fit, rezerva 1 GB)
            + mmproj (~0,9 GB) + KV cache q8_0 pro 128K (~1,4 GB; plná attention jen v 10/40 vrstvách)
            + cache expertů (~0,9 GB); embeddings na 8GB kartě na procesoru
RAM 16 GB:  zbytek expertů přes mmap (stránkuje z NVMe), runtime, démon (<150 MB)
NVMe:       engram tabulka (mmap, čtou se jen potřebné řádky), KV sloty relací, bloby
```

Naměřeno (LocalAI logy 10.–12. 12. 2026):

| Metrika | Hodnota |
|---|---|
| Generování (bez LoRA, bez MTP) | **19–24 tok/s** |
| Generování s LoRA hierophant | 6–13 tok/s |
| Prefill dlouhého promptu | **~182 tok/s** (42 875 tokenů za 236 s) |
| Prefill krátkých přírůstků | 14–52 tok/s (experti se dočítají z RAM/disku) |
| MTP zapnuté (výchozí hloubka) | 19–20 tok/s → pomalejší; od b13710 s cache expertů naopak rychlejší, viz níže |
| Obrázek 512×512 do vision | ~8 s |

**Důsledek:** každých 10K tokenů, které se musí znovu prefillovat, stojí ~1 minutu.
Celý návrh kontextu (kap. 5) je podřízený tomu, aby se to nestávalo.

**Měření GOLEM F0 (12. 12. 2026, [eval/reports/F0-baseline.md](../eval/reports/F0-baseline.md)):**
10/10 funkčních testů; s pouhými 0,9–2,9 GB volné RAM jen 7–11 tok/s generování (experti se
čtou z NVMe), prefill 4,8K tokenů 137–256 tok/s, VRAM 6,5 GB. **Volná RAM je největší páka na
rychlost** – před prací zavřít náročné aplikace. `--parallel 2` generování nezpomaluje.

**Cache expertů a předvídání (25. 12. 2026, [F8-enginy](../eval/reports/F8-enginy.md),
[F8-nova-llamacpp](../eval/reports/F8-nova-llamacpp.md)):** cache drží nejpoužívanější experty ve VRAM a ostatní dočítá z RAM,
předvídání (MTP) navrhne dvě slova dopředu a model je naráz ověří; odpovědi se tím nemění. S llama.cpp b13710 píše výchozí
Q2 v plné sestavě (131K, 4 sloty, obrázky na kartě) 44 tok/s česky a 40 v kódu, s b13141 to bylo 27 a 22; ISTA 47 a 43.

O sestavě rozhoduje démon při každém startu (`crates/golem-daemon/src/llama.rs`, stejně i `scripts/start_llm.py`), aby platila
i změna kontextu, karty nebo jiný program na ní. Potřebu karty bere z `config/downloads.toml`, rezerva je 400 MiB:

| Zbývá na kartě | Sestava |
|---|---|
| aspoň 1 400 MiB vedle modelu s předvídáním (`moe_fast`) | cache + MTP |
| aspoň 500 MiB vedle modelu bez něj (`moe_cache`) | jen cache |
| méně; celý model se vejde na kartu; RAM menší než model + 6 GB; víc karet; model bez změřené potřeby | `--fit` jako dřív |

- **Načtení:** hledání expertů přímo na kartě funguje jen s `--load-mode none`, tedy s modelem celým v RAM. `load_mode = "auto"` ho zvolí,
  když je volná RAM aspoň o 4 GB větší než soubor modelu, jinak zůstane `mmap`. Start pak trvá 16–18 s.
- **Embedding** (`[llm.embed] device = "auto"`) běží na kartě s méně než 11 GB volné paměti na procesoru. Jeho gigabajt je na 8 GB kartě lepší dát
  cache expertů.
- **Ručně:** `moe_cache_mib` (0 = vypnuto), `mtp`, `load_mode`, `device`. Se starší llama.cpp se použije jen cache, bez předvídání.
- Ověřeno jen na 8GB kartě. S engram tabulkou nic z toho nesouvisí, ta se čte z disku stejně.

Kam mizí zbytek času a návrh enginu na míru: [18_ENGINE_GOLEM.md](18_ENGINE_GOLEM.md).

**Prefix cache u hybridního modelu:** Qwen4 má rekurentní vrstvy (Gated DeltaNet), jejichž stav
llama.cpp neumí vrátit na libovolný token – obnovuje ho z checkpointů po ~`ubatch` blocích.
Po připojení zprávy se tedy přepočítá až ~1 024 tokenů (naměřeno 1 028 z 4 830). Stabilní prefix
je proto stejně důležitý; navíc nemá smysl „šetřit“ pod velikost jednoho bloku.

## 2a. Dva inferenční backendy: llama.cpp a Strata

GOLEM mluví s modelem přes OpenAI-kompatibilní API, takže engine je vyměnitelný. Patří k modelu: volí se
v Nastavení → Lokální modely (`[llm.engines]` v `config/local.toml`) a s přepnutím modelu se přepne sám;
`[inference] backend` v `config/golem.toml` platí pro modely nastavené na „Automaticky“. Podrobná analýza a zdroje čísel: [17_STRATA_A_UNSLOTH.md](17_STRATA_A_UNSLOTH.md).

| | **A: llama.cpp** (výchozí – vyhrál A/B F0) | **B: Strata** (nainstalovaná, druhý backend) |
|---|---|---|
| Rozložení MoE | statické (`--fit`, experti na CPU/mmap) | **adaptivní expert cache ve VRAM** (učí se), CPU počítá chybějící experty souběžně |
| Prefill | 137–256 tok/s (náš F0) | 4 194–4 581 tok/s na RTX 4070 12 GB / 61 GB RAM (cizí měření) |
| Generování | 7–11 tok/s (F0, málo volné RAM), 19–24 tok/s (Hermes) | RTX 2080 Ti 11 GB: ~77–83 tok/s (110 GB RAM); 16 GB RAM nikdo neměřil |
| MTP / DFlash2 | MTP 2 od b13710 zapnuté (dřív pomalejší); DFlash2 rychlý v kódu, pomalý česky | `--mtp auto` rozhoduje engine sám; na ≤ 12 GB kartě ve výchozím stavu vypnuté |
| KV cache | q8_0 | **int8** (doporučeno pro Qwen4: KL 0,007, nejrychlejší prefill) |
| Uložení KV relace | `--slot-save-path` | `--slot-save-path` (stejné API) |
| Uvolnění VRAM za běhu | ne (jen uspat/restartovat) | **`POST /v1/vram`** (elastická expert cache) |
| LoRA za běhu | ano | ne |
| JSON gramatikou | ano (`json_schema`) | ne: odpověď se ověří (`check_schema`) a jednou zopakuje |
| Embeddings / rerank | ano (pomocné servery) | ne |
| Soubor modelu | UD-Q2_K_XL, ISTA (GSQ-RCO-IQ3_XXS) | ISTA po přípravě vlastních souborů (17,5 GB, kap. 3a), nebo modely Straty; náš UD-Q2_K_XL neumí |

**Výsledek A/B 14. 12. 2026** ([report](../eval/reports/F0-backend-ab.md)): na 8 GB VRAM + 16 GB RAM vede
llama.cpp v agentním tahu (TTFT 4,4 s vs 8,2–8,6 s), v relaci 5 tahů (28 s vs 48 s) a v prefillu 25K tokenů
(~790 vs ~435 tok/s); Strata vede jen v prvním tokenu krátkého dotazu (0,6 s vs 3 s) a generování chatu
(17 vs 14,5 tok/s). Strata pinuje do RAM jen ~6,4 GB → 40–47 % expertů a PLE tabulka zůstávají na disku.
S 32 GB RAM změřeno 23. 12. 2026, výsledek stejný.

**Nové měření 1. 1. 2027** (Strata 0.2.48, ISTA, 32 GB RAM, kontext 32K): dřívější nastavení Straty bylo
nevhodné. Teď píše 88 tok/s česky a 106 v kódu (llama.cpp 55 a 70), 25K tokenů přečte za 12 s (26 s) a pět
agentních tahů zvládne za 9 s (20 s). Ve třech kolech sady úloh (1. a 2. 1. 2027, bez paměťové úlohy, která
potřebuje běžící službu) splnila 101 ze 120, llama.cpp 107 ze 120; rozdíl může být náhoda. Kolo trvalo na
Stratě 20 až 26 minut, na llama.cpp 39 až 51. Výchozí zatím zůstává llama.cpp, Strata je na výběr v Nastavení.

**Pravidlo:** hlavní chat/agent běží na rychlejším backendu podle benchmarku F0 (kap. 11);
llama.cpp zůstává vždy pro embeddings, reranking, gramatikou vynucené výstupy a LoRA profily.
Router v `golem-llm` zná schopnosti backendu (`BackendCaps`) a požadavek, který je potřebuje
(např. `json_schema` s gramatikou), pošle tam, kde je k dispozici.

## 3. Spouštěcí profil llama-serveru (backend A)

Konfigurace je v `config/golem.toml` (`[llm.main]`), spouští ji supervisor démona
(`golem-daemon`, F1 – hlídá zdraví a restartuje) nebo ručně `scripts/start_llm.py`; obě cesty
sestaví stejný příkaz (tady pro RTX 4060 8 GB a 32 GB RAM):

```
llama-server.exe
  --model model/Q2/Qwen4-35B-A3B-UD-Q2_K_XL-00001-of-00002.gguf
  --mmproj model/mmproj-F16.gguf
  --host 127.0.0.1 --port 7701 --alias golem-main
  --ctx-size 131072 --parallel 4 --kv-unified
  --threads 8 --threads-batch 8 --batch-size 2048 --ubatch-size 2048
  --flash-attn on --cache-type-k q8_0 --cache-type-v q8_0
  --fit off --n-gpu-layers 99 --cpu-moe --moe-cache-mib 900
  --spec-type draft-mtp --spec-draft-n-max 2 --spec-draft-n-ubatch 64
  --load-mode none --lazy-mode auto
  --jinja --reasoning auto --reasoning-budget 2048
  --cache-reuse 256 --slot-save-path data/kv-slots
  --n-predict 24576 --dry-multiplier 0
  --metrics --slots --no-webui
```

| Volba | Proč |
|---|---|
| `--parallel 4 --kv-unified` | hlavní agent, subagenti a pomocné úlohy (shrnutí, paměť) nad sdíleným KV poolem |
| `--batch 2048 --ubatch 1024` (s předvídáním 2048) | MoE s experty v RAM: větší ubatch = méně průchodů vahami při prefillu (Qwen3-Coder: 780 s → 334 s; Q2, první token po 7,7K: 10,1 → 8,2 s) |
| `q8_0` KV | hybridní model má malou KV cache, q8_0 bez měřitelné ztráty |
| `--cpu-moe --moe-cache-mib` | experti v RAM, nejpoužívanější v cache na kartě (kap. 2); po pádu na paměť karty ji démon při dalším startu zmenší o 300 MiB |
| `--spec-type draft-mtp`, 2 návrhy | předvídání přes MTP hlavu, kterou má model v sobě |
| `--load-mode none` | model celý v RAM, jen tak umí llama.cpp hledat experty rovnou na kartě |
| `--fit on` | když se cache nevejde: llama.cpp sám rozloží vrstvy/experty mezi GPU a CPU s rezervou 1 GB |
| `--reasoning-budget 2048` | bez stropu model přemýšlí tisíce tokenů a nejedná; per-request se mění |
| `--cache-reuse 256` + `cache_prompt` | znovupoužití KV i při drobném posunu kontextu |
| `--slot-save-path` | uložení KV cache relace na disk → obnova relace bez re-prefillu |
| `--dry-multiplier 0` | DRY trestal opisování cest ze zadání (test 30.10.: 0/3 vs 3/3) |
| `--n-predict 24576` | strop proti zacyklení; dlouhé soubory píše agent po částech |
| `--no-webui` | UI dělá GOLEM; vestavěné nástroje/MCP llama-serveru nepoužíváme (vlastní policy) |

## 3a. Spouštěcí profil Straty (backend B)

Strata se instaluje a aktualizuje vlastním instalátorem (MIT), GOLEM její kód nekopíruje.

**V Golemovi** (od 1. 1. 2027, `crates/golem-app/src/strata.rs`): na výběr ji mají modely se sekcí
`strata` v `config/downloads.toml`, zatím Qwen4 ISTA.

- `strata launch` naše soubory ISTA odmítne (nezná tuhle velikost). Golem proto jednou připraví vlastní
  kopii jejími nástroji (`qwen4_split_gguf.py`, `iq_pack.py --compat-bf16`, `qwen4_mtp_rt.py`) do
  `model/strata/<model>/`: 17,5 GB, pár minut, nic se nestahuje. Původní model zůstane pro llama.cpp.
- Démon pak spouští přímo její server (`serve/server.py --offline`) s konfigurací v `data/strata/`, na
  stejném portu jako llama.cpp a pod stejným supervisorem. Obrázky čte `strata-vision` na procesoru.
- Nenaběhne-li, nebo spadne-li podruhé, nastoupí llama.cpp; důvod je v oznámení a v Nastavení.
- Má jeden slot: subagenti a pomocné úlohy čekají, až hlavní agent dopíše.

**Ručně** s modely Straty (`[llm.strata]` v `config/golem.toml`): `strata launch` → `/health` →
`strata launch --stop`. `python scripts/start_llm.py --backend strata --dry-run` vypíše příkaz:

```
strata launch --family qwen4-35b-a3b --model Compact
  --data-dir %USERPROFILE%\Strata\models
  --context 128k --parallel 2 --vision cpu --port 7701
  --effort high --yes --no-tui --output json
```

| Volba | Proč |
|---|---|
| `--model Compact` | nejmenší build (11,49 GB) → na 16 GB RAM se do paměti vejde nejvíc expertů |
| `--vision cpu` | čtečka obrázků nezabírá VRAM; ta zůstane expertům (pod 24 GB VRAM to Strata dělá sama) |
| `--parallel 2` | hlavní agent + subagent/pomocné úlohy (jako u llama.cpp) |
| `--effort high` | výchozí úroveň přemýšlení; požadavky ji přepisují (`reasoning_effort`) |
| engine: `--kv int8`, `--expert-cache auto`, `--prefill 4096` | výchozí hodnoty Straty pro Qwen4 (měřené) |
| run config: `"vram_elastic": true` | povolí `POST /v1/vram` pro GPU arbiter (opt-in, NVIDIA) |
| `--deterministic` (jen pro eval) | opakovatelné výstupy; cena ~3 % rychlosti |

Přesná jména voleb ověřit `strata launch --help` nainstalované verze (Strata se mění rychle).

## 4. Profily vzorkování a uvažování

| Profil | Použití | temp | top_p | top_k | min_p | presence | reasoning |
|---|---|---|---|---|---|---|---|
| `think` | coding, plánování, agentní úlohy | 1.0 | 0.95 | 20 | 0.05 | 0 | effort `high`, budget 2048–4096 |
| `think-deep` | těžké problémy, RSI návrhy | 1.0 | 0.95 | 20 | 0.05 | 0 | `xhigh`, budget 8192 |
| `fast` | chat, titulky, klasifikace, shrnutí, paměť | 0.7 | 0.8 | 20 | 0 | 1.5 | `off` |
| `precise` | strukturované výstupy, judge, extrakce | 0.3 | 0.9 | 20 | 0.05 | 0 | `off` nebo `low` |
| `voice` | hlasová konverzace | 0.7 | 0.8 | 20 | 0 | 1.5 | `off`, max 300 tokenů |
| `summary` | komprese historie | 0.3 | 0.9 | 20 | 0.05 | 0 | `off`; `stop` na `<tool_call>` / `<function=` |

Hodnoty `think`/`fast` jsou doporučení Qwen/Unsloth. `precise` je náš profil (ladí ho RSI).
16. 12. 2026: `min_p` 0 → 0,05 u `think`/`think-deep` (výchozí hodnota llama-serveru, se kterou
běží Hermes – ořízne nejméně pravděpodobné tokeny, u Q2 kvantu méně překlepů v identifikátorech)
a nový profil `summary` (souhrny bez uvažování, nízká teplota, `stop` proti volání nástroje
místo souhrnu) – eval/reports/F2-hermes-pruzkum.md, bod A. Profil může mít pole `stop`.
Profil se posílá v každém požadavku (`temperature`, `top_p`, `top_k`, `min_p`,
`presence_penalty`, `chat_template_kwargs`), takže přepínání nic nenačítá.

**Cizí písmo (24. 12. 2026):** Q2 občas vloží do české odpovědi čínské slovo. `[llm] block_foreign_script`
(společné pro všechny profily, platí po restartu; od 24. 12. 2026 na přání uživatele výchozí `false`) po zapnutí
v každém požadavku na llama-server zakáže přes
`logit_bias` tokeny s čínským, japonským, korejským, arabským a podobným písmem, azbukou a vietnamskými
písmeny. Seznam se čte ze slovníku právě načteného modelu. Písmo, které je v zadání nebo v přečteném
souboru, zůstává povolené; všechna písma povolí zmínka o cizím jazyce v zadání nebo přiložený obrázek.
Vložená anglická slova to neřeší. Teplota ani `min_p` se kvůli tomu neměnily – eval/reports/F8-cizi-slova.md.

**Chat šablona Qwen4 (vytaženo z GGUF metadat):**

| Prvek | Hodnota |
|---|---|
| Přepínače uvažování | `enable_thinking` (true/false/none), `reasoning_effort` ∈ `xhigh`/`high`/`low`/`off` (výchozí `high`), `preserve_thinking` |
| Konflikty | llama-server s `--reasoning auto` sám doplní `enable_thinking=true`, takže samotné `reasoning_effort: "off"` skončí HTTP 500 (chyba šablony). **Vždy posílat oba přepínače konzistentně:** vypnuto = `{enable_thinking: false, reasoning_effort: "off"}`, zapnuto = `{enable_thinking: true, reasoning_effort: "high"}` (ověřeno 12. 12. 2026) |
| Formát volání nástrojů | XML: `<tool_call><function=jméno><parameter=p>hodnota</parameter></function></tool_call>` – llama.cpp ho převádí na OpenAI `tool_calls` |
| Argumenty v historii | šablona čte `arguments` jako slovník – llama-server převádí JSON řetězec z OpenAI formátu (ověřeno v `smoke_test.py`, test „tool výsledek → odpověď“) |
| Výchozí sampling v GGUF | temp 1.0, top_p 0.95, top_k 20 |
| Další z metadat | 41 bloků (vč. MTP vrstvy), plná attention každá 4. vrstva, 16 hlav / 2 KV hlavy, hyper-connections, sparse attention indexer top-k 2048 |

## 5. Ekonomika kontextu (proč je GOLEM rychlý)

1. **Stabilní prefix**: `[system] [nástroje] [index skillů] [instrukce projektu]` se během relace
   nemění → KV cache prefixu se počítá jednou. Dynamické věci (čas, vzpomínky, stav) jdou
   **na konec**, ne do systémového promptu.
2. **Slot na relaci**: každá relace má přidělený slot (`id_slot`) a `cache_prompt: true`.
   Při přepnutí relace se KV aktuální relace uloží (`POST /slots/0?action=save`) a cílová obnoví
   (`action=restore`). Obnova 40K kontextu = sekundy místo 4 minut.
3. **Štíhlý start**: systémový prompt ≤ 2,2K tokenů, schémata jádra nástrojů ≤ 3K, index skillů
   ≤ 1K, instrukce projektu ≤ 2K. Zkušenost z Hermesu: 22 KB promptu + 36 KB nástrojů malý model
   mátlo a prodlužovalo prefill. (16. 12. 2026: 1,5K → 2,2K pro pravidla práce s nástroji
   a úprav souborů převzatá z Hermesu – eval/reports/F2-hermes-pruzkum.md, bod G; prompt je
   stabilní prefix v KV cache, navýšení stojí jen jednorázový prefill.)
4. **Výsledky nástrojů mimo kontext**: velký výstup (log, soubor) se uloží do blobu, do kontextu
   jde náhled + odkaz; agent si dočte, co potřebuje.
5. **Průběžná komprese místo „velkého třesku“**: na pozadí (slot 1, profil `summary`) se udržuje
   rolling summary starších tahů. Při 75 % okna se nejdřív levně ořežou staré velké výstupy
   nástrojů (jeden řádek místo výpisu); když to nestačí, historie se nahradí souhrnem (cíl
   ~2 000 tokenů, bez přemýšlení). Zkušenost z Hermesu: komprese s přemýšlením trvala 7–16 minut.
6. **Subagenti s vlastním kontextem**: průzkum velkého repa dělá subagent, hlavní kontext dostane
   jen výsledek.
7. **Celý přepis při kompresi** (nápad z Unsloth Studia): při kompresi se celá větev zapíše do souboru
   a souhrn na něj odkazuje – agent si může dočíst detail, který souhrn vynechal.
8. **Připnuté instrukce**: stálé pokyny uživatele („odpovídej česky“, „necommituj“) přežijí kompresi
   i rolling kontext – drží se v pracovní paměti, ne jen v historii.
9. **Konverzační cache enginu**: Strata ukládá checkpointy po blocích, kořen = systémový prompt
   (`--prompt-cache-root`), volitelně checkpoint na hranici zpráv (pomůže, když agent přepíše
   poslední zprávu). Všechny tři mechanismy odměňují totéž co bod 1 – neměnit začátek kontextu.

## 6. Spekulativní dekódování – měřit, ne věřit

| Varianta | Očekávání na tomto HW | Kdy zapnout |
|---|---|---|
| `--spec-type draft-mtp --spec-draft-n-max 2` | naměřeno pomalejší (experti v RAM) | jen když bude celý model ve VRAM |
| `draft-mtp` s `n-max 1` (přijetí ~0,89) | možná mírný zisk | otestovat v F0 |
| `ngram-mod` (bez draft modelu) | zisk při přepisování souborů (výstup opakuje vstup) | otestovat pro edit/refaktoring |
| Strata `--mtp auto` (MTP sidecar 375 MB) | engine rozhodne při startu podle umístění modelu a rychlosti PCIe; na ≤ 12 GB kartě výchozí vypnuto | nechat na `auto`, ověřit v F0 |
| Strata prompt lookup | úpravy kódu +6–11 % | zapnuté ve Stratě, nic neřešit |
| Strata DFlash2 (395M drafter, opt-in, NVIDIA sm_75+) | zabírá VRAM, kterou potřebují experti | až s větší GPU |

Pozor po dotrénování: LoRA/fine-tune sníží přijetí návrhů MTP draftu → trenažér musí drafter
přetrénovat (docs/09), jinak zrychlení zmizí.

## 7. Model router

Router (`golem-llm`) vybírá **backend + profil** pro každý požadavek:

| Signál | Pravidlo |
|---|---|
| Typ úlohy | coding/plánování → `think`; chat/shrnutí/paměť → `fast`; JSON/judge → `precise`; hlas → `voice` |
| Obrázek v požadavku | hlavní model (má mmproj) |
| Délka kontextu | > 120K → nejdřív komprese / subagent |
| Soukromí | data označená `private` nikdy do cloudu |
| Nezávislost | RSI/Ctx2Skill judge může volat jiný model (cloud nebo lokální s jiným promptem), aby se model nehodnotil sám |
| Rozpočet | cloud volání mají denní limit nákladů (config) |

✅ Další modely GGUF jde najít na Hugging Face: Nastavení, Lokální modely, nebo `golem models search`
(`golem-app/src/hf.rs`). U každé kvantizace je vidět, jestli se vejde na grafiku. Ukládá se pevná verze repozitáře
a SHA-256, kontext je nejvýš 65 536 tokenů. Model, jehož šablona nezná nástroje, je označený; jestli novou
architekturu zná připnutý llama.cpp, se pozná až při spuštění.

✅ Hlavní model se volí v Nastavení (`[llm.main] preset`, nabídka v `config/downloads.toml`), model chatu pod polem pro
zprávu a jde ho měnit i uprostřed chatu. Cloudové modely: Claude (oficiální Rust SDK `anthropic`) a OpenAI (Responses
API), seznam se načte po připojení účtu. Útrata je v `data/cloud-usage.json`, po vyčerpání limitu se dotaz neodešle.

Backendy: `local-main` (7701), `local-embed` (7702), `local-rerank` (7703), volitelně
`openrouter`, `anthropic`, `openai` (klíče v Windows Credential Manager).

Router mód llama-serveru (`--models-dir`, `--models-preset`) je připravený pro budoucí
přepínání mezi více lokálními modely; procesy ale řídí supervisor GOLEMu, protože GPU arbiter
musí rozhodovat o VRAM (kap. 9).

## 8. Spolehlivost volání nástrojů s Q2 modelem

1. Nativní tool calling přes šablonu (`--jinja`).
2. Parser toleruje odchylky (chybějící uvozovky, komentáře, `True`/`False`, useknutý JSON).
   Pravidla „samoléčení“ (stejná jako v Unsloth Studiu): opravuje se **jen syntaxe, nikdy obsah**;
   textové volání se převede na strukturované **jen pro deklarované nástroje**; nespárovaný text se
   nikdy nemaže; nejednoznačný nebo useknutý vstup = neopravovat, vrátit chybu modelu.
3. Validace proti JSON Schema → při chybě **jedna** oprava: chyba se vrátí modelu stručně
   („pole `path` chybí“), ne celý stack trace.
4. Druhé selhání → stejné volání s **gramatikou** (`response_format: json_schema`) – llama.cpp
   vynutí validní strukturu. Strata gramatiku nemá (jen prompt + validace), router proto takové
   volání pošle na llama.cpp, pokud běží, jinak zkusí ještě jednu opravu s příkladem.
5. Detektor zacyklení (LoopGuard, F2): stejná chyba 2× / stejné volání 3× → poznámka k výsledku
   („změň přístup“), teprve stejná chyba 4× / stejné volání 5× → zastavit, reflexe, případně
   dotaz uživatele (zkušenost z profilu Astra a z Hermesu: varovat dřív, než zastavit).
   Neúspěšný `shell` (červené testy) se jako stejná chyba nepočítá.
5a. Oprava volání (F2, `golem_llm::repair_json` a `golem_tools::repair`): JSON – koncové
   čárky, Python literály, skutečné konce řádků v řetězcích, chybějící `}`/`]` za úplnou
   hodnotou (useknutý řetězec se nedoplňuje); jméno nástroje (velikost písmen, CamelCase,
   `functions.x`, cizí jména `read_file`/`bash`, překlep s podobností ≥ 0,7 – jen jednoznačně);
   argumenty podle schématu (aliasy `file_path`/`old_string`, `"42"` → 42, `"true"` → true,
   JSON v řetězci → pole/objekt, hodnota enumu bez ohledu na velikost písmen).
5b. Přechodná chyba spojení (přerušený stream, restart serveru, `503 Loading model`) →
   tah se zopakuje, nejvýš 5× s rostoucí prodlevou do 30 s (`LlmError::is_transient`,
   `[agent.guards] model_retries`, event `model.retry`; docs/04 kap. 1). V měření 2 tahle
   chyba bez opakování ukončila jeden pokus GOLEMu.
6. Metrika `tool_call_valid_rate` v golem-bench; cíl ≥ 95 %.

## 9. GPU/VRAM arbiter

| Lease | Odhad VRAM | Co arbiter udělá |
|---|---|---|
| `llm-main` | 5–7 GB (dle `--fit` / expert cache) | výchozí držitel GPU |
| `diffusion` | 4–7 GB | **Strata:** `POST /v1/vram {"reserve_mib": N}` uvolní část expert cache, model běží dál pomaleji; **llama.cpp:** uloží KV sloty, uspí/restartuje LLM s menším `-ngl`. Pak spustí sd-server |
| `music` / `sfx` | 4–8 GB | totéž, media worker |
| `stt-gpu` | ~1 GB | přesnější čeština hlasu (CzechSpeech): bez leasu, spustí se jen s 950 MiB volné karty a démon o ně zmenší cache expertů, když je model stažený a na cache ještě zbude (Q4 na 8 GB ne); Parakeet běží na CPU |
| `train-local` | 6–8 GB | exkluzivně; hlavní LLM na CPU-only nebo vypnutý (trénink vždy vytlačí inferenci – stejně jako v Unsloth Studiu) |

Pravidla: jeden exkluzivní lease velkých úloh, fronta s prioritami (interaktivní > pozadí),
timeout leasu, vynucené uvolnění při pádu procesu, telemetrie z NVML. UI ukazuje, kdo GPU drží.

Pořadí uvolňování VRAM (od nejlevnějšího): 1) elastická expert cache (Strata), 2) vision čtečka na CPU,
3) uložit KV sloty na disk a uspat LLM, 4) vypnout LLM. Po skončení leasu opačně: vrátit VRAM
(`{"reserve_mib": null}`), obnovit KV slot. Volitelně **keep-warm TTL**: model se po N minutách
nečinnosti uvolní sám, běžící stream se nikdy nepřeruší.

**Stav (F4, `golem-gpu/src/arbiter.rs`, měření `eval/reports/F4-gpu-arbiter.md`):** ✅ pro llama.cpp.
Arbiter běží v démonu a půjčuje GPU procesům přes `/api/gpu` a `golem gpu run`.

- Uvolní jen tolik, kolik je potřeba: když stačí embedding a reranker, hlavní model běží dál. Jinak
  počká na konec rozepsané odpovědi, uloží KV sloty a proces zastaví (~2 s). Po poslední úloze ve
  frontě se modely vrátí i s KV (~11 s).
- Uspaný model (`--sleep-idle-seconds`) se počítá, jako by místo držel, protože by se mohl probudit.
- Cizí proces ani server spuštěný mimo démona se nikdy nezastaví. Když se úloha nevejde, žádost skončí chybou
  a jmenuje procesy na GPU.
- Požadavky na model během půjčky nespadnou, ale počkají (nejdéle `[gpu] lease_timeout_s`).
- Lease bez obnovy propadne (`ttl_s`, výchozí 60 s), takže spadlý worker GPU nezablokuje.
- Půjčka přežije restart démona: zapisuje se do `data/gpu-lease.json`, nový démon ji převezme a modely odložené
  kvůli ní spustí, až když ji držitel vrátí nebo ji přestane obnovovat.
- `keep_warm_idle_s` se předává llama-serveru jako `--sleep-idle-seconds`. Při uspání se KV ztratí.
- Kroky `vram_elastic` a `vision_cpu` na llama.cpp za běhu nejdou, zůstávají pro Stratu.

## 10. Upgrade cesty

| Změna | Přínos | Cena |
|---|---|---|
| **Strata Compact v3** (15,3 GB + vlastní PLE tabulka) | engine Straty, páteř menší než UD-Q2_K_XL | stáhnout ~27 GB; kvalitu ověřit na golem-bench |
| **ISTA GSQ-RCO-IQ2_S** (13,39 GB, MTP v souboru) | lepší kvalita na bit, běží v obou enginech | stáhnout ~13,4 GB |
| Q4 páteř (`UD-Q4_K_M` 23,7 GB) + stejný engram (hardlink) | vyšší kvalita | pomalejší (~7–15 tok/s), víc čtení z disku |
| REAP-prořezaný Qwen4 (trenažér, docs/09) | doménový model s méně experty → vejde se do 16 GB RAM | kvalita mimo doménu klesá |
| Engram v jiné přesnosti (`--ple`, Q5_1 15 GB / IQ4_NL 11,5 GB) | kvalita vs. disk | ověřit benchmarkem |
| 32 GB RAM | experti v RAM místo disku → vyšší tok/s, Q4 použitelné, ale dvakrát pomalejší než Q2 a ISTA (F8); automatika ho volí od 48 GB | hardware |
| Vzdálený GPU (RPC `ggml-rpc-server` / cloud) | větší modely | latence sítě |
| Malý pomocný model (≤ 2B, CPU) | paralelní klasifikace/paměť bez slotu hlavního modelu | RAM navíc – až s 32 GB |

## 11. Benchmark fáze 0 (povinný před implementací agenta)

Měřit `scripts/smoke_test.py --bench` + `llama-bench` / `llama-batched-bench`:

1. tok/s generování a prefillu pro kontext 4K / 32K / 64K / 128K,
2. `--parallel 1` vs `2` (propustnost i latence),
3. `ubatch` 512 / 1024 / 2048,
4. MTP `n-max 1`, `ngram-mod` při přepisu souboru,
5. obnova KV slotu (čas `restore` pro 40K kontext),
6. vision latence 512² / 1024² (mmproj na GPU vs CPU – na CPU zbude ~0,9 GB VRAM expertům),
7. kvalita: golem-bench seed (reasoning, coding, tool use, čeština) – viz [16](16_EVAL_A_BENCHMARKY.md),
8. **A/B llama.cpp vs Strata** podle [17 kap. 5](17_STRATA_A_UNSLOTH.md#5-rozhodovací-benchmark-f0):
   stejný den, střídavě (ABBA), zavřené ostatní aplikace, generování / prefill / TTFT / zásah expert
   cache / špička RAM a VRAM / golem-bench / smoke test. Výsledek → `eval/reports/F0-backend-ab.md`
   a nastavení `[inference] backend`.
