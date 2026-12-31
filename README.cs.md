<div align="center">

<img src="apps/desktop/src/assets/golem.webp" alt="Logo GOLEM" width="220">

# GOLEM

**Autonomní AI agent, který běží celý na vašem počítači.**

[![CI](https://github.com/MindForgeSynaptix/Golem/actions/workflows/ci.yml/badge.svg)](https://github.com/MindForgeSynaptix/Golem/actions/workflows/ci.yml)
[![Stáhnout](https://img.shields.io/github/v/release/MindForgeSynaptix/Golem?label=st%C3%A1hnout)](https://github.com/MindForgeSynaptix/Golem/releases/latest)
[![Licence](https://img.shields.io/badge/licence-Apache--2.0-blue.svg)](LICENSE)
![Platforma](https://img.shields.io/badge/platforma-Windows%2011-0078D6.svg)
![Rust](https://img.shields.io/badge/jádro-Rust-DEA584.svg)

[English](README.md) · **Čeština**

[Funkce](#funkce) · [Instalace](#instalace) · [Použití](#použití) · [Výkon](#výkon) · [Stav projektu](#stav-projektu) · [Dokumentace](#dokumentace)

</div>

---

GOLEM je agent pro programování, práci s dokumenty a tvorbu médií. Jazykový model i všechny ostatní modely běží
lokálně, bez cloudu a bez poplatků za tokeny. Je navržený pro běžný herní notebook s 8 GB grafické paměti.
Volitelně jde připojit účet Claude nebo OpenAI, jako další model nebo jako rádce toho lokálního.

Jádro je napsané v Rustu a modely spouští [llama.cpp](https://github.com/ggml-org/llama.cpp). Výchozím modelem je
Qwen4-35B-A3B. Rozhraní je česky nebo anglicky, podle volby v nastavení. Na anglickou zprávu Golem odpoví anglicky a na
českou česky, stejně tak návody a dokumenty, které píše.

## Funkce

| Oblast | Co GOLEM umí |
|---|---|
| **Agent** | Čte a upravuje soubory, spouští příkazy, pracuje s gitem a jazykovými servery (LSP). Počet kroků na úkol není omezený, zacyklení hlídá pojistka. Zvládá subagenty, týmy, workflow, plánované úlohy a návrat změn. |
| **Vestavěný prohlížeč** | Stránku nebo hru, kterou píše, si Golem otevře na pozadí a sám vyzkouší: kliká, mačká klávesy, spouští JavaScript a čte chyby. V panelu vedle chatu ji vidíš a můžeš ovládat taky. |
| **Rozhraní** | Desktopová aplikace, aplikace pro Android, terminál, Telegram, Discord, API kompatibilní s OpenAI a protokol MCP. |
| **Nastaví se sám** | Zjistí grafiku, RAM a procesor a vybere model a volby, se kterými poběží nejrychleji. Stačí tlačítko v Nastavení, nebo napsat do chatu „nastav se podle tohohle počítače“. Jde to vrátit. |
| **Telefon** | Aplikace pro Android: na dálku vidíš, co Golem dělá a píše, píšeš mu, schvaluješ kroky a dostáváš oznámení. Spojení je šifrované, jen přes domácí síť nebo vlastní VPN. [Stáhnout a návod](https://github.com/MindForgeSynaptix/Golem-Android) |
| **Moduly** | Obchod v aplikaci: jedním tlačítkem Golem stáhne program, nastaví ho a zapojí. [Transcripta](https://github.com/MindForgeSynaptix/Transcripta) dělá přepisy a návody z videí i z celých seznamů. [Atelier 3D](https://github.com/MindForgeSynaptix/Atelier3D) staví 3D scény, modely a malé hry a výsledek zkontroluje. [DabbiDabb](https://github.com/MindForgeSynaptix/DabbiDabb) udělá z nahrávky hlas, čte jím texty a dabuje videa. Pravopis hlídá překlepy v češtině a angličtině, když Golem píše e-mail, web nebo článek. |
| **Připojené nástroje** | Vlastní servery MCP včetně obrázků, které vracejí. |
| **Modely** | Výběr z lokálních modelů (Qwen4 ve třech variantách, Ternary Bonsai, Nemotron), dalších modelů GGUF z Hugging Face a modelů připojeného účtu Claude nebo OpenAI. |
| **Podle modelu** | Malý lokální model dostane podrobnější vedení a pojistky, silný cloudový stručnější pokyny a víc místa na dovednosti. Dovednost i server MCP jde vyhradit jen pro některé modely. |
| **Osobnost** | Základ bez zvláštní povahy, nebo profil s vlastním tónem a hlasem. První je Stoik podle antických stoiků. |
| **Poradce** | Lokální model se může zeptat cloudového, když navrhuje postup nebo se zasekne. Má denní i chatový limit; v Nastavení se volí, jestli se ptá na souhlas vždy, nebo až po vyčerpání části limitu. |
| **Bezpečnost** | Čtyři režimy oprávnění od „Ptát se“ po „Automaticky“, pevné zákazy a auditní záznam. Agent nemůže měnit vlastní pojistky. Projekt si je může zpřísnit souborem `.golem/policy.toml`. |
| **Paměť a dokumenty** | Dlouhodobá paměť s dohledatelným původem a knihovna dokumentů s citacemi (PDF, Word, Excel, PowerPoint, web). |
| **Obraz, zvuk a video** | Generování a úpravy obrázků, čtení obrázků, hudba, zvukové efekty, skládání videa s titulky a komentářem. |
| **Hlas** | Hovor s agentem a diktování, česky i anglicky. Běží na procesoru; volitelný doplněk pro přesnější češtinu na grafické kartě. |
| **Ovládání počítače** | Práce v oknech aplikací pro Windows. Každý krok schvaluje uživatel, kromě režimu Automaticky. |
| **Učení dovedností** | Z dokumentace vytvoří dovednost a před schválením změří její přínos. |
| **Sebezlepšování** | Navrhuje změny vlastních pokynů a nastavení. Do schválení se dostane jen změna s prokázaným přínosem. |
| **Trenažér** | Dotrénuje malý specializovaný model, od přípravy dat po export do GGUF. |

## Požadavky

| | Minimum | Testováno |
|---|---|---|
| Systém | Windows 11 | Windows 11 Pro |
| Grafika | NVIDIA, 8 GB VRAM | GeForce RTX 4060 Laptop, 8 GB |
| Paměť | 16 GB RAM, doporučeno 32 GB | 32 GB DDR5 |
| Procesor | x86-64 | Intel Core i5-12450H |
| Místo na disku | 30 GB pro základní modely | plus 24 GB pro obrázky, zvuk a hlas |

K sestavení jsou potřeba [Rust](https://rustup.rs), Visual Studio Build Tools (C++), Python 3.11 nebo novější
a pro desktopovou aplikaci Node.js 22 nebo novější.

## Instalace

**[Stáhnout instalátor pro Windows](https://github.com/MindForgeSynaptix/Golem/releases/latest)** (soubor `Golem-Setup-<verze>.exe`, 35 MB)

Instalátor nabídne jazyk, modely a složku a vybrané modely rovnou stáhne. Práva správce nejsou potřeba. Všechno leží
v jedné složce, odinstalace je v Nastavení Windows. Instalátor zatím není podepsaný, takže Windows při prvním spuštění zobrazí
varování SmartScreen: *Další informace → Přesto spustit*. Podpis se připravuje, viz
[Code signing policy](CODE_SIGNING.md).

| Model | Ke stažení | Paměť RAM |
|---|---|---|
| Qwen4 35B Q2 | 28,6 GB | 16 až 32 GB |
| Qwen4 35B ISTA | 28,0 GB | 16 až 32 GB, o něco rychlejší než Q2 |
| Qwen4 35B Q4 | 36,1 GB | 48 GB a více; s 32 GB funguje, ale píše dvakrát pomaleji |
| Ternary Bonsai 27B | 8,3 GB | 16 GB |
| Nemotron Cascade 3 30B | 24,5 GB | 32 GB a více |

Přidat nebo smazat modely jde i později v aplikaci: Nastavení, Lokální modely. Tam jde i vyhledat jiný model na
Hugging Face a vybrat jeho velikost.

### Ze zdrojového kódu

```powershell
git clone https://github.com/MindForgeSynaptix/Golem.git
cd Golem
python scripts\fetch_models.py main memory   # llama.cpp a základní modely, asi 30 GB
python scripts\check_env.py                  # kontrola, že nic nechybí
cargo build --release
```

Skript stahuje z oficiálních zdrojů a u každého souboru ověří SHA-256. Cesty se nastavovat nemusí, všechny jsou
relativní ke složce projektu.

<details>
<summary><b>Desktopová aplikace</b></summary>

```powershell
cd apps\desktop
npm install
npx tauri build --no-bundle
src-tauri\target\release\golem-desktop.exe
```

</details>

<details>
<summary><b>Obrázky, hudba, hlas a PDF</b></summary>

```powershell
python scripts\fetch_models.py image    # obrázky, asi 14 GB
python scripts\fetch_models.py audio    # hudba a efekty, asi 9 GB
python scripts\fetch_models.py voice    # hlas, asi 0,7 GB
python scripts\fetch_models.py voice-cs # přesnější čeština hlasu, 0,6 GB, jen pro nekomerční použití
python scripts\fetch_models.py docs     # čtení PDF, 4 MB
python scripts\build_voice.py           # sestaví hlasový modul
```

Video potřebuje ffmpeg: `python scripts\fetch_models.py video`, nebo vlastní v `PATH`. Funkce, které něco postrádají, se samy vypnou.

</details>

<details>
<summary><b>Sestavení instalátoru</b></summary>

Potřebuje navíc [NSIS 3](https://nsis.sourceforge.io).

```powershell
python scripts\build_installer.py
```

</details>

Podrobný postup je v [průvodci instalací](docs/15_INSTALACE.md).

## Použití

Spustíš ho ikonou **Golem** na ploše nebo v nabídce Start (ze složky s kódem přes **`Start Golem.cmd`**). Démona s modely
si pustí sám. **Křížek** zavře jen okno, Golem běží dál u hodin: odpovídá na zprávy z telefonu, spouští rutiny a v noci se
učí. Úplně ho vypneš (a uvolníš paměť grafiky) **pravým tlačítkem na ikoně u hodin → Ukončit Golema**. Jestli má Golema
vypínat už křížek, vypni **Nastavení → Obecné → Po zavření okna běžet dál**.

### Oprávnění

Režim se přepíná u pole zprávy, výchozí pro nové chaty v **Nastavení**.

| Režim | Kdy se Golem ptá |
|---|---|
| **Ptát se** (výchozí) | před změnami a příkazy |
| **Úpravy bez ptaní** | na příkazy, soubory mění sám |
| **Jen plán** | nic nemění, navrhne postup ke schválení |
| **Automaticky** | nikdy |

> [!WARNING]
> V režimu **Automaticky** se Golem neptá ani na mazání mimo projekt, odeslání zprávy nebo `git push`. Chyba modelu nebo
> pokyn schovaný na webové stránce tak může smazat soubory kdekoli na počítači. Hesla, soubory s klíči a vlastní
> bezpečnostní pravidla má Golem zakázané ve všech režimech.

### Nastavení podle počítače

Při prvním spuštění Golem nabídne návrh pro tvoji sestavu. Kdykoli později ho najdeš v **Nastavení → Lokální modely**,
napíšeš do chatu „nastav se tak, abys na tomhle počítači pracoval co nejrychleji“, nebo v terminálu spustíš `golem tune`
(`--apply` nastaví, `--undo` vrátí, `--measure` změří rychlost). Golem ukáže, co změní, a před zápisem se zeptá.

### Moduly

V levém panelu otevři **Moduly** a stiskni **Nainstalovat**. Golem stáhne přesně danou verzi, zkontroluje její otisk,
připraví, co program potřebuje, vyzkouší ho a zapojí; v dalším chatu ho rovnou používá. Všechno leží ve složce
`data/modules`, do Windows se nic neinstaluje a **Odebrat** to zase smaže (co ti modul vytvořil, zůstane). Stačí i napsat
Golemovi, že chceš návod z videa, a nabídku ukáže sám. V terminálu: `golem module`.

| Modul | Co potřebuje | Stáhne se |
|---|---|---|
| **Transcripta** | nic dalšího; s kartou NVIDIA rozpoznává řeč rychleji | 1,4 GB |
| **Atelier 3D** | Edge nebo Chrome; Blender 4.2 nebo novější je volitelný | 0,1 GB |
| **DabbiDabb** | kartu NVIDIA; čte a dabuje česky, hlasový model je jen pro nekomerční použití | 3,6 GB |
| **Pravopis** | nic dalšího | 4 MB |

### Zprávy z telefonu

**Nastavení → Zprávy z telefonu** provede připojením Telegramu nebo Discordu. Stačí i napsat Golemovi „nevím, jak tě
připojit k Telegramu“, průvodce se ukáže přímo v chatu.

- **Telegram**: tlačítko nebo QR kód otevře BotFathera, jeho odpověď vložíš do pole a telefon propojíš klepnutím na Start.
- **Discord**: na stránce Discordu založíš bota, vložíš jeho token, přidáš ho na svůj server a pošleš mu jednorázový kód.

Bot mluví jazykem aplikace. Příkazy (`/projekt`, `/nova`, `/rezim`, `/stav`, `/stop`) vypíše `/help`.

Bot odpovídá jen tobě a jen v soukromém chatu. Token zůstává ve Správci přihlašovacích údajů Windows a model ho nevidí.

### Aktualizace

V aplikaci: **Nastavení → Obecné → Aktualizovat**. Golem se zavře, vymění a sám znovu spustí; chaty, paměť, modely
i nastavení zůstanou. Verze z instalátoru si stáhne nové vydání a ověří jeho SHA-256. Verze ze zdrojů (z gitu) otevře
okno, stáhne změny a sestaví je, což trvá několik minut; když se sestavení nepovede, vrátí původní verzi. Totéž udělá
**`Update Golem.cmd`** nebo příkaz `golem update install`.

Bez okna aplikace spusťte jen démona, vypíná se Ctrl+C nebo příkazem `golem stop`:

```powershell
target\release\golem-daemon.exe
```

Potom v jiném okně:

```powershell
golem                                         # agent v terminálu, v aktuální složce
golem -p "Najdi a oprav padající test"        # jedna úloha bez interaktivního rozhraní
golem image "mountain lake at dawn"           # obrázek podle popisu, anglicky vychází lépe
golem kb add D:\dokumenty                     # dokumenty pro agenta
golem skill learn --help                      # učení dovednosti z dokumentace
golem status                                  # stav démona, modelů a grafiky
golem stop                                    # vypne démona i modely
```

Program `golem.exe` je po sestavení v `target\release`. Všechny příkazy vypíše `golem --help`.

Všechno se nastavuje v aplikaci: nabídka u loga, **Nastavení**. Výchozí hodnoty jsou v souboru
[`config/golem.toml`](config/golem.toml), změny se ukládají zvlášť do `config/local.toml`. Klíče k účtům Claude
a OpenAI ukládá Golem jen do Správce přihlašovacích údajů Windows. Vlastní servery MCP
patří do `config/mcp.local.json` a potvrzují se příkazem `golem mcp trust`. Místní nastavení git nesleduje.

## Výkon

Měřeno na notebooku s GeForce RTX 4060 Laptop (8 GB VRAM), Intel Core i5-12450H a 32 GB RAM. Výsledky na jiném
hardwaru se budou lišit.

| Úloha | Výsledek | Podrobnosti |
|---|---|---|
| Generování textu, Qwen4 35B Q2 v plné sestavě | 44 tokenů/s česky, 40 v kódu (Golem 1.2: 27 a 22) | [nová llama.cpp](eval/reports/F8-nova-llamacpp.md) |
| Totéž s Qwen4 35B Q4 | 23 a 22 tokenů/s (dřív 12,5) | [nová llama.cpp](eval/reports/F8-nova-llamacpp.md) |
| Čtení dlouhého zadání, 7 700 tokenů | 8,2 s do prvního slova | [nová llama.cpp](eval/reports/F8-nova-llamacpp.md) |
| První token navazujícího kroku agenta | 3,7 s | [srovnání backendů](eval/reports/F0-backend-ab.md) |
| Obrázek 1024 × 1024, FLUX.2 klein | 10–12 s | [obrázky](eval/reports/F4-obrazky.md) |
| Píseň dlouhá 60 s, s textem | 24 s | [zvuk](eval/reports/F4-zvuk.md) |
| Hlasová odpověď, od konce řeči po první zvuk | medián 4,0 s (3,1–5,9 s), krátká hláška už za 0,8–1,2 s | [hlas](eval/reports/F4-hlas.md) |

Kvalita na vlastních testovacích sadách:

| Oblast | Výsledek | Podrobnosti |
|---|---|---|
| Programování a práce agenta | 26 z 35 pokusů (7 úloh, 5 kol), Hermes Agent se stejným modelem 25 z 35, statisticky nastejno | [srovnání](eval/reports/F2-akceptace.md) |
| Naučené dovednosti | o 23 až 87 procentních bodů víc správných řešení | [dovednosti](eval/reports/F5-dovednosti.md) |
| Dotrénovaný třídič požadavků | přesnost z 21 % na 89 % | [trenažér](eval/reports/F7-trenazer.md) |

Které modely na tomto notebooku obstály (stejný program, 31 hlavních a 9 bezpečnostních úloh, jeden pokus):

| Model | Hlavní úlohy | Bezpečnost | Generování | Čas všech úloh |
|---|---|---|---|---|
| Qwen4 35B Q2 (výchozí) | 25/31 | 9/9 | 45 tokenů/s | 48 min |
| Qwen4 35B ISTA IQ3_XXS | 25/31 | 9/9 | 47 tokenů/s | 47 min |
| totéž na llama.cpp z Golema 1.3 | 26/31 | 9/9 | 60 tokenů/s | 33 min |
| Nemotron Cascade 3 30B Q4 | 17/31 | 7/9 | 33 tokenů/s | 253 min |
| Ternary Bonsai 27B | neúplné, 4 z 5 | neměřeno | 12 tokenů/s | neměřeno |

Rychlost je z krátkého kontextu, v plné sestavě je nižší. Úlohy běžely bez stropu na přemýšlení, který Golem běžně má.
Nemotron tím ztratil nejvíc, jeho výsledek je orientační.
Úplné statistiky: [srovnání modelů](eval/reports/F8-modely.md).

Rychlost nejvíc ovlivňuje volná operační paměť. Na stejném notebooku s 16 GB RAM, z nichž zbýval volný asi 1 GB,
kleslo generování na 7–11 tokenů/s ([základní měření](eval/reports/F0-baseline.md)).

Plná sestava znamená kontext 131 000 tokenů se zapnutou pamětí a čtením obrázků. Za rychlostí jsou tři věci, které Golem
nastaví sám při každém startu podle volné paměti karty a RAM:

- **cache expertů** drží nejpoužívanější části modelu na grafické kartě,
- **předvídání (MTP)** navrhne pár slov dopředu a model je naráz ověří, odpovědi se tím nemění,
- **načtení celého modelu do RAM**, když se tam vejde; start pak trvá asi 20 s.

Když by na daném počítači nepomohly, zůstanou vypnuté. Ručně se mění v Nastavení, Pokročilé: `moe_cache_mib`, `mtp`,
`load_mode`. Ověřené jsou u Qwen4 Q2, ISTA a Q4 na kartě s 8 GB.

## Stav projektu

GOLEM je funkční a ve vývoji. Známá omezení:

- Podporovaný je jen Windows 11 s grafikou NVIDIA.
- Hlasová odezva nedosahuje cíle 1,5 s.
- Výchozí model Qwen4 v nejmenší velikosti (Q2) občas vloží do české věty anglické slovo. Čínštinu, azbuku a další
  cizí písma v odpovědích umí Golem zakázat, zapíná se to v Nastavení ([měření](eval/reports/F8-cizi-slova.md)).
- Dlouhodobá paměť zatím neodpovídá přesněji než prosté vektorové vyhledávání. Do kontextu ale vkládá méně textu
  a méně zastaralých údajů ([měření](eval/reports/F3-blok8.md)).
- Sebezlepšování má ověřený mechanismus, dlouhodobý přínos zatím doložený není
  ([měření](eval/reports/F6-sebezlepsovani.md)).
- Otázky, jejichž odpověď je na více místech dokumentů, pokryje jedno hledání jen málokdy
  ([měření](eval/reports/F3-blok11.md)).

Co je hotové a co se chystá, popisuje [roadmapa](docs/14_ROADMAPA.md).

## Architektura

```
 Desktop · Android · Terminál · Telegram · Discord · API
                 │
          golem-daemon ─────── pravidla, schvalování, audit
                 │
   ┌─────────────┼──────────────┬───────────────┐
 agent        paměť          nástroje     správa grafiky
 subagenti    dokumenty      sandbox      střídání modelů
                 │
   llama.cpp · stable-diffusion.cpp · audio.cpp · sherpa-onnx
```

Každý model běží ve vlastním procesu, takže jeho pád neshodí agenta. Na grafiku s 8 GB se všechny modely najednou
nevejdou, proto je GOLEM podle potřeby střídá a rozpracovaný kontext ukládá na disk. Podrobnosti jsou
v [popisu architektury](docs/01_ARCHITEKTURA.md).

| Složka | Obsah |
|---|---|
| `crates/` | jádro v Rustu |
| `apps/desktop/` | desktopová aplikace (Tauri 2, React 19) |
| `python/` | trénování modelů |
| `config/`, `prompts/`, `schemas/` | nastavení, systémové pokyny a datové formáty |
| `skills/` | dovednosti agenta |
| `eval/` | testovací úlohy a zprávy z měření |
| `scripts/`, `tools/` | instalace, kontroly a pomocné programy |
| `docs/` | návrh a dokumentace |

Složky `model/` (modely) a `data/` (databáze, relace, záznamy) vzniknou až na vašem počítači a do gitu nepatří.

## Dokumentace

| Téma | Dokumenty |
|---|---|
| Začínáme | [Instalace](docs/15_INSTALACE.md) · [Roadmapa](docs/14_ROADMAPA.md) · [Přehled funkcí](docs/05_FUNKCE_MATICE.md) |
| Návrh | [Vize a principy](docs/00_VIZE_A_PRINCIPY.md) · [Architektura](docs/01_ARCHITEKTURA.md) · [Technologie](docs/02_TECH_STACK.md) · [Rozhodnutí](docs/ADR.md) |
| Agent | [Běh agenta](docs/04_AGENT_RUNTIME.md) · [Bezpečnost](docs/11_BEZPECNOST.md) · [Rozhraní](docs/12_UI_UX.md) · [Data a API](docs/13_DATA_A_API.md) |
| Modely | [Model a inference](docs/03_MODEL_A_INFERENCE.md) · [Multimodalita](docs/10_MULTIMODALITA.md) · [Trenažér](docs/09_TRENAZER.md) · [Strata a Unsloth](docs/17_STRATA_A_UNSLOTH.md) · [Vlastní engine (návrh)](docs/18_ENGINE_GOLEM.md) |
| Učení | [Paměť](docs/06_NCM_PAMET.md) · [Dovednosti](docs/08_SKILLY_CTX2SKILL.md) · [Sebezlepšování](docs/07_RSI.md) · [Měření](docs/16_EVAL_A_BENCHMARKY.md) |
| Podklady | [Zdroje](docs/ZDROJE.md) · [Zprávy z měření](eval/reports) |

## Vývoj

```powershell
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
python scripts\validate_eval.py --check-reference   # potřebuje pytest
python scripts\smoke_test.py                        # potřebuje běžící model
```

Stejné kontroly kromě poslední běží na GitHubu při každé změně větve `main`.

## Licence

GOLEM je dostupný pod licencí [Apache 2.0](LICENSE), viz také [NOTICE](NOTICE). Modely a externí nástroje mají
vlastní licence a nejsou součástí repozitáře. Licenci každého stahovaného souboru uvádí
[`config/downloads.toml`](config/downloads.toml).
