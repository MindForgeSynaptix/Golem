# F3 blok 5 – knowledge base (17. 12. 2026)

Navazuje na [F3-blok4](F3-blok4.md). Cíl podle docs/06 kap. 8 a docs/13: dokumenty uživatele
(soubory, složky, weby) rozdělené podle struktury, hybridní vyhledávání s citacemi a nástroj
agenta. Zápis dělá uživatel (`golem kb add`), agent jen čte.

## Co přibylo

| Část | Kde | Poznámka |
|---|---|---|
| Schéma | `golem-store/migrations/0007_kb.sql`, `golem-store/build.rs` | `kb_documents` (zdroj + scope unikátní, verze, BLAKE3, `trust`), `kb_chunks` (kontext, řádky), `kb_vectors`, `kb_fts` (FTS5 bez diakritiky, triggery). `build.rs` vynutí nový build při nové migraci (`sqlx::migrate!` je vkládá při kompilaci – bez něj testy hlásily „no such table“) |
| Dělení | `golem-memory/src/kb/chunk.rs` | Markdown podle nadpisů (cesta nadpisů = kontext, bloky kódu se netrhají, samotný nadpis zůstane u obsahu), kód podle bloků na nejvyšší úrovni (symbol = kontext, malé bloky jako importy se slučují), text podle odstavců; příliš dlouhé po řádcích, pak po větách, nakonec po znacích; limit `chunk_tokens` |
| Jádro | `golem-memory/src/kb/mod.rs` | `KnowledgeBase`: `add` (redakce tajemství, verze podle hashe obsahu + verze dělení, náhrada úseků v transakci, vektory hned – výpadek embeddingu přidání nezastaví), `search` (vektory ∪ BM25 → RRF → `per_doc` → `k` do rozpočtu tokenů), `read` (úsek se sousedy, jen v povolených scope), `list`, `resolve_doc`, `outline`, `remove`, `reembed_missing`, `stats` |
| Aplikace | `golem-app/src/kb.rs` | `[kb]` nastavení, sdílená instance na databázi, import souborů a složek (`ignore`: `.gitignore`, bez skrytých; citlivá jména `.env*`, `auth.json`, `*.pem`, `*.key`, `id_rsa`, `*token*`, `*secret*`, `credentials` se odmítnou; limit velikosti a počtu; HTML → Markdown) a URL; nástroj `kb` |
| Web | `golem-tools/src/web.rs` | `fetch_document` – stejné pojistky jako nástroj `web` (soukromé adresy, limit velikosti, převod HTML) |
| Registrace | `golem-app/src/setup.rs` | `kb` jen při `[kb] enabled` a když policy povolí `kb search` bez ptaní; eval (`without_memory`) vypne i KB |
| Spánek | `golem-app/src/memory.rs` | konsolidace doplní chybějící vektory KB |
| CLI | `golem-cli/src/kb.rs` | `golem kb [stats\|add <cesta\|url>… [--scope global\|project]\|list\|search\|show\|remove\|reembed]` |
| Config | `config/golem.toml` `[kb]` | `chunk_tokens = 350`, `search_k = 5`, `per_doc = 3`, `token_budget = 2500`, `max_file_kb = 1024`, `max_files = 2000`, volitelně `query_instruction` |

**Odchylky od docs:**

- Kód se dělí heuristikou místo AST (tree-sitter by byla nová závislost).
- „Contextual retrieval“ je levná varianta: kontext „Název › Nadpis“ se přidá k textu pro
  embedding, bez shrnutí modelem.
- Místo skupiny `kb_*` je jeden nástroj `kb` s `op` (jako `memory`).

## Testy

- `kb::chunk` (5): formáty podle přípony; Markdown podle nadpisů s cestou a celým blokem kódu,
  malé sekce se při velkém limitu sloučí; dlouhá sekce v limitu; nadpis zůstane u tabulky; kód
  po funkcích a `impl`.
- `tests/kb.rs` (3, pytel slov místo modelu):
  - přidání, hledání přes vektor i BM25, citace a kontext, scope projektu vs. globální, čtení se
    sousedy, cizí scope přečíst nejde;
  - verze: stejný obsah = beze změny, nový obsah nahradí úseky ve fulltextu i indexu;
    `resolve_doc` podle krátkého id i zdroje;
  - výpadek embeddingu: přidání projde, najde ho fulltext, `reembed_missing` doplní;
  - redakce hesla, odebrání smaže i fulltext;
  - obsah z webu = taint, `per_doc`.
- `golem-app kb` (3): citlivé soubory, relativní cesty v citacích, import složky (HTML → Markdown,
  `.png` přeskočen, `.env` ani zadaný přímo), opakovaný import = beze změny, nástroj search / read /
  list s relativní cestou.
- `cargo test --workspace` ✓ (41 sad), `cargo clippy --workspace --tests` ✓ (jen dřívější varování
  manifestu o nepoužitých závislostech workspace).

## Živé ověření

Proběhlo v dočasném GOLEM_HOME se skutečným Qwen3-Embedding na :7702 a hlavním modelem Qwen4-35B-A3B
na :7701, s pravidlem pro `kb` jen v kopii policy.

- **Import:** `golem kb add docs README.md skills/golem` → 23 dokumentů, 287 úseků, všechny
  s vektorem, 16 s. `./docs/ADR.md` podruhé → „beze změny“ (stejný soubor přes jinou cestu).
- **Hledání** (CLI, top 1 správně ve všech 5 dotazech, i bez diakritiky a anglicky):

  | Dotaz | Top 1 |
  |---|---|
  | limit latence vybavování paměti | roadmapa F3 |
  | zálohy | 11 › Spolehlivost |
  | „proc pouzivame SQLite misto Postgres“ | ADR-002 |
  | „how does the policy engine decide“ | 11 › Policy engine |
  | jak spustit llama.cpp | ADR-015 / 03 › spouštěcí profil |

  Latence je 90–110 ms, první dotaz 480 ms (studený embedding).
- **Agent:** `golem -p "…proč SQLite místo PostgreSQL a jaký je limit latence…"`.
  - Agent sám zavolal 2× `kb search` a odpověděl správně (embedded first, ADR-002; p95 < 240 ms,
    naměřeno 106–144 / 192 ms).
  - Odpověď má 5 citací `[kb:…]`. Všechny jsem dohledal v databázi a odpovídají citovanému obsahu.
  - 75 s, 19 tok/s.
- **URL:** lokální testovací stránka přes `python -m http.server` (v temp configu
  `allow_private = true`).
  - Výsledek: „+ … (obsah z webu = nedůvěryhodný)“, druhé přidání → „beze změny“, hledání ji najde.
  - Na skutečném internetu jsem URL import nezkoušel.
- **Opravy podle živého běhu:**
  - Cesty se ukládaly malými písmeny → teď kanonická cesta se skutečnou velikostí písmen a
    v nástroji relativně k projektu.
  - Samotný nadpis před velkým blokem (README „Klíčová čísla“) se oddělil od obsahu → zůstane
    u něj.
  - Změna dělení se neprojevila při opětovném přidání → hash zahrnuje verzi dělení.

**Pravidlo policy:** uživatel 17. 12. 2026 schválil `kb-read` (`tool = "kb"`, `op` search, read
nebo list → allow) a pravidlo je v `config/policy/default.toml`. Test `kb_rule_in_core_policy`
ověřuje, že jiné operace padnou na výchozí „ask“ a že nástroj je v sadě agenta, ale v evalu ne.

Neověřeno: agent s tainted výsledkem z webu v živém běhu (jen test), UI pro KB (zatím není).

## Co zbývá

- **KB později:** reranker (model ke stažení – na povolení), query expansion, multi-hop, GraphRAG,
  hrany `about` NCM → KB, knowledge gap detection, hodnocení zdrojů, crawl, PDF, panel v UI.
- **F3 dál:** paměťový benchmark + baseline „jen vektorový RAG“ (akceptace F3), předehřátí
  embeddingu.
