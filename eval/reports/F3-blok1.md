# F3 – blok 1: úložiště paměti, embedding a vybavování (17. 12. 2026)

## Co vzniklo

| Část | Kde | Stav |
|---|---|---|
| Embedding model | `model/embed/Qwen3-Embedding-0.6B-Q8_0.gguf` (Qwen/Qwen3-Embedding-0.6B-GGUF, 639 150 592 B) | ✅ SHA-256 `06507c7b42688469c4e7298b0a1e16deff06caf291cf0a5b278c308249c3e439` = HF LFS oid; skener uživatele: OK (GGUF v3, qwen3, 310 tenzorů, 0 NaN/Inf, nic přibaleného) |
| Embedding server | `[llm.embed]` → `golem-daemon` (`llama::build_aux`, supervisor `llama-embed`) | ✅ živě: start 2 s, po zabití procesu restart za ~4 s (backoff 2 s) |
| Klient embeddingů | `golem-llm::embed` (`Embedder`, `HttpEmbedder`) | ✅ instrukce jen u dotazu, zkrácení (Matryoshka), normalizace |
| Schéma | `crates/golem-store/migrations/0006_memory.sql` | ✅ uzly, hrany, přístupy, entity, vektory, FTS5 |
| Úložiště | `golem-memory::store::SqliteMemory` | ✅ zápis s redakcí tajemství, deduplikace (≥ 0,92 ve stejném scope = posílení), `temporal_next` v relaci, hrany, nahrazení (`superseded`) |
| Vybavování | `golem-memory::recall` | ✅ vektory ∪ BM25 ∪ entity ∪ relace → šíření aktivace (2 skoky) → ACT-R + váhy → MMR do rozpočtu tokenů; blok „Vzpomínky“ s `[m:id]` |
| Redakce | `golem-types::redact` (přesunuto z Telegramu, sdílené) | ✅ |
| Dodatek ADR-002 | `docs/ADR.md` | ✅ SQLite FTS5 + vektory místo LanceDB |

Ještě **není** napojené na agenta (vkládání do tahu, citace → zpětná vazba) – to je další blok
spolu s enkodérem.

## Ověření

- `cargo test -p golem-memory`: 5 jednotkových testů (aktivace, typy, config, FTS dotaz, index)
  a 5 integračních nad SQLite v paměti (`tests/recall.rs`): vybavení + deduplikace + brána
  relevance, redakce hesla, scope bez prosakování mezi projekty, entita bez shody slov, šíření
  aktivace chyba → oprava (`solved_by`) s bonusem za valenci při ladění, nahrazení, rozpočet
  tokenů a `k_max`, `temporal_next`, znovuotevření (vektory z disku), provoz bez embedderu (jen BM25).
- `cargo test -p golem-llm -p golem-types -p golem-daemon -p golem-server` prochází,
  `cargo clippy` bez nových varování, `cargo check --workspace` OK.

## Kvalita embeddingu (sanity, čeština)

| Dvojice | Kosinová podobnost |
|---|---|
| parafráze téhož faktu (3×) | 0,86 / 0,89 / 0,96 |
| rozpor („česky a stručně“ vs. „anglicky a podrobně“) | 0,80 |
| jiný fakt téhož tématu | 0,52 / 0,65 |
| dotaz → relevantní vzpomínka (3×) | 0,69–0,71 |
| dotaz → nesouvisející | 0,22–0,29 |

Mini test 5 dotazů nad 6 vzpomínkami: správná top-1 ve 4/5; pátý („proč se spustil druhý
model“) byl nejednoznačný (0,390 vs. 0,380). Plné měření kvality je paměťový benchmark (pozdější blok).

Důsledek pro prahy: `dedup_threshold = 0.92` slučuje jen skoro shodné věty; pásmo 0,80–0,92
(parafráze i rozpory) bude rozhodovat enkodér s LLM. `min_similarity = 0.35`.

## Latence (`examples/recall_bench.rs`)

10 000 syntetických vzpomínek (text z české slovní zásoby, náhodné vektory 1024 dim, ~3 hrany a
~4 přístupy na uzel), 100 dotazů, dotaz embedduje skutečný server, souborová SQLite (WAL).

První verze šířila aktivaci ze všech kandidátů: 724 kandidátů, p95 324 ms (graf 52 ms, skóre 85 ms).
Po omezení semínek (20 na skok), předvýběru 60 kandidátů do skórování a `UNION ALL` dotazu na hrany:

| Konfigurace embeddingu | Hlavní model | p50 | p95 | z toho embedding p95 |
|---|---|---|---|---|
| CPU 6 vláken | neběží | 99 ms | 106 ms | 87 ms |
| CPU 6 vláken | načtený, nečinný | 101 ms | 109 ms | 87 ms |
| CPU 6 vláken | generuje (2 sloty) | 264 ms | **331 ms** | 293 ms |
| CPU 4 vlákna | načtený, nečinný | 109–112 ms | 123–144 ms | 102–112 ms |
| CPU 4 vlákna | generuje (2 sloty) | 169 ms | **192 ms** | 169 ms |
| GPU (`-ngl 99`) | načtený, nečinný | 44 ms | 65 ms | 20 ms |
| GPU (`-ngl 99`) | generuje (2 sloty) | 68 ms | 160 ms | 129 ms |

Zbytek vybavení mimo embedding: hledání ~15 ms (z toho většina FTS – syntetická slovní zásoba
má jen 90 slov, takže dotaz trefí skoro všechny dokumenty; reálný text je řidší), graf ~3 ms,
skóre + MMR ~3 ms.

**Rozhodnutí:** do 120 ms se vybavení spolehlivě nevejde – hlavní model má experty MoE na CPU
(8 vláken) a souběžné generování (subagenti, víc slotů) embedding dotazu brzdí. Podle pokynu
uživatele je limit zvednut na **240 ms** (docs/06 kap. 10, docs/00, docs/14). Výchozí
konfigurace: **CPU, 4 vlákna** – drží limit v obou situacích (144 / 192 ms). GPU varianta je
rychlejší, ale vezme ~1 GB VRAM, kterou `--fit` hlavního modelu drží jako rezervu (po spuštění
zbylo 488 MiB) – ponechána jako komentovaná volba v `[llm.embed]`.

> **Oprava (blok 6, 21. 12. 2026):** řádky „CPU“ v tabulce neměří čisté CPU. CUDA build
> llama.cpp i s `--n-gpu-layers 0` přesouvá výpočty na GPU, takže čísla platí jen pro bdělou GPU;
> po pár sekundách klidu trval embedding dotazu až 530 ms. Embedding je teď celý na GPU s malým
> kontextem – viz [F3-blok6](F3-blok6.md).

## Odchylky od návrhu

- LanceDB nahrazena SQLite FTS5 + vektory (rozhodnutí uživatele, dodatek ADR-002).
- Reranker není v každém tahu (rozhodnutí uživatele „později“; na CPU by trval sekundy).
- Embedding model Qwen3-Embedding-0.6B místo e5-small (GGUF e5 od keisuke-miyako měl tokenizér
  `bert` nad sentencepiece slovníkem → nesmyslné tokeny; smazán).
