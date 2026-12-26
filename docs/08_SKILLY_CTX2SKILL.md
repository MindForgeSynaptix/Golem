# 08 – Skilly, Ctx2Skill a Trace2Skill

## 1. Skill systém

Formát = **Agent Skills standard** (stejný jako Claude Code / `ProjectHermes/shared_skills`):

```
skills/<kategorie>/<skill>/
  SKILL.md          # frontmatter + instrukce
  scripts/          # volitelné pomocné skripty (spouští se jen přes policy)
  references/       # volitelné podklady načítané na vyžádání
  templates/
  eval/             # GOLEM rozšíření: testovací úlohy skillu (pro A/B a RSI)
```

```markdown
---
name: llama-cpp-tuning
description: Use when tuning llama-server flags for speed on low VRAM. CZ: zrychli llama.cpp.
version: 3
agents: [all]                 # nebo [coder, trainer]
models: [local]               # nepovinné: jen pro některé modely (viz níže)
origin: ctx2skill             # human | ctx2skill | trace2skill | rsi | import
provenance: {source: "docs/llama-server.md@blake3:…", run: "c2s-2026-12-20-01"}
metrics: {ab_delta: +0.12, trigger_precision: 0.81, uses: 37}
---
# Postup
…
```

**Explicitní zmínka:** `@jméno-skillu` v poslední zprávě uživatele načte celý SKILL.md ještě před
první generací (jen celé slovo mimo kód a citace; zamítnutý/nenačtený skill se modelu ohlásí jako
nedostupný). Princip převzatý z Unsloth Studia – nespoléhá na to, že si model skill zavolá sám.

**Progresivní odhalování:** v kontextu je jen index `name + description` (≤ 1K tokenů).
Agent si tělo načte nástrojem `skill` (nebo ho načte router podle sémantické shody s úlohou).
Odkazované soubory (`references/`) se čtou až podle potřeby.

**Zdroje skillů** (pořadí priority při konfliktu jmen):
1. projekt `.golem/skills/`, 2. GOLEM `skills/`, 3. externí `ProjectHermes/shared_skills`
   (`[skills] external_dirs`), 4. vygenerované (`data/skills-generated/`, po schválení se
   přesunou do 2.).

**Podle modelu** (25. 12. 2026): `models:` omezí dovednost na některé modely. Platí značky `local`, `cloud`, `claude`,
`openai`, předvolba lokálního modelu (`qwen4-q2`) nebo název cloudového; stačí začátek po pomlčku (`claude-opus`). Bez
`models:` je dovednost pro všechny. Když má jeden zdroj dvě dovednosti stejného jména, vyhraje ta psaná pro aktuální model.
Stejné pole mají servery v `config/mcp.json` (`"models": ["cloud"]`). Přehled v okně ukazuje všechny dovednosti i s omezením.
Claude navíc dostane dovednosti uložené pro Claude Code (`~/.claude/skills`, vypíná `[skills] claude_code`). Formát
SKILL.md je společný; vestavěné dovednosti a nástroje samotné aplikace Claude Code se přes API nepřenášejí.

**Pravidla** (převzato ze shared_skills README): `description` ≤ 160 znaků, začíná
„Use when …“, končí `CZ: …`; bez názvů nástrojů konkrétního agenta; cizí skilly jen
s kompatibilní licencí a jejím souborem.

**Metriky skillu:** A/B delta (úspěšnost s / bez skillu na jeho `eval/` úlohách), přesnost
spouštění (načten, když byl relevantní), náklad v tokenech, počet použití, poslední úspěch.
Skill s negativní deltou → návrh na vyřazení.

**Bezpečnost:** skripty skillů z cizích zdrojů se před prvním spuštěním skenují a vyžadují
schválení; generované skilly nesmí obsahovat instrukce měnící policy (kontrola validátorem).

**Stav F1 (15. 12. 2026):** registr skillů ze souborů (`crates/golem-skills/src/fs.rs`):
zdroje projekt `.golem/skills/` > `[skills] dirs` > `[skills] external_dirs`, filtr `agents:`,
varování u chybějících polí a popisu > 160 znaků. **`@jméno-skillu`** ve zprávě uživatele připojí
tělo skillu před první generací (headless i TUI; neznámá zmínka se ohlásí jako nedostupná).
Nástroj `skill` + index v systémovém promptu: nástroj se registruje jen s pravidlem policy, které
`skill` povolí bez ptaní – pravidlo `skills-load` schválil uživatel 15. 12. 2026.
Vygenerované skilly a metriky skillů přijdou s Ctx2Skill/Trace2Skill (F2).

## 2. Ctx2Skill (dovednosti z kontextu)

Zdroj: *From Context to Skills: Can Language Models Learn from Context Skillfully?*
(arXiv 2604.27660, kód `github.com/S1s-Z/Ctx2Skill`, MIT). Self-play pěti agentů, bez lidských
anotací; zlepšení řešení úloh na CL-bench (např. GPT-4.1 11,1 % → 16,5 %). Výstup jsou skilly
vložitelné do libovolného modelu. **Cross-Time Replay** brání adversariálnímu kolapsu.

### GOLEM implementace (`golem-skills::ctx2skill`, Rust, lokální model)

```
vstup: kontext (dokumentace, repo, API, PDF, sada poznámek) + cílová doména
  │
  ├─ Challenger  (precise): vytvoří úlohy z kontextu + rubriku/očekávanou odpověď + obtížnost
  ├─ Reasoner    (think):   řeší úlohy s kontextem + AKTUÁLNÍ sadou skillů
  ├─ Judge       (precise, nezávislý prompt/model): hodnotí podle rubriky → pass/fail + důvod
  ├─ Proposer    (think):   rozbor neúspěchů i úspěchů → návrhy změn skillů (co chybělo)
  └─ Generator   (precise): zapíše/aktualizuje SKILL.md (formát, stručnost, bez halucinací mimo kontext)
  │
  ├─ Cross-Time Replay: buffer úloh ze všech předchozích iterací; nová verze skillu se hodnotí
  │   i na nich → Challenger nemůže „vyhrát“ jen úlohami proti aktuální verzi
  └─ Výběr: nejlepší verze napříč iteracemi (ne poslední) podle skóre na replay + nových úlohách
výstup: skill/ + eval/ (úlohy) + report (skóre po iteracích) + provenance (hash zdroje)
```

| Parametr | Výchozí | Poznámka |
|---|---|---|
| iterace | 6 | |
| úloh na iteraci | 16 | |
| replay buffer | 64 úloh | stratifikace podle obtížnosti |
| profil Challenger/Judge/Generator | `precise` (reasoning off) | šetří čas |
| odhad času | 1–3 h na skill (lokálně, ~20 tok/s) | běží v noci jako background úloha |

**Validace portu:** `python/ctx2skill_ref` spustí oficiální implementaci proti našemu
llama-serveru (OpenAI-compatible API) na stejném kontextu → porovnáme skóre s Rust portem.

### Kdy Ctx2Skill použít

- nová knihovna / API / interní dokumentace („nauč se llama.cpp server API“),
- doménové postupy (Rust async, Three.js, bezpečnostní audit),
- **Knowledge gap detection** z NCM: chybí znalost → Ctx2Skill úloha nad nalezenými zdroji.

## 3. Trace2Skill (dovednosti z vlastních běhů)

Zdroj: *Trace2Skill: Distill Trajectory-Local Lessons into Transferable Agent Skills*
(arXiv 2603.25158, Qwen, kód `github.com/Qwen-Applications/Trace2Skill`). Analyzuje **mnoho
trajektorií najednou**, ne skill po každém běhu.

```
event store ─► výběr trajektorií rodiny úloh (např. „úpravy Three.js scén“, 20–50 běhů)
  ├─ Error analyst (subagent):   z neúspěchů → patche skillu („nikdy nevolej X před Y“)
  ├─ Success analyst (subagent): z úspěchů → osvědčené postupy
  └─ Merge (induktivně):         všechny patche → jedna konsolidovaná aktualizace skill adresáře
─► validace na eval úlohách rodiny (A/B) ─► nová verze skillu (verzováno v gitu)
```

Umí **prohloubit existující lidský skill** i vytvořit nový. Data má GOLEM zadarmo: každý běh je
v event store (nástroje, chyby, výsledky, hodnocení uživatele).

## 4. Životní cyklus skillu

```
návrh (ctx2skill | trace2skill | rsi | člověk)
  → validace formátu + bezpečnostní kontrola
  → A/B na eval úlohách (delta > 0, CI)
  → schválení (auto pro R3 dle configu / člověk)
  → aktivní (index) → telemetrie → evoluce (RSI) → vyřazení (negativní delta, nepoužívaný)
```

### Co je naprogramované (F5, 23. 12. 2026)

```
golem skill learn <jméno> <soubory|složky|adresy…> --topic "…"   # Ctx2Skill
golem skill trace <jméno> --topic "…" [--eval] [--only …] [--exclude …]   # Trace2Skill
golem skill bench <jméno> --task …     # A/B na úlohách golem-benche
golem skill check | ab | show | approve | retire | gaps
```

V aplikaci je to obrazovka **Dovednosti**. Naučená dovednost leží v `data/skills-generated/`
a agent ji nevidí, dokud ji uživatel neschválí. Bez doloženého přínosu (dolní mez 95% intervalu
nad nulou) chce schválení potvrdit podruhé.

Odchylky od článků:

- **Řešitel nikdy nevidí podklad.** Měří se, co přidá samotná dovednost; model s podkladem
  v kontextu by úlohy vyřešil i bez ní.
- **Závěrečné A/B má vlastní úlohy.** Vzniknou před učením a učení je nevidí. Úloha, kterou model
  nevyřeší ani s podkladem, se zahodí.
- **Podklad se dělí na části podle nadpisů** a dovednost má oddíly, protože se do kontextu nevejde
  celý. První verze vznikne z podkladu, další kola opravují oddíly podle chyb.
- **Názvy, které v podkladu nejsou, program odstraní** (parametry, funkce, cesty).
- **Každý řádek se před měřením porovná s podkladem.** Oprava projde, jen když věta, o kterou se opírá, v podkladu
  doslova je. Hotovou dovednost zkontroluje `golem skill check <jméno> <podklady…>` a rovnou ji znovu změří.
- **Podklad víc než 6× větší než dovednost vyvolá upozornění.** Rozsáhlá referenční dokumentace patří do knowledge
  base, dovednost je na užší téma.
- **Trace2Skill měří na úlohách, ze kterých se neučil** (`--exclude`).
- Odpovědi modelu se ukládají, přerušené učení naváže. Běží ve slotech 1–3, slot 0 zůstává chatu.
- Porovnání s oficiálními implementacemi v Pythonu jsme nedělali.

## 5. Startovní knihovna

- Externí: `ProjectHermes/shared_skills` (safe-file-editing, work-loop, post-code-verification,
  web-app-visual-check, threejs-scene, single-file-web-app, frontend-design, playground,
  python-scripts, web-performance, docs-research).
- GOLEM vlastní (`skills/`): `golem-self-dev` (jak pracovat na kódu GOLEMa),
  `llama-cpp-ops` (provoz a ladění llama-serveru na tomto HW),
  `web-deep-search` (nefunkční odkaz: projde okolí adresy skriptem `nearby.py`, ověří nález; 26. 12. 2026). Záchrana useknutého zápisu je
  zabudovaná v nástroji `write`, ne ve skillu (viz docs/04 kap. 3).
- `LocalAI/Skills/Context_reduction_SKILL.md` je ve skutečnosti cizí skill „session-handoff“
  bez uvedené licence → neimportovat, dokud není licence jasná.
- První Ctx2Skill kandidáti: llama.cpp server API, rmcp/MCP, Tauri 2, Unsloth trénink,
  stable-diffusion.cpp parametry.
