//! Zápis a vybavování nad SQLite v paměti s deterministickým „embedderem“ (pytel slov →
//! hashované dimenze). Skutečný model měří `examples/recall_bench.rs`.

use std::sync::Arc;

use async_trait::async_trait;
use golem_llm::{EmbedKind, Embedder, LlmError};
use golem_memory::{
    Cue, EdgeKind, MemoryConfig, MemoryKind, NewMemory, RememberOutcome, SqliteMemory, Valence,
};

struct BagOfWords;

const DIM: usize = 256;

fn bag(text: &str) -> Vec<f32> {
    let mut v = vec![0f32; DIM];
    for w in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3)
    {
        let w: String = w.to_lowercase().chars().take(5).collect();
        let h = w.bytes().fold(1469598103934665603u64, |h, b| {
            (h ^ b as u64).wrapping_mul(1099511628211)
        });
        v[(h % DIM as u64) as usize] += 1.0;
    }
    golem_llm::embed::finish_vector(v, None)
}

#[async_trait]
impl Embedder for BagOfWords {
    fn model_id(&self) -> String {
        "bag@256".into()
    }
    async fn embed(&self, texts: &[String], _kind: EmbedKind) -> Result<Vec<Vec<f32>>, LlmError> {
        Ok(texts.iter().map(|t| bag(t)).collect())
    }
}

async fn memory() -> (golem_store::SqliteStore, SqliteMemory) {
    let store = golem_store::SqliteStore::in_memory().await.unwrap();
    let mem = SqliteMemory::open(
        store.pool().clone(),
        Some(Arc::new(BagOfWords)),
        MemoryConfig::default(),
    )
    .await
    .unwrap();
    (store, mem)
}

fn fact(text: &str) -> NewMemory {
    NewMemory::new(MemoryKind::Semantic, "global", text)
}

#[tokio::test]
async fn remembers_recalls_and_dedups() {
    let (_s, mem) = memory().await;
    let a = mem
        .remember(fact(
            "Aktualizace llama.cpp se dělá skriptem novy_model.py v LocalAI.",
        ))
        .await
        .unwrap();
    mem.remember(fact("Uživatel chce odpovědi česky a stručně."))
        .await
        .unwrap();
    mem.remember(fact("MTP na tomto notebooku zpomaluje generování tokenů."))
        .await
        .unwrap();
    // téměř stejná věta = posílení, ne nový uzel
    let again = mem
        .remember(fact(
            "Aktualizace llama.cpp se dělá skriptem novy_model.py v LocalAI!",
        ))
        .await
        .unwrap();
    assert!(
        matches!(again, RememberOutcome::Reinforced(ref id, _) if id == a.id()),
        "{again:?}"
    );
    assert_eq!(mem.count().await.unwrap(), 3);

    let r = mem
        .recall(&Cue::new("Jak se dělá aktualizace llama.cpp?"))
        .await
        .unwrap();
    assert_eq!(r.items[0].id, a.id(), "{:#?}", r.items);
    assert!(r.items[0].via.contains(&"ann") && r.items[0].via.contains(&"bm25"));
    let block = r.render();
    assert!(
        block.starts_with("<vzpomínky>")
            && block.contains(&format!("[m:{}]", &a.id()[a.id().len() - 6..]))
    );
    assert_eq!(r.resolve_short(&a.id()[a.id().len() - 6..]), Some(a.id()));

    // nesouvisející dotaz nic nevloží (brána relevance)
    let none = mem
        .recall(&Cue::new("Kolik stojí letenka do Tokia?"))
        .await
        .unwrap();
    assert!(none.items.is_empty(), "{:#?}", none.items);
}

#[tokio::test]
async fn secrets_are_redacted_before_storing() {
    let (_s, mem) = memory().await;
    let id = mem
        .remember(fact("Přihlášení do testovací DB: heslo = Xyzzy-pokus-42"))
        .await
        .unwrap();
    let node = mem.get(id.id()).await.unwrap().unwrap();
    assert!(!node.content.contains("Xyzzy"), "{}", node.content);
}

#[tokio::test]
async fn scope_entities_graph_and_supersede() {
    let (_s, mem) = memory().await;
    let mut p = NewMemory::new(
        MemoryKind::Procedural,
        "project:golem",
        "Testy se spouští cargo test --workspace.",
    );
    p.entities = vec!["Cargo".into()];
    let golem = mem.remember(p).await.unwrap();
    let other = mem
        .remember(NewMemory::new(
            MemoryKind::Procedural,
            "project:jiny",
            "Testy se spouští pytest -q.",
        ))
        .await
        .unwrap();

    let mut cue = Cue::new("Jak se spouští testy?");
    cue.scopes = vec!["project:golem".into(), "user".into()];
    let r = mem.recall(&cue).await.unwrap();
    assert!(r.items.iter().any(|x| x.id == golem.id()));
    assert!(
        !r.items.iter().any(|x| x.id == other.id()),
        "cizí projekt nesmí prosáknout"
    );

    // entita bez shody slov
    let mut cue = Cue::new("něco úplně jiného");
    cue.entities = vec!["cargo".into()];
    let r = mem.recall(&cue).await.unwrap();
    assert_eq!(r.items.first().map(|x| x.id.as_str()), Some(golem.id()));

    // šíření aktivace: chyba → oprava (bez společných slov s dotazem)
    let mut err = fact("Build padá na chybě linkeru LNK1104 u golem.exe.");
    err.valence = Valence::Failure;
    let err = mem.remember(err).await.unwrap();
    let mut fix = fact("Zavřít běžící démona, pak znovu sestavit.");
    fix.valence = Valence::FailureFixed;
    let fix = mem.remember(fix).await.unwrap();
    mem.add_edge(err.id(), fix.id(), EdgeKind::SolvedBy, 0.9)
        .await
        .unwrap();
    let mut cue = Cue::new("Linker hlásí LNK1104 při buildu golem.exe");
    cue.debugging = true;
    let r = mem.recall(&cue).await.unwrap();
    let ids = r.ids();
    assert!(
        ids.contains(&err.id().to_string()) && ids.contains(&fix.id().to_string()),
        "{:#?}",
        r.items
    );
    let f = r.items.iter().find(|x| x.id == fix.id()).unwrap();
    assert!(f.via.contains(&"graph") && f.parts.valence > 0.0);

    // nahrazení: starší fakt už se nevybaví
    let new = mem
        .remember(fact("Testy GOLEMu: cargo nextest run."))
        .await
        .unwrap();
    mem.supersede(golem.id(), new.id()).await.unwrap();
    let r = mem.recall(&Cue::new("cargo test workspace")).await.unwrap();
    assert!(!r.items.iter().any(|x| x.id == golem.id()));
    assert_eq!(
        mem.get(golem.id()).await.unwrap().unwrap().status,
        "superseded"
    );
}

#[tokio::test]
async fn budget_mmr_session_and_reopen() {
    let (store, mem) = memory().await;
    let topics = [
        "sekce [llm]",
        "klíč timeout",
        "výchozí port",
        "cesty Windows",
        "komentáře",
        "pole agentů",
        "proměnné prostředí",
        "chybějící soubor",
        "duplicitní klíče",
        "Unicode názvy",
        "velká čísla",
        "prázdné tabulky",
    ];
    for t in topics {
        let mut m = NewMemory::new(
            MemoryKind::Episodic,
            "global",
            format!("Upravil jsem parser konfigurace ({t}) a spustil testy parseru."),
        );
        m.session_id = Some("s1".into());
        mem.remember(m).await.unwrap();
    }
    let mut cue = Cue::new("parser konfigurace testy");
    cue.token_budget = 90;
    let r = mem.recall(&cue).await.unwrap();
    let used: usize = r
        .items
        .iter()
        .map(|x| golem_memory::estimate_tokens(&x.content) + 12)
        .sum();
    assert!(!r.items.is_empty() && used <= 90, "{used}");

    let mut cue = Cue::new("parser konfigurace testy");
    cue.k_max = 3;
    assert_eq!(mem.recall(&cue).await.unwrap().items.len(), 3);

    // epizody relace jsou propojené temporal_next
    let n: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM memory_edges WHERE kind = 'temporal_next'")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(n, 11);

    // po znovuotevření se vektory načtou z disku
    let again = SqliteMemory::open(
        store.pool().clone(),
        Some(Arc::new(BagOfWords)),
        MemoryConfig::default(),
    )
    .await
    .unwrap();
    assert_eq!(again.indexed(), 12);
    let ids = again
        .recall(&Cue::new("parser konfigurace"))
        .await
        .unwrap()
        .ids();
    again.record_access(&ids, "retrieved").await.unwrap();
}

#[tokio::test]
async fn works_without_embedder() {
    let store = golem_store::SqliteStore::in_memory().await.unwrap();
    let mem = SqliteMemory::open(store.pool().clone(), None, MemoryConfig::default())
        .await
        .unwrap();
    let a = mem
        .remember(fact("Výchozí port hlavního modelu je 7701."))
        .await
        .unwrap();
    let r = mem
        .recall(&Cue::new("Jaký port má hlavní model?"))
        .await
        .unwrap();
    assert_eq!(
        r.items.first().map(|x| x.id.as_str()),
        Some(a.id()),
        "BM25 stačí i bez vektorů"
    );
}

/// Model se skriptovanými odpověďmi (JSON z extrakce a z porovnání).
struct Scripted(std::sync::Mutex<Vec<String>>, std::sync::atomic::AtomicU32);

#[async_trait]
impl golem_llm::LlmBackend for Scripted {
    fn name(&self) -> &str {
        "scripted"
    }
    async fn chat_stream(
        &self,
        req: golem_llm::ChatRequest,
    ) -> Result<futures::stream::BoxStream<'static, Result<golem_llm::Delta, LlmError>>, LlmError>
    {
        assert!(req.json_schema.is_some() && req.tools.is_empty());
        assert_eq!(req.slot, Some(1), "enkodér běží v pomocném slotu");
        self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let text = self.0.lock().unwrap().remove(0);
        Ok(Box::pin(futures::stream::iter(vec![
            Ok(golem_llm::Delta::Text(text)),
            Ok(golem_llm::Delta::Done),
        ])))
    }
    async fn slot_save(&self, _: u32, _: &str) -> Result<(), LlmError> {
        Ok(())
    }
    async fn slot_restore(&self, _: u32, _: &str) -> Result<(), LlmError> {
        Ok(())
    }
    async fn tokenize_count(&self, t: &str) -> Result<usize, LlmError> {
        Ok(t.len() / 3)
    }
}

#[tokio::test]
async fn encoder_extracts_and_resolves_contradiction() {
    use golem_memory::{Encoder, Episode, ScopePolicy};
    let (_s, mem) = memory().await;
    let old_text =
        "Uživatel chce odpovědi v češtině, stručné, s příklady kódu, bez emoji a bez tabulek.";
    let new_text =
        "Uživatel chce odpovědi v angličtině, podrobné, s příklady kódu, bez emoji a bez tabulek.";
    let sim: f32 = bag(old_text)
        .iter()
        .zip(bag(new_text))
        .map(|(a, b)| a * b)
        .sum();
    assert!(
        (0.80..0.92).contains(&sim),
        "testovací věty musí být v pásmu: {sim}"
    );
    let old = mem
        .remember(NewMemory::new(MemoryKind::Preference, "user", old_text))
        .await
        .unwrap();

    let extract = serde_json::json!({"analysis": "Dvě věci k zapamatování.", "candidates": [
        {"kind": "preference", "content": new_text, "entities": [], "importance": 0.8,
         "valence": "neutral", "confidence": 0.9, "scope": "user"},
        {"kind": "procedural", "content": "Build GOLEMu padá na LNK1104, když běží démon; pomůže ho zavřít.",
         "entities": ["golem.exe"], "importance": 0.7, "valence": "failure_fixed", "confidence": 0.9, "scope": "project"},
        {"kind": "semantic", "content": "nejistá věc", "entities": [], "importance": 0.9,
         "valence": "neutral", "confidence": 0.3, "scope": "global"}
    ]});
    let llm = Arc::new(Scripted(
        std::sync::Mutex::new(vec![
            extract.to_string(),
            // sloučené znění si vymýšlí hodnotu (GPT-9), proto se nepoužije
            r#"{"items": [{"id": 1, "reason": "jiný jazyk", "relation": "contradicts"}], "merged": "Uživatel chce odpovědi v angličtině od modelu gpt-9."}"#.into(),
        ]),
        Default::default(),
    ));
    let enc = Encoder::new(llm.clone(), "precise", Some(1));
    let scopes = ScopePolicy {
        project: Some("project:golem".into()),
        persona: None,
    };

    // bez signálů salience se model nevolá
    let quiet = Episode {
        user_text: "díky".into(),
        completed: true,
        ..Default::default()
    };
    let r = enc.encode(&mem, &quiet, &scopes).await.unwrap();
    assert!(r.signals.is_empty() && r.llm_calls == 0);

    let ep = Episode {
        session_id: Some("s1".into()),
        user_text: "Odteď mi odpovídej anglicky. A oprav build.".into(),
        final_text: "Příčinou byl běžící démon.".into(),
        tool_errors: 1,
        worked: true,
        completed: true,
        ..Default::default()
    };
    let r = enc.encode(&mem, &ep, &scopes).await.unwrap();
    assert_eq!(
        (r.candidates, r.created.len(), r.skipped, r.llm_calls),
        (3, 2, 1, 2),
        "{r:?}"
    );
    assert_eq!(r.superseded.len(), 1);
    assert_eq!(r.superseded[0].0, old.id());
    assert_eq!(
        mem.get(old.id()).await.unwrap().unwrap().status,
        "superseded"
    );
    assert_eq!(
        mem.get(&r.created[0]).await.unwrap().unwrap().content,
        new_text
    );
    // obě vzpomínky vedou k téže původní epizodě
    for id in &r.created {
        let e = mem.episodes_of(id).await.unwrap();
        assert_eq!(e.len(), 1);
        assert!(e[0]["text"].as_str().unwrap().contains("A oprav build."));
    }
    let proc = mem.get(&r.created[1]).await.unwrap().unwrap();
    assert_eq!(
        (proc.scope.as_str(), proc.valence.as_str()),
        ("project:golem", "failure_fixed")
    );
    // situace jde do summary a do vektoru, ne do obsahu
    assert_eq!(
        proc.summary.as_deref(),
        Some("Odteď mi odpovídej anglicky. A oprav build.")
    );
    assert_eq!(llm.1.load(std::sync::atomic::Ordering::SeqCst), 2);

    let mut cue = Cue::new("Jaké odpovědi chce uživatel?");
    cue.scopes = scopes.recall_scopes();
    let ids = mem.recall(&cue).await.unwrap().ids();
    assert!(ids.contains(&r.created[0]) && !ids.contains(&old.id().to_string()));
}

/// Engine bez gramatiky (Strata) občas tvar nedodrží: model dostane schéma a jeden další pokus.
#[tokio::test]
async fn encoder_asks_again_for_the_right_shape() {
    use golem_memory::Encoder;
    let good = r#"{"analysis": "nic", "candidates": []}"#;
    let cand = r#"{"candidates": [{"kind": "semantic", "content": "Projekt používá pnpm.", "importance": 0.8, "valence": "neutral", "confidence": 0.9, "scope": "project"}]}"#;
    // (odpovědi, kolik vzpomínek vyšlo, kolikrát se model ptal)
    for (answers, found, calls) in [
        (vec![good], Some(0), 1),
        (vec!["Tady je výsledek: nic.", good], Some(0), 2),
        // ani napodruhé: použije se, co se přečíst dá
        (vec![cand, "promiň"], Some(1), 2),
        (vec!["nevím", "nevím"], None, 2),
    ] {
        let llm = Arc::new(Scripted(std::sync::Mutex::new(answers.iter().map(|a| a.to_string()).collect()), Default::default()));
        let got = Encoder::new(llm.clone(), "precise", Some(1)).extract("epizoda").await;
        assert_eq!(got.ok().map(|c| c.len()), found, "{answers:?}");
        assert_eq!(llm.1.load(std::sync::atomic::Ordering::SeqCst), calls, "{answers:?}");
    }
}

async fn edge_count(store: &golem_store::SqliteStore, kind: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM memory_edges WHERE kind = ?")
        .bind(kind)
        .fetch_one(store.pool())
        .await
        .unwrap()
}

/// Spánek: re-embedding bez vektoru, shluk → reflexe s `derived_from`, rozpor → `contradicts`,
/// stará nedůležitá vzpomínka → archiv (připnutá a preference ne); zdroje se konsolidují jednou.
#[tokio::test]
async fn consolidation_reflects_decays_and_reembeds() {
    use golem_memory::{ConsolidateOptions, Encoder, consolidate, short_id};
    let (store, mem) = memory().await;
    // s ostatními už porovnané (jako po enkodéru); porovnání má vlastní test
    let ep = |t: &str| {
        let mut m = NewMemory::new(MemoryKind::Episodic, "project:p", t);
        m.provenance = serde_json::json!({"compared": true});
        m
    };
    let texts = [
        "Cargo build padal na chybě linkeru LNK1104, protože běžel starý golem.exe; pomohlo ukončit proces.",
        "Linker hlásil LNK1104 při cargo build, golem.exe byl spuštěný; po ukončení procesu build prošel.",
        "Znovu chyba LNK1104 během cargo build – golem.exe držel běžící démon, ukončení procesu pomohlo.",
        "LNK1104 u cargo build se objevil i dnes; golem.exe měl otevřený TUI, po zavření linker prošel.",
    ];
    let mut ids = vec![];
    for t in texts {
        let r = mem.remember(ep(t)).await.unwrap();
        assert!(
            matches!(r, RememberOutcome::Created(_)),
            "parafráze se nesmí sloučit: {t}"
        );
        ids.push(r.id().to_string());
    }
    mem.remember(ep(
        "Uživatel má na notebooku tmavé téma terminálu a písmo Cascadia.",
    ))
    .await
    .unwrap();
    // bez vektoru (embedding server byl nedostupný)
    let mut port = fact("Démon GOLEMu poslouchá na portu 7700.");
    port.provenance = serde_json::json!({"compared": true});
    let novec = mem.remember_with_vector(port, None).await.unwrap();
    // staré a nedůležité → archiv; připnutá a preference zůstanou
    let mut old = vec![];
    for (kind, pinned, text) in [
        (
            MemoryKind::Semantic,
            false,
            "Kdysi se zkoušel editor Kakoune.",
        ),
        (
            MemoryKind::Semantic,
            true,
            "Heslo k wifi v kavárně bylo na tabuli.",
        ),
        (
            MemoryKind::Preference,
            false,
            "Uživatel občas poslouchá jazz.",
        ),
    ] {
        let mut m = NewMemory::new(kind, "user", text);
        m.importance = 0.2;
        m.pinned = pinned;
        m.provenance = serde_json::json!({"compared": true});
        old.push(mem.remember(m).await.unwrap().id().to_string());
    }
    let past = (chrono::Utc::now() - chrono::Duration::days(60))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    for id in &old {
        sqlx::query("UPDATE memory_nodes SET created_at = ? WHERE id = ?")
            .bind(&past)
            .bind(id)
            .execute(store.pool())
            .await
            .unwrap();
        sqlx::query("UPDATE memory_access SET at = ? WHERE node_id = ?")
            .bind(&past)
            .bind(id)
            .execute(store.pool())
            .await
            .unwrap();
    }

    let s: Vec<&str> = ids.iter().map(|i| short_id(i)).collect();
    let answer = serde_json::json!({
        "reflections": [
            {"content": "Chyba LNK1104 při cargo build na Windows znamená, že soubor drží běžící golem.exe (démon) – před buildem ho ukonči.",
             "kind": "procedural", "importance": 0.8, "confidence": 0.95,
             "derived_from": [format!("m:{}", s[0]), s[1]]},
            {"content": "Soubor golem.exe drží vždy otevřený TUI, nikdy démon.", "kind": "semantic",
             "importance": 0.5, "confidence": 0.9, "derived_from": [s[2], s[3]]},
            {"content": "Třetí reflexe se už nevezme.", "kind": "semantic",
             "importance": 0.5, "confidence": 0.9, "derived_from": [s[0], s[1]]}
        ],
        "contradictions": [{"ids": [s[2], s[3], "ZZZZZZ"], "description": "kdo drží soubor"}]
    })
    .to_string();
    let llm = Arc::new(Scripted(
        std::sync::Mutex::new(vec![answer]),
        Default::default(),
    ));
    let enc = Encoder::new(llm.clone(), "precise", Some(1));
    let mut opts = ConsolidateOptions {
        cluster_threshold: 0.3,
        ..Default::default()
    };
    let prompt = golem_memory::consolidate::DEFAULT_CONSOLIDATE;

    // dry-run: plán bez modelu a bez zápisu
    opts.dry_run = true;
    let plan = consolidate(&mem, Some(&enc), prompt, &opts).await;
    assert_eq!(
        (plan.missing_vectors, plan.reembedded, plan.llm_calls),
        (1, 0, 0)
    );
    assert_eq!(plan.clusters.len(), 1, "{:?}", plan.clusters);
    assert_eq!(plan.clusters[0].ids, ids);
    assert_eq!(plan.archived, [old[0].clone()]);
    assert_eq!(mem.count().await.unwrap(), 9);

    opts.dry_run = false;
    let rep = consolidate(&mem, Some(&enc), prompt, &opts).await;
    assert!(rep.errors.is_empty(), "{:?}", rep.errors);
    assert_eq!(
        (rep.reembedded, rep.llm_calls, rep.reflections.len()),
        (1, 1, 1)
    );
    assert_eq!(rep.archived, [old[0].clone()]);
    assert_eq!(rep.contradictions.len(), 1);
    assert_eq!(rep.contradictions[0].ids, [ids[2].clone(), ids[3].clone()]);
    assert_eq!(rep.skipped, 1, "reflexe na sporných zdrojích se zahodí");
    assert_eq!(edge_count(&store, "derived_from").await, 2);
    assert_eq!(edge_count(&store, "contradicts").await, 1);
    let refl = mem.get(&rep.reflections[0]).await.unwrap().unwrap();
    assert_eq!(
        (
            refl.kind.as_str(),
            refl.scope.as_str(),
            refl.confidence as f32
        ),
        ("reflection", "project:p", 0.8)
    );
    assert_eq!(mem.missing_vectors().await.unwrap(), 0);
    let r = mem
        .recall(&Cue::new("Jaký port má démon GOLEMu?"))
        .await
        .unwrap();
    assert_eq!(r.items.first().map(|x| x.id.as_str()), Some(novec.id()));
    let r = mem
        .recall(&Cue::new("cargo build hlásí LNK1104, co s tím?"))
        .await
        .unwrap();
    assert!(r.ids().contains(&rep.reflections[0]), "reflexe se vybavuje");

    // podruhé: zdroje už konsolidované, model se nevolá (Scripted by spadl na prázdném seznamu)
    let again = consolidate(&mem, Some(&enc), prompt, &opts).await;
    assert!(
        again.clusters.is_empty() && again.llm_calls == 0,
        "{again:?}"
    );
}

/// Export → import do prázdné databáze: uzly, entity, hrany; opakovaný import nic nezdvojí;
/// vektory doplní re-embedding; neplatné řádky se nahlásí.
#[tokio::test]
async fn export_import_roundtrip() {
    let (_s1, a) = memory().await;
    let mut m = fact("Qwen4 na tomto notebooku běží s kontextem 65536 tokenů.");
    m.entities = vec!["Qwen4".into()];
    let x = a.remember(m).await.unwrap();
    let y = a
        .remember(NewMemory::new(
            MemoryKind::Preference,
            "user",
            "Uživatel chce odpovědi česky.",
        ))
        .await
        .unwrap();
    a.add_edge(x.id(), y.id(), EdgeKind::Semantic, 0.4)
        .await
        .unwrap();
    a.archive(y.id()).await.unwrap();
    let active = a.export_jsonl(None, false).await.unwrap();
    assert_eq!(active.len(), 1, "jen aktivní, hrana k archivované vypadne");
    let lines = a.export_jsonl(None, true).await.unwrap();
    assert_eq!(lines.len(), 3);
    assert!(
        lines[0].contains("\"record\":\"node\"") && lines[0].contains("\"entities\":[\"qwen4\"]")
    );

    let (s2, b) = memory().await;
    let mut text = lines.join("\n");
    text.push_str("\n{\"record\":\"node\",\"id\":\"X\",\"kind\":\"nic\",\"scope\":\"user\",\"content\":\"c\",\"created_at\":\"2026-01-01T00:00:00Z\"}\nnení json\n");
    let rep = b.import_jsonl(&text).await.unwrap();
    assert_eq!((rep.nodes, rep.edges, rep.existing), (2, 1, 0));
    assert_eq!(
        rep.invalid.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
        [4, 5]
    );
    let again = b.import_jsonl(&lines.join("\n")).await.unwrap();
    assert_eq!((again.nodes, again.edges, again.existing), (0, 0, 3));
    assert_eq!(b.get(y.id()).await.unwrap().unwrap().status, "archived");
    assert_eq!(b.missing_vectors().await.unwrap(), 1);
    assert_eq!(b.reembed_missing(100).await.unwrap(), 1);
    let r = b.recall(&Cue::new("Jaký kontext má Qwen4?")).await.unwrap();
    assert_eq!(r.items.first().map(|i| i.id.as_str()), Some(x.id()));
    let stats = b.stats().await.unwrap();
    assert_eq!(stats["status"]["archived"], 1);
    let ents: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memory_entities")
        .fetch_one(s2.pool())
        .await
        .unwrap();
    assert_eq!(ents, 1);
}

/// UI paměti: výpis s filtry a stránkováním, detail s hranami, oprava (nová verze převezme
/// hrany a vybavuje se místo staré), obnovení z archivu, časová osa a metriky.
#[tokio::test]
async fn browse_detail_revise_restore() {
    use golem_memory::{BrowseFilter, Cue};
    let (_s, mem) = memory().await;
    let a = mem
        .remember(fact("Démon GOLEM poslouchá na portu 7700."))
        .await
        .unwrap();
    let mut p = NewMemory::new(
        MemoryKind::Procedural,
        "project:p",
        "Testy projektu se spouští příkazem cargo test --workspace.",
    );
    p.entities = vec!["cargo".into()];
    let b = mem.remember(p).await.unwrap();
    let c = mem
        .remember(fact("Záloha běží každou neděli ve dvě ráno."))
        .await
        .unwrap();
    mem.add_edge(a.id(), b.id(), EdgeKind::Semantic, 0.6)
        .await
        .unwrap();
    mem.set_pinned(c.id(), true).await.unwrap();

    let all = mem.browse(&BrowseFilter::default()).await.unwrap();
    assert_eq!(all["items"].as_array().unwrap().len(), 3);
    assert_eq!(all["items"][0]["id"], c.id(), "nejnovější první");
    let page = mem
        .browse(&BrowseFilter {
            limit: Some(2),
            ..Default::default()
        })
        .await
        .unwrap();
    let next = page["next"].as_i64().expect("další stránka");
    let rest = mem
        .browse(&BrowseFilter {
            before: Some(next),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(rest["items"][0]["id"], a.id());
    assert!(rest["next"].is_null());
    let f = |text: &str| BrowseFilter {
        text: Some(text.into()),
        ..Default::default()
    };
    // bez diakritiky a jako prefix; všechna slova musí sedět
    let hit = mem.browse(&f("zaloha nedel")).await.unwrap();
    assert_eq!(hit["items"].as_array().unwrap().len(), 1);
    assert!(
        mem.browse(&f("záloha port")).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let proj = mem
        .browse(&BrowseFilter {
            scope: Some("project:p".into()),
            kind: Some("procedural".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(proj["items"][0]["id"], b.id());
    let pinned = mem
        .browse(&BrowseFilter {
            pinned: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(pinned["items"].as_array().unwrap().len(), 1);

    let d = mem.detail(b.id()).await.unwrap().unwrap();
    assert_eq!(d["entities"], serde_json::json!(["cargo"]));
    assert_eq!(d["edges"][0]["direction"], "in");
    assert_eq!(d["edges"][0]["other"]["id"], a.id());
    assert_eq!(d["access"]["counts"]["written"], 1);
    assert_eq!(d["has_vector"], true);

    // oprava: nová verze, stará nahrazená, hrany převzaté
    let new = mem
        .revise(
            a.id(),
            "Démon GOLEM poslouchá na portu 7700 jen na 127.0.0.1.",
        )
        .await
        .unwrap();
    let old = mem.detail(a.id()).await.unwrap().unwrap();
    assert_eq!(old["status"], "superseded");
    let nd = mem.detail(&new).await.unwrap().unwrap();
    assert_eq!(nd["provenance"]["author"], "user");
    assert!(nd["confidence"].as_f64().unwrap() > 0.89);
    let kinds: Vec<&str> = nd["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"semantic") && kinds.contains(&"supersedes"));
    let r = mem
        .recall(&Cue::new("Na jakém portu poslouchá démon?"))
        .await
        .unwrap();
    assert_eq!(r.items[0].id, new, "vybaví se opravená verze");
    assert!(mem.revise(a.id(), "znovu").await.is_err(), "nahrazená ne");

    // archiv a obnovení
    mem.archive(b.id()).await.unwrap();
    let arch = mem
        .browse(&BrowseFilter {
            status: Some("archived".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(arch["items"][0]["id"], b.id());
    assert!(mem.restore(b.id()).await.unwrap());
    assert!(!mem.restore(a.id()).await.unwrap(), "nahrazená se neobnoví");
    let r = mem
        .recall(&Cue {
            scopes: vec!["project:p".into()],
            ..Cue::new("Jak spustit testy projektu cargo?")
        })
        .await
        .unwrap();
    assert!(r.items.iter().any(|i| i.id == b.id()));

    let tl = mem.timeline(None, 7).await.unwrap();
    let tl = tl.as_array().unwrap();
    assert_eq!(tl.len(), 7);
    let total: i64 = tl
        .iter()
        .flat_map(|d| d["kinds"].as_object().unwrap().values())
        .map(|v| v.as_i64().unwrap())
        .sum();
    assert_eq!(total, 4, "3 + opravená verze");
    let u = mem.usage(7).await.unwrap();
    assert_eq!(u["access"]["written"]["count"], 4);
    mem.record_access(std::slice::from_ref(&new), "retrieved")
        .await
        .unwrap();
    mem.record_access(std::slice::from_ref(&new), "used")
        .await
        .unwrap();
    let u = mem.usage(7).await.unwrap();
    assert_eq!(u["cite_rate"], 1.0);
}

/// Nahrazená verze zůstane hledatelná: shoda s původním textem chyby přivede k aktuální verzi,
/// která nese předchozí obsah jako „dříve platilo“; stará verze sama se nevloží (blok 7).
#[tokio::test]
async fn superseded_text_leads_to_current_version() {
    let open = |history: bool| async move {
        let store = golem_store::SqliteStore::in_memory().await.unwrap();
        let cfg = MemoryConfig {
            history,
            ..Default::default()
        };
        let mem = SqliteMemory::open(store.pool().clone(), Some(Arc::new(BagOfWords)), cfg)
            .await
            .unwrap();
        (store, mem)
    };
    for history in [true, false] {
        let (_s, mem) = open(history).await;
        let old = mem
            .remember(fact(
                "Build firmwaru selhává, linker xtensa-esp32-elf-gcc chybí v PATH; pomůže spustit export-esp.ps1 v každém terminálu.",
            ))
            .await
            .unwrap();
        let new = mem
            .remember(fact(
                "Prostředí ESP-IDF se načítá automaticky z profilu PowerShellu, ruční spouštění odpadá.",
            ))
            .await
            .unwrap();
        mem.supersede(old.id(), new.id()).await.unwrap();
        let r = mem
            .recall(&Cue::new(
                "Build nenašel xtensa-esp32-elf-gcc, linker chybí.",
            ))
            .await
            .unwrap();
        assert!(!r.items.iter().any(|x| x.id == old.id()));
        let hit = r.items.iter().find(|x| x.id == new.id());
        if history {
            let hit = hit.unwrap_or_else(|| panic!("{:#?}", r.items));
            assert!(hit.via.contains(&"history"));
            assert!(hit.previous[0].contains("xtensa"));
            assert!(
                r.render()
                    .contains("dříve platilo, už neplatí: Build firmwaru")
            );
        } else {
            assert!(hit.is_none(), "bez historie stará slova nevedou nikam");
        }
    }
    // delší řetěz: k poslední předchozí verzi se přidá i ta, na kterou se dotaz ptá
    let (_s, mem) = open(true).await;
    let mut ids: Vec<String> = vec![];
    for t in [
        "Sklad ukládá data do SQLite v souboru sklad.db.",
        "Sklad ukládá data do PostgreSQL na portu 5433.",
        "Sklad ukládá data do PostgreSQL na portu 5432.",
    ] {
        let id = mem.remember(fact(t)).await.unwrap().id().to_string();
        if let Some(old) = ids.last() {
            mem.supersede(old, &id).await.unwrap();
        }
        ids.push(id);
    }
    let r = mem
        .recall(&Cue::new("Proč sklad nepoužívá SQLite soubor sklad.db?"))
        .await
        .unwrap();
    let hit = r.items.iter().find(|x| x.id == ids[2]).unwrap();
    assert_eq!(hit.previous.len(), 2, "{:?}", hit.previous);
    assert!(hit.previous[0].contains("5433") && hit.previous[1].contains("SQLite"));
    assert!(
        hit.text()
            .contains("; ještě dřív: Sklad ukládá data do SQLite")
    );
    // historie přežije znovuotevření (vektory nahrazených se načtou zvlášť)
    let store = golem_store::SqliteStore::in_memory().await.unwrap();
    let mem = SqliteMemory::open(
        store.pool().clone(),
        Some(Arc::new(BagOfWords)),
        MemoryConfig::default(),
    )
    .await
    .unwrap();
    let old = mem
        .remember(fact("Port databáze skladu je 5433."))
        .await
        .unwrap();
    let new = mem
        .remember(fact("Databáze běží na standardním čísle."))
        .await
        .unwrap();
    mem.supersede(old.id(), new.id()).await.unwrap();
    let mem = SqliteMemory::open(
        store.pool().clone(),
        Some(Arc::new(BagOfWords)),
        MemoryConfig::default(),
    )
    .await
    .unwrap();
    let r = mem.recall(&Cue::new("port databáze skladu")).await.unwrap();
    assert_eq!(r.items.first().map(|x| x.id.as_str()), Some(new.id()));
}

/// Profil uživatele: jen aktivní vzpomínky ve scope `user`, připnuté první, nahrazené ne.
#[tokio::test]
async fn user_profile_selects_user_scope() {
    let (_s, mem) = memory().await;
    let lang = mem
        .remember(NewMemory::new(
            MemoryKind::Preference,
            "user",
            "Odpovídat česky a stručně.",
        ))
        .await
        .unwrap();
    let ram16 = mem
        .remember(NewMemory::new(
            MemoryKind::Semantic,
            "user",
            "Notebook má 16 GB RAM.",
        ))
        .await
        .unwrap();
    let ram32 = mem
        .remember(NewMemory::new(
            MemoryKind::Semantic,
            "user",
            "Notebook má nově 32 GB RAM.",
        ))
        .await
        .unwrap();
    mem.supersede(ram16.id(), ram32.id()).await.unwrap();
    mem.remember(NewMemory::new(
        MemoryKind::Procedural,
        "project:sklad",
        "Testy skladu: pytest -q.",
    ))
    .await
    .unwrap();
    let nas = mem
        .remember(NewMemory::new(
            MemoryKind::Semantic,
            "user",
            "Zálohy jdou na NAS.",
        ))
        .await
        .unwrap();
    mem.set_pinned(nas.id(), true).await.unwrap();

    let p = mem.user_profile(10, 600).await.unwrap();
    let ids: Vec<&str> = p.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids.first(), Some(&nas.id()), "připnutá první: {p:#?}");
    assert!(ids.contains(&lang.id()) && ids.contains(&ram32.id()));
    assert!(!ids.contains(&ram16.id()), "nahrazená do profilu nepatří");
    assert_eq!(p.len(), 3, "projektová vzpomínka do profilu nepatří");
    let text = golem_memory::render_profile(&p);
    assert!(text.contains("Jak chce pracovat a komunikovat:\n- [m:"));
    assert_eq!(mem.user_profile(1, 600).await.unwrap().len(), 1);
    assert!(mem.user_profile(10, 5).await.unwrap().is_empty());
}

/// Původní epizoda: hodnota, kterou výtah nezachytil, vzpomínku najde a dostane se do bloku;
/// hodnota mezitím nahrazená je v ní označená. Export a import epizodu přenese.
#[tokio::test]
async fn episodes_keep_lost_details() {
    let (_s, mem) = memory().await;
    let ep = mem
        .store_episode(
            Some("s1"),
            "Uživatel: Založ backend.\nAgent: Backend poslouchá na portu 8020 a databáze MariaDB jede v kontejneru regaly-db.",
        )
        .await
        .unwrap();
    let port = mem
        .remember(fact("Backend poslouchá na portu 8020."))
        .await
        .unwrap();
    let db = mem
        .remember(fact("Projekt používá relační databázi."))
        .await
        .unwrap();
    for n in [&port, &db] {
        mem.link_episode(n.id(), &ep).await.unwrap();
    }
    let new = mem
        .remember(fact("Backend teď poslouchá na portu 8035."))
        .await
        .unwrap();
    mem.supersede(port.id(), new.id()).await.unwrap();

    let r = mem
        .recall(&Cue::new("Databáze MariaDB v kontejneru regaly-db"))
        .await
        .unwrap();
    let hit = r.items.iter().find(|x| x.id == db.id()).expect("vzpomínka");
    assert!(hit.via.contains(&"episode"), "{:?}", hit.via);
    let text = hit.text();
    assert!(text.contains("kontejneru regaly-db"), "{text}");
    assert!(text.contains("8020 [dříve]"), "{text}");
    assert_eq!(
        r.items.iter().filter(|x| !x.evidence.is_empty()).count(),
        1,
        "každá epizoda nejvýš jednou"
    );

    let lines = mem.export_jsonl(None, true).await.unwrap().join("\n");
    let (_s2, other) = memory().await;
    let rep = other.import_jsonl(&lines).await.unwrap();
    assert!(rep.invalid.is_empty(), "{:?}", rep.invalid);
    assert_eq!((rep.nodes, rep.episodes), (3, 1));
    assert_eq!(other.episodes_of(db.id()).await.unwrap().len(), 1);
    assert!(other.embed_episodes(100).await.unwrap() > 0);
    let again = other.import_jsonl(&lines).await.unwrap();
    assert_eq!((again.nodes, again.episodes), (0, 0));
}

/// Když v paměti nic nesedí, blok zůstane prázdný; společné obecné slovo nestačí.
#[tokio::test]
async fn unrelated_question_injects_nothing() {
    let (_s, mem) = memory().await;
    for i in 0..12 {
        mem.remember(fact(&format!(
            "Projekt číslo {i} používá server skupiny {i}, oddíl {}.",
            ["alfa", "beta", "gama", "delta"][i % 4]
        )))
        .await
        .unwrap();
    }
    let r = mem
        .recall(&Cue::new(
            "Projekt potřebuje přeložit básničku o jarní louce",
        ))
        .await
        .unwrap();
    assert!(r.items.is_empty(), "{:#?}", r.items);
}

/// Vzpomínka zapsaná nástrojem se se staršími porovná ve spánku a změnu dožene; podruhé už ne.
#[tokio::test]
async fn sleep_compares_pending_memories() {
    use golem_memory::{ConsolidateOptions, Encoder, consolidate};
    let (_s, mem) = memory().await;
    let mut old = fact("Zálohy projektů jdou každou neděli na disk E:.");
    old.provenance = serde_json::json!({"compared": true});
    let old = mem.remember(old).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let new = mem
        .remember(fact("Zálohy projektů jdou každou neděli na NAS."))
        .await
        .unwrap();
    let llm = Arc::new(Scripted(
        std::sync::Mutex::new(vec![
            r#"{"items": [{"id": 1, "reason": "jiné místo", "relation": "contradicts"}], "merged": ""}"#
                .into(),
        ]),
        Default::default(),
    ));
    let enc = Encoder::new(llm.clone(), "precise", Some(1));
    let opts = ConsolidateOptions::default();
    let prompt = golem_memory::consolidate::DEFAULT_CONSOLIDATE;
    let rep = consolidate(&mem, Some(&enc), prompt, &opts).await;
    assert!(rep.errors.is_empty(), "{:?}", rep.errors);
    assert_eq!(
        rep.superseded,
        [(old.id().to_string(), new.id().to_string())]
    );
    let rep = consolidate(&mem, Some(&enc), prompt, &opts).await;
    assert_eq!(rep.llm_calls, 0, "každá vzpomínka se porovná jednou");
}

mod records {
    use super::*;
    use golem_memory::records::draft;
    use golem_memory::{Episode, Origin, ScopePolicy};
    use golem_types::{ContentPart, Message, Role, ToolCall};

    fn policy() -> ScopePolicy {
        ScopePolicy {
            project: Some("project:web".into()),
            persona: None,
        }
    }

    fn message(role: Role, text: &str) -> Message {
        Message {
            role,
            content: vec![ContentPart::Text { text: text.into() }],
            tool_calls: vec![],
            tool_call_id: None,
            reasoning: None,
        }
    }

    /// Běh: otázka, volitelně jedno volání nástroje s výstupem, odpověď.
    fn run(question: &str, tool: Option<(&str, &str, &str)>, answer: &str) -> Episode {
        let mut messages = vec![];
        if let Some((name, path, result)) = tool {
            let mut call = message(Role::Assistant, "");
            call.tool_calls.push(ToolCall {
                id: "c1".into(),
                name: name.into(),
                arguments: serde_json::json!({ "path": path }),
            });
            let mut out = message(Role::Tool, result);
            out.tool_call_id = Some("c1".into());
            messages = vec![call, out];
        }
        Episode {
            session_id: Some("s1".into()),
            user_text: question.into(),
            messages,
            final_text: answer.into(),
            completed: true,
            ..Default::default()
        }
    }

    const PORT: &str = "Na jakém portu poslouchá galerie obrázků?";

    fn port_from_file() -> Episode {
        run(
            PORT,
            Some(("read", "config/app.toml", "[server]\nport = 8020")),
            "Galerie obrázků poslouchá na portu 8020.",
        )
    }

    /// Původ podle toho, jestli je údaj ve výstupu nástroje; ozvěna paměti, neúspěch
    /// a drobnosti se neukládají.
    #[test]
    fn origin_is_decided_by_tool_output() {
        let d = draft(&port_from_file(), false).unwrap();
        assert_eq!(d.origin, Origin::Tools);
        assert_eq!(d.source.as_deref(), Some("read config/app.toml"));
        let origin = |e: &Episode, asked| draft(e, asked).map(|d| d.origin);

        // nástroj běžel, ale údaj v jeho výstupu není → jen tvrzení
        let mut e = run(
            PORT,
            Some(("read", "config/app.toml", "[server]\nworkers = 2")),
            "Galerie obrázků poslouchá na portu 8020.",
        );
        assert_eq!(origin(&e, false), Some(Origin::Claim));
        assert_eq!(
            origin(&e, true),
            None,
            "model už rozhodl, že to za nic nestojí"
        );
        // chyba nástroje ani paměť nejsou podklad
        e = run(
            PORT,
            Some(("read", "x", "CHYBA: 8020")),
            "Port je asi 8020.",
        );
        assert_eq!(origin(&e, false), Some(Origin::Claim));
        e = run(PORT, Some(("memory", "x", "port 8020")), "Port je 8020.");
        assert_eq!(origin(&e, false), Some(Origin::Claim));

        // odpověď jen opakuje vybavenou paměť
        e.recalled = vec!["Galerie obrázků má port 8020.".into()];
        assert_eq!(origin(&e, false), None);
        // totéž doložené nástrojem taky nic nepřidává, nová hodnota ano
        e = port_from_file();
        e.recalled = vec!["Galerie obrázků má port 8020.".into()];
        assert_eq!(origin(&e, false), None);
        e.recalled = vec!["Galerie obrázků má port 7000.".into()];
        assert_eq!(origin(&e, false), Some(Origin::Tools));

        for (q, a) in [
            ("Ahoj, jak se máš?", "Dobře, díky za optání."),
            ("Kolik je 15 % z 2400?", "Je to přesně 360."),
            (PORT, "To nevím, v projektu to nikde není."),
            ("Pokračuj.", "Dobře, pokračuju v práci."),
        ] {
            assert_eq!(origin(&run(q, None, a), false), None, "{q}");
        }
        e = port_from_file();
        e.completed = false;
        assert_eq!(origin(&e, false), None, "přerušený běh");
    }

    /// Záznam doplní blok, jen když paměť odpověď nemá, a je v něm poznat, odkud je.
    #[tokio::test]
    async fn record_fills_gap_and_yields_to_memory() {
        let (_s, mem) = memory().await;
        let (id, origin) = mem
            .store_record(&port_from_file(), &policy(), false)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(origin, Origin::Tools);
        assert_eq!(mem.count().await.unwrap(), 0, "vzpomínka nevznikla");
        let mut cue = Cue::new("Na jakém portu poslouchá galerie?");
        cue.scopes = vec!["project:web".into(), "user".into(), "global".into()];
        let r = mem.recall(&cue).await.unwrap();
        assert!(r.items.is_empty() && r.records.len() == 1, "{r:#?}");
        let block = r.render();
        assert!(
            block.contains("zjistil přes read config/app.toml"),
            "{block}"
        );
        assert_eq!((r.ids().len(), r.all_ids()), (0, vec![id.clone()]));

        // jiný projekt ho nevidí, nesouvisející otázka taky ne
        cue.scopes = vec!["project:jiny".into(), "user".into()];
        assert!(mem.recall(&cue).await.unwrap().is_empty());
        cue.scopes = vec!["project:web".into()];
        cue.text = "Kdy jede vlak do Brna?".into();
        assert!(mem.recall(&cue).await.unwrap().is_empty());

        // novější jistá vzpomínka s jinou hodnotou má přednost
        cue.text = "Na jakém portu poslouchá galerie?".into();
        mem.remember(NewMemory::new(
            MemoryKind::Semantic,
            "project:web",
            "Na portu 8035 poslouchá galerie.",
        ))
        .await
        .unwrap();
        let r = mem.recall(&cue).await.unwrap();
        assert_eq!(r.items.len(), 1);
        assert!(
            r.records
                .iter()
                .all(|x| x.older && x.line().contains("při rozporu platí ony")),
            "{r:#?}"
        );
    }

    /// Hodnota, kterou od té doby nahradila novější vzpomínka: zjištěný údaj se označí,
    /// dohad se nevybaví vůbec.
    #[tokio::test]
    async fn replaced_values_are_not_presented_as_valid() {
        for claim in [false, true] {
            let (_s, mem) = memory().await;
            let mut e = port_from_file();
            if claim {
                e.messages.clear();
            }
            mem.store_record(&e, &policy(), false)
                .await
                .unwrap()
                .unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            let old = mem.remember(fact("Backend má 8020.")).await.unwrap();
            let new = mem.remember(fact("Backend má 8035.")).await.unwrap();
            mem.supersede(old.id(), new.id()).await.unwrap();
            let r = mem.recall(&Cue::new(PORT)).await.unwrap();
            if claim {
                assert!(r.records.is_empty(), "{r:#?}");
            } else {
                assert!(r.records[0].text.contains("8020 [dříve]"), "{r:#?}");
            }
        }
    }

    /// Stejná otázka znovu: jeden záznam. Dohad nenahradí zjištěné, zjištěné nahradí dohad.
    #[tokio::test]
    async fn repeated_question_keeps_the_best_record() {
        let (_s, mem) = memory().await;
        let claim = run(PORT, None, "Myslím, že galerie jede na 9999.");
        let list = async || {
            let v = mem.list_records(None, None, None, 10).await.unwrap();
            v["items"].as_array().unwrap().clone()
        };
        assert!(
            mem.store_record(&claim, &policy(), false)
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            mem.store_record(&port_from_file(), &policy(), false)
                .await
                .unwrap()
                .is_some()
        );
        let l = list().await;
        assert_eq!((l.len(), l[0]["origin"].as_str()), (1, Some("tools")));
        assert!(
            mem.store_record(&claim, &policy(), false)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(list().await.len(), 1);
    }

    /// Životnost, prodloužení citací, `forget`, export a import; epizod vzpomínek se to netýká.
    #[tokio::test]
    async fn lifetime_hide_and_transfer() {
        let (_s, mem) = memory().await;
        let store = async |q: &str, tool: bool| {
            let mut e = run(q, None, "Odpověď zní 8020.");
            if tool {
                e.messages = port_from_file().messages;
            }
            mem.store_record(&e, &policy(), false)
                .await
                .unwrap()
                .unwrap()
                .0
        };
        let tools = store(PORT, true).await;
        let claim = store("Jaký port bys dal galerii obrázků?", false).await;
        let ep = mem
            .store_episode(None, "Uživatel: port?\nAgent: 8020")
            .await
            .unwrap();
        let day = |d| chrono::Utc::now() + chrono::Duration::days(d);
        assert!(mem.expired_records(day(59)).await.unwrap().is_empty());
        assert_eq!(
            mem.expired_records(day(61)).await.unwrap(),
            vec![claim.clone()]
        );
        assert_eq!(mem.expired_records(day(91)).await.unwrap().len(), 2);
        assert_eq!(
            mem.use_records(&[tools.clone(), ep.clone(), "x".into()])
                .await
                .unwrap(),
            vec![tools.clone()]
        );

        let lines = mem.export_jsonl(None, true).await.unwrap().join("\n");
        let (_s2, other) = memory().await;
        let rep = other.import_jsonl(&lines).await.unwrap();
        assert!(rep.invalid.is_empty(), "{:?}", rep.invalid);
        assert_eq!(rep.episodes, 2, "epizoda bez vzpomínky se nepřenáší");
        other.embed_episodes(100).await.unwrap();
        assert_eq!(
            other.recall(&Cue::new(PORT)).await.unwrap().records.len(),
            1
        );
        let bad = lines.replace("\"origin\":\"claim\"", "\"origin\":\"jiny\"");
        assert_eq!(
            memory()
                .await
                .1
                .import_jsonl(&bad)
                .await
                .unwrap()
                .invalid
                .len(),
            1
        );

        assert!(mem.hide_record(&tools).await.unwrap());
        let r = mem.recall(&Cue::new(PORT)).await.unwrap();
        assert!(r.records.iter().all(|x| x.id != tools), "{r:#?}");
        assert_eq!(
            mem.delete_records(&[claim, ep]).await.unwrap(),
            1,
            "epizodu nechá"
        );
    }
}
