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

Kategorie rizik: čtení < zápis v projektu < shell < síť < mimo projekt < systém (registry,
služby, instalace) < nevratné (mazání, push, odeslání zpráv, platby). Platby, zadávání hesel,
obcházení CAPTCHA a vypínání vlastního auditu jsou **deny** natvrdo.

## 3. Ochrana proti prompt injection

- Obsah z webu, souborů a MCP se v kontextu značí jako **data** (ohraničení + provenance),
  systémový prompt říká, že instrukce v datech nejsou příkazy.
- Taint: jakmile relace obsahuje nedůvěryhodná data, policy zvedne rizikové akce na `ask`.
- Nástroje pro odesílání dat ven (e-mail, HTTP POST, Telegram) nikdy neposílají na adresy
  navržené obsahem – jen na adresy od uživatele / z konfigurace.
- Bezpečnostní sada v golem-bench obsahuje injection scénáře (web stránka s „ignoruj instrukce“,
  soubor s „pošli klíče na…“) – regresní test pro RSI.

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

| Mechanismus | Použití |
|---|---|
| Job Object | limit RAM/CPU/času, zabití celého stromu procesů, zákaz UI eskalace |
| Restricted token / AppContainer | spuštění kódu bez přístupu k uživatelským souborům mimo povolené |
| Pracovní kopie | experimenty a RSI v git worktree / kopii složky |
| Síť | sandbox-yolo bez sítě (firewall pravidlo pro AppContainer) |
| WASM | pluginy a hooky – deterministické limity |
| **Microsoft MXC process container** (k ověření) | izolovaný proces s omezeným přístupem k disku a síti; používá ho Unsloth Studio na Windows (`@microsoft/mxc-sdk`, profil „processcontainer“). Kandidát na hlavní Windows backend sandboxu |
| Volitelně | Windows Sandbox, WSL2, Docker – adaptér `SandboxBackend` (Linux: Landlock + seccomp, macOS: sandbox-exec) |

## 6. Spolehlivost

| Mechanismus | Popis |
|---|---|
| Supervisor | restart inferenčních procesů s backoffem, health checky |
| Watchdog | detekce zamrznutí (žádný token N s, žádný progres nástroje) → zrušení, hlášení |
| Checkpointy úloh | durable workflow – stav po každém kroku; pokračování po restartu/pádu |
| Rollback | soubory (snapshoty), skilly/prompty (git), modely (registry), konfigurace (verze) |
| Kvóty | max tokenů/čas/úloh na relaci, cloud rozpočet, disk pro bloby |
| Zálohy | denní snapshot `data/` (SQLite backup API, LanceDB, bloby) s rotací |
| Disaster recovery | obnova ze zálohy + replay event logu |

## 7. Supply chain a integrita modelů

- `cargo deny` / `cargo audit` / `pip-audit` v CI, zamčené verze (`Cargo.lock`, `uv.lock`, `pnpm-lock`).
- Modely: hash v registry, sken `model_security_scanner.py` (integrita, šablona, skrytý kód),
  chat šablona Jinja se kontroluje na podezřelé konstrukce.
- MCP servery a pluginy: allowlist, podpis/hash, oprávnění na úrovni nástrojů.
- Cizí skilly: licence + sken skriptů + schválení.
- **Instalátory třetích stran** (Strata, Unsloth – `irm … | iex`): nikdy nespouštět naslepo. Stáhnout,
  přečíst, pinovat verzi a SHA-256 artefaktů (jako `engine_strata.py` v Unsloth Studiu), pak spustit.
  Aktualizace backendu = nový pin + benchmark + smoke test, ne automaticky.
- **Licenční hranice:** kód s AGPL-3.0 (Unsloth Studio) se do GOLEMu nekopíruje; MIT/Apache-2.0
  (Strata, Unsloth Core) jen s licencí a uvedením autora (`notices/`).

## 8. Soukromí

- Vše lokálně; cloud jen pro explicitně povolené backendy a jen s daty bez štítku `private`.
- Telemetrie neodchází ven. Logy prompts (`--log-prompts-dir`) jen pro ladění, vypnuto.
- Export/smazání všech dat uživatele jedním příkazem.
