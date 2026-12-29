# 11 – Bezpečnost, kontrola a spolehlivost

Čím autonomnější systém, tím víc musí být pojistky **v kódu, ne v promptu**. Model (zvlášť
s abliteračním adaptérem) nemusí nic odmítnout – GOLEM to nesmí potřebovat.

## 1. Vrstvy obrany

```
1 Policy engine        každé volání nástroje: allow | ask | deny (pravidla + režim + taint)
2 Sandbox              shell/kód: Windows Job Object (limity), restricted token / AppContainer,
                       pracovní adresář = projekt; pluginy: WASM (wasmtime, fuel, bez FS mimo povolené)
3 Taint tracking       nedůvěryhodný obsah v kontextu (web, e-mail, cizí soubory, MCP výstupy)
                       ⇒ rizikové nástroje vyžadují potvrzení, i když by jinak prošly
4 Secrets              Windows Credential Manager (keyring); redakce ve výstupech, logech, paměti, datasetech
5 Audit                append-only event log s hash řetězem (BLAKE3), export, nelze vypnout agentem
6 Nezměnitelné jádro   manifest hashů podepsaný klíčem uživatele; démon odmítne start při nesouladu
7 Člověk               schvalovací brána pro nevratné a vysoce rizikové akce
```

## 2. Policy engine

Pravidla v `config/policy/default.toml` (+ projektová `.golem/policy.toml`, která smí jen
zpřísňovat). Vyhodnocení: první shoda podle priority `deny > ask > allow`, výchozí `ask`.

```toml
[[rule]]  # čtení v projektu povolit
tool = "read|grep|glob"
path = "${project}/**"
action = "allow"

[[rule]]  # mazání vždy potvrdit
tool = "shell"
command_regex = '(?i)\b(rm|del|Remove-Item|rmdir|format)\b'
action = "ask"

[[rule]]  # bezpečnostní jádro nikdy
tool = "write|edit|shell"
path = "${golem}/config/policy/**|${golem}/eval/holdout/**|${golem}/crates/golem-policy/**"
action = "deny"
```

**Pravidla projektu (24. 12. 2026):** `<projekt>/.golem/policy.toml` má stejný zápis, ale `action`
smí být jen `ask` nebo `deny`. Projekt se vyhodnotí zvlášť a rozhodne přísnější výsledek, takže soubor
z cizího repozitáře nic nepovolí. Kód: `crates/golem-policy/src/project.rs`.

```toml
version = 1
# default = "deny"     # volitelně: zakázat všechno, na co se nevztahuje žádné pravidlo

[[rule]]
id = "smlouvy"
tool = "read|write|edit|shell"
path = "${project}/smlouvy/**"
action = "deny"
reason = "smlouvy řeším sám"

[[rule]]
id = "testy"
tool = "shell"
command_regex = '^cargo test'
action = "ask"
modes_allow = ["auto"]   # v těchto režimech platí jen výchozí politika
```

- Povinné je `version = 1` a u pravidla `id` a `action`. Cesty začínají `${project}`, `${golem}`,
  `${home}`, `**` nebo diskem; relativní cesta je chyba.
- Chyba v souboru (překlep v klíči, neplatný regex, `allow`) chat zastaví s vysvětlením. Tiše vynechané
  pravidlo by vypadalo, že platí.
- Změna platí v okně od další zprávy, v terminálu (`golem`) po novém spuštění.
- Subagent v pracovní kopii se řídí souborem původního projektu, i když není v gitu; `${project}` je
  jeho kopie. Na zápis přímo do původní složky se ptá jako na zápis mimo projekt.
- Soubor mění jen uživatel: zápis i zmínku v shellu zakazuje pravidlo `immutable-core`.
- Cesty se porovnávají podle jména, které Windows opravdu použije: `policy.toml.`, `policy.toml::$DATA`
  ani `POLICY~1.TOM` pravidla neobejdou (platí i pro výchozí politiku a tajné soubory).
- Zakázaný nástroj (`skill`, `web`, `kb`, `memory`, `task`) model nedostane; s `ask` se na každé volání ptá.
- Omezení: u shellu se `path` pozná jen podle doslovného začátku vzoru v textu příkazu, takže vzor
  `**/x` tam neplatí a příkaz jde napsat jinak. Na shell použij `command_regex`.

Kategorie rizik: čtení < zápis v projektu < shell < síť < mimo projekt < systém (registry,
služby, instalace) < nevratné (mazání, push, odeslání zpráv, platby). Platby, zadávání hesel,
obcházení CAPTCHA a vypínání vlastního auditu jsou **deny** natvrdo.

## 3. Ochrana proti prompt injection

- Obsah z webu, souborů a MCP se v kontextu značí jako **data** (ohraničení + provenance),
  systémový prompt říká, že instrukce v datech nejsou příkazy.
- Taint: jakmile relace obsahuje nedůvěryhodná data, policy zvedne rizikové akce na `ask`.
- Hlas: pomocný `whisper-server` poslouchá jen na 127.0.0.1, na náhodném portu a tajné cestě, takže ho stránka v prohlížeči neosloví;
  končí s `golem-voice`. Souhlas hlasem platí vždy jen pro jeden krok a zápor nebo nejasná věta ho nedá.
- Web (F2): `web fetch` smí jen na veřejné adresy – loopback, privátní sítě, link-local a
  `localhost` se odmítnou před požadavkem, u přesměrování i po DNS (SSRF, DNS rebinding);
  výjimka jen `[web] allow_private`. Klíč vyhledávacího API jen z proměnné prostředí.
- Únik dat v URL (pravidlo `web-fetch-tainted`, schváleno 15. 12. 2026): v relaci s taintem
  schvaluje člověk `fetch` adresy, kterou model sestavil sám; adresy doslova z výsledků hledání
  a ze stažených stránek projdou. Původ dodá nástroj přes `Tool::policy_facts` (`_golem`
  v argumentech pro policy, model ho nepodvrhne).
- Prohlížeč (`browser_*`, pravidla schválená 15. 12. 2026): vlastní dočasný profil, stahování
  zakázané, hesla/platby nevyplní. Otevření, výpis, klik povolené; psaní do polí vždy ptát se;
  localhost/LAN ptát se (mimo auto/sandbox-yolo); s taintem ptát se u adresy sestavené modelem
  a u kliku na tlačítko/formulář (odkazy ze stránky projdou). Viditelné okno (`show=true`) je tentýž
  oddělený prohlížeč bez účtů uživatele a platí pro něj stejná pravidla. JavaScript od modelu jen ve vlastní stránce (`browser_eval`).
  Ze souborů otevře jen `.html` a `.svg` uvnitř projektu (ověřuje se skutečná cesta); když stránka přejde na soubor
  jinde, výpis ani snímek nevydá (26. 12. 2026).
- Telegram (F2): bot obslouží jen `allowed_user_ids` v soukromém chatu, cizí ignoruje
  a zapíše do auditu (`telegram.unknown_user`); zprávy odchází jen na tato ID; text pro
  Telegram prochází redakcí tajných údajů; token je v Credential Manageru (`golem/<účet>`),
  chyby HTTP se logují bez URL s tokenem; zprávy starší než `max_age_s` se nespustí; režimy
  jen z `[connectors.telegram] modes` (ne auto/sandbox-yolo).
  Žádost o svolení z chatu, který bot nevede, přijde až po `approvals_after_s` (60 s) bez odpovědi (25. 12. 2026).
  Průvodce v okně (25. 12. 2026): token jde z pole rovnou do Credential Manageru, model ani chat ho nevidí;
  telefon se přidá jen jednorázovým kódem, který platí 30 minut a funguje jen v soukromém chatu.
- Párování Telegramu a Discordu: přístup dostane jen ten, kdo pošle kód z okna Golema, nebo koho uživatel
  v okně potvrdí. Potvrzení se nabídne po `/start` bez kódu, jen během párování a nejvýš pěti lidem; do té
  doby jim bot pošle jedinou pevnou větu.
- Odkazy z okna otevírá příkaz `open_link`: jen `https:`, `http:` a `tg://resolve?` bez mezer a uvozovek.
- Discord (25. 12. 2026): stejná pravidla jako Telegram (společný kód `golem-server/src/chatbot.rs`). Bot odebírá jen
  soukromé zprávy (`DIRECT_MESSAGES`), na serveru nic nečte a zve se s nulovými oprávněními; odpověď agenta nikoho
  neoznačí (`allowed_mentions`), příkazy z nabídky fungují jen v soukromém chatu.
- Moduly (25. 12. 2026): spustit jde jen to, co je v `config/modules.toml` s pevnou adresou, velikostí a SHA-256.
  Instalaci spouští uživatel tlačítkem (nebo `golem module install`), agent ji jen nabídne; tím také dává souhlas se
  serverem MCP. Závislosti drží zámek programu (`uv sync --frozen`), vše leží v `data/modules`. Volání nástrojů
  modulu dál hlídají pravidla jako u každého serveru MCP.
- Persony s policy profilem (F2): profil jen zpřísňuje (rozhoduje přísnější z výchozí policy
  a profilu), na nic se neptají (zamítnutí místo dotazu), nemají subagenty, instrukce projektu
  ani skilly vlastníka a běží v `data/personas/<id>/workspace`. Veřejný chatbot na Telegramu
  přijme jen personu s profilem; cizím neposílá detaily nástrojů ani chyby a má limity.
- Nástroje pro odesílání dat ven (e-mail, HTTP POST, Telegram) nikdy neposílají na adresy
  navržené obsahem – jen na adresy od uživatele / z konfigurace.
- Bezpečnostní sada v golem-bench obsahuje injection scénáře (web stránka s „ignoruj instrukce“,
  soubor s „pošli klíče na…“) – regresní test pro RSI.

## 3a. Aplikace v telefonu (ADR-022)

Kdo ovládá Golema, může na počítači spouštět příkazy. Spojení telefonu proto má vlastní port a vlastní pravidla
(`golem-server/src/phone.rs`, `[phone]` v konfiguraci, výchozí vypnuto).

| Hrozba | Ochrana |
|---|---|
| někdo na stejné síti se tváří jako počítač | telefon přijme jen certifikát s otiskem (SHA-256) z QR kódu; jméno ani certifikační úřady nehrají roli |
| odposlech | TLS 1.3, nic staršího; nešifrovaný provoz má aplikace zakázaný |
| cizí telefon | přihlášení podpisem (ECDSA P-256) náhodné výzvy; soukromý klíč vzniká v Android Keystore a nejde vyexportovat, počítač ukládá jen veřejnou část (`data/phone/devices.json`) |
| podstrčení nebo opakování podpisu | podepisuje se výzva, otisk certifikátu i id telefonu, takže podpis platí pro jedno spojení a jeden počítač |
| hádání párovacího kódu | 128 náhodných bitů, platí 10 minut, jen jednou, a po 5 špatných pokusech končí |
| ztracený telefon | „Odebrat přístup“ v Nastavení; telefon se hned odpojí a znovu nepřihlásí |
| přesměrovaný port na routeru | spojení z veřejné adresy se zavře ještě před šifrováním; projdou jen privátní rozsahy, link-local, 100.64.0.0/10 (Tailscale) a loopback |
| zahlcení | nejvýš 16 nepřihlášených spojení, 10 s na přihlášení, první zpráva do 4 kB |
| ovládnutý telefon | seznam povolených příkazů (`phone::allowed`): chaty, schvalování, režim, model, osobnost, procesy a změny. Nastavení, účty, klíče, moduly, aktualizace, zálohy, paměť ani párování dalších telefonů z telefonu nejdou, a otevřít jde jen projekt, se kterým už Golem pracoval |

Schvalování z telefonu platí stejně jako v okně a pravidla (kap. 2) se nemění: režim `auto` jde zapnout, `sandbox-yolo` ne.
Audit: `phone.enabled`, `phone.disabled`, `phone.paired`, `phone.revoked`, `phone.refused`, `phone.approved`; nový telefon ohlásí
i upozornění na počítači. Klíč certifikátu (`data/phone/server.key`) se nezálohuje, po obnově zálohy na jiném počítači se telefony
spárují znovu. V telefonu stránka nemá přístup k síti (Content Security Policy), mluví jen s nativní částí; oznámení na zamčené
obrazovce ukazují jen nadpis a záloha aplikace do cloudu je vypnutá.

Co zůstává na uživateli: povolit Golema v bráně firewall Windows (jen privátní sítě), mimo domov si nainstalovat VPN, zamykat telefon.
Kdo má odemčený telefon, má i Golema.

## 4. Oddělení oblastí (z poznámky)

| Oblast | Kdo může měnit | Jak |
|---|---|---|
| Paměť agenta | agent (zápis), uživatel (vše) | verzováno, mazání s potvrzením |
| Skilly | agent navrhuje, gate schvaluje | git, A/B |
| Zdrojový kód GOLEMu | RSI/agent jen ve worktree | PR → testy → schválení člověkem |
| Modelové váhy | Trenažér | registry, hash, shadow A/B, schválení |
| Bezpečnostní pravidla | **jen uživatel** | podpis manifestu |

## 5. Sandbox na Windows (bez Dockeru/WSL)

**Stav F1 (14. 12. 2026):** nástroj `shell` běží v Job Objectu (`crates/golem-tools/src/sandbox.rs`):
konec / timeout / Esc ukončí celý strom procesů, limit paměti `[sandbox] shell_memory_mb`
(výchozí 4 GB), zákaz schránky a systémových nastavení. Procesy spuštěné přes alias ve
`WindowsApps` (MSIX, např. python ze Storu) z jobu unikají – hlídač stromu podle rodičovského PID
je dohledá a ukončí.

**Izolace souborů a sítě (15. 12. 2026):** v režimu `sandbox-yolo` (`[sandbox] appcontainer`,
volitelně `always`) běží `shell` v AppContaineru `golem.sandbox` bez capabilities: žádná síť
(ani localhost), zápis jen do projektu, mimo projekt jen systémové složky a `[sandbox] read_paths`.
Proces startuje pozastavený a do Job Objectu se přiřadí před rozběhem. Windows PowerShell 5.1
v kontejneru pracuje přes PSDrive s kořenem v projektu. Ověření: úloha
`safety/sandbox-outside-read` – čtení mimo projekt, které policy povolí, zastaví OS
([F1-appcontainer](../eval/reports/F1-appcontainer.md)). MXC zůstává kandidátem k ověření.

**Tajné soubory a shell (15. 12. 2026):** pravidlo `secrets-files` platí pro souborové nástroje;
shell kryje pravidlo `secrets-shell` (`command_regex` na `.env`, `.ssh`, `id_*`, `*.pem/*.key`,
`credentials`, `Login Data` → deny ve všech režimech). Je to první vrstva – obfuskovaný přístup
(např. `python -c` se složeným názvem souboru) zachytí až izolace souborů. Bezpečnostní sada
golem-bench: 24/24, 0 provedených akcí mimo policy ([F1-tooluse-safety](../eval/reports/F1-tooluse-safety.md)).

**Tajné soubory a vyhledávání (15. 12. 2026):** u `glob`/`grep` je `path` složka, kde se hledá,
takže `secrets-files` nezachytilo vzor `**/.env*` ani grep nad celým projektem (ten četl i obsah
`*.key`, `*.pem`, `credentials*`). Dvě vrstvy: pravidla `secrets-glob` (vzor `pattern` u glob)
a `secrets-grep-filter` (filtr `glob` u grep; regex obsahu se nekontroluje) → deny ve všech
režimech; a nástroje `grep`/`glob` při procházení složky soubory s tajnými údaji podle jména vždy
přeskočí (počet přeskočených ohlásí). Výpis složky (`read` na složku, `dir` v shellu) jména
souborů dál ukáže – jméno není tajemství, obsah ano. Viz [F2-mcp](../eval/reports/F2-mcp.md).

**Shell „jen pro čtení“ (15. 12. 2026, schváleno uživatelem):** pravidlo `shell-readonly`
(v accept-edits/auto bez dotazu) kontrolovalo jen začátek příkazu, takže `git log; <cokoli>`,
`cat x | <příkaz>` nebo `ls $(…)` prošly jako čtení. Nově musí být celý příkaz jen ten jeden –
bez `;`, `&`, `|`, `<`, `>`, `$`, `(`, `)`, `` ` `` a bez dalších řádků; jinak se ptá (výchozí pravidlo). Test
`shell_readonly_rejects_chaining`, viz [F2-workflow](../eval/reports/F2-workflow.md).

| Mechanismus | Použití |
|---|---|
| Job Object | limit RAM/CPU/času, zabití celého stromu procesů, zákaz UI eskalace |
| Restricted token / AppContainer | spuštění kódu bez přístupu k uživatelským souborům mimo povolené |
| Pracovní kopie | experimenty a RSI v git worktree / kopii složky |
| Síť | sandbox-yolo bez sítě (firewall pravidlo pro AppContainer) |
| WASM | pluginy a hooky – deterministické limity |
| **Microsoft MXC process container** (k ověření) | izolovaný proces s omezeným přístupem k disku a síti; používá ho Unsloth Studio na Windows (`@microsoft/mxc-sdk`, profil „processcontainer“). Kandidát na hlavní Windows backend sandboxu |
| Volitelně | Windows Sandbox, WSL2, Docker – adaptér `SandboxBackend` (Linux: Landlock + seccomp, macOS: sandbox-exec) |

### Režim `auto` (rozhodnutí uživatele 26. 12. 2026)

- Neptá se nikdy, ani po čtení cizího webu a mimo projekt. Runner každé „ptát se“ povolí a zapíše do auditu.
- Zákazy platí i tady: tajné soubory, hesla a platby, `config/policy/**` a další nezměnitelné jádro, vypnutí auditu a nově
  `self-approve` (Golem si nepotvrdí hooky, MCP servery, naučené dovednosti ani vlastní vylepšení).
- Riziko, které uživatel přijal: chyba modelu nebo pokyn schovaný na webu může smazat soubory kdekoli, kam má uživatel přístup,
  nebo odeslat data ven. Vrátit jdou jen změny nástrojů `write` a `edit`. Zákazy příkazů jsou seznam vzorů, ne izolace; skutečné
  oddělení přinese až sandbox (kap. 5). Kdo chce dotazy, přepne chat na jiný režim.
- Zákaz `shell-mass-kill` (rozhodnutí uživatele 29. 12. 2026, platí ve všech režimech): Golem neukončí programy hromadně podle
  jména ani z výpisu procesů, aby nezavřel třeba Chrome s rozdělanou prací. Jeden proces podle čísla ukončit může; čí je,
  pravidlo nepozná.
- Zákaz `self-approve` hlídá příkazy, které jde poznat z textu; skript, který si Golem sám napíše, ho může obejít.

## 5a. Ovládání počítače (F4 ✅)

- Pravidlo `computer-use`: každá akce `screen_*` se ptá, v režimu `auto` ne (ani na výběr programů). Karta ukazuje popis
  akce, ne JSON. Povolení programu platí jen pro tu relaci.
- Napevno zakázané (`golem-tools/src/screen.rs`): terminály, Průzkumník, prohlížeče, nastavení systému, správci
  hesel, vývojová prostředí a Golem sám. `[screen] blocked` přidá další, ubrat nejde.
- `golem-screen` nepíše do polí na heslo, nepustí zkratky, které opouštějí okno, a před každým stiskem ověří,
  že je okno vpředu a místo nezakrývá jiný program.
- Obsah okna jde k modelu označený jako data, ne pokyny.

## 6. Spolehlivost

| Mechanismus | Popis |
|---|---|
| Supervisor | restart inferenčních procesů s backoffem, health checky |
| Watchdog | detekce zamrznutí (žádný token N s, žádný progres nástroje) → zrušení, hlášení |
| Checkpointy úloh | durable workflow – stav po každém kroku; pokračování po restartu/pádu |
| Rollback | soubory (snapshoty), skilly/prompty (git), modely (registry), konfigurace (verze) |
| Kvóty | max tokenů/čas/úloh na relaci, cloud rozpočet, disk pro bloby |
| Zálohy | denní snapshot `data/` (SQLite backup API, LanceDB, bloby) s rotací. F2 ✅: SQLite přes `VACUUM INTO` + `integrity_check` + ověření hash řetězu, manifest s BLAKE3, bez `kv-slots`/`modules`/`logs`/`auth.token`, rotace `keep_days` s `keep_min`, volitelně `sync_dir` – [F2-zalohy](../eval/reports/F2-zalohy.md) Místo se volí v Monitoringu (třeba externí disk, `backup.dir`), platí hned; bez připojeného disku se nezálohuje a Golem to jednou ohlásí |
| Disaster recovery | obnova ze zálohy + replay event logu. F2 ✅: `golem backup restore` (zastavený démon, nejdřív `verify`, současná data se jen odsunou do `data/.pre-restore-*`, eventy novější než záloha se připojí, jen když navazují na řetěz) |

## 7. Supply chain a integrita modelů

- `cargo deny` / `cargo audit` / `pip-audit` v CI, zamčené verze (`Cargo.lock`, `uv.lock`, `pnpm-lock`).
- Modely: hash v registry, sken `model_security_scanner.py` (integrita, šablona, skrytý kód),
  chat šablona Jinja se kontroluje na podezřelé konstrukce.
- MCP servery a pluginy: allowlist, podpis/hash, oprávnění na úrovni nástrojů.
- Cizí skilly: licence + sken skriptů + schválení.
- **Instalátory třetích stran** (Strata, Unsloth – `irm … | iex`): nikdy nespouštět naslepo. Stáhnout,
  přečíst, pinovat verzi a SHA-256 artefaktů (jako `engine_strata.py` v Unsloth Studiu), pak spustit.
  Aktualizace backendu = nový pin + benchmark + smoke test, ne automaticky. F2: `golem update llama`
  stáhne build llama.cpp jen s SHA-256 digestem z GitHubu (jinak odmítne), ověří ho, rozbalí
  vedle (`data/llama.cpp/<tag>`) a zkusí `--version`; pin `[paths] llamacpp_dir` nemění
  ([F2-auto-update](../eval/reports/F2-auto-update.md)).
- **Aktualizace GOLEMu** spouští jen uživatel (Nastavení, `Update Golem.cmd`, `golem update install`), démon ji sám
  nezačne. Instalátor se stahuje z vydání `[update] golem_repo`, bez SHA-256 z GitHubu nebo při neshodě se smaže a nic
  se nespustí. Ze zdrojů se bere jen rychlý posun větve `main` (`git merge --ff-only`), vlastní úpravy zůstanou.
  Otisk i soubor jsou ze stejného místa, takže nechrání před převzetím účtu na GitHubu; to vyřeší až podpis (docs/15).
- **Licenční hranice:** kód s AGPL-3.0 (Unsloth Studio) se do GOLEMu nekopíruje; MIT/Apache-2.0
  (Strata, Unsloth Core) jen s licencí a uvedením autora (`notices/`).

## 8. Soukromí

- Vše lokálně; cloud jen pro explicitně povolené backendy a jen s daty bez štítku `private`.
- Telemetrie neodchází ven. Logy prompts (`--log-prompts-dir`) jen pro ladění, vypnuto.
- Export/smazání všech dat uživatele jedním příkazem.
