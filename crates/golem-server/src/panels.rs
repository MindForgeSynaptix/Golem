//! Data pro panely desktopu (docs/12): procesy na pozadí, kontext relace, konektory, rutiny,
//! výběr složky projektu a správa relací. Vše přes zprávu `panel` na `/ws`.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use chrono::{DateTime, Local, Utc};
use golem_media::AudioKind;
use golem_store::tasks::{self, TaskSpec};
use golem_types::{ContentPart, Message, Role};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::Hub;
use crate::hub::parse_mode;
use crate::link::ChatApp;

const MAX_DIRS: usize = 2000;
const MAX_RESULT_CHARS: usize = 40_000;

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum PanelRequest {
    /// Jde použít hlas a jaké hlasy jsou k dispozici.
    Voice,
    Processes,
    StopProcess {
        id: String,
    },
    Context {
        session_id: String,
    },
    Connectors {
        project: String,
    },
    Routines,
    RoutinePreview {
        schedule: String,
    },
    RoutineSave {
        /// Bez id nová rutina.
        #[serde(default)]
        id: Option<String>,
        name: String,
        schedule: String,
        prompt: String,
        project: String,
        mode: String,
    },
    RoutineState {
        id: String,
        active: bool,
    },
    RoutineRun {
        id: String,
    },
    RoutineDelete {
        id: String,
    },
    RoutineResult {
        id: String,
    },
    Browse {
        #[serde(default)]
        path: Option<String>,
    },
    MakeDir {
        path: String,
        name: String,
    },
    RenameSession {
        session_id: String,
        title: String,
    },
    ArchiveSession {
        session_id: String,
        archived: bool,
    },
    /// Projekt zmizí ze seznamu: jeho chaty jdou do archivu, složka na disku zůstane.
    RemoveProject {
        project: String,
    },
    /// Vrátí chaty, které archivoval `RemoveProject`.
    RestoreSessions {
        session_ids: Vec<String>,
    },
    /// Větev chatu od zadání na místě `at`; `files` = vrátit i soubory do stavu před ním.
    BranchSession {
        session_id: String,
        at: usize,
        #[serde(default)]
        files: bool,
    },
    /// Soubory, které chat změnil.
    Changes {
        session_id: String,
    },
    Subagents {
        session_id: String,
    },
    Subagent {
        session: String,
    },
    Media {
        #[serde(default)]
        limit: Option<usize>,
    },
    MediaDelete {
        file: String,
    },
    Skills {
        #[serde(default)]
        project: Option<String>,
    },
    SkillDetail {
        name: String,
        #[serde(default)]
        project: Option<String>,
    },
    SkillLearn {
        name: String,
        topic: String,
        sources: Vec<String>,
    },
    SkillLearnStop,
    Evolve,
    EvolveStart {
        #[serde(default)]
        hours: Option<f64>,
    },
    EvolveStop,
    /// `act`: `approve`, `canary`, `rollback`, `dismiss`.
    EvolveAct {
        id: String,
        act: String,
    },
    Kb,
    KbSearch {
        query: String,
        #[serde(default)]
        project: Option<String>,
    },
    KbAdd {
        targets: Vec<String>,
        /// Dokumenty platí jen v tomhle projektu; jinak všude.
        #[serde(default)]
        project: Option<String>,
    },
    KbRemove {
        id: String,
    },
    Train,
    /// `act`: `data`, `run`, `eval`, `resume`.
    TrainStart {
        act: String,
        key: String,
    },
    TrainStop,
    /// `act`: `approve`, `archive`.
    TrainAct {
        id: String,
        act: String,
    },
    SkillApprove {
        name: String,
        #[serde(default)]
        force: bool,
        #[serde(default)]
        project: Option<String>,
    },
    SkillRetire {
        name: String,
        #[serde(default)]
        project: Option<String>,
    },
    Settings,
    SettingSet {
        path: String,
        /// `null` = výchozí hodnota.
        value: Value,
    },
    Cloud,
    CloudConnect {
        provider: String,
        key: crate::settings::Secret,
    },
    CloudRefresh {
        provider: String,
    },
    CloudDisconnect {
        provider: String,
    },
    Models,
    ModelsInstall {
        ids: Vec<String>,
    },
    ModelsStop,
    ModelRemove {
        id: String,
    },
    /// Modely GGUF na Hugging Face podle názvu nebo odkazu.
    ModelSearch {
        query: String,
    },
    /// Kvantizace jednoho z nich.
    ModelQuants {
        repo: String,
    },
    /// Přidá kvantizaci do nabídky a začne ji stahovat.
    ModelAdd {
        repo: String,
        quant: String,
    },
    /// Model chatu; bez `model` lokální.
    SetModel {
        session_id: String,
        #[serde(default)]
        model: Option<String>,
    },
    /// Osobnost rozdělaného chatu.
    SetPersona {
        session_id: String,
        persona: String,
    },
    /// Vymění lokální model a hned Golema restartuje, aby se načetl.
    ModelUse {
        id: String,
    },
    /// Engine modelu: `auto` | `llama.cpp` | `strata`. Strata si předtím připraví soubory.
    ModelEngine {
        id: String,
        engine: String,
    },
    /// Smaže soubory připravené pro Stratu.
    StrataRemove {
        id: String,
    },
    /// Nastavení podle počítače: sestava, návrh a jestli se už použil.
    Tune,
    TuneApply,
    TuneUndo,
    /// Krátká zkouška rychlosti běžícího modelu.
    TuneMeasure,
    /// Obchod s moduly: nabídka a průběh instalace.
    Modules,
    ModuleInstall {
        id: String,
        #[serde(default)]
        options: Vec<String>,
    },
    ModuleStop,
    ModuleEnable {
        id: String,
        enabled: bool,
    },
    ModuleRemove {
        id: String,
    },
    /// Telegram nebo Discord: stav pro průvodce.
    Link {
        app: ChatApp,
    },
    /// Token bota; u Telegramu stačí celá zpráva od BotFathera.
    LinkConnect {
        app: ChatApp,
        token: crate::settings::Secret,
    },
    LinkPair {
        app: ChatApp,
    },
    LinkUnpair {
        app: ChatApp,
        id: String,
    },
    /// Potvrzení nebo odmítnutí člověka, který botovi stiskl Start.
    LinkAnswer {
        app: ChatApp,
        id: String,
        yes: bool,
    },
    /// Kam ukládat zálohy; bez cesty zpátky do složky Golema.
    BackupDir {
        #[serde(default)]
        path: Option<String>,
    },
    LinkDisconnect {
        app: ChatApp,
    },
    /// Aplikace v telefonu: stav, adresy a spárované telefony.
    Phone,
    PhoneEnable {
        enabled: bool,
    },
    /// Nový QR kód; `on = false` párování zruší.
    PhonePair {
        on: bool,
    },
    PhoneRevoke {
        id: String,
    },
    Restart,
    /// Panel Prohlížeč: provede zásah uživatele a vrátí obraz stránky; `quiet` = bez obrazu.
    Browser {
        #[serde(default)]
        input: Option<golem_tools::browser::Input>,
        #[serde(default)]
        quiet: bool,
    },
    /// Chtěl uživatel vidět stránku, kterou Golem právě otevřel?
    BrowserWanted,
    /// Verze Golema a co je nového (z poslední kontroly).
    Update,
    UpdateCheck,
    /// Aktualizuje Golema; ten se přitom zavře a znovu spustí.
    UpdateInstall,
}

impl Hub {
    async fn set_archived(&self, ids: &[String], archived: bool) -> anyhow::Result<()> {
        let status = if archived { "archived" } else { "open" };
        for id in ids {
            self.store().set_session_status(id, status).await?;
            // otevřená relace by při uložení vrátila starý stav
            if let Some(hs) = self.opened(id).await {
                hs.record.lock().await.status = status.into();
            }
        }
        Ok(())
    }

    async fn browser(&self, input: Option<golem_tools::browser::Input>, quiet: bool) -> anyhow::Result<Value> {
        use base64::Engine;
        let hub = self.env().browser_hub().context("prohlížeč je vypnutý, nebo chybí Chrome i Edge")?;
        if let Some(i) = input {
            hub.input(i).await.map_err(anyhow::Error::msg)?;
        }
        if quiet {
            return Ok(json!({}));
        }
        let busy = self.is_busy().await;
        let v = hub.view(busy).await;
        let mut out = serde_json::to_value(&v)?;
        out["image"] = json!(v.image.map(|i| format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(i))));
        Ok(out)
    }

    pub async fn panel(&self, r: PanelRequest) -> anyhow::Result<Value> {
        use PanelRequest::*;
        Ok(match r {
            Voice => crate::voice::status(self.env()),
            Settings => self.settings()?,
            SettingSet { path, value } => self.setting_set(&path, value).await?,
            Cloud => self.cloud(),
            CloudConnect { provider, key } => self.cloud_connect(&provider, &key).await?,
            CloudRefresh { provider } => self.cloud_refresh(&provider).await?,
            CloudDisconnect { provider } => self.cloud_disconnect(&provider).await?,
            Models => self.models()?,
            ModelsInstall { ids } => self.models_install(ids)?,
            ModelsStop => self.models_stop()?,
            ModelRemove { id } => self.model_remove(&id).await?,
            ModelSearch { query } => json!({"models": golem_app::hf::search(golem_app::hf::HOST, &query).await?}),
            ModelQuants { repo } => serde_json::to_value(golem_app::hf::detail(golem_app::hf::HOST, &self.env().root, &repo).await?)?,
            ModelAdd { repo, quant } => self.model_add(&repo, &quant).await?,
            SetPersona { session_id, persona } => self.set_persona(&session_id, &persona).await?,
            ModelUse { id } => self.model_use(&id).await?,
            ModelEngine { id, engine } => self.model_engine(&id, &engine).await?,
            StrataRemove { id } => self.strata_remove(&id).await?,
            SetModel { session_id, model } => self.set_model(&session_id, model.as_deref()).await?,
            Tune => self.tune().await?,
            TuneApply => self.tune_apply().await?,
            TuneUndo => self.tune_undo().await?,
            TuneMeasure => self.tune_measure().await?,
            Modules => self.modules()?,
            ModuleInstall { id, options } => self.module_install(id, options).await?,
            ModuleStop => self.module_stop()?,
            ModuleEnable { id, enabled } => self.module_enable(&id, enabled).await?,
            ModuleRemove { id } => self.module_remove(&id).await?,
            Link { app } => self.link_state(app).await,
            LinkConnect { app, token } => self.link_connect(app, &token).await?,
            LinkPair { app } => self.link_pair(app).await?,
            LinkUnpair { app, id } => self.link_unpair(app, &id).await?,
            LinkAnswer { app, id, yes } => self.link_answer(app, &id, yes).await?,
            BackupDir { path } => self.backup_dir(path.as_deref()).await?,
            LinkDisconnect { app } => self.link_disconnect(app).await?,
            Phone => self.phone_state().await,
            PhoneEnable { enabled } => self.phone_enable(enabled).await?,
            PhonePair { on } => self.phone_pair(on).await?,
            PhoneRevoke { id } => self.phone_revoke(&id).await?,
            Restart => self.restart().await?,
            Browser { input, quiet } => self.browser(input, quiet).await?,
            BrowserWanted => json!({"wanted": self.env().browser_hub().is_some_and(|b| b.wants_panel())}),
            Update => self.update_state(),
            UpdateCheck => self.update_check(),
            UpdateInstall => self.update_install().await?,
            Processes => self.processes().await?,
            StopProcess { id } => {
                json!({"stopped": golem_tools::shell::jobs::ShellJobs::global().stop(&id)})
            }
            Context { session_id } => self.context(&session_id).await?,
            Connectors { project } => self.connectors(&project).await?,
            Routines => self.routines().await?,
            RoutinePreview { schedule } => preview(&schedule),
            RoutineSave {
                id,
                name,
                schedule,
                prompt,
                project,
                mode,
            } => {
                self.routine_save(id, name, schedule, prompt, project, mode)
                    .await?
            }
            RoutineState { id, active } => {
                let state = if active { "active" } else { "paused" };
                self.store().set_task_state(&id, state).await?;
                self.routines().await?
            }
            RoutineRun { id } => {
                if !self.store().run_task_now(&id).await? {
                    bail!("rutina je pozastavená, nejdřív ji zapni");
                }
                self.routines().await?
            }
            RoutineDelete { id } => {
                self.store().delete_task(&id).await?;
                self.audit("task.deleted", json!({"task_id": id})).await;
                self.routines().await?
            }
            RoutineResult { id } => self.routine_result(&id).await?,
            Skills { project } => self.skills_overview(project.as_deref()).await?,
            SkillDetail { name, project } => self.skill_detail(&name, project.as_deref()).await?,
            SkillLearn {
                name,
                topic,
                sources,
            } => self.skill_learn(name, topic, sources).await?,
            SkillLearnStop => self.skill_learn_stop().await?,
            Evolve => self.evolve_overview(),
            EvolveStart { hours } => {
                self.evolve_start(hours, false)?;
                self.evolve_overview()
            }
            EvolveStop => {
                self.evolve_stop();
                self.evolve_overview()
            }
            EvolveAct { id, act } => self.evolve_act(&id, &act).await?,
            Kb => self.kb_overview().await?,
            KbSearch { query, project } => self.kb_search(&query, project.as_deref()).await?,
            KbAdd { targets, project } => self.kb_add(targets, project.as_deref()).await?,
            KbRemove { id } => self.kb_remove(&id).await?,
            Train => self.train_overview(),
            TrainStart { act, key } => self.train_start(&act, &key)?,
            TrainStop => self.train_stop(),
            TrainAct { id, act } => self.train_act(&id, &act).await?,
            SkillApprove {
                name,
                force,
                project,
            } => self.skill_approve(&name, force, project.as_deref()).await?,
            SkillRetire { name, project } => self.skill_retire(&name, project.as_deref()).await?,
            Browse { path } => browse(path.as_deref())?,
            MakeDir { path, name } => make_dir(&path, &name)?,
            RenameSession { session_id, title } => {
                let title: String = title.trim().chars().take(120).collect();
                if title.is_empty() {
                    bail!("název nesmí být prázdný");
                }
                if !self.store().rename_session(&session_id, &title).await? {
                    bail!("relace nenalezena");
                }
                // otevřená relace si metadata drží v paměti a při uložení by název vrátila
                if let Some(hs) = self.opened(&session_id).await {
                    hs.record.lock().await.title = Some(title.clone());
                }
                json!({"session_id": session_id, "title": title})
            }
            ArchiveSession {
                session_id,
                archived,
            } => {
                if archived && self.running_session().await.as_deref() == Some(&session_id) {
                    bail!("agent v této relaci právě pracuje");
                }
                let status = if archived { "archived" } else { "open" };
                if !self.store().set_session_status(&session_id, status).await? {
                    bail!("relace nenalezena");
                }
                if let Some(hs) = self.opened(&session_id).await {
                    hs.record.lock().await.status = status.into();
                }
                json!({"session_id": session_id, "archived": archived})
            }
            RemoveProject { project } => {
                let ids = self.store().project_session_ids(&project).await?;
                if self.running_session().await.is_some_and(|r| ids.contains(&r)) {
                    bail!("agent v tomto projektu právě pracuje");
                }
                self.set_archived(&ids, true).await?;
                json!({"project": project, "session_ids": ids})
            }
            RestoreSessions { session_ids } => {
                self.set_archived(&session_ids, false).await?;
                json!({"session_ids": session_ids})
            }
            BranchSession {
                session_id,
                at,
                files,
            } => self.branch_session(&session_id, at, files).await?,
            Changes { session_id } => self.session_changes(&session_id).await?,
            Subagents { session_id } => self.subagents(&session_id).await?,
            Subagent { session } => self.subagent_events(&session).await?,
            Media { limit } => {
                let dir = golem_app::media::media_dir(self.env());
                json!({"items": golem_app::media::library(&dir, limit.unwrap_or(200).min(500))})
            }
            MediaDelete { file } => {
                golem_app::media::remove(&golem_app::media::media_dir(self.env()), &file)?;
                json!({"deleted": file})
            }
        })
    }

    pub(crate) async fn skill_event(&self, kind: &str, payload: Value) {
        self.audit(kind, payload).await
    }

    pub(crate) async fn audit(&self, kind: &str, payload: Value) {
        use golem_bus::EventStore;
        let store = self.store();
        if let Err(e) = store.append(golem_types::Event::draft(kind, payload)).await {
            tracing::warn!("audit {kind}: {e}");
        }
    }

    async fn processes(&self) -> anyhow::Result<Value> {
        let shell = golem_tools::shell::jobs::ShellJobs::global().overview();
        // příkazy jsou i v evidenci úloh na pozadí → zbydou subagenti
        let agents: Vec<Value> = golem_tools::background::BackgroundTasks::global()
            .all_pending()
            .into_iter()
            .filter(|(_, id, _)| !shell.iter().any(|j| j["id"] == json!(id)))
            .map(|(session, id, label)| json!({"id": id, "session_id": session, "label": label}))
            .collect();
        Ok(json!({
            "running_session": self.running_session().await,
            "shell": shell,
            "agents": agents,
            "gpu": self.gpu().map(|g| g.status()).unwrap_or_default(),
        }))
    }

    /// Z čeho se skládá kontext relace (odhad podle znaků, přepočtený na změřený součet).
    async fn context(&self, session_id: &str) -> anyhow::Result<Value> {
        let hs = self
            .opened(session_id)
            .await
            .context("relace není otevřená")?;
        // může čekat na načtení modelu → dřív, než se relace zamkne (jinak stojí i její otevření)
        let rt = self.project_rt(&hs.project, hs.persona().as_ref(), hs.variant.as_deref(), hs.model().as_deref()).await?;
        let Ok(s) = hs.session.try_lock() else {
            // relaci drží běh; UI nechá poslední rozpad
            return Ok(json!({"busy": true}));
        };
        let schemas = rt.runtime.tools.openai_schemas();
        let tools_chars: usize = schemas.iter().map(|t| t.to_string().chars().count()).sum();
        let mut parts = message_chars(&s.messages);
        parts.insert(1, ("tools", tools_chars));
        let mut files: Vec<String> = s
            .tool_ctx
            .seen_file_hashes
            .keys()
            .map(|p| s.tool_ctx.display(p))
            .collect();
        files.sort();
        Ok(json!({
            "tokens": s.context_tokens,
            "parts": scale(&parts, s.context_tokens),
            "tool_names": rt.runtime.tools.names(),
            "messages": s.messages.iter().filter(|m| m.role != Role::System).count(),
            "compactions": s.compactions,
            "tainted": s.tainted,
            "files": files,
        }))
    }

    async fn connectors(&self, project: &str) -> anyhow::Result<Value> {
        let env = self.env();
        let project = golem_app::setup::clean_abs(Path::new(project))?;
        let flag = |path: &[&str], default: bool| {
            env.get(path).and_then(|v| v.as_bool()).unwrap_or(default)
        };
        let mut items: Vec<Value> = vec![];
        let mut add = |id: &str, name: &str, state: &str, detail: String| {
            items.push(json!({"id": id, "name": name, "state": state, "detail": detail}));
        };
        for app in ChatApp::ALL {
            let on = self.link_state(app).await["running"] == true;
            let detail = if on { "psaní s agentem a schvalování z mobilu" } else { "zapíná se v Nastavení" };
            add(app.id(), app.name(), if on { "on" } else { "off" }, detail.into());
        }
        let web = env.web_config().is_some();
        add(
            "web",
            "Web",
            if web { "on" } else { "off" },
            "hledání a čtení stránek".into(),
        );
        let images = golem_app::media::Images::from_env(env);
        let (state, detail) = match &images {
            None => ("off", "zapíná se v Nastavení".to_string()),
            Some(i) if i.engine.available() => ("on", format!("model {}", i.engine.default_model)),
            Some(_) => (
                "setup",
                "není stažený, najdeš ho v Nastavení".into(),
            ),
        };
        add("images", "Obrázky", state, detail);
        let (state, detail) = match golem_app::sounds::Sounds::from_env(env) {
            None => ("off", "zapíná se v Nastavení"),
            Some(s) => match [AudioKind::Music, AudioKind::Sfx].map(|k| s.engine.available(k)) {
                [true, true] => ("on", "skladby, písně a zvukové efekty"),
                [true, false] => ("on", "skladby a písně"),
                [false, true] => ("on", "zvukové efekty"),
                _ => ("setup", "není stažený, najdeš ho v Nastavení"),
            },
        };
        add("audio", "Hudba a zvuky", state, detail.to_string());
        let (state, detail) = match golem_app::video::from_env(env) {
            Some(_) => ("on", "rozbor a skládání videa"),
            None => ("setup", "není stažený, najdeš ho v Nastavení"),
        };
        add("video", "Video", state, detail.to_string());
        let v = crate::voice::status(env);
        let (state, detail) = match v["state"].as_str() {
            Some("on") => ("on", "diktování, hovor a čtení odpovědí".to_string()),
            Some("missing") => (
                "setup",
                "není stažený, najdeš ho v Nastavení".to_string(),
            ),
            _ => ("off", "zapíná se v Nastavení".to_string()),
        };
        add("voice", "Hlas", state, detail);
        for (id, name, key, detail) in [
            ("memory", "Paměť", "memory", "vzpomínky z předchozích chatů"),
            (
                "kb",
                "Knihovna dokumentů",
                "kb",
                "dokumenty přidané přes golem kb add",
            ),
            (
                "lsp",
                "Jazykové servery",
                "lsp",
                "definice, odkazy a chyby v kódu",
            ),
            (
                "browser",
                "Prohlížeč",
                "browser",
                "ovládání webových stránek",
            ),
            (
                "screen",
                "Ovládání počítače",
                "screen",
                "programy, které v chatu povolíš",
            ),
        ] {
            let on = flag(&[key, "enabled"], true);
            add(id, name, if on { "on" } else { "off" }, detail.into());
        }
        let mcp_on = flag(&["mcp", "enabled"], true);
        let mut mcp = vec![];
        for st in env.mcp_status(&project).into_iter().filter(|s| s.exists) {
            let file = st.file.to_string_lossy().to_string();
            if let Some(e) = &st.error {
                mcp.push(json!({"name": file, "state": "error", "detail": e}));
            }
            for (name, cfg) in &st.servers {
                let (state, detail) = match (mcp_on && cfg.enabled, st.trusted) {
                    (false, _) => ("off", ""),
                    (true, false) => ("setup", "čeká na potvrzení: golem mcp trust"),
                    (true, true) => ("on", "potvrzený"),
                };
                mcp.push(json!({"name": name, "state": state, "detail": detail, "file": file}));
            }
        }
        let skills = env.skills(&project);
        Ok(json!({
            "items": items,
            "mcp": mcp,
            "skills": skills.skills.iter()
                .map(|s| json!({"name": s.meta.name, "description": s.meta.description}))
                .collect::<Vec<_>>(),
        }))
    }

    async fn routines(&self) -> anyhow::Result<Value> {
        let list: Vec<Value> = self
            .store()
            .list_tasks()
            .await?
            .into_iter()
            .filter_map(|t| {
                let s = t.spec?;
                Some(json!({
                    "id": t.id, "name": t.name, "active": t.state == "active",
                    "schedule": s.schedule, "prompt": s.prompt, "project": s.project,
                    "mode": s.mode, "workflow": s.workflow,
                    "next_run": t.next_run, "last_run": t.last_run, "last_status": t.last_status,
                }))
            })
            .collect();
        let v = self.config(&["scheduler", "enabled"]);
        let enabled = v.and_then(|v| v.as_bool()).unwrap_or(true);
        Ok(json!({"routines": list, "scheduler": enabled}))
    }

    async fn routine_save(
        &self,
        id: Option<String>,
        name: String,
        schedule: String,
        prompt: String,
        project: String,
        mode: String,
    ) -> anyhow::Result<Value> {
        if parse_mode(&mode).is_none() {
            bail!("neznámý režim {mode}");
        }
        let project = golem_app::setup::clean_abs(Path::new(&project))?;
        if !project.is_dir() {
            bail!("složka {} neexistuje", project.display());
        }
        let name = Some(name.trim().to_string()).filter(|n| !n.is_empty());
        let store = self.store();
        let old = match &id {
            Some(id) => Some(
                store
                    .get_task(id)
                    .await?
                    .and_then(|t| t.spec)
                    .context("rutina neexistuje")?,
            ),
            None => None,
        };
        let spec = TaskSpec {
            schedule: schedule.trim().to_string(),
            prompt: prompt.trim().to_string(),
            project: project.to_string_lossy().to_string(),
            mode,
            // co se v UI nenastavuje, zůstane, jak bylo
            profile: old
                .as_ref()
                .map(|o| o.profile.clone())
                .unwrap_or_else(|| "think".into()),
            max_turns: old.as_ref().map_or(0, |o| o.max_turns),
            workflow: old.and_then(|o| o.workflow),
        };
        let payload = json!({"schedule": spec.schedule, "prompt": spec.prompt,
            "project": spec.project, "mode": spec.mode, "via": "ui"});
        let (kind, id) = match id {
            Some(id) => {
                store.update_task(&id, name, spec).await?;
                ("task.updated", id)
            }
            None => ("task.created", store.create_task(name, spec).await?.id),
        };
        let mut payload = payload;
        payload["task_id"] = json!(id);
        self.audit(kind, payload).await;
        self.routines().await
    }

    /// Text posledního výsledku (`data/tasks/<id>/…`).
    async fn routine_result(&self, id: &str) -> anyhow::Result<Value> {
        let task = self
            .store()
            .get_task(id)
            .await?
            .context("rutina neexistuje")?;
        let dir = self.env().data_dir().join("tasks").join(&task.id);
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        files.sort_by_key(|p| p.metadata().and_then(|m| m.modified()).ok());
        let Some(last) = files.last() else {
            return Ok(json!({"text": null}));
        };
        let text: String = std::fs::read_to_string(last)?
            .chars()
            .take(MAX_RESULT_CHARS)
            .collect();
        Ok(json!({"text": text, "file": last.to_string_lossy()}))
    }
}

/// Nejbližší termíny výrazu, nebo proč neplatí.
fn preview(schedule: &str) -> Value {
    let mut at = Local::now();
    let mut next: Vec<DateTime<Utc>> = vec![];
    for _ in 0..3 {
        match tasks::next_after(schedule, at) {
            Ok(t) => {
                next.push(t);
                at = t.with_timezone(&Local);
            }
            Err(e) if next.is_empty() => return json!({"invalid": e}),
            Err(_) => break,
        }
    }
    json!({"next": next})
}

/// Znaky podle druhu obsahu; pořadí odpovídá pořadí v kontextu.
fn message_chars(messages: &[Message]) -> Vec<(&'static str, usize)> {
    let (mut system, mut user, mut answer, mut thinking, mut calls) = (0, 0, 0, 0, 0);
    for m in messages {
        let text: usize = m
            .content
            .iter()
            .map(|p| match p {
                ContentPart::Text { text } => text.chars().count(),
                ContentPart::BlobRef { preview, .. } => preview.chars().count(),
                // obrázek zabere řádově tisíc tokenů
                ContentPart::Image { .. } => golem_agent::IMAGE_CHARS,
            })
            .sum();
        match m.role {
            Role::System => system += text,
            Role::User => user += text,
            Role::Assistant => answer += text,
            Role::Tool => calls += text,
        }
        thinking += m.reasoning.as_ref().map_or(0, |r| r.chars().count());
        calls += m
            .tool_calls
            .iter()
            .map(|c| c.name.len() + c.arguments.to_string().chars().count())
            .sum::<usize>();
    }
    vec![
        ("system", system),
        ("user", user),
        ("answer", answer),
        ("thinking", thinking),
        ("calls", calls),
    ]
}

/// Rozdělí změřené tokeny podle znaků; bez měření odhad 3 znaky na token.
fn scale(parts: &[(&str, usize)], tokens: u32) -> Vec<Value> {
    let total: usize = parts.iter().map(|(_, c)| c).sum();
    let tokens = if tokens > 0 {
        tokens as usize
    } else {
        total / 3
    };
    parts
        .iter()
        .map(|(k, c)| json!({"kind": k, "tokens": (c * tokens).checked_div(total).unwrap_or(0)}))
        .collect()
}

/// Složky v `path`; bez cesty domovská složka. UI z toho skládá výběr projektu.
fn browse(path: Option<&str>) -> anyhow::Result<Value> {
    let dir = match path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => golem_app::setup::clean_abs(Path::new(p))?,
        None => std::env::home_dir().context("domovská složka není známá")?,
    };
    if !dir.is_dir() {
        bail!("složka {} neexistuje", dir.display());
    }
    let mut dirs: Vec<String> = std::fs::read_dir(&dir)
        .with_context(|| format!("složku {} nejde přečíst", dir.display()))?
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| !n.starts_with('.') && !n.starts_with('$'))
        .take(MAX_DIRS)
        .collect();
    dirs.sort_by_key(|n| n.to_lowercase());
    #[cfg(windows)]
    let roots: Vec<String> = ('A'..='Z')
        .map(|c| format!("{c}:\\"))
        .filter(|r| Path::new(r).is_dir())
        .collect();
    #[cfg(not(windows))]
    let roots = vec!["/".to_string()];
    Ok(json!({
        "path": dir.to_string_lossy(),
        "parent": dir.parent().map(|p| p.to_string_lossy()),
        "dirs": dirs,
        "roots": roots,
    }))
}

/// Nová složka projektu: jen jedno jméno uvnitř existující složky.
fn make_dir(path: &str, name: &str) -> anyhow::Result<Value> {
    let name = name.trim();
    let bad = |c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c);
    if name.is_empty() || name.chars().any(bad) || name.ends_with('.') || name.starts_with('.') {
        bail!("název složky nesmí obsahovat < > : \" / \\ | ? * ani začínat nebo končit tečkou");
    }
    let parent = golem_app::setup::clean_abs(Path::new(path))?;
    if !parent.is_dir() {
        bail!("složka {} neexistuje", parent.display());
    }
    let dir = parent.join(name);
    if dir.exists() {
        bail!("složka {name} už existuje");
    }
    std::fs::create_dir(&dir)
        .with_context(|| format!("složku {} nejde vytvořit", dir.display()))?;
    Ok(json!({"path": dir.to_string_lossy()}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_picker_is_contained() {
        let dir = std::env::temp_dir().join(format!("golem-pick-{}", golem_types::JobId::new()));
        std::fs::create_dir_all(dir.join("alfa")).unwrap();
        std::fs::create_dir_all(dir.join(".skryta")).unwrap();
        std::fs::write(dir.join("soubor.txt"), "x").unwrap();
        let path = dir.to_string_lossy().to_string();
        let v = browse(Some(&path)).unwrap();
        assert_eq!(v["dirs"], json!(["alfa"]), "jen složky, bez skrytých");
        for bad in ["", "..", "a/b", "a\\b", "C:", "tecka."] {
            assert!(make_dir(&path, bad).is_err(), "{bad}");
        }
        assert!(make_dir(&path, "Nový projekt").is_ok());
        assert!(make_dir(&path, "Nový projekt").is_err(), "už existuje");
        assert_eq!(
            browse(Some(&path)).unwrap()["dirs"],
            json!(["alfa", "Nový projekt"])
        );
        assert!(browse(Some(&dir.join("neni").to_string_lossy())).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Projekt odstraněný ze seznamu: chaty v archivu, složka na disku zůstane a jde to vrátit.
    #[tokio::test]
    async fn project_can_be_removed_and_returned() {
        let dir = std::env::temp_dir().join(format!("golem-projekt-{}", ulid::Ulid::new()));
        for p in ["prvni", "druhy"] {
            std::fs::create_dir_all(dir.join(p)).unwrap();
        }
        let store = std::sync::Arc::new(golem_store::SqliteStore::open(dir.join("golem.db")).await.unwrap());
        let hub = Hub::new(crate::test_env(&dir), store.clone());
        for p in ["prvni", "prvni", "druhy"] {
            let id = hub.open(&dir.join(p).to_string_lossy(), None, None).await.unwrap()["id"].as_str().unwrap().to_string();
            hub.set_mode(&id, "auto").await.unwrap();
        }
        let list = async || hub.projects().await.unwrap().iter().map(|p| (p["name"].as_str().unwrap().to_string(), p["sessions"].as_u64().unwrap())).collect::<std::collections::BTreeMap<_, _>>();
        let all = list().await;
        assert_eq!((all["prvni"], all["druhy"]), (2, 1));
        let path = hub.projects().await.unwrap().iter().find(|p| p["name"] == "prvni").unwrap()["path"].as_str().unwrap().to_string();
        let gone = hub.panel(PanelRequest::RemoveProject { project: path }).await.unwrap();
        assert_eq!(gone["session_ids"].as_array().unwrap().len(), 2);
        assert!(!list().await.contains_key("prvni") && list().await["druhy"] == 1);
        assert!(dir.join("prvni").is_dir());
        let session_ids = serde_json::from_value(gone["session_ids"].clone()).unwrap();
        hub.panel(PanelRequest::RestoreSessions { session_ids }).await.unwrap();
        assert_eq!(list().await, all);
    }

    #[test]
    fn schedule_preview() {
        let v = preview("0 7 * * 1-5");
        assert_eq!(v["next"].as_array().unwrap().len(), 3);
        assert!(preview("nesmysl")["invalid"].is_string());
    }

    #[test]
    fn context_parts_sum_to_measured_tokens() {
        let msg = |role, t: &str| Message {
            role,
            content: vec![ContentPart::Text { text: t.into() }],
            tool_calls: vec![],
            tool_call_id: None,
            reasoning: (role == Role::Assistant).then(|| "x".repeat(100)),
        };
        let parts = message_chars(&[
            msg(Role::System, &"s".repeat(300)),
            msg(Role::User, &"u".repeat(100)),
            msg(Role::Assistant, &"a".repeat(100)),
            msg(Role::Tool, &"t".repeat(400)),
        ]);
        let v = scale(&parts, 2000);
        let get = |k: &str| v.iter().find(|p| p["kind"] == k).unwrap()["tokens"].clone();
        assert_eq!(get("system"), 600);
        assert_eq!(get("thinking"), 200);
        assert_eq!(get("calls"), 800);
        assert_eq!(scale(&[("system", 0)], 0)[0]["tokens"], 0);
        assert_eq!(scale(&[("system", 300)], 0)[0]["tokens"], 100);
    }

    #[test]
    fn requests_parse() {
        let p = |s: &str| serde_json::from_str::<PanelRequest>(s);
        assert!(matches!(
            p(r#"{"op":"browse"}"#),
            Ok(PanelRequest::Browse { path: None })
        ));
        assert!(p(r#"{"op":"routine_state","id":"A","active":false}"#).is_ok());
        assert!(p(r#"{"op":"smaz_vse"}"#).is_err());
    }
}
