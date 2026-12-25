# Architektonická rozhodnutí (ADR)

Formát: kontext → rozhodnutí → alternativy → důsledky. Při změně rozhodnutí nový ADR, starý
označit „nahrazeno“.

## ADR-001 Rust jádro + Python workery
- **Kontext:** poznámka STRUKTURA doporučuje Rust jádro, poznámka „do hloubky“ Python backend.
- **Rozhodnutí:** jádro (agent, nástroje, paměť, policy, server) v Rustu; Python jen jako
  workery pro ML (trénink, hudba, SFX) přes MCP.
- **Alternativy:** Python backend (FastAPI) – rychlejší start vývoje, ale GIL, vyšší RAM,
  slabší izolace; TypeScript backend – horší pro systémové věci.
- **Důsledky:** delší F1, ale nízká latence a RAM; ML zůstává v nejlepším ekosystému.

## ADR-002 Embedded úložiště
- **Rozhodnutí:** SQLite (WAL) + LanceDB + blob store + git.
- **Alternativy:** PostgreSQL+pgvector, Neo4j, Qdrant, Redis, Temporal (poznámka „do hloubky“);
  SurrealDB (graf+vektor+FTS v jednom, embedded, licence BSL).
- **Důsledky:** nulová správa serverů, malá RAM. Graf řešíme tabulkami + `petgraph` v RAM.
  `golem-store` traity umožní později Postgres/SurrealDB adaptér.
- **Dodatek (17. 12. 2026, F3 – rozhodnutí uživatele):** paměť NCM a knowledge base začínají
  **bez LanceDB**: fulltext přes **SQLite FTS5** (`unicode61 remove_diacritics`, BM25), vektory
  jako BLOB (f32, normalizované) v tabulce `memory_vectors` a v RAM přesné hledání skalárním
  součinem (`golem-memory::index`). Důvod: žádná další nativní závislost (lancedb táhne
  protoc/arrow, docs/15), jedna databáze pro uzly, hrany, přístupy i fulltext (transakce, záloha
  `VACUUM INTO` beze změny), a při 10K uzlech × 1024 dimenzí je přesné hledání ~5 ms. Změřeno:
  vybavení p95 106 ms celkem na 10K uzlech (eval/reports/F3-blok1.md). LanceDB (nebo HNSW
  index) zůstává jako pozdější adaptér za stejným rozhraním, až paměť přeroste ~200K uzlů.

## ADR-003 Inference jako samostatné procesy
- **Rozhodnutí:** llama-server / sd-server jako child procesy řízené supervisorem.
- **Alternativy:** linkovat llama.cpp do Rustu (`llama-cpp-2` crate) – nižší režie, ale pád
  enginu = pád jádra a upgrade = rebuild.
- **Důsledky:** izolace, upgrade výměnou binárky (stávající flow `novy_model.py`), HTTP režie
  je proti generování zanedbatelná.

## ADR-004 MCP jako jednotný protokol nástrojů
- **Rozhodnutí:** externí nástroje i Python workery přes MCP (`rmcp` 3.x, spec 2026-07-28).
- **Důsledky:** jeden model oprávnění a auditu; workery lze spouštět lokálně i vzdáleně.

## ADR-005 Standardní formáty (Agent Skills, agenti jako Markdown, AGENTS.md)
- **Rozhodnutí:** kompatibilita s Claude Code / shared_skills.
- **Důsledky:** sdílení skillů mezi GOLEMem, Hermesem a Claude Code bez konverze.

## ADR-006 Event sourcing
- **Rozhodnutí:** append-only event log s hash řetězem jako zdroj pravdy; tabulky jsou projekce.
- **Důsledky:** audit, replay, větvení relací, Trace2Skill a datasety „zadarmo“; nutná
  disciplína ve verzování schémat eventů.

## ADR-007 Tauri 2 + React místo Electronu
- **Důsledky:** ~10× menší instalátor, výrazně méně RAM; WebView2 na Windows je součástí OS.

## ADR-008 WASM pluginy
- **Rozhodnutí:** pluginy a uživatelské hooky jako WASM komponenty (wasmtime).
- **Alternativy:** nativní DLL (nebezpečné), Python pluginy (pomalé, bez sandboxu).

## ADR-009 Prefix-stabilní kontext a perzistentní KV
- **Kontext:** naměřený prefill ~182 tok/s (43K tokenů = 236 s).
- **Rozhodnutí:** neměnný prefix, dynamika na konci, slot na relaci, `--slot-save-path`,
  štíhlé prompty, výsledky nástrojů do blobů.
- **Důsledky:** omezení pro funkce, které by chtěly měnit systémový prompt za běhu (řeší se
  připojením „systémové poznámky“ na konec).

## ADR-010 GPU arbiter s exkluzivními leasy
- **Kontext:** 8 GB VRAM.
- **Důsledky:** média a trénink čekají ve frontě; LLM se uspává a obnovuje z KV slotu.

## ADR-011 Trénink 35B na cloudu, malé modely lokálně
- **Kontext:** Qwen4 LoRA s experty 42–84 GB VRAM (Unsloth).
- **Důsledky:** vzdálený worker je součást F7; lokálně specialisté ≤ 4B.

## ADR-012 Vlastní NCM
- **Kontext:** BioCortex NCM nemá veřejné API ani kód.
- **Rozhodnutí:** vlastní implementace principů (asociace, 2. řád, konsolidace, malý počet
  vkládaných vzpomínek) + jejich metriky.

## ADR-013 Ohraničené RSI
- **Rozhodnutí:** RSI R1–R3 automaticky po gate, R4–R6 se schválením; kritéria přijetí,
  holdout a bezpečnostní jádro mimo dosah RSI.

## ADR-014 Bez povinného Dockeru/WSL
- **Kontext:** na stroji nejsou; RAM je vzácná.
- **Rozhodnutí:** sandbox přes Job Objects / AppContainer / WASM; Docker/WSL2 jako volitelný backend.

## ADR-015 Vyměnitelný inferenční backend: llama.cpp + Strata (14. 12. 2026)
- **Kontext:** Strata 0.2.31 podporuje Qwen4-35B-A3B a na GPU ≥ 11 GB je výrazně rychlejší než llama.cpp
  (adaptivní expert cache, prefill ~4 500 tok/s na RTX 4070, MTP). Na 8 GB VRAM + 16 GB RAM to nikdo
  nezměřil a Strata nemá LoRA, embeddings, rerank ani gramatiku.
- **Rozhodnutí:** `golem-llm` má backendy se schopnostmi (`BackendCaps`); hlavní model běží na tom, který
  vyhraje A/B benchmark F0; llama.cpp zůstává pro pomocné modely, gramatiku a LoRA. Strata se řídí jako
  externí proces (`strata launch`), nekopíruje se ani neforkuje. Upřesňuje ADR-003.
- **Alternativy:** zůstat jen u llama.cpp (jistota, pomalejší); fork Straty (neudržitelné tempo vydání).
- **Důsledky:** dvě sady parametrů a testů; smoke test a golem-bench musí běžet proti oběma.
- **Výsledek A/B (14. 12. 2026):** výchozí zůstává llama.cpp – na 16 GB RAM je Strata v agentním tahu ~1,9×
  pomalejší (40–47 % expertů z disku). Strata zůstává nainstalovaná jako druhý backend.
- **Opakování s 32 GB RAM (23. 12. 2026):** llama.cpp dál vede, agentní relace 21 s proti 36 s.

## ADR-016 Unsloth: Core v trenažéru, Studio jen jako inspirace a volitelná aplikace (14. 12. 2026)
- **Kontext:** Unsloth Core je Apache-2.0, Unsloth Studio/Desktop (kompletní harness s tréninkem v UI) je AGPL-3.0.
- **Rozhodnutí:** `python/trainer` používá Unsloth Core; ze Studia přebíráme principy (drafter retrain,
  early stopping, multi-LoRA, REAP, decision modely, Data Recipes, samoléčení tool calls, KV swap,
  @skill zmínky, připnuté instrukce, přepis při kompresi). Žádný kód ze `studio/`. Volitelný adaptér
  `trainer.backend = "unsloth-studio"` řídí nainstalovanou aplikaci přes její MCP/API.
- **Důsledky:** GOLEM zůstává licenčně čistý; plnou funkčnost trenažéru stavíme sami nad Core.

## ADR-017 GPU arbiter: nejdřív elastická VRAM, pak uspání (14. 12. 2026)
- **Rozhodnutí:** pořadí uvolňování VRAM: elastická expert cache (Strata `POST /v1/vram`) → vision na CPU
  → uložit KV sloty a uspat LLM → vypnout LLM. Návrat opačně. Volitelný keep-warm TTL.
- **Důsledky:** generování obrázků nemusí zastavit chat; s llama.cpp platí původní ADR-010.

## ADR-018 Soubory modelu: menší páteř + sdílená PLE tabulka (14. 12. 2026; upřesněno týž den)
- **Kontext:** na 16 GB RAM rozhoduje o rychlosti, kolik expertů se vejde do RAM/VRAM. Naše PLE tabulka
  (`…-00002-of-00002.gguf`, SHA-256 `419b9385…`) je přesně ta, kterou pinují Strata i Unsloth Studio.
- **Rozhodnutí:** kandidáti Strata Compact (11,49 GB), ISTA GSQ-RCO-IQ2_S (13,39 GB) vedle současného
  UD-Q2_K_XL (16,2 GB); PLE tabulka se nestahuje znovu (hardlink / `--model-path`). Volba podle F0.
- **Upřesnění po instalaci:** Strata UD-Q2_K_XL neumí a buildy `.strata` mají vlastní PLE tabulku (Compact v3 =
  15,3 GB + 11,5 GB). Naši tabulku znovu použije jen GGUF build Unsloth (UD-IQ3_XXS 17,2 GB).

## ADR-019 Trenažér malých modelů bez Unsloth (23. 12. 2026)
- **Kontext:** Unsloth vyžaduje `torchao` a to nemá pro PyTorch cu130 balíček pro Windows. Lokálně trénujeme jen
  modely do pár miliard parametrů, kde jeho úspory paměti nerozhodují.
- **Rozhodnutí:** `python/trainer` používá Transformers, PEFT, TRL a bitsandbytes. Mění to ADR-016 v části „Core
  v trenažéru“; pro Qwen4 na pronajaté GPU s Linuxem zůstává Unsloth první volbou.
- **Důsledky:** worker není MCP server, ale proces nad složkou jobu (`job.json`, data, `events.jsonl`). Složka je
  soběstačná, takže stejný job půjde spustit i na jiném stroji. Stahování cizího kódu z Hugging Face (hub kernels)
  je vypnuté.

## ADR-020 Instalátor v NSIS, modely se stahují při instalaci (23. 12. 2026)
- **Kontext:** uživatel si má při instalaci vybrat složku a modely. Instalátor z Tauri (také NSIS) takovou nabídku
  nemá a modely mají desítky GB, do instalátoru se nevejdou.
- **Rozhodnutí:** vlastní předpis `installer/golem.nsi`, instalace pro jednoho uživatele bez práv správce, vše v jedné
  složce. Stahuje `golem models install`, stejný kód jako Nastavení v aplikaci; průběh předává v souboru INI.
- **Důsledky:** základní nabídka modelů je v `config/downloads.toml`, vlastní modely uživatele
  v `config/models.local.toml`. Podpis přes SignPath Foundation je připravený a čeká na schválení projektu
  (docs/15 kap. 1b3), do té doby SmartScreen varuje. Trenažér se neinstaluje, potřebuje Python a uv.

## ADR-021 Vlastní engine: řízení v Rustu, jádra z qwen4_fast (25. 12. 2026) – odloženo, místo něj nová llama.cpp
- **Kontext:** uživatel chce engine na míru Golemovi a Qwen4, rychlejší než llama.cpp i qwen4_fast. Měření
  ([F8-profil-enginu](../eval/reports/F8-profil-enginu.md)): qwen4_fast má rychlejší krok na kartě (14,0 ms proti asi 19–22), llama.cpp
  lepší zacházení s cache expertů, předvídání přes MTP a všechny funkce, které Golem potřebuje.
- **Návrh:** samostatný proces s řízením v Rustu a výpočetními jádry převzatými z qwen4_fast; llama.cpp zůstává výchozí, záložní a
  kontrolní engine. Postup po etapách s podmínkou zastavení: [docs/18](18_ENGINE_GOLEM.md). Upřesnilo by ADR-003 a ADR-015.
- **Alternativy:** engine od nuly; přenesení flact z Linuxu; trvalý fork llama.cpp; zůstat u llama.cpp s novou verzí a MTP – ta
  poslední platí, když v etapě E1 dá aspoň 60 tok/s česky a 80 v kódu.
- **Výsledek E1** ([F8-nova-llamacpp](../eval/reports/F8-nova-llamacpp.md)): llama.cpp b13710 dá 61 tok/s česky (MTP) a 89 v kódu (DFlash2), v ostré
  sestavě 55 / 60. Vypočtený náskok enginu je jen 1,07–1,26× a 0,91–1,15×, podmínka 1,2× tedy splněná není. Doporučení: engine nestavět,
  přejít na novou llama.cpp.
- **Rozhodnutí:** uživatel 25. 12. 2026 zvolil přechod na llama.cpp b13710 (verze 1.3.0, [docs/03](03_MODEL_A_INFERENCE.md) kap. 2). Návrh enginu
  zůstává v dokumentaci pro případ, že se vývoj llama.cpp pro Qwen4 zastaví.
- **Důsledky (kdyby se stavěl):** engine slouží jedinému modelu, převzatá jádra jsou CUDA C++ a každá změna musí projít testem shody výstupu.

## ADR-022 Aplikace pro Android: dálkové ovládání Golema na počítači přes vlastní spojení (25. 12. 2026)
- **Kontext:** uživatel chce Golema z telefonu úplně ovládat a vidět, co dělá a píše, podobně jako přes Telegram, ale v aplikaci
  dělané pro něj. Hlavní model má 28 GB a na telefonu běžet nemůže.
- **Rozhodnutí o podobě:** Golem zůstává na počítači, telefon je jeho plnohodnotné ovládání. Obrazovky chatu se sdílejí s desktopem
  (React v `apps/desktop`, vstup `mobile.html`), okolo nich je tenká nativní aplikace v Javě: spojení, klíč v zabezpečeném
  úložišti, služba na pozadí a oznámení. Je ve vlastním repozitáři [Golem-Android](https://github.com/MindForgeSynaptix/Golem-Android), Golema má
  jako submodul v pevné verzi a sestavuje se přímo nástroji Android SDK.
- **Rozhodnutí o spojení:** vlastní port 7710, výchozí vypnuto. TLS 1.3 s certifikátem počítače, jehož otisk telefon zná z QR kódu;
  telefon se prokazuje podpisem klíčem, který z něj nejde vytáhnout, a každý telefon jde zvlášť odebrat. Doma přes Wi-Fi, mimo domov
  přes soukromou VPN (doporučený Tailscale). Do internetu se nic neotvírá. Podrobnosti v [docs/11 kap. 3a](11_BEZPECNOST.md).
- **Alternativy:** Tauri 2 pro Android (NDK a přes 1,5 GB navíc, službu na pozadí by stejně bylo potřeba napsat zvlášť a WebView neumí
  přijmout certifikát podle otisku); čistě nativní rozhraní (druhá implementace chatu, která by se rozcházela s desktopem); webová
  aplikace (chce veřejně důvěryhodný certifikát a na pozadí neumí oznámení); server uprostřed nebo oznámení přes Google (účet a cizí
  služba mezi telefonem a počítačem); otevřít telefonu `/ws` s tokenem (jeden společný token nejde odebrat jednomu telefonu a dává
  přístup i k nastavení a účtům).
- **Důsledky:** z telefonu nejde měnit nastavení, účty, moduly ani paměť, jen práce s chaty. Oznámení na pozadí drží trvalé spojení, tedy
  službu s tichým oznámením; po restartu telefonu se musí aplikace jednou otevřít. Aplikace není v Google Play, instaluje se z APK.
  Podpisový klíč vzniká mimo repozitář a uživatel si ho musí zálohovat. Verze pro iPhone by potřebovala jiný obal.
