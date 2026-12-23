# F3 blok 10 – uzavření paměti, CI a reranker (22. 12. 2026)

## Uzavření paměti

Uživatel 22. 12. 2026 rozhodl uzavřít paměť jako **splněnou zčásti**: na neviděných testech
neporáží jednoduchý vektorový RAG (bloky 7–9). Vkládá méně vzpomínek a méně zastaralých, ale ve
správnosti odpovědí nevede. V F3 zbývají jen položky knowledge base.

## CI

`.github/workflows/ci.yml` (push do `main`, pull requesty), jen oficiální akce, `contents: read`:

| Úloha | Co dělá |
|---|---|
| `rust` (Windows) | `cargo clippy -D warnings`, `cargo test --workspace --locked` |
| `ui` (Linux) | `npm ci --ignore-scripts`, `npm run build` |
| `eval` (Windows) | `validate_eval.py --check-reference` |

Kroky prošly v čistém klonu na tomhle počítači. Na GitHubu workflow zatím neběžel. `cargo fmt` v CI
není, část souborů je záměrně psaná hustě.

## Reranker

- `golem-llm::rerank`: klient `/v1/rerank`. `KnowledgeBase::with_reranker` přeřadí nejlepších
  `rerank_candidates` (20) kandidátů. Při chybě nebo překročení `rerank_timeout_ms` platí původní
  pořadí a `golem kb search` vypíše důvod.
- Démon umí server `[llm.rerank]` spustit, hlídat a zavřít stejně jako embedding.
- Model `bge-reranker-v2-m3-Q4_K_M.gguf` (gpustack, Apache-2.0, 438 MB) stažený se souhlasem uživatele, SHA-256
  souhlasí s Hugging Face. Skener: struktura i váhy v pořádku, stav CAUTION kvůli 17 tokenům se směrovými
  znaky Unicode v mnohojazyčném slovníku; reranker text negeneruje, jen vrací skóre.
- **Zapnutý** (`enabled = true`). Kde model chybí, hledání ho přeskočí.

### Přínos

Stejné otázky i korpus (70 dokumentů, 625 úseků) v jednom běhu, 20 kandidátů:

| Řazení | 1. místo | do 3 | do 5 | MRR | doba (medián) |
|---|---|---|---|---|---|
| RRF | 30 % | 57 % | 76 % | 0,46 | 20 ms |
| **RRF + reranker** | **49 %** | **78 %** | **84 %** | **0,62** | 373 ms |

U 16 otázek se správný úsek posunul výš, u 5 níž (znaménkový test p = 0,027). 40 kandidátů nepomáhá
(46 % / 73 % / 81 %) a trvá dvakrát déle. Úseky, které reranker postavil nad správný, jsem prošel; klíč
jsem kvůli nim neměnil. Neúspěchy jsou hlavně otázky, kde se slova dotazu s textem vůbec nepotkají
(„převádí řeč na text“ × „STT“).

### Vedle hlavního modelu

Qwen4-35B-A3B Q2 (`scripts/start_llm.py`) + embedding + reranker, 8 GB VRAM:

| | |
|---|---|
| Paměť rerankeru | ~320 MB načtený, ~100 MB uspaný |
| Volná VRAM, když běží všechno | ~500 MB |
| Dotaz s probuzením / načtený / při generování | 2 s / 0,37 s / 0,5–0,6 s |
| Generování hlavního modelu | 14–16 tok/s samotné, 17 tok/s s hledáním každé 3 s (zpomalení není vidět, rozdíl je zahřívání) |

Funguje to v obou pořadích: hlavní model spuštěný při načteném i při uspaném rerankeru.

### Předběžný odhad s náhradním modelem

Místo rerankeru běžel Qwen3-Embedding 0.6B Q8_0 v režimu `--rerank`. Je podobně velký, takže čas
a paměť jsou odhad pro bge-reranker-v2-m3; jeho pořadí nic neznamená. Hlavní model neběžel.

| Kde | 10 úseků | 20 úseků (~7 400 tokenů) | VRAM |
|---|---|---|---|
| CPU, 4 vlákna | 15,4 s | 32,5 s | 0 |
| CPU, 8 vláken | 15,9 s | 32,8 s | 0 |
| GPU | 0,18 s | **0,37 s** | +1,2 GB |
| GPU po uspání (`--sleep-idle-seconds`) | – | 1,1 s i s probuzením | +0,1 GB ve spánku |

Původní plán „reranker na CPU“ je tím vyloučený, proto GPU s uspáním po 30 s. Skutečný model bere
méně VRAM než náhrada (320 MB místo 1,2 GB).

## Měření hledání: `golem kb bench` (výchozí stav bez rerankeru)

37 otázek (`eval/kb/questions.toml`) nad Markdownem z `docs/`, `eval/reports/` a `skills/`
(69 dokumentů, 616 úseků). Výsledek je správný, když úsek obsahuje zadané řetězce. Stačí embedding server.

| Otázky | počet | 1. místo | do 3 | do 5 | MRR |
|---|---|---|---|---|---|
| všechny | 37 | 30 % | 57 % | **76 %** | 0,46 |
| jinými slovy | 25 | 28 % | 52 % | 76 % | 0,45 |
| přesný název | 6 | 50 % | 100 % | 100 % | 0,69 |
| anglicky | 6 | 17 % | 33 % | 50 % | 0,26 |

Hledání trvá 20 ms (medián). Správný úsek je mezi 20 kandidáty u **34 z 37** otázek (92 %), takže
reranker má kam zlepšovat: ze 76 % nejvýš na 92 %.

**Oprava hledání:** z názvu `verify_on_stop` zbyl ve fulltextu jen začátek `verify*`. Názvy
s `_ - . / :` a čísla se teď hledají navíc jako přesná fráze (`via: exact`).

**Omezení:**
- Sada je malá a vznikla v tomhle bloku; opravu přesných názvů jsem na ní i ladil. Není to neviděný test.
- Klíč odpovědí jsem po prvním běhu doplnil o úseky, které na otázku prokazatelně odpovídají. Našel
  jsem je mezi výsledky RRF, klíč tedy může trochu nadržovat jemu, ne rerankeru.
- Korpus se mění s dokumentací (i tímhle reportem), čísla se dají srovnávat jen v jednom běhu.

## Ověření

298/298 testů, clippy čistý, `validate_eval` 32 úloh bez chyb. Démon v dočasném `GOLEM_HOME`: oba
pomocné servery naběhly do 6 s, hledání s rerankerem trvalo 0,4 s, po ukončení démona nezůstal žádný
proces. Když reranker nestihne limit nebo neběží, platí pořadí RRF.
