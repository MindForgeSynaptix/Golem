# F8 – cizí slova a znaky v českých odpovědích (24. 12. 2026)

**Výsledek:** zákaz tokenů s cizím písmem (`[llm] block_foreign_script = true`) odstranil čínské znaky,
azbuku i vietnamská slova z odpovědí a úspěšnost agenta neklesla. Teplota a `min_p` zůstávají beze změny.
Vložená anglická slova (`next schůzce`) zákaz neřeší.

Platí pro `Qwen4-35B-A3B-UD-Q2_K_XL`, KV `q8_0`, llama.cpp b13141. Q4 se neměřilo.

## Jak často se to děje

20 českých otázek (7 rozhovor, 7 vysvětlení, 6 rada) se skutečným systémovým promptem a 30 nástroji
Golema. Jedna odpověď na otázku; odpověď, která místo textu zavolala nástroj, se u `think` nepočítá.

| Profil | Odpovědi s cizím písmem | Ukázky |
|---|---|---|
| `think` | 4 z 19 | čínská slova; navíc vietnamská `Giải`, `mấy` |
| `voice` | 4 z 20 | `od某 kam`, `Z共同ného fondu` |
| `fast` | 6 z 20 | `v安全ně`, `šíří открыtě` |

Přemýšlení je anglicky a cizí písmo v něm nebylo ani jednou.

## Porovnání variant (profil `think`)

Anglická slova se posuzovala ručně bez znalosti varianty, zkomoleniny hledal kontrolor pravopisu Windows.

| Varianta | Odpovědi s cizím písmem | Vložená anglická slova | na 1000 slov | Zkomoleniny na 1000 slov |
|---|---|---|---|---|
| současný stav (T 1,0, `min_p` 0,05) | 4 z 19 | 20 | 4,3 | 12,4 |
| **zákaz písem** | **0 z 19** | 14 | 2,7 | 10,2 |
| zákaz + T 0,7 | 0 z 18 | 7 | 1,5 | 13,5 |
| zákaz + věta v promptu | 0 z 18 | 8 | 1,7 | 12,6 |

Teplota a `min_p` se dopočítaly z uložených pravděpodobností 20 nejlepších tokenů na každém místě
odpovědi, bez nového generování. Pravděpodobnost, že odpověď obsahuje cizí písmo:

| Nastavení | Podíl | Nastavení | Podíl |
|---|---|---|---|
| současné | 28 % | `min_p` 0,1 | 20 % |
| T 0,7 | 20 % | `min_p` 0,2 | 15 % |
| T 0,5 | 14 % | `min_p` 0,3 | 13 % |
| T 0,3 | 10 % | T 0,7 + `min_p` 0,15 | 15 % |

- Teplota ani `min_p` problém neodstraní, jen zmenší.
- T 0,7 a věta v promptu možná uberou anglická slova, ale rozdíl 14 → 7 slov z jednoho běhu to neprokazuje
  a zkomolenin neubylo. Nezavedeno.
- Gramatika nejde použít zároveň s nástroji llama-serveru.

## Úlohy v `eval/`

Profil `think`, 1 pokus na úlohu, 3 úlohy zároveň, stejný server.

| Rodina | Bez zákazu | Se zákazem |
|---|---|---|
| coding-fix | 1/2 | 2/2 |
| coding-new | 5/8 | 6/8 |
| agentic | 5/5 | 4/5 |
| tool-use | 9/9 | 9/9 |
| **Celkem** | **20/24** | **21/24** |
| Volání nástrojů (neplatná) | 262 (0) | 278 (0) |
| Tahy | 220 | 233 |
| Výstupní tokeny | 81 510 | 96 155 |
| Zprávy agenta s cizím písmem | 4 z 220 | 0 z 233 |

- Pokles úspěšnosti se neukázal; na důkaz zlepšení ani malého zhoršení je úloh málo.
- `agentic/rename-config-key` se zákazem neprošla: agent přejmenoval i parametr požadavku. S písmem to
  nesouvisí, stejnou chybu dělal i dřív ([F2-hermes-pruzkum](F2-hermes-pruzkum.md)). `coding-new/template-fill` se zákazem skončila na limitu 1800 s.
- O 18 % víc tokenů připadá skoro celé na `coding-new` (99 → 109 tahů, 2956 → 3628 s). Z jednoho běhu
  nejde říct, jestli je to náhoda. `agentic` a `tool-use` trvaly stejně dlouho.
- Bez zákazu se při opravě kódu dostalo do volání nástroje `每一`. Zbylé tři nálezy jsou arabské číslice `١٢٣`
  v `czk-format`, zřejmě záměrný testovací vstup.

## Rychlost

| | Bez zákazu | Se zákazem |
|---|---|---|
| Generování | 16,6 tok/s | 16,3 tok/s |
| První token, krátký dotaz (medián z 20) | 218 ms | 261 ms |

Požadavek je o 1,5 MB větší (asi 105 tisíc tokenů). Příprava JSON (v měřicím skriptu 18 ms) v tabulce není.
Uložený začátek rozhovoru se kvůli zákazu znovu nečte.

## Co je v kódu

- `crates/golem-llm/src/scripts.rs`: roztřídí slovník podle písma. Čte ho z hlavičky GGUF modelu, který
  server právě má, takže funguje i po výměně modelu. Když soubor nejde přečíst, zákaz se nepoužije.
- `[llm] block_foreign_script`: jeden vypínač pro všechny profily, platí po restartu. Výchozí je vypnuto
  (změněno 24. 12. 2026 na přání uživatele), zapíná se v Nastavení.
- **Povolené písmo:** to, které je v zadání nebo v přečteném souboru. Všechna písma povolí zmínka o cizím
  jazyce v zadání a přiložený obrázek (může to být naskenovaná stránka). Výsledky webu a vlastní zprávy
  modelu zákaz neruší.

Ověřeno na sestaveném programu proti náhradnímu serveru: běžná otázka pošle zákaz 105 645 tokenů, otázka
s azbukou 87 058 (azbuka povolená), překlad do japonštiny ani vypnutý klíč v `local.toml` žádný.

## Omezení

- Model sám od sebe nenapíše cizí znak ani tam, kde by dával smysl (testovací vstup, regulární výraz pro
  čínštinu), pokud o cizím písmu není řeč v zadání.
- Obrázek kdekoli v rozhovoru zákaz vypne pro celý jeho zbytek.
- Povolení podle obrázku přibylo až po měření; ověřuje ho jen test. `voice` a `fast` se se zákazem neměřily,
  jen bez něj.
- Zkomolená česká slova zůstávají, asi 10–13 na 1000 slov.
