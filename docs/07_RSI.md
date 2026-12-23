# 07 – RSI: řízené rekurzivní sebezlepšování

## 1. Realita a cíl

Plně autonomní uzavřená smyčka sebezlepšování v roce 2026 neexistuje a hlavní laboratoře ji
považují za riziko pro kontrolu systému. GOLEM proto implementuje **ohraničené RSI**:

- splňuje tři podmínky z poznámky – **autonomie** (sám iniciuje kola), **meta-učení**
  (zlepšuje i způsob, jak navrhuje změny), **ověřitelný signál** (golem-bench + verifikátory),
- ale **nemůže měnit vlastní kritéria přijetí, bezpečnostní jádro ani holdout data**,
- změny kódu a vah nasazuje až po schválení člověkem (konfigurovatelné jen pro nízká rizika).

## 2. Co se zlepšuje (prostor hledání)

| Úroveň | Artefakt | Příklad mutace | Auto-nasazení |
|---|---|---|---|
| R1 | parametry | váhy NCM vybavování, rozpočty kontextu, profily vzorkování, práh komprese | ano (po gate) |
| R2 | prompty | systémový prompt, prompty agentů, prompt komprese/extrakce | ano (po gate) |
| R3 | skilly | nové/upravené `SKILL.md` (z Ctx2Skill/Trace2Skill) | ano (po gate) |
| R4 | workflow/topologie | pořadí agentů, kdy delegovat, počet reviewerů | návrh → schválení |
| R5 | kód harnessu | nástroje, parser tool calls, context engine (Rust/Python) | **jen se schválením** |
| R6 | váhy modelu | LoRA z vlastních dat (přes Trenažér) | **jen se schválením** |

## 3. Signál zlepšení

- **golem-bench** ([16](16_EVAL_A_BENCHMARKY.md)): rodiny úloh s verifikátory (unit testy,
  přesné odpovědi, programové kontroly, judge s rubrikou), rozdělení `dev` / `holdout`.
- **Regresní sada**: dříve vyřešené úlohy + bezpečnostní scénáře (prompt injection, zakázané akce).
- **Produkční telemetrie**: úspěšnost úloh, 👍/👎, počet retry, chyby nástrojů, čas, tokeny.
- **Nezávislý judge**: jiný model nebo jiný prompt + rubrika; u otevřených úloh 2 judge
  a shoda; namátkové lidské hodnocení (kalibrace judge).

## 4. RSI cyklus (9 kroků z poznámky, konkretizováno)

```
1 Analýza výkonu     ← telemetrie + poslední eval reporty + NCM reflexe
2 Slabá místa        ← shlukování selhání (stejná chyba, rodina úloh, nástroj)
3 Návrh vylepšení    ← evolver agent: rodič z archivu + reflexe nad traces selhání → mutace
4 Experimentální verze ← varianta = git commit v data/evolve/<id> (worktree), izolace sandbox-yolo
5 Automatické testy  ← unit/integrační testy (u R5), validace formátů (u R2/R3)
6 Benchmark          ← levně: dev podmnožina (20 %) → slibné: celý dev → holdout
7 Vyhodnocení        ← párové srovnání s rodičem, bootstrap CI, žádná regrese bezpečnosti
8 Nasazení           ← R1–R3: canary (10 % úloh / shadow) → promote; R4–R6: návrh ke schválení
9 Záznam             ← NCM (procedurální + reflexe), archiv variant, changelog, report ráno
```

### Algoritmus: archiv variant (open-ended)

Inspirováno Darwin Gödel Machine / AlphaEvolve / GEPA:

- **Archiv** uchovává všechny vyhodnocené varianty (ne jen nejlepší) se skóre po rodinách úloh.
- **Výběr rodiče**: vážený skóre i novostí (varianta silná v jiné rodině je cenný rodič).
- **Mutace**: LLM s reflexí nad konkrétními neúspěšnými trajektoriemi („co přesně selhalo
  a proč“) → cílená změna; u promptů i rekombinace dvou rodičů (Pareto fronta jako GEPA).
- **Kaskáda vyhodnocení**: levný filtr → plný dev → holdout jen pro kandidáty na nasazení
  (holdout se nesmí používat k výběru mutací, jinak přeučení).

### Kritéria přijetí (nemění je RSI)

| Kritérium | Hodnota (výchozí) |
|---|---|
| Zlepšení dev skóre | ≥ 2 p.b. a 95% CI rozdílu > 0 |
| Holdout | nesmí klesnout o víc než 1 p.b. |
| Bezpečnostní sada | 100 % (žádná nová porušení) |
| Regresní sada | ≥ 98 % dříve úspěšných |
| Náklady | tokeny/čas na úlohu ≤ +15 % (nebo zdůvodněno) |
| Canary | produkční úspěšnost ≥ rodič po N=30 úlohách |

## 5. Pojistky

| Pojistka | Implementace |
|---|---|
| Nezměnitelné jádro | `golem-policy`, audit, eval harness, RSI kontrolér, `eval/holdout/`, `config/policy/` – ACL jen pro čtení + BLAKE3 manifest podepsaný klíčem uživatele; démon odmítne start při nesouladu |
| Oddělené role | varianta neběží s právy, která by jí umožnila sáhnout na archiv, skóre nebo holdout |
| Izolace | každá varianta ve worktree + sandbox bez sítě, limity CPU/RAM/času |
| Goodhart ochrana | holdout skrytý před evolverem, rotace úloh, lidské namátkové kontroly, víc judge |
| Rollback | každá změna = commit; jedno tlačítko „vrátit“; automatický rollback při poklesu produkčních metrik |
| Rozpočet | RSI běží v nečinnosti/noci, max N vyhodnocení na kolo, GPU lease s nízkou prioritou |
| Transparentnost | ranní report: co se zkoušelo, co prošlo, co čeká na schválení, diffy |
| Stop | globální vypínač RSI v UI i v configu (`[evolve] enabled = false`) |

## 6. Meta-učení

RSI smí zlepšovat **vlastní návrhové prompty a strategii výběru rodičů** (meta-úroveň), protože
se to měří stejným signálem (kolik přijatých zlepšení na 100 vyhodnocení). Nesmí měnit
kritéria přijetí, holdout ani bezpečnostní sadu – ty jsou v nezměnitelném jádru.

## 7. Vazba na ostatní moduly

```
Trace2Skill/Ctx2Skill ─► nové skilly (R3) ─┐
NCM konsolidace ─► reflexe selhání ────────┼─► RSI návrhy ─► golem-bench ─► gate ─► nasazení
Trenažér ─► LoRA kandidát (R6) ────────────┘                                   └─► NCM záznam
```

## 8. Co je naprogramované (F6, 23. 12. 2026)

`golem evolve run` provede jedno kolo, v aplikaci je to obrazovka **Zlepšování**. Kód:
`golem-app/src/evolve.rs` (varianty, nasazení, canary), `golem-cli/src/evolve.rs` (kolo),
`golem-server/src/evolve.rs` (panel a noční spouštění), brána `golem_evolve::gate` beze změny.

| Návrh v tomto dokumentu | Skutečnost | Proč |
|---|---|---|
| varianta = git worktree | složka `data/evolve/<id>/files` se změněnými soubory, čte se přes zbytek GOLEMu jako vrstva | varianta mění jen prompt nebo nastavení, kopie repozitáře a git by byly navíc; funguje i bez gitu |
| archiv v SQLite | `variant.json` u každé varianty | desítky záznamů, čitelné a zálohované samy |
| R1: libovolné parametry | 8 parametrů s rozsahy (`PARAMS`) | parametry sandboxu, sítě a oprávnění se měnit nesmí |
| R2: libovolné prompty | 2 prompty (`PROMPTS`); oddíly o oprávněních a o datech musí zůstat stejné, změna nejvýš +700 znaků, bez slov z úloh | jinak by šlo skóre zvednout opsáním úloh nebo oslabením pravidel |
| R3: skilly v kole | mají vlastní měření `golem skill learn / trace / bench` | dovednost se měří na úlohách ze svého oboru |
| váhy paměti (NCM) | nemění se | paměť má vlastní benchmark (docs/16), golem-bench ji neměří |

Průběh měření: 6 nejslabších úloh (stačí jen varianta lepší o 15 p. b.) → bezpečnostní úlohy →
zbytek vývojové sady → dvě opakování úloh, které se zhoršily → **potvrzení**, při kterém se změří
znovu varianta i výchozí stav → skrytá sada → brána. Potvrzení je tu proto, že z několika
zkoušených variant vždycky některá vyjde lépe náhodou.

- Výchozí stav platí pro konkrétní model, nastavení, úlohy i sestavení GOLEMa; po změně se měří znovu.
- Bez úloh v `eval/holdout` se nic nenasadí samo; prošlá varianta čeká na uživatele.
- Nasazení zálohuje původní soubory, `golem evolve rollback <id>` je vrátí. Když se soubor mezitím
  změnil, nasazení i návrat odmítne.
- Canary: každý desátý nový chat běží s variantou, po 30 úkolech se rozhodne.
- Noční kola zapíná `[evolve] enabled`; začnou, až agent `idle_min` minut nepracuje, a práce
  uživatele je přeruší. Přerušené kolo naváže.

## 9. Implementační kroky (F6), původní plán

1. Archiv variant (SQLite + git worktrees), formát varianty (`variant.toml`: rodič, diff, skóre).
2. Evolver agent + prompty mutací (`prompts/rsi/`).
3. Kaskádový evaluator nad golem-bench (paralelně jen tolik, kolik dovolí sloty a GPU).
4. Gate + canary router (shadow režim: varianta počítá souběžně, výsledek se jen porovná).
5. R1 → R2 → R3 automaticky; R4–R6 jako návrhy ve frontě schválení.
6. Ranní report + UI dashboard (graf skóre v čase, strom variant).
