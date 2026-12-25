//! Obchod s moduly v okně: nabídka, instalace na pozadí, zapnutí a odebrání (`golem_app::modules`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::bail;
use golem_app::{catalog::Progress, modules};
use serde_json::{Value, json};

use crate::Hub;

/// Instalace, která běží nebo skončila naposledy; naráz jen jedna.
#[derive(Default)]
pub struct Job {
    id: Mutex<Option<String>>,
    progress: Mutex<Option<Progress>>,
    cancel: Mutex<Option<Arc<AtomicBool>>>,
}

impl Job {
    pub(crate) fn busy(&self) -> bool {
        self.cancel.lock().is_ok_and(|c| c.is_some())
    }
}

impl Hub {
    pub(crate) fn modules(&self) -> anyhow::Result<Value> {
        let job = self.module_job.id.lock().ok().and_then(|i| i.clone());
        Ok(json!({
            "items": modules::list(self.env())?,
            "disk_free": golem_app::gpu::telemetry::disk_free(&self.env().root),
            "job": job.map(|id| json!({"id": id, "progress": self.module_job.progress.lock().ok().and_then(|p| p.clone())})),
        }))
    }

    /// Instalace mění programy, které může zrovna používat agent.
    async fn modules_idle(&self) -> anyhow::Result<()> {
        if self.running_session().await.is_some() {
            bail!("Golem právě pracuje; počkej, až skončí");
        }
        if self.module_job.busy() {
            bail!("ještě se instaluje jiný modul");
        }
        Ok(())
    }

    pub(crate) async fn module_install(&self, id: String, options: Vec<String>) -> anyhow::Result<Value> {
        self.modules_idle().await?;
        let env = self.env().clone();
        if !modules::load(&env.root)?.contains_key(&id) {
            bail!("modul {id} v nabídce není");
        }
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut c = self.module_job.cancel.lock().unwrap_or_else(|e| e.into_inner());
            if c.is_some() {
                bail!("ještě se instaluje jiný modul");
            }
            *c = Some(cancel.clone());
        }
        *self.module_job.id.lock().unwrap_or_else(|e| e.into_inner()) = Some(id.clone());
        *self.module_job.progress.lock().unwrap_or_else(|e| e.into_inner()) = Some(Progress { state: "running".into(), ..Default::default() });
        // běžící server modulu by držel soubory, které se mají vyměnit
        self.reset_projects().await;
        let hub = self.me();
        tokio::spawn(async move {
            let report = |p: &Progress| {
                if let Some(h) = hub.upgrade()
                    && let Ok(mut s) = h.module_job.progress.lock()
                {
                    *s = Some(p.clone());
                }
            };
            let result = modules::install(&env, &id, &options, &cancel, &report).await;
            let Some(h) = hub.upgrade() else { return };
            if let Err(e) = &result {
                let stopped = cancel.load(Ordering::Relaxed);
                tracing::warn!("modul {id}: {e:#}");
                if let Ok(mut p) = h.module_job.progress.lock() {
                    let p = p.get_or_insert_default();
                    p.state = if stopped { "canceled" } else { "error" }.into();
                    p.error = (!stopped).then(|| format!("{e:#}"));
                }
            }
            // další zpráva v chatu už uvidí nové nástroje a dovednosti
            h.reset_projects().await;
            if let Ok(mut c) = h.module_job.cancel.lock() {
                *c = None;
            }
            h.audit("module.installed", json!({"module": id, "options": options, "ok": result.is_ok()})).await;
        });
        self.modules()
    }

    pub(crate) fn module_stop(&self) -> anyhow::Result<Value> {
        if let Ok(c) = self.module_job.cancel.lock()
            && let Some(c) = c.as_ref()
        {
            c.store(true, Ordering::Relaxed);
        }
        self.modules()
    }

    pub(crate) async fn module_enable(&self, id: &str, enabled: bool) -> anyhow::Result<Value> {
        self.modules_idle().await?;
        modules::set_enabled(self.env(), id, enabled).await?;
        self.reset_projects().await;
        self.audit("module.enabled", json!({"module": id, "enabled": enabled})).await;
        self.modules()
    }

    pub(crate) async fn module_remove(&self, id: &str) -> anyhow::Result<Value> {
        self.modules_idle().await?;
        self.reset_projects().await;
        modules::remove(self.env(), id).await?;
        self.module_job.id.lock().unwrap_or_else(|e| e.into_inner()).take();
        self.audit("module.removed", json!({"module": id})).await;
        self.modules()
    }
}
