//! Nastavení v UI: volby z configu, cloudové účty, lokální modely, aktualizace a restart démona.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, bail};
use golem_app::backup::BackupConfig;
use golem_app::{catalog, cloud, settings, strata, tune, update};
use golem_llm::cloud::Provider;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::Hub;
use crate::link::ChatApp;

/// Klíč z UI. V logu ani v ladicím výpisu se neobjeví.
#[derive(Clone, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[skryto]")
    }
}

/// Stahování modelů; běží nejvýš jedno.
#[derive(Default)]
pub struct Downloads {
    progress: Mutex<Option<catalog::Progress>>,
    cancel: Mutex<Option<Arc<AtomicBool>>>,
    /// Něco se stáhlo; servery modelů se spouštějí jen při startu démona.
    fresh: AtomicBool,
}

/// Kontrola nebo instalace nové verze, která právě běží, a jak skončila ta poslední.
#[derive(Default)]
pub struct Updating {
    /// `check` | `install`
    busy: Option<&'static str>,
    error: Option<String>,
}

fn provider(id: &str) -> anyhow::Result<Provider> {
    Provider::parse(id).with_context(|| format!("neznámý poskytovatel {id}"))
}

impl Hub {
    /// Jazyk rozhraní; mění se za běhu.
    pub fn language(&self) -> String {
        self.env().language()
    }

    pub(crate) fn settings(&self) -> anyhow::Result<Value> {
        let mut v = settings::view(&self.env().root, &self.env().config)?;
        if self.downloads.fresh.load(Ordering::Relaxed) {
            v["restart"] = true.into();
        }
        Ok(v)
    }

    pub(crate) async fn setting_set(&self, path: &str, value: Value) -> anyhow::Result<Value> {
        settings::set(&self.env().root, path, value.clone())?;
        self.audit("settings.changed", json!({"path": path, "value": value})).await;
        if path.starts_with("backup.") {
            self.monitor.set_backup(BackupConfig::from_env(self.env())).await;
        }
        if path.starts_with("cloud.") || path.starts_with("advisor.") {
            self.reset_cloud().await;
        }
        if path.starts_with("phone.") {
            self.phone_start().await;
        }
        for app in ChatApp::ALL {
            if path.starts_with(&format!("connectors.{}.", app.id())) {
                self.link_start(app).await;
            }
        }
        self.settings()
    }

    /// Přesune ukládání záloh do vybrané složky; `None` = zpátky do složky Golema. Hotové zálohy
    /// zůstanou, kde jsou.
    pub(crate) async fn backup_dir(&self, path: Option<&str>) -> anyhow::Result<Value> {
        let env = self.env();
        let old = BackupConfig::from_env(env).dir;
        let value = match path {
            Some(p) => {
                let dir = golem_app::backup::prepare_dir(&env.data_dir(), Path::new(p), self.language() == "en")?;
                json!(dir.to_string_lossy())
            }
            None => Value::Null,
        };
        self.setting_set("backup.dir", value).await?;
        let new = BackupConfig::from_env(env).dir;
        let left = if new == old { 0 } else { golem_app::backup::list(&old).len() };
        Ok(json!({"dir": new, "left": left, "old": old}))
    }

    pub(crate) fn cloud(&self) -> Value {
        cloud::status(self.env())
    }

    pub(crate) async fn cloud_connect(&self, id: &str, key: &Secret) -> anyhow::Result<Value> {
        let p = provider(id)?;
        cloud::connect(self.env(), p, &key.0).await?;
        self.audit("cloud.connected", json!({"provider": id})).await;
        self.reset_cloud().await;
        Ok(self.cloud())
    }

    pub(crate) async fn cloud_refresh(&self, id: &str) -> anyhow::Result<Value> {
        cloud::refresh(self.env(), provider(id)?).await?;
        self.reset_cloud().await;
        Ok(self.cloud())
    }

    pub(crate) async fn cloud_disconnect(&self, id: &str) -> anyhow::Result<Value> {
        cloud::disconnect(self.env(), provider(id)?)?;
        self.audit("cloud.disconnected", json!({"provider": id})).await;
        self.reset_cloud().await;
        Ok(self.cloud())
    }

    /// Lokální modely a doplňky, průběh stahování a cloudové modely pro výběr v chatu.
    pub(crate) fn models(&self) -> anyhow::Result<Value> {
        let env = self.env();
        let all = catalog::load(&env.root)?;
        let live = env.live();
        let engines = settings::engines(&env.root);
        let preset = |c: &toml::Value| {
            c.get("llm").and_then(|l| l.get("main")).and_then(|m| m.get("preset")).and_then(|p| p.as_str()).map(String::from)
        };
        let items: Vec<Value> = all
            .iter()
            .filter(|(_, g)| !g.hidden)
            .map(|(id, g)| {
                let mut licenses: Vec<&str> = g.files().map(|f| f.license.as_str()).collect();
                licenses.dedup();
                // engine na výběr mají jen modely, které umí i Stratu
                let engine = g.strata.as_ref().map(|p| {
                    json!({
                        "chosen": strata::chosen(&engines, id).unwrap_or("auto"),
                        "installed": strata::find(&p.shape).is_some(),
                        "ready": strata::ready(&env.root, id, g),
                        "bytes": p.bytes,
                    })
                });
                json!({
                    "id": id, "name": g.name, "about": g.about, "model": g.is_model(), "ram_gb": g.ram_gb,
                    "required": g.required, "recommended": g.recommended, "bytes": g.size(),
                    "installed": g.installed(&env.root), "custom": g.custom,
                    "missing_bytes": catalog::to_download(&env.root, &all, std::slice::from_ref(id)),
                    "licenses": licenses, "engine": engine,
                })
            })
            .collect();
        let ram = golem_app::gpu::ram_gb();
        let progress = self.downloads.progress.lock().ok().and_then(|p| p.clone());
        Ok(json!({
            "items": items,
            "ram_gb": ram,
            "recommended": ram.and_then(|r| golem_app::tune::pick(&all, &env.root, r, 0)),
            // zvolený v nastavení a ten, se kterým démon opravdu běží
            "selected": preset(&live),
            "running": preset(&env.config),
            // engine, který opravdu běží, a proč to případně není zvolená Strata
            "engine": self.status.get().map(|s| s.borrow()["engine"].clone()),
            "disk_free": golem_app::gpu::telemetry::disk_free(&env.root),
            "download": progress,
            "cloud": cloud::models(env).iter().map(cloud::summary).collect::<Vec<_>>(),
        }))
    }

    pub(crate) fn models_install(&self, ids: Vec<String>) -> anyhow::Result<Value> {
        let root = self.env().root.clone();
        let all = catalog::load(&root)?;
        let ids = catalog::with_required(&all, ids);
        // další model jen přibude v nabídce; restart je potřeba kvůli doplňkům a zvolenému modelu
        let selected = self.models()?["selected"].clone();
        let needs_restart = all
            .iter()
            .any(|(id, g)| ids.contains(id) && !g.installed(&root) && (!g.is_model() || selected == json!(id)));
        let cancel = self.download_begin()?;
        let hub = self.me();
        tokio::spawn(async move {
            let report = |p: &catalog::Progress| {
                if let Some(h) = hub.upgrade() {
                    h.download_progress(p);
                }
            };
            let result = catalog::install(&root, &ids, &cancel, &report).await;
            let Some(h) = hub.upgrade() else { return };
            h.download_end(&result, &cancel);
            let ok = result.is_ok();
            if ok && needs_restart {
                h.downloads.fresh.store(true, Ordering::Relaxed);
            }
            h.audit("models.installed", json!({"items": ids, "ok": ok})).await;
        });
        self.models()
    }

    fn download_begin(&self) -> anyhow::Result<Arc<AtomicBool>> {
        let cancel = {
            let mut c = self.downloads.cancel.lock().unwrap_or_else(|e| e.into_inner());
            if c.is_some() {
                bail!("stahování už běží");
            }
            c.insert(Arc::new(AtomicBool::new(false))).clone()
        };
        self.download_progress(&catalog::Progress { state: "running".into(), ..Default::default() });
        Ok(cancel)
    }

    fn download_progress(&self, p: &catalog::Progress) {
        if let Ok(mut s) = self.downloads.progress.lock() {
            *s = Some(p.clone());
        }
    }

    fn download_end(&self, result: &anyhow::Result<()>, cancel: &AtomicBool) {
        if let Ok(mut p) = self.downloads.progress.lock()
            && let Some(p) = p.as_mut()
        {
            let stopped = cancel.load(Ordering::Relaxed);
            (p.state, p.error) = match result {
                Ok(()) => ("done".into(), None),
                Err(_) if stopped => ("canceled".into(), None),
                Err(e) => ("error".into(), Some(format!("{e:#}"))),
            };
        }
        if let Ok(mut c) = self.downloads.cancel.lock() {
            *c = None;
        }
    }

    /// Zvolí engine modelu. Stratě se napřed připraví soubory, volba platí, až budou hotové.
    pub(crate) async fn model_engine(&self, id: &str, engine: &str) -> anyhow::Result<Value> {
        let root = self.env().root.clone();
        let model = catalog::model(&root, id).with_context(|| format!("neznámý model {id}"))?;
        let Some(profile) = &model.strata else { bail!("tenhle model běží jen na llama.cpp") };
        let wanted = match engine {
            "auto" => None,
            strata::LLAMA | strata::STRATA => Some(engine),
            _ => bail!("neznámý engine {engine}"),
        };
        if wanted != Some(strata::STRATA) || strata::ready(&root, id, &model) {
            self.engine_save(id, wanted).await?;
            return self.models();
        }
        if strata::find(&profile.shape).is_none() {
            bail!("Strata na tomhle počítači není nainstalovaná");
        }
        if !model.installed(&root) {
            bail!("tenhle model není stažený; stáhni ho v Nastavení, Lokální modely");
        }
        let cancel = self.download_begin()?;
        let (hub, id) = (self.me(), id.to_string());
        tokio::spawn(async move {
            let report = |p: &catalog::Progress| {
                if let Some(h) = hub.upgrade() {
                    h.download_progress(p);
                }
            };
            let result = strata::prepare(&root, &id, &model, &cancel, &report).await;
            let Some(h) = hub.upgrade() else { return };
            let result = match result {
                Ok(()) => h.engine_save(&id, Some(strata::STRATA)).await,
                e => e,
            };
            h.download_end(&result, &cancel);
        });
        self.models()
    }

    async fn engine_save(&self, id: &str, engine: Option<&str>) -> anyhow::Result<()> {
        settings::set_engine(&self.env().root, id, engine)?;
        self.audit("models.engine", json!({"item": id, "engine": engine.unwrap_or("auto")})).await;
        Ok(())
    }

    pub(crate) async fn strata_remove(&self, id: &str) -> anyhow::Result<Value> {
        let env = self.env();
        let model = catalog::model(&env.root, id).with_context(|| format!("neznámý model {id}"))?;
        // běžící i zvolený engine: soubory musí zůstat i do restartu
        let m = self.models()?;
        let runs = m["running"] == json!(id) && m["engine"]["name"] == strata::STRATA;
        let engines = settings::engines(&env.root);
        if runs || strata::engine(&engines, id, &model) == strata::STRATA {
            bail!("tenhle model Stratu používá; nejdřív zvol llama.cpp a restartuj Golema");
        }
        let freed = strata::forget(&env.root, id)?;
        self.audit("models.strata_removed", json!({"item": id, "bytes": freed})).await;
        self.models()
    }

    pub(crate) async fn model_add(&self, repo: &str, quant: &str) -> anyhow::Result<Value> {
        if self.downloads.cancel.lock().is_ok_and(|c| c.is_some()) {
            bail!("stahování už běží");
        }
        let root = &self.env().root;
        let d = golem_app::hf::detail(golem_app::hf::HOST, root, repo).await?;
        let id = golem_app::hf::add(golem_app::hf::HOST, root, &d, quant)?;
        self.audit("models.added", json!({"item": id, "repo": repo, "revision": d.revision})).await;
        self.models_install(vec![id])
    }

    pub(crate) fn models_stop(&self) -> anyhow::Result<Value> {
        if let Ok(c) = self.downloads.cancel.lock()
            && let Some(c) = c.as_ref()
        {
            c.store(true, Ordering::Relaxed);
        }
        self.models()
    }

    pub(crate) async fn model_remove(&self, id: &str) -> anyhow::Result<Value> {
        let m = self.models()?;
        if m["selected"] == json!(id) || m["running"] == json!(id) {
            bail!("tenhle model Golem používá; nejdřív zvol jiný a restartuj Golema");
        }
        let freed = catalog::remove(&self.env().root, id)?;
        self.audit("models.removed", json!({"item": id, "bytes": freed})).await;
        self.models()
    }

    /// Nastavení podle počítače (`golem_app::tune`).
    pub(crate) async fn tune(&self) -> anyhow::Result<Value> {
        let env = self.env();
        let machine = tune::Machine::detect(&env.root).await;
        let wanted = tune::wanted(env, &machine);
        let mut v = serde_json::to_value(tune::plan(&env.root, machine)?)?;
        // název modelu, který je zvolený teď
        let preset = env.live().get("llm").and_then(|l| l.get("main")?.get("preset")?.as_str().map(String::from));
        v["current"] = json!(catalog::load(&env.root)?.into_iter().find(|(id, _)| Some(id) == preset.as_ref()).map(|(_, g)| g.name));
        v["wanted"] = wanted.into();
        v["applied"] = json!(tune::applied(env).map(|a| a.at));
        v["restart"] = (self.downloads.fresh.load(Ordering::Relaxed) || settings::needs_restart(&env.root, &env.config)).into();
        v["download"] = json!(self.downloads.progress.lock().ok().and_then(|p| p.clone()));
        Ok(v)
    }

    pub(crate) async fn tune_apply(&self) -> anyhow::Result<Value> {
        let env = self.env();
        let plan = tune::plan(&env.root, tune::Machine::detect(&env.root).await)?;
        tune::apply(env, &plan)?;
        self.audit("tune.applied", json!({"changes": plan.changes, "model": plan.model.map(|m| m.id)})).await;
        self.tune().await
    }

    pub(crate) async fn tune_undo(&self) -> anyhow::Result<Value> {
        tune::undo(self.env())?;
        self.audit("tune.undone", json!({})).await;
        self.tune().await
    }

    pub(crate) async fn tune_measure(&self) -> anyhow::Result<Value> {
        if self.running_session().await.is_some() {
            bail!("Golem právě pracuje, měření by bylo zkreslené; zkus to, až skončí");
        }
        let speed = tune::measure(self.env()).await?;
        self.audit("tune.measured", json!({"tok_s": speed})).await;
        Ok(json!({"tok_s": speed}))
    }

    /// Přepne na jiný stažený lokální model. Model se načítá se startem Golema, proto následuje restart.
    pub(crate) async fn model_use(&self, id: &str) -> anyhow::Result<Value> {
        let m = self.models()?;
        let item = m["items"].as_array().and_then(|a| a.iter().find(|i| i["id"] == json!(id) && i["model"] == json!(true)));
        if !item.is_some_and(|i| i["installed"] == json!(true)) {
            bail!("tenhle model není stažený; stáhni ho v Nastavení, Lokální modely");
        }
        let restart = m["running"] != json!(id);
        if restart {
            // volbu uložit, až když jde restartovat, ať nečeká na příští spuštění
            self.can_restart().await?;
        }
        self.setting_set("llm.main.preset", json!(id)).await?;
        if restart { self.restart().await } else { Ok(json!({"restarting": false})) }
    }

    /// Restart démona i s modelem. Když agent pracuje, odmítne.
    pub(crate) async fn restart(&self) -> anyhow::Result<Value> {
        self.can_restart().await?;
        self.restart.store(true, Ordering::SeqCst);
        self.request_shutdown();
        Ok(json!({"restarting": true}))
    }

    async fn can_restart(&self) -> anyhow::Result<()> {
        if self.running_session().await.is_some() {
            bail!("Golem právě pracuje; restartuj ho, až skončí");
        }
        if self.downloads.cancel.lock().is_ok_and(|c| c.is_some()) {
            bail!("ještě se stahuje model; počkej, nebo stahování zastav");
        }
        if self.module_job.busy() {
            bail!("ještě se instaluje modul; počkej, nebo instalaci zastav");
        }
        Ok(())
    }

    /// Verze Golema, co je nového a jestli se právě kontroluje nebo instaluje.
    pub(crate) fn update_state(&self) -> Value {
        let cfg = update::UpdateConfig::from_env(self.env());
        let status = update::load_state(&cfg).map(|(s, _)| s);
        let mut v = json!({
            "version": env!("CARGO_PKG_VERSION"),
            "kind": update::kind(&cfg.root),
            "checked_at": status.as_ref().and_then(|s| s.checked_at),
            "latest": null, "commits": [], "behind": 0,
        });
        if let Some(r) = status.as_ref().and_then(|s| s.release.as_ref()).filter(|r| r.newer()) {
            v["latest"] = json!({"version": r.latest.trim_start_matches('v'), "url": r.url});
        }
        if let Some(g) = status.as_ref().and_then(|s| s.golem.as_ref()) {
            v["behind"] = g.behind.into();
            // „hash zpráva“ → zpráva
            v["commits"] = g.commits.iter().map(|c| c.split_once(' ').map_or(c.as_str(), |(_, m)| m)).collect();
        }
        if let Ok(u) = self.updating.lock() {
            v["busy"] = json!(u.busy);
            v["error"] = json!(u.error);
        }
        v
    }

    /// Zabere aktualizaci pro sebe; `false`, když už nějaká běží.
    fn update_begin(&self, what: &'static str) -> bool {
        let mut u = self.updating.lock().unwrap_or_else(|e| e.into_inner());
        if u.busy.is_some() {
            return false;
        }
        *u = Updating { busy: Some(what), ..Default::default() };
        true
    }

    /// Kontrola na pozadí: git i GitHub můžou odpovídat déle, než čeká okno.
    pub(crate) fn update_check(&self) -> Value {
        if self.update_begin("check") {
            let cfg = update::UpdateConfig::from_env(self.env());
            let hub = self.me();
            tokio::spawn(async move {
                let (status, _) = update::check_and_record(&cfg).await;
                if let Some(h) = hub.upgrade()
                    && let Ok(mut u) = h.updating.lock()
                {
                    // chyba u llama.cpp s verzí Golema nesouvisí
                    let error = status.errors.into_iter().find(|e| e.starts_with("GOLEM"));
                    *u = Updating { error, ..Default::default() };
                }
            });
        }
        self.update_state()
    }

    /// Nová verze Golema. Když agent pracuje nebo se stahuje model, odmítne.
    pub(crate) async fn update_install(&self) -> anyhow::Result<Value> {
        if self.running_session().await.is_some() {
            bail!("Golem právě pracuje; aktualizuj ho, až skončí");
        }
        if self.downloads.cancel.lock().is_ok_and(|c| c.is_some()) {
            bail!("ještě se stahuje model; počkej, nebo stahování zastav");
        }
        if !self.update_begin("install") {
            bail!("aktualizace už běží");
        }
        let cfg = update::UpdateConfig::from_env(self.env());
        self.audit("update.started", json!({"from": env!("CARGO_PKG_VERSION"), "kind": update::kind(&cfg.root)})).await;
        let hub = self.me();
        tokio::spawn(async move {
            let error = update::install_golem(&cfg, &|m| tracing::info!("aktualizace: {m}")).await.err();
            if error.is_none() {
                // Golema za chvíli zavře instalátor nebo skript; okno skriptu jde ale zavřít i bez aktualizace
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            }
            if let Some(h) = hub.upgrade()
                && let Ok(mut u) = h.updating.lock()
            {
                *u = Updating { busy: None, error };
            }
        });
        Ok(self.update_state())
    }

    pub fn restart_requested(&self) -> bool {
        self.restart.load(Ordering::SeqCst)
    }
}
