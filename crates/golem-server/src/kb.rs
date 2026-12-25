//! Dokumenty (knowledge base) v desktopu: přehled, přidání souborů, složek a stránek, hledání
//! a odebrání (docs/06 kap. 8). Pracuje se sdílenou KB démona, nové úseky tak agent hned najde.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, anyhow, bail};
use golem_app::kb::{KbSettings, fill_vectors, import_path, import_url, kb_scopes};
use golem_app::memory::project_scope;
use golem_app::scan::{Scans, may_be_scan};
use golem_memory::{AddOutcome, KnowledgeBase};
use serde::Serialize;
use serde_json::{Value, json};

use crate::Hub;

/// Kolik dokumentů se pošle do okna; hledání jde přes všechny.
const MAX_LIST: usize = 500;

#[derive(Clone, Default, Serialize)]
struct Import {
    /// `running`, `done`
    state: &'static str,
    /// Co se právě přidává.
    now: String,
    /// Text je uložený, počítají se vektory.
    indexing: bool,
    /// Kolikátá naskenovaná strana z kolika se čte.
    page: Option<(usize, usize)>,
    added: usize,
    updated: usize,
    unchanged: usize,
    /// (zdroj, proč se nepřidal)
    problems: Vec<(String, String)>,
}

static IMPORT: Mutex<Option<Import>> = Mutex::new(None);

fn with(f: impl FnOnce(&mut Import)) {
    if let Some(i) = IMPORT.lock().unwrap().as_mut() {
        f(i);
    }
}

fn err(e: golem_memory::anyhow_like::Error) -> anyhow::Error {
    anyhow!("{e}")
}

impl Hub {
    async fn kb(&self) -> anyhow::Result<(KbSettings, Arc<KnowledgeBase>)> {
        let settings = KbSettings::from_env(self.env())
            .context("dokumenty jsou vypnuté (Nastavení, Hledání v dokumentech)")?;
        let kb = settings
            .open()
            .await
            .context("dokumenty se nepodařilo otevřít")?;
        Ok((settings, kb))
    }

    pub(crate) async fn kb_overview(&self) -> anyhow::Result<Value> {
        let (_, kb) = self.kb().await?;
        let docs = kb.list(&[]).await.map_err(err)?;
        let missing = kb.missing_vectors().await.map_err(err)?;
        let total = docs.len();
        Ok(
            json!({"documents": docs.into_iter().take(MAX_LIST).collect::<Vec<_>>(), "total": total, "missing": missing, "import": *IMPORT.lock().unwrap()}),
        )
    }

    /// Najde úseky stejně jako nástroj agenta.
    pub(crate) async fn kb_search(
        &self,
        query: &str,
        project: Option<&str>,
    ) -> anyhow::Result<Value> {
        let (_, kb) = self.kb().await?;
        let scopes = project.map_or_else(Vec::new, |p| kb_scopes(Path::new(p)));
        let r = kb.search(query.trim(), &scopes, 8).await.map_err(err)?;
        Ok(json!({"hits": r.hits}))
    }

    /// Přidá podklady na pozadí. `project` = platí jen v tom projektu.
    pub(crate) async fn kb_add(
        &self,
        targets: Vec<String>,
        project: Option<&str>,
    ) -> anyhow::Result<Value> {
        let (settings, kb) = self.kb().await?;
        let targets: Vec<String> = targets
            .into_iter()
            .map(|t| t.trim().trim_matches('"').to_string())
            .filter(|t| !t.is_empty())
            .collect();
        if targets.is_empty() {
            bail!("napiš aspoň jeden soubor, složku nebo adresu");
        }
        let is_web = |t: &str| t.starts_with("http://") || t.starts_with("https://");
        // překlep v cestě se má ukázat hned ve formuláři
        for t in targets.iter().filter(|t| !is_web(t)) {
            if !Path::new(t).is_absolute() {
                bail!("„{t}“ není celá cesta (třeba D:\\dokumenty) ani webová adresa");
            }
            if !Path::new(t).exists() {
                bail!("{t} neexistuje");
            }
        }
        let web = self.env().web_config();
        if web.is_none() && targets.iter().any(|t| is_web(t)) {
            bail!("web je vypnutý (Nastavení, Hledání a čtení na webu)");
        }
        {
            let mut i = IMPORT.lock().unwrap();
            if i.as_ref().is_some_and(|i| i.state == "running") {
                bail!("jedno přidávání už běží");
            }
            *i = Some(Import {
                state: "running",
                now: targets[0].clone(),
                ..Default::default()
            });
        }
        let scope = project.map_or_else(|| "global".to_string(), |p| project_scope(Path::new(p)));
        let me = self.me();
        let env = self.env().clone();
        tokio::spawn(async move {
            // i kdyby import zpanikařil, další musí jít spustit
            struct End;
            impl Drop for End {
                fn drop(&mut self) {
                    with(|i| i.state = "done");
                }
            }
            let end = End;
            let mut scans = None;
            if targets.iter().any(|t| may_be_scan(t)) {
                scans = Scans::from_env(&env, settings.scan_pages).await;
            }
            if let Some(s) = &mut scans {
                s.on_page = Some(Arc::new(|n, total| with(|i| i.page = Some((n, total)))));
            }
            for t in &targets {
                with(|i| (i.now, i.page) = (t.clone(), None));
                if let (true, Some(web)) = (is_web(t), &web) {
                    let r = import_url(&kb, web, t, &scope).await;
                    with(|i| match r {
                        Ok(AddOutcome::Added { .. }) => i.added += 1,
                        Ok(AddOutcome::Updated { .. }) => i.updated += 1,
                        Ok(AddOutcome::Unchanged { .. }) => i.unchanged += 1,
                        Err(e) => i.problems.push((t.clone(), format!("{e:#}"))),
                    });
                    continue;
                }
                let r = import_path(&kb, &settings, &PathBuf::from(t), &scope, scans.as_ref()).await;
                with(|i| match r {
                    Ok(r) => {
                        i.added += r.added;
                        i.updated += r.updated;
                        i.unchanged += r.unchanged;
                        i.problems
                            .extend(r.errors.into_iter().chain(r.skipped).take(50));
                    }
                    Err(e) => i.problems.push((t.clone(), format!("{e:#}"))),
                });
            }
            with(|i| (i.indexing, i.page) = (true, None));
            if let Err(e) = fill_vectors(&env, &settings, &kb, 100_000).await {
                tracing::warn!("kb: vektory se nepodařilo dopočítat: {e:#}");
            }
            drop(end);
            let done = IMPORT.lock().unwrap().clone();
            if let (Some(hub), Some(i)) = (me.upgrade(), done) {
                hub.skill_event("kb.import", json!({"added": i.added, "updated": i.updated, "problems": i.problems.len(), "scope": scope, "by": "user"})).await;
            }
        });
        self.kb_overview().await
    }

    pub(crate) async fn kb_remove(&self, id: &str) -> anyhow::Result<Value> {
        let (_, kb) = self.kb().await?;
        let doc = kb.resolve_doc(id).await.map_err(err)?;
        if !kb.remove(id).await.map_err(err)? {
            bail!("dokument už v seznamu není");
        }
        if let Some(d) = doc {
            golem_app::scan::forget(&self.env().data_dir(), &d.source);
        }
        self.skill_event("kb.remove", json!({"document": id, "by": "user"}))
            .await;
        self.kb_overview().await
    }
}
