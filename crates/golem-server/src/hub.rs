//! Hub relací démona (docs/13 kap. 3): relace agenta pro desktop/web UI přes `/ws`.
//! Drží runtime pro každý projekt (policy, nástroje, hooky, MCP), otevřené relace a nejvýš
//! jeden běh naráz (jedno GPU, slot 0). Eventy runtime jdou busem všem klientům; schvalování
//! se ptá připojených klientů (bez klienta = zamítnuto, jako headless bez terminálu).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use async_trait::async_trait;
use golem_agent::{AgentRuntime, ApprovalRequest, Approver, ContextLimits, RunConfig, Session};
use golem_app::persona::Persona;
use golem_app::{GolemEnv, session};
use golem_bus::{EventBus, EventStore};
use golem_llm::{LlmBackend, OpenAiClient};
use golem_store::{SessionRecord, SqliteStore};
use golem_types::{ContentPart, Message, PermissionMode, Role};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex, broadcast, oneshot};

/// Agent právě pracuje v jiné relaci (jeden běh naráz); volající může počkat a zkusit znovu.
#[derive(Debug)]
pub struct HubBusy(pub String);

impl std::fmt::Display for HubBusy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "agent právě pracuje v relaci {} – počkej nebo ho zastav", self.0)
    }
}

impl std::error::Error for HubBusy {}

/// Pokyn před zprávou zadané hlasem; v chatu se nezobrazuje. Další zprávy mají krátkou verzi: každý
/// token navíc zdrží odpověď o setinu vteřiny.
const VOICE_NOTE_AGAIN: &str = "<hlas>Zase krátce, nahlas.</hlas>";
/// Pokyn k mluvené odpovědi: celý jen poprvé v chatu. O krátkou první větu si neříká, i když by
/// zazněla dřív: model pak řekl výsledek před výpočtem a počty měl 16 z 20 správně místo 20.
pub(crate) fn voice_note(messages: &[Message]) -> &'static str {
    let known = messages.iter().any(|m| {
        m.role == Role::User
            && m.content.iter().any(|p| matches!(p, ContentPart::Text { text } if text.contains(VOICE_NOTE)))
    });
    if known { VOICE_NOTE_AGAIN } else { VOICE_NOTE }
}
const VOICE_NOTE: &str = "<hlas>Uživatel mluví a odpověď poslouchá. Odpověz krátce a přirozeně, \
    jednou až třemi větami, bez odrážek, tabulek a kódu; podrobnosti nabídni. Čísla piš číslicemi. \
    Co nevíš jistě, řekni rovnou; názvy a jména si nevymýšlej.</hlas>";

/// Zprávy klienta (UI → démon).
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMsg {
    ListProjects,
    /// Znovu pozdrav a čekající schválení (aplikace se vrátila z pozadí).
    Sync,
    /// Obrázek z chatu pro telefon, který nemá přístup k `/api/image`.
    Image { hash: String },
    ListPersonas,
    /// Snímek monitoringu (GPU, RAM, model, statistika agenta).
    Monitor,
    /// Záloha data/ teď (výsledek přijde všem jako `backup_finished`).
    BackupNow,
    /// Panel Paměť: přehled, výpis, detail, úpravy (`req` se vrátí v odpovědi `memory`).
    Memory {
        #[serde(default)]
        req: u64,
        request: golem_app::memory::MemoryRequest,
    },
    /// Konsolidace paměti teď (výsledek přijde všem jako `memory_consolidated`).
    MemoryConsolidate {
        #[serde(default)]
        dry_run: bool,
    },
    /// Okno desktopu získalo/ztratilo fokus (systémové notifikace jen bez fokusu).
    UiFocus { focused: bool },
    ListSessions { project: String },
    /// Bez `session_id` = nová relace projektu.
    OpenSession {
        project: String,
        #[serde(default)]
        session_id: Option<String>,
        /// Persona nové relace (`config/personas/<id>.toml`); bez ní výchozí.
        #[serde(default)]
        persona: Option<String>,
        /// Cloudový model nové relace; bez něj lokální.
        #[serde(default)]
        model: Option<String>,
    },
    SendMessage {
        session_id: String,
        text: String,
        /// Zadáno hlasem: profil `voice` a krátká mluvená odpověď.
        #[serde(default)]
        voice: bool,
        /// Obrázky png/jpg (base64), které má model vidět.
        #[serde(default)]
        images: Vec<String>,
    },
    /// Uživatel ještě mluví: model si začne číst, co zatím zaznělo.
    /// Prázdný `text` = právě začal mluvit; bez `session_id` jde o první zprávu nového chatu.
    Prepare {
        #[serde(default)]
        session_id: Option<String>,
        project: String,
        #[serde(default)]
        persona: Option<String>,
        text: String,
    },
    /// Kde a s jakou osobností začne příští nový chat; model si jeho začátek přečte předem.
    NextChat {
        project: String,
        #[serde(default)]
        persona: Option<String>,
    },
    /// Panely a správa v UI (procesy, kontext, konektory, rutiny, složky); odpověď `panel`.
    Panel { req: u64, request: crate::panels::PanelRequest },
    SetMode { session_id: String, mode: String },
    Cancel { session_id: String },
    Approve { request_id: String, answer: String },
    /// Schválení plánu z režimu plan: přepne režim a pošle agentovi pokyn plán provést.
    ApprovePlan { session_id: String, mode: String },
}

/// Zprávy démona (démon → UI).
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMsg {
    Hello { version: String, running: Option<String>, language: String, default_mode: String },
    Projects { projects: Vec<Value> },
    /// Obrázek jako data URL; `null` = už není uložený.
    Image { hash: String, data: Option<String> },
    Personas { personas: Vec<Value> },
    Monitor { monitor: Value },
    BackupStarted,
    BackupFinished { ok: bool, result: Value },
    /// Odpověď na `memory` (při chybě `result.error`).
    Memory { req: u64, result: Value },
    MemoryConsolidated { ok: bool, dry_run: bool, report: Value },
    /// Odpověď na `panel` (při chybě `result.error`).
    Panel { req: u64, result: Value },
    Notification { notification: golem_app::notify::Notification },
    Sessions { project: String, sessions: Vec<Value> },
    Session { session: Value },
    Event { event: golem_types::Event },
    /// Model čte zadání nebo rozhovor: (přečteno, celkem) tokenů; `total` 0 = už nečte.
    Reading { done: u32, total: u32 },
    ApprovalRequest {
        request_id: String,
        session_id: Option<String>,
        tool: String,
        args: Value,
        reason: String,
        risk: golem_types::Risk,
    },
    ApprovalResolved { request_id: String, answer: String },
    RunStarted { session_id: String },
    RunFinished { session_id: String, outcome: Value },
    Error { message: String },
}

/// Režimy, které jde zvolit z UI (sandbox-yolo jen z příkazové řádky – vědomá volba).
pub fn parse_mode(name: &str) -> Option<PermissionMode> {
    Some(match name {
        "ask" => PermissionMode::Ask,
        "accept-edits" => PermissionMode::AcceptEdits,
        "plan" => PermissionMode::Plan,
        "auto" => PermissionMode::Auto,
        _ => return None,
    })
}

/// Klíč „povolit v této relaci“: nástroj + příkaz/cesta.
fn approval_key(req: &ApprovalRequest) -> String {
    let detail = req
        .args
        .get("command")
        .or_else(|| req.args.get("path"))
        .and_then(Value::as_str)
        .unwrap_or("");
    format!("{}|{}|{detail}", req.tool, req.scope)
}

/// Klíč runtime: (projekt, id persony, varianta, cloudový model).
type RtKey = (PathBuf, Option<String>, Option<String>, Option<String>);

/// Model chatu a jeho meze.
type ChatModel = (Arc<dyn LlmBackend>, ContextLimits);

pub(crate) struct ProjectRt {
    pub(crate) runtime: Arc<AgentRuntime>,
    /// Text `.golem/policy.toml`, se kterým runtime vznikl.
    rules: Option<String>,
}

/// Pohled na relaci během běhu (relaci drží běh): zprávy před během + eventy běhu.
#[derive(Default)]
struct LiveRun {
    messages: Value,
    context_tokens: u32,
    events: Vec<golem_types::Event>,
}

pub struct HubSession {
    pub id: String,
    pub project: PathBuf,
    persona: std::sync::Mutex<Option<Arc<Persona>>>,
    /// Zkoušená varianta sebezlepšování, se kterou chat začal.
    pub(crate) variant: Option<String>,
    /// Cloudový model chatu (`anthropic/claude-opus-5-6`); `None` = lokální.
    model: std::sync::Mutex<Option<String>>,
    live: std::sync::Mutex<Option<LiveRun>>,
    pub session: Arc<Mutex<Session>>,
    pub(crate) record: Mutex<SessionRecord>,
    mode: std::sync::Mutex<PermissionMode>,
    allowed: std::sync::Mutex<HashSet<String>>,
}

impl HubSession {
    /// Režim, jak ho zná okno.
    fn mode_name(&self) -> &'static str {
        golem_policy::mode_name(self.mode.lock().map(|m| *m).unwrap_or(PermissionMode::Ask))
    }

    fn put_mode(&self, name: &str) -> bool {
        let Some(m) = parse_mode(name) else { return false };
        if let Ok(mut g) = self.mode.lock() {
            *g = m;
        }
        true
    }

    pub(crate) fn model(&self) -> Option<String> {
        self.model.lock().ok().and_then(|m| m.clone())
    }

    /// Osobnost chatu; jde změnit i v rozdělaném chatu (`Hub::set_persona`).
    pub(crate) fn persona(&self) -> Option<Arc<Persona>> {
        self.persona.lock().ok().and_then(|p| p.clone())
    }
}

struct Running {
    session_id: String,
    task: tokio::task::JoinHandle<()>,
}

pub struct Hub {
    env: GolemEnv,
    store: Arc<SqliteStore>,
    pub bus: EventBus,
    /// Zprávy všem klientům (schvalování, začátek/konec běhu).
    pub out: broadcast::Sender<ServerMsg>,
    llm_url: String,
    llm: Mutex<Option<(Arc<OpenAiClient>, ContextLimits)>>,
    /// Připojené cloudové modely, které už některý chat použil.
    cloud: Mutex<HashMap<String, ChatModel>>,
    /// Runtime podle (projekt, persona).
    projects: Mutex<HashMap<RtKey, Arc<ProjectRt>>>,
    sessions: Mutex<HashMap<String, Arc<HubSession>>>,
    running: Mutex<Option<Running>>,
    /// Žádost o ukončení démona (`golem stop`).
    quit: tokio::sync::Notify,
    /// Po ukončení se má démon spustit znovu.
    pub(crate) restart: std::sync::atomic::AtomicBool,
    pub(crate) downloads: crate::settings::Downloads,
    pub(crate) module_job: crate::modules::Job,
    pub(crate) updating: std::sync::Mutex<crate::settings::Updating>,
    pub(crate) links: crate::link::Links,
    pub(crate) phones: crate::phone::Phones,
    /// Čekající schválení: odpověď + zpráva pro klienty připojené později.
    approvals: std::sync::Mutex<HashMap<String, (oneshot::Sender<String>, ServerMsg)>>,
    /// Relace, jejíž KV je teď ve slotu 0.
    pub(crate) slot_owner: Mutex<Option<String>>,
    clients: std::sync::atomic::AtomicUsize,
    pub(crate) monitor: golem_app::monitor::Monitor,
    notifier: Arc<golem_app::notify::Notifier>,
    started: std::time::Instant,
    /// GPU arbiter démona (docs/03 kap. 9).
    gpu: std::sync::OnceLock<golem_app::gpu::GpuArbiter>,
    /// Stav démona (`/status`): UI podle něj pozná, že se model teprve načítá.
    pub(crate) status: std::sync::OnceLock<tokio::sync::watch::Receiver<Value>>,
    pub(crate) prepare: crate::prepare::Prepare,
    /// Projekt a osobnost příštího nového chatu, jak je má vybrané okno.
    next_chat: std::sync::Mutex<Option<(PathBuf, Option<String>)>>,
    /// Začátek chatu, který model právě čte (soubor), a jak čtení přerušit.
    reading: std::sync::Mutex<Option<(String, Arc<tokio::sync::Notify>)>>,
    me: Weak<Hub>,
}

/// Čtení začátku chatu ustoupilo jinému.
#[derive(Debug)]
struct GaveWay;

impl std::fmt::Display for GaveWay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("přednost dostal jiný chat")
    }
}

impl std::error::Error for GaveWay {}

/// Kratší čtení je hned hotové, okno ho neukazuje.
const SHOW_READING_TOKENS: u32 = 1500;

/// Úklid po čtení začátku, i když ho zruší Zastavit.
struct ReadingGuard<'a>(&'a Hub);

impl Drop for ReadingGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut r) = self.0.reading.lock() {
            *r = None;
        }
        let _ = self.0.out.send(ServerMsg::Reading { done: 0, total: 0 });
    }
}

/// Po každém startu modelu (nové PID) jednou připraví začátek chatů.
/// Kolik textu model přečte při prohřátí.
const HEAT_CHARS: usize = 6000;

async fn warm_on_start(hub: Weak<Hub>, mut status: tokio::sync::watch::Receiver<Value>) {
    let mut done = Value::Null;
    loop {
        let pid = {
            let s = status.borrow_and_update();
            (s["llm"]["state"] == "ready").then(|| s["llm"]["pid"].clone())
        };
        if let Some(pid) = pid
            && !pid.is_null()
            && pid != done
        {
            done = pid;
            let Some(hub) = hub.upgrade() else { return };
            if let Err(e) = hub.warm(false).await {
                tracing::warn!("začátek chatů se nepřipravil: {e:#}");
            }
        }
        if status.changed().await.is_err() {
            return;
        }
    }
}

/// Schvalování přes připojená UI.
struct HubApprover {
    hub: Weak<Hub>,
}

#[async_trait]
impl Approver for HubApprover {
    async fn approve(&self, req: &ApprovalRequest) -> bool {
        let Some(hub) = self.hub.upgrade() else {
            return false;
        };
        hub.ask(req).await
    }
}

impl Hub {
    pub fn new(env: GolemEnv, store: Arc<SqliteStore>) -> Arc<Self> {
        let llm_url = env.llm_url(None);
        let (out, _) = broadcast::channel(1024);
        let monitor = golem_app::monitor::Monitor::new(&env, store.clone());
        let notifier = golem_app::notify::Notifier::from_env(&env);
        Self::with_notifier(env, store, notifier, monitor, llm_url, out)
    }

    /// Hub se zadaným centrem notifikací (testy).
    pub fn new_with_notifier(env: GolemEnv, store: Arc<SqliteStore>, notifier: Arc<golem_app::notify::Notifier>) -> Arc<Self> {
        let llm_url = env.llm_url(None);
        let (out, _) = broadcast::channel(1024);
        let monitor = golem_app::monitor::Monitor::new(&env, store.clone());
        Self::with_notifier(env, store, notifier, monitor, llm_url, out)
    }

    fn with_notifier(
        env: GolemEnv,
        store: Arc<SqliteStore>,
        notifier: Arc<golem_app::notify::Notifier>,
        monitor: golem_app::monitor::Monitor,
        llm_url: String,
        out: broadcast::Sender<ServerMsg>,
    ) -> Arc<Self> {
        if let Some(b) = env.browser_hub() {
            b.use_panel();
        }
        Arc::new_cyclic(|me| Hub {
            env,
            store,
            bus: EventBus::new(8192),
            out,
            llm_url,
            llm: Mutex::new(None),
            cloud: Mutex::new(HashMap::new()),
            projects: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            running: Mutex::new(None),
            quit: tokio::sync::Notify::new(),
            restart: Default::default(),
            downloads: Default::default(),
            module_job: Default::default(),
            updating: Default::default(),
            links: Default::default(),
            phones: Default::default(),
            approvals: std::sync::Mutex::new(HashMap::new()),
            slot_owner: Mutex::new(None),
            clients: std::sync::atomic::AtomicUsize::new(0),
            monitor,
            notifier,
            started: std::time::Instant::now(),
            gpu: Default::default(),
            status: Default::default(),
            prepare: Default::default(),
            next_chat: Default::default(),
            reading: Default::default(),
            me: me.clone(),
        })
    }

    pub(crate) fn me(&self) -> std::sync::Weak<Hub> {
        self.me.clone()
    }

    pub fn env(&self) -> &GolemEnv {
        &self.env
    }

    pub fn set_status(&self, status: tokio::sync::watch::Receiver<Value>) {
        let _ = self.status.set(status.clone());
        if self.warm_prompt() {
            tokio::spawn(warm_on_start(self.me.clone(), status));
        }
    }

    /// Soubor se stavem modelu po přečtení začátku chatu. Jiné pokyny, nástroje nebo nastavení
    /// modelu = jiný soubor.
    fn prefix_file(&self, system: &Message, tools: &[Value]) -> String {
        let model = self.env.get(&["llm", "main"]).map(|m| m.to_string()).unwrap_or_default();
        let text = json!([system, tools, model]).to_string();
        format!("{}{}.bin", golem_app::kvslots::PREFIX, &blake3::hash(text.as_bytes()).to_hex()[..16])
    }

    /// Uvolní slot 0, když v něm model čte začátek jiného chatu než `need`.
    pub(crate) fn yield_slot(&self, need: Option<&str>) {
        if let Ok(r) = self.reading.lock()
            && let Some((file, stop)) = &*r
            && Some(file.as_str()) != need
        {
            stop.notify_one();
        }
    }

    /// Začátek, který potřebuje chat bez uloženého stavu a bez historie.
    pub(crate) fn needed_prefix(&self, saved: bool, messages: &[Message], rt: &ProjectRt) -> Option<String> {
        (!saved && messages.len() == 1).then(|| self.prefix_file(&messages[0], &rt.runtime.tools.openai_schemas()))
    }

    /// Do slotu 0 nahraje začátek chatu z disku; když tam není, nechá ho model přečíst a uloží.
    /// `true` = četl ho model (jeho váhy jsou tedy v paměti).
    async fn load_prefix(
        &self,
        llm: &OpenAiClient,
        system: &Message,
        rt: &ProjectRt,
        profile: &str,
    ) -> anyhow::Result<(String, bool)> {
        use futures::StreamExt;
        let tools = rt.runtime.tools.openai_schemas();
        let file = self.prefix_file(system, &tools);
        if llm.slot_restore(0, &file).await.is_ok() {
            return Ok((file, false));
        }
        let stop = Arc::new(tokio::sync::Notify::new());
        if let Ok(mut r) = self.reading.lock() {
            *r = Some((file.clone(), stop.clone()));
        }
        let _guard = ReadingGuard(self);
        let start = golem_agent::text_message(Role::User, ".");
        let req = golem_llm::ChatRequest {
            messages: vec![system.clone(), start],
            tools,
            profile: golem_types::ProfileName(profile.to_string()),
            slot: Some(0),
            json_schema: None,
        };
        // první kousek odpovědi = začátek je přečtený; zbytek netřeba
        let read = async { Ok::<_, golem_llm::LlmError>(llm.chat_stream(req).await?.next().await) };
        tokio::select! {
            r = read => if let Some(Err(e)) = r? {
                return Err(e.into());
            },
            _ = stop.notified() => return Err(GaveWay.into()),
        }
        llm.slot_save(0, &file).await?;
        Ok((file, true))
    }

    /// Do slotu 0 dostane KV chatu (id, uložený stav), pokud tam je něco jiného. Bez chatu jen
    /// společný začátek nových chatů.
    pub(crate) async fn claim_slot(
        &self,
        owner: &mut Option<String>,
        llm: &OpenAiClient,
        chat: Option<(&str, Option<String>)>,
        messages: &[Message],
        rt: &ProjectRt,
        profile: &str,
    ) {
        let id = chat.as_ref().map(|c| c.0.to_string());
        if owner.is_some() && *owner == id {
            return;
        }
        if let Some(file) = chat.and_then(|c| c.1) {
            let _ = llm.slot_restore(0, &file).await;
        } else if messages.len() == 1 {
            let prefix = self.prefix_file(&messages[0], &rt.runtime.tools.openai_schemas());
            if owner.as_deref() != Some(&prefix)
                && let Err(e) = self.load_prefix(llm, &messages[0], rt, profile).await
            {
                tracing::debug!("začátek chatu se nepřipravil: {e:#}");
                if e.is::<GaveWay>() {
                    *owner = None;
                    return;
                }
            }
            if id.is_none() {
                *owner = Some(prefix);
                return;
            }
        }
        *owner = id;
    }

    /// Okno si vybralo projekt nebo osobnost příštího chatu: model si jeho začátek přečte předem.
    fn choose_next_chat(&self, project: &str, persona: Option<String>) {
        let Ok(project) = golem_app::setup::clean_abs(Path::new(project)) else { return };
        let next = Some((project, persona));
        let Ok(mut now) = self.next_chat.lock() else { return };
        if *now == next {
            return;
        }
        *now = next;
        drop(now);
        // před načtením modelu stačí si volbu zapamatovat, použije ji příprava po startu
        let ready = self.status.get().is_some_and(|s| s.borrow()["llm"]["state"] == "ready");
        if let Some(hub) = self.me.upgrade().filter(|h| ready && h.warm_prompt()) {
            tokio::spawn(async move {
                if let Err(e) = hub.warm(true).await {
                    tracing::debug!("začátek chatů se nepřipravil: {e:#}");
                }
            });
        }
    }

    fn warm_prompt(&self) -> bool {
        self.env.get(&["supervisor", "warm_prompt"]).and_then(|v| v.as_bool()).unwrap_or(true)
    }

    /// Kde a s kým nejspíš začne příští chat: podle volby v okně, jinak podle posledního chatu.
    async fn next_chat(&self) -> anyhow::Result<Option<(PathBuf, Arc<Persona>)>> {
        let chosen = self.next_chat.lock().ok().and_then(|n| n.clone());
        if let Some((project, persona)) = chosen
            && project.is_dir()
            && let Ok(persona) = self.env.find_persona(persona.as_deref())
        {
            return Ok(Some((project, Arc::new(persona))));
        }
        let personas = golem_app::setup::clean_abs(&self.env.data_dir().join("personas")).ok();
        let Some((saved, project)) = self
            .store
            .list_projects()
            .await?
            .into_iter()
            .filter_map(|(p, _, _)| golem_app::setup::clean_abs(Path::new(&p)).ok().map(|dir| (p, dir)))
            .find(|(_, p)| p.is_dir() && !personas.as_ref().is_some_and(|d| p.starts_with(d)))
        else {
            return Ok(None);
        };
        let last = self.store.last_persona(&saved).await?;
        let persona = match last.and_then(|id| self.env.find_persona(Some(&id)).ok()).filter(|p| !p.is_public()) {
            Some(p) => p,
            None => self.env.find_persona(None)?,
        };
        Ok(Some((project, Arc::new(persona))))
    }

    /// Model předem zpracuje začátek příštího chatu (pokyny a nástroje), takže první zpráva nečeká
    /// desítky vteřin na jeho přečtení. `chosen` = volbu změnilo okno, model už běží.
    async fn warm(&self, chosen: bool) -> anyhow::Result<()> {
        let Some((project, persona)) = self.next_chat().await? else {
            return Ok(());
        };
        let rt = self.project_rt(&project, Some(&persona), None, None).await?;
        let (llm, _) = self.llm().await?;
        let env = self.env.with_persona(Some((*persona).clone()));
        let opened = session::open(&env, llm.as_ref(), &project, None, "ask", None).await?;
        let need = self.needed_prefix(false, &opened.session.messages, &rt);
        if self.running.lock().await.is_none() {
            self.yield_slot(need.as_deref());
        }
        // zámek po celou dobu: zpráva, která začátek potřebuje, na přípravu počká a využije ji;
        // jiná ji přeruší (`yield_slot`)
        let mut owner = self.slot_owner.lock().await;
        if self.running.lock().await.is_some() {
            return Ok(()); // uživatel byl rychlejší
        }
        if chosen && *owner == need {
            return Ok(());
        }
        if owner.is_some() && !chosen {
            // model se vrátil po úloze na GPU; rozdělaný chat už ve slotu má
            drop(owner);
            return self.heat(&llm, &opened.session.messages[0]).await;
        }
        let started = std::time::Instant::now();
        *owner = None;
        let read = match self.load_prefix(&llm, &opened.session.messages[0], &rt, persona.profile()).await {
            Ok((file, read)) => {
                *owner = Some(file);
                read
            }
            Err(e) if e.is::<GaveWay>() => return Ok(()),
            Err(e) => return Err(e),
        };
        drop(owner);
        tracing::info!("začátek chatů je připravený ({:.1} s)", started.elapsed().as_secs_f32());
        if read || chosen {
            return Ok(()); // čtením se model načetl celý, prohřívat není co
        }
        self.heat(&llm, &opened.session.messages[0]).await
    }

    /// Obnovený začátek chatu modelu ušetří čtení, jeho váhy ale po startu ještě nejsou v paměti
    /// a první krátká zpráva by je tahala z disku (změřeno až 18 s místo 2 s). Kus textu
    /// v pomocném slotu je načte předem; slotu s chatem se nedotkne.
    async fn heat(&self, llm: &OpenAiClient, system: &Message) -> anyhow::Result<()> {
        use futures::StreamExt;
        let started = std::time::Instant::now();
        let text: String = system
            .content
            .iter()
            .filter_map(|p| if let ContentPart::Text { text } = p { Some(text.as_str()) } else { None })
            .collect();
        let part: String = text.chars().take(HEAT_CHARS).collect();
        let req = golem_llm::ChatRequest {
            messages: vec![golem_agent::text_message(Role::User, format!("Shrň česky jednou větou:\n{part}"))],
            tools: vec![],
            profile: golem_types::ProfileName("summary".into()),
            slot: Some(1),
            json_schema: None,
        };
        let mut answer = llm.chat_stream(req).await?;
        for _ in 0..20 {
            if self.running.lock().await.is_some() || answer.next().await.is_none() {
                break; // uživatel už něco chce
            }
        }
        tracing::info!("model je prohřátý ({:.1} s)", started.elapsed().as_secs_f32());
        Ok(())
    }

    pub fn set_gpu(&self, gpu: golem_app::gpu::GpuArbiter) {
        let _ = self.gpu.set(gpu);
    }

    pub fn gpu(&self) -> Option<golem_app::gpu::GpuArbiter> {
        self.gpu.get().cloned()
    }

    /// Počká na hlavní model, když ho odložil GPU arbiter.
    pub async fn wait_model(&self) -> golem_llm::GateWait {
        golem_llm::Gate::wait(&golem_app::gate::DaemonGate::from_env(&self.env)).await
    }

    /// Nejdelší čekání na GPU (`[gpu] lease_timeout_s`).
    pub fn gpu_wait_s(&self) -> u64 {
        let v = self.config(&["gpu", "lease_timeout_s"]);
        v.and_then(|v| v.as_integer()).unwrap_or(900).max(1) as u64
    }

    /// Centrum notifikací démonu.
    pub fn notifier(&self) -> Arc<golem_app::notify::Notifier> {
        self.notifier.clone()
    }

    /// Název relace (pro notifikace); nová relace ho ještě nemá.
    async fn session_title(&self, id: &str) -> Option<String> {
        let hs = self.sessions.lock().await.get(id).cloned()?;
        let title = hs.record.lock().await.title.clone();
        title.filter(|t| !t.trim().is_empty())
    }

    pub fn client_connected(&self) {
        self.clients
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn client_disconnected(&self) {
        self.clients
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// Čeká žádost ještě na odpověď?
    pub fn approval_waits(&self, request_id: &str) -> bool {
        self.approvals.lock().is_ok_and(|a| a.contains_key(request_id))
    }

    /// Režim nového chatu v okně (`[permissions] default_mode`), platí hned po změně.
    pub fn default_mode(&self) -> String {
        let c = self.env.live();
        let m = c.get("permissions").and_then(|p| p.get("default_mode")).and_then(|v| v.as_str()).unwrap_or("ask");
        if parse_mode(m).is_some() { m.into() } else { "ask".into() }
    }

    /// Čekající žádosti o schválení (pro nově připojeného klienta).
    pub fn pending_approvals(&self) -> Vec<ServerMsg> {
        self.approvals
            .lock()
            .map(|a| a.values().map(|(_, m)| m.clone()).collect())
            .unwrap_or_default()
    }

    /// Hodnota z `config/golem.toml` (např. `["api", "project"]`).
    pub fn config(&self, path: &[&str]) -> Option<toml::Value> {
        self.env.get(path).cloned()
    }

    /// Adresa llama-serveru (OpenAI API modelu).
    pub fn llm_url(&self) -> &str {
        &self.llm_url
    }

    pub fn store(&self) -> Arc<SqliteStore> {
        self.store.clone()
    }

    /// Běží teď nějaký běh agenta?
    pub async fn is_busy(&self) -> bool {
        self.running
            .lock()
            .await
            .as_ref()
            .is_some_and(|r| !r.task.is_finished())
    }

    /// Vloží do nové (prázdné) relace dosavadní konverzaci klienta (OpenAI API posílá celou
    /// historii). První zpráva uživatele dostane blok prostředí jako při `send`.
    pub async fn seed(&self, session_id: &str, history: Vec<(Role, String)>) -> anyhow::Result<()> {
        let hs = self.get(session_id).await?;
        let mut s = hs.session.lock().await;
        if s.messages.iter().any(|m| m.role != Role::System) {
            anyhow::bail!("relace {session_id} už konverzaci má");
        }
        let mut first_user = true;
        for (role, mut text) in history {
            if role == Role::User && first_user {
                first_user = false;
                text = format!(
                    "{}\n\n{text}",
                    golem_context::environment_block(&hs.project, chrono::Local::now())
                );
            }
            s.messages.push(Message {
                role,
                content: vec![ContentPart::Text { text }],
                tool_calls: vec![],
                tool_call_id: None,
                reasoning: None,
            });
        }
        Ok(())
    }

    /// Snímek monitoringu + stav démona (doba běhu, klienti, běžící relace).
    pub async fn monitor(&self) -> Value {
        let mut snap = self.monitor.snapshot().await;
        snap["daemon"] = json!({
            "uptime_s": self.started.elapsed().as_secs(),
            "clients": self.clients.load(std::sync::atomic::Ordering::SeqCst),
            "running_session": self.running_session().await,
            "pending_approvals": self.pending_approvals().len(),
        });
        if let Some(s) = self.status.get() {
            let llm = s.borrow()["llm"].clone();
            snap["llm"]["state"] = llm["state"].clone();
            snap["llm"]["reason"] = llm["reason"].clone();
        }
        snap["gpu_lease"] = self.gpu.get().map(|g| g.status()).unwrap_or_default();
        snap
    }

    /// Požádá démona o ukončení (stejně jako Ctrl+C v jeho okně).
    pub fn request_shutdown(&self) {
        self.quit.notify_one();
    }

    pub async fn shutdown_requested(&self) {
        self.quit.notified().await;
    }

    pub async fn running_session(&self) -> Option<String> {
        self.running.lock().await.as_ref().map(|r| r.session_id.clone())
    }

    /// Dotaz na schválení: všem klientům; bez klienta, po 10 min nebo bez odpovědi = ne.
    pub(crate) async fn ask(&self, req: &ApprovalRequest) -> bool {
        let session_id = self.running_session().await;
        let hs = match &session_id {
            Some(id) => self.sessions.lock().await.get(id).cloned(),
            None => None,
        };
        // veřejná persona (cizí lidé): nikoho se neptá, co by se ptalo, se zamítne
        if hs.as_ref().and_then(|h| h.persona()).is_some_and(|p| p.is_public()) {
            return false;
        }
        let key = approval_key(req);
        if let Some(hs) = &hs
            && hs.allowed.lock().map(|a| a.contains(&key)).unwrap_or(false)
        {
            return true;
        }
        if self.clients.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            return false;
        }
        let request_id = golem_types::JobId::new().to_string();
        let (tx, rx) = oneshot::channel();
        let msg = ServerMsg::ApprovalRequest {
            request_id: request_id.clone(),
            session_id: session_id.clone(),
            tool: req.tool.clone(),
            args: req.args.clone(),
            reason: req.reason.clone(),
            risk: req.risk,
        };
        if let Ok(mut a) = self.approvals.lock() {
            a.insert(request_id.clone(), (tx, msg.clone()));
        }
        let _ = self.out.send(msg);
        {
            let what = match req.args.get("command").and_then(|c| c.as_str()) {
                Some(c) => format!("{}: {}", req.tool, golem_app::notify::clip(c, 120)),
                None if !req.scope.is_empty() => golem_app::notify::clip(&req.reason, 160),
                None => req.tool.clone(),
            };
            let title = match &session_id {
                Some(id) => self.session_title(id).await.unwrap_or_default(),
                None => String::new(),
            };
            let mut n = golem_app::notify::Notification::new(
                "approval",
                "warn",
                "Čeká na schválení",
                if title.is_empty() { what } else { format!("{what} · {}", golem_app::notify::clip(&title, 60)) },
            );
            if let Some(id) = &session_id {
                n = n.in_session(id.clone());
            }
            self.notifier.notify(n);
        }
        let answer = tokio::time::timeout(Duration::from_secs(600), rx)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_else(|| "deny".into());
        if let Ok(mut a) = self.approvals.lock() {
            a.remove(&request_id);
        }
        let _ = self.out.send(ServerMsg::ApprovalResolved {
            request_id,
            answer: answer.clone(),
        });
        if answer == "session"
            && let Some(hs) = &hs
            && let Ok(mut a) = hs.allowed.lock()
        {
            a.insert(key);
        }
        answer == "once" || answer == "session"
    }

    pub(crate) fn answer(&self, request_id: &str, answer: &str) -> Result<(), String> {
        if !matches!(answer, "once" | "session" | "deny") {
            return Err(format!("neznámá odpověď {answer} (once, session, deny)"));
        }
        let tx = self
            .approvals
            .lock()
            .ok()
            .and_then(|mut a| a.remove(request_id))
            .ok_or("žádost o schválení už neplatí")?
            .0;
        let _ = tx.send(answer.to_string());
        Ok(())
    }

    /// Model (líně – llama-server nemusí při startu démona běžet).
    pub(crate) async fn llm(&self) -> anyhow::Result<(Arc<OpenAiClient>, ContextLimits)> {
        let mut g = self.llm.lock().await;
        if let Some((l, c)) = g.as_ref() {
            return Ok((l.clone(), c.clone()));
        }
        let profiles = ["think", "think-deep", "fast", "precise", "voice"];
        let out = self.out.clone();
        let llm = self.env.llm(&self.llm_url, &profiles).await?.with_progress(Arc::new(move |done, total| {
            if total >= SHOW_READING_TOKENS {
                let _ = out.send(ServerMsg::Reading { done, total });
            }
        }));
        let limits = self.env.context_limits(&llm).await;
        let llm = Arc::new(llm);
        *g = Some((llm.clone(), limits.clone()));
        Ok((llm, limits))
    }

    /// Model chatu: zvolený cloudový, jinak lokální.
    async fn chat_model(&self, model: Option<&str>) -> anyhow::Result<ChatModel> {
        let Some(id) = model else {
            let (llm, limits) = self.llm().await?;
            return Ok((llm, limits));
        };
        let mut g = self.cloud.lock().await;
        if let Some(m) = g.get(id) {
            return Ok(m.clone());
        }
        let m = golem_app::cloud::find(&self.env, id)?;
        let limits = self.env.cloud_limits(&m);
        let llm = golem_app::cloud::client(&self.env, m, golem_app::cloud::Purpose::Chat)?;
        g.insert(id.to_string(), (llm.clone(), limits.clone()));
        Ok((llm, limits))
    }

    /// Po změně účtů nebo nastavení cloudu a poradce: chaty si model i nástroje sestaví znovu.
    pub(crate) async fn reset_cloud(&self) {
        self.cloud.lock().await.clear();
        self.reset_projects().await;
    }

    /// Další zpráva načte nástroje, MCP servery a dovednosti znovu; servery bez běžícího agenta skončí.
    pub(crate) async fn reset_projects(&self) {
        self.projects.lock().await.clear();
    }

    /// Přepne model chatu; `None` = lokální.
    pub(crate) async fn set_model(&self, session_id: &str, model: Option<&str>) -> anyhow::Result<Value> {
        let hs = self.get(session_id).await?;
        if self.running_session().await.as_deref() == Some(session_id) {
            anyhow::bail!("Golem v tomhle chatu právě pracuje, model přepneš, až skončí");
        }
        if let Some(id) = model {
            golem_app::cloud::find(&self.env, id)?;
        }
        if hs.persona().is_some_and(|p| p.is_public()) && model.is_some() {
            anyhow::bail!("veřejná persona běží jen na lokálním modelu");
        }
        {
            let mut s = hs.session.lock().await;
            let mut record = hs.record.lock().await;
            // každý druh modelu má svoje pokyny a dovednosti; nový model stejně čte chat od začátku
            if record.state.get("model").and_then(Value::as_str) != model {
                s.set_system_prompt(self.chat_prompt(&hs, hs.persona().as_deref(), model)?);
            }
            match model {
                Some(id) => record.state["model"] = json!(id),
                None => {
                    if let Some(o) = record.state.as_object_mut() {
                        o.remove("model");
                    }
                }
            }
            let llm = self.env.llm_client(&self.llm_url, &[])?;
            session::persist(&llm, &self.store, &s, &mut record, false).await?;
        }
        if let Ok(mut m) = hs.model.lock() {
            *m = model.map(String::from);
        }
        Ok(self.view(&hs).await)
    }

    /// Systémový prompt chatu pro danou osobnost a model.
    fn chat_prompt(&self, hs: &HubSession, persona: Option<&Persona>, model: Option<&str>) -> anyhow::Result<String> {
        let mut env = self.env.with_persona(persona.cloned()).with_model(model);
        if let Some(v) = hs.variant.as_deref().and_then(|id| golem_app::evolve::find(&env, id).ok()) {
            env = v.env(&env)?;
        }
        env.system_prompt(&hs.project, "ask")
    }

    /// Změní osobnost rozdělaného chatu: pokyny, nástroje a hlas platí od další zprávy, historie zůstává.
    pub(crate) async fn set_persona(&self, session_id: &str, id: &str) -> anyhow::Result<Value> {
        let hs = self.get(session_id).await?;
        if self.running_session().await.as_deref() == Some(session_id) {
            anyhow::bail!("Golem v tomhle chatu právě pracuje, osobnost přepneš, až skončí");
        }
        // rozhovor s cizím člověkem nesmí dostat osobnost s přístupem k souborům a příkazům
        let strangers = golem_app::setup::clean_abs(&self.env.data_dir().join("personas"));
        if strangers.is_ok_and(|d| hs.project.starts_with(d)) {
            anyhow::bail!("v rozhovoru s cizími lidmi se osobnost přepnout nedá");
        }
        let persona = self.env.find_persona(Some(id))?;
        let model = hs.model();
        if persona.is_public() && model.is_some() {
            anyhow::bail!("{} běží jen na lokálním modelu, nejdřív ho v chatu vyber", persona.name);
        }
        if hs.persona().is_none_or(|p| p.id != persona.id) {
            let mut s = hs.session.lock().await;
            let mut record = hs.record.lock().await;
            s.set_system_prompt(self.chat_prompt(&hs, Some(&persona), model.as_deref())?);
            s.persona = Some(persona.id.clone());
            let llm = self.env.llm_client(&self.llm_url, &[])?;
            session::persist(&llm, &self.store, &s, &mut record, false).await?;
            if let Ok(mut p) = hs.persona.lock() {
                *p = Some(Arc::new(persona));
            }
        }
        Ok(self.view(&hs).await)
    }

    pub(crate) async fn project_rt(
        &self,
        project: &Path,
        persona: Option<&Arc<Persona>>,
        variant: Option<&str>,
        model: Option<&str>,
    ) -> anyhow::Result<Arc<ProjectRt>> {
        // skončená varianta už pro chat neplatí, dál jede s běžným nastavením
        let layer = variant.and_then(|id| golem_app::evolve::canary(&self.env).filter(|v| v.id == id));
        let key = (project.to_path_buf(), persona.map(|p| p.id.clone()), layer.as_ref().map(|v| v.id.clone()), model.map(String::from));
        // změna `.golem/policy.toml` platí od další zprávy, ne až po restartu
        let rules = golem_policy::project::read(project).map_err(anyhow::Error::msg)?;
        if let Some(p) = self.projects.lock().await.get(&key).filter(|p| p.rules == rules) {
            return Ok(p.clone());
        }
        let (llm, limits) = self.chat_model(model).await?;
        let mut env = self.env.with_persona(persona.map(|p| (**p).clone())).with_model(model);
        if let Some(v) = &layer {
            env = v.env(&env)?;
        }
        for w in env.connect_mcp(project).await {
            tracing::warn!("{w}");
        }
        let event_store: Arc<dyn EventStore> = self.store.clone();
        let mut runtime = env.runtime(
            project,
            llm,
            Arc::new(HubApprover {
                hub: self.me.clone(),
            }),
            Some(event_store),
            self.bus.clone(),
            &limits,
        )?;
        if !persona.is_some_and(|p| p.is_public()) && env.persona_allows(golem_app::setup_tool::TOOL) {
            runtime.tools.add(Arc::new(golem_app::setup_tool::SetupTool::new(&env)));
        }
        for w in &runtime.hooks.warnings {
            tracing::warn!("{w}");
        }
        let p = Arc::new(ProjectRt {
            runtime: Arc::new(runtime),
            rules,
        });
        self.projects.lock().await.insert(key, p.clone());
        Ok(p)
    }

    /// Persony pro UI (výběr u nové relace).
    pub fn personas(&self) -> Vec<Value> {
        let (all, warnings) = self.env.personas();
        for w in warnings {
            tracing::warn!("{w}");
        }
        let default = self.env.find_persona(None).map(|p| p.id).unwrap_or_default();
        all.iter()
            .map(|p| {
                let mut v = p.summary();
                v["default"] = (p.id == default).into();
                v
            })
            .collect()
    }

    pub fn find_persona(&self, id: Option<&str>) -> anyhow::Result<Persona> {
        self.env.find_persona(id)
    }

    /// Pracovní složka veřejné persony (`data/personas/<id>/workspace`).
    pub fn persona_workspace(&self, id: &str) -> anyhow::Result<PathBuf> {
        self.env.persona_workspace(id)
    }

    pub async fn projects(&self) -> anyhow::Result<Vec<Value>> {
        let personas_dir = golem_app::setup::clean_abs(&self.env.data_dir().join("personas")).ok();
        Ok(self
            .store
            .list_projects()
            .await?
            .into_iter()
            .map(|(path, n, last)| {
                // pracovní složka veřejné persony (data/personas/<id>/workspace) – rozhovory s cizími
                let persona = personas_dir.as_ref().and_then(|d| {
                    Path::new(&path)
                        .strip_prefix(d)
                        .ok()
                        .and_then(|r| r.components().next())
                        .map(|c| c.as_os_str().to_string_lossy().to_string())
                });
                let name = match &persona {
                    Some(id) => format!("persona {id} (veřejné rozhovory)"),
                    None => Path::new(&path)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| path.clone()),
                };
                json!({"path": path, "name": name, "sessions": n, "updated_at": last})
            })
            .collect())
    }

    /// Pracoval už Golem v téhle složce?
    pub(crate) async fn knows_project(&self, project: &str) -> bool {
        let Ok(dir) = golem_app::setup::clean_abs(Path::new(project)) else { return false };
        let known = self.store.list_projects().await.unwrap_or_default();
        known.iter().any(|(p, _, _)| golem_app::setup::clean_abs(Path::new(p)).is_ok_and(|k| k == dir))
    }

    pub async fn sessions(&self, project: &str) -> anyhow::Result<Vec<Value>> {
        // stejný tvar cesty jako při ukládání (C:\… s normalizovanými lomítky); smazaná složka
        // není chyba, její chaty zůstávají pod uloženou cestou
        let project = golem_app::setup::clean_abs(Path::new(project)).unwrap_or_else(|_| project.replace('/', "\\").into());
        Ok(self
            .store
            .list_sessions(&project.to_string_lossy(), 100)
            .await?
            .into_iter()
            .map(|s| {
                json!({"id": s.id, "title": s.title, "updated_at": s.updated_at,
                       "parent_id": s.parent_id, "branch_turn": s.branch_turn,
                       "turns": s.user_messages})
            })
            .collect())
    }

    /// Otevře (načte nebo založí) relaci; vrací její pohled pro UI.
    pub async fn open(
        &self,
        project: &str,
        session_id: Option<&str>,
        persona: Option<&str>,
    ) -> anyhow::Result<Value> {
        let project = golem_app::setup::clean_abs(Path::new(project))?;
        if !project.is_dir() {
            anyhow::bail!("projekt {} neexistuje", project.display());
        }
        if let Some(id) = session_id {
            // bez zámku mapy relací během skládání pohledu
            let open = self.sessions.lock().await.get(id).cloned();
            if let Some(hs) = open {
                return Ok(self.view(&hs).await);
            }
        }
        // jen čtení uložených dat: historie jde otevřít i bez běžícího modelu
        let llm = self.env.llm_client(&self.llm_url, &[])?;
        let mut resumed = match session_id {
            Some(id) => Some(
                session::find_resumed(&self.store, Some(id), Some(&project))
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("relace {id} nenalezena"))?,
            ),
            None => None,
        };
        if let Some((rec, _)) = &resumed
            && Path::new(&rec.project) != project
        {
            anyhow::bail!("relace patří jinému projektu");
        }
        // persona: uložená relace má svou, nová zvolenou (jinak výchozí)
        let persona_id = match &resumed {
            Some((rec, _)) => rec.state.get("persona").and_then(Value::as_str).map(str::to_string),
            None => Some(self.env.find_persona(persona)?.id),
        };
        let persona = match &persona_id {
            Some(id) => Some(Arc::new(self.env.find_persona(Some(id))?)),
            None => None,
        };
        // KV slot obnoví až běh: slot 0 může mít jiná relace, která zrovna pracuje
        let kv_slot_file = resumed.as_mut().and_then(|(rec, _)| rec.kv_slot_file.take());
        let mut env = self.env.with_persona(persona.as_ref().map(|p| (**p).clone()));
        // část nových chatů zkouší navrženou změnu (docs/07); veřejné persony nikdy
        let variant = match &resumed {
            Some((rec, _)) => rec.state.get("variant").and_then(Value::as_str).map(str::to_string),
            None if persona.as_ref().is_some_and(|p| p.is_public()) => None,
            None => golem_app::evolve::canary_for_new_chat(&self.env).map(|v| v.id),
        };
        if resumed.is_none() && let Some(id) = &variant {
            env = golem_app::evolve::find(&env, id)?.env(&env)?;
        }
        let opened = session::open(&env, &llm, &project, resumed, "ask", None).await?;
        let id = opened.session.id.to_string();
        let mut record = opened.record;
        record.kv_slot_file = kv_slot_file;
        if let Some(id) = &variant {
            record.state["variant"] = json!(id);
        }
        if !opened.resumed {
            // nová relace se uloží hned (objeví se v seznamu)
            session::persist(&llm, &self.store, &opened.session, &mut record, false).await?;
        }
        let mode = record.state.get("mode").and_then(Value::as_str).map(String::from);
        let hs = Arc::new(HubSession {
            id: id.clone(),
            project,
            persona: std::sync::Mutex::new(persona),
            variant,
            model: std::sync::Mutex::new(record.state.get("model").and_then(Value::as_str).map(String::from)),
            live: std::sync::Mutex::new(None),
            session: Arc::new(Mutex::new(opened.session)),
            record: Mutex::new(record),
            mode: std::sync::Mutex::new(PermissionMode::Ask),
            allowed: std::sync::Mutex::new(HashSet::new()),
        });
        // chat po restartu pokračuje v režimu, ve kterém byl
        if let Some(m) = mode {
            hs.put_mode(&m);
        }
        self.sessions.lock().await.insert(id, hs.clone());
        Ok(self.view(&hs).await)
    }

    async fn view(&self, hs: &HubSession) -> Value {
        let running = self.running_session().await;
        // zámek drží i ten, kdo čeká na načtení modelu – pohled relace na to čekat nesmí
        let model = hs.model();
        let cloud = model.as_deref().and_then(|id| golem_app::cloud::find(&self.env, id).ok());
        let ctx_size = cloud.as_ref().and_then(|m| self.env.cloud_limits(m).ctx_size).or_else(|| self.llm.try_lock().ok().and_then(|l| l.as_ref().and_then(|(_, l)| l.ctx_size)).or_else(|| {
            let n = self.env.get(&["llm", "main", "ctx_size"])?.as_integer()?;
            u32::try_from(n).ok()
        }));
        let mode = hs.mode_name();
        // běžící relaci drží běh → stav z doby před během + jeho dosavadní eventy
        let (messages, context_tokens, live_events) = match hs.session.try_lock() {
            Ok(s) => (crate::branches::session_messages(&s), s.context_tokens, Value::Null),
            Err(_) => match hs.live.lock().ok().and_then(|l| {
                l.as_ref()
                    .map(|l| (l.messages.clone(), l.context_tokens, json!(l.events)))
            }) {
                Some(v) => v,
                None => {
                    let s = hs.session.lock().await;
                    (crate::branches::session_messages(&s), s.context_tokens, Value::Null)
                }
            },
        };
        let (title, parent_id) = match hs.record.try_lock() {
            Ok(r) => (r.title.clone(), r.parent_id.clone()),
            Err(_) => (None, None),
        };
        json!({
            "id": hs.id,
            "project": hs.project.to_string_lossy(),
            "persona": hs.persona().map(|p| json!({
                "id": p.id, "name": p.name, "public": p.is_public(),
                "default": self.env.find_persona(None).is_ok_and(|d| d.id == p.id),
            })),
            "title": title,
            "parent_id": parent_id,
            "mode": mode,
            "running": running.as_deref() == Some(hs.id.as_str()),
            "context_tokens": context_tokens,
            "ctx_size": ctx_size,
            "model": model,
            "messages": messages,
            "live_events": live_events,
        })
    }

    pub async fn set_mode(&self, session_id: &str, mode: &str) -> anyhow::Result<Value> {
        let hs = self.get(session_id).await?;
        let before = hs.mode_name();
        if !hs.put_mode(mode) {
            anyhow::bail!("režim {mode} z UI nejde (ask, accept-edits, plan, auto)");
        }
        if before != hs.mode_name() {
            // běžící chat se uloží na konci běhu
            let s = hs.session.try_lock();
            let mut record = hs.record.lock().await;
            record.state["mode"] = json!(hs.mode_name());
            if let Ok(s) = s {
                let llm = self.env.llm_client(&self.llm_url, &[])?;
                session::persist(&llm, &self.store, &s, &mut record, false).await?;
            }
        }
        Ok(self.view(&hs).await)
    }

    /// Relace otevřená v tomto procesu.
    pub(crate) async fn opened(&self, session_id: &str) -> Option<Arc<HubSession>> {
        self.sessions.lock().await.get(session_id).cloned()
    }

    async fn get(&self, session_id: &str) -> anyhow::Result<Arc<HubSession>> {
        self.sessions
            .lock()
            .await
            .get(session_id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("relace {session_id} není otevřená (open_session)"))
    }

    /// Spustí běh agenta na pozadí; průběh jde busem, konec jako `RunFinished`.
    pub async fn send(&self, session_id: &str, text: &str) -> anyhow::Result<()> {
        self.start(session_id, text, false, vec![]).await
    }

    /// Přiložené obrázky (base64) → bloby. Typ se pozná podle obsahu, ne podle tvrzení klienta.
    fn store_images(&self, images: &[String], cloud: bool) -> anyhow::Result<Vec<ContentPart>> {
        use base64::Engine;
        if images.is_empty() {
            return Ok(vec![]);
        }
        if images.len() > 6 {
            anyhow::bail!("najednou jde přiložit nejvýš 6 obrázků");
        }
        if !cloud && !self.env.vision() {
            anyhow::bail!("tento model obrázky nevidí (chybí [llm.main] mmproj)");
        }
        let store = golem_store::BlobStore::new(self.env.data_dir().join("blobs"))?;
        images
            .iter()
            .map(|b64| {
                // obrázek ze starší zprávy (úprava, zkusit znovu) už uložený je
                let bytes = if b64.starts_with("b3:") {
                    store.get(b64).map_err(|_| anyhow::anyhow!("obrázek už není uložený"))?
                } else {
                    base64::engine::general_purpose::STANDARD
                        .decode(b64)
                        .map_err(|_| anyhow::anyhow!("obrázek se nepodařilo přečíst"))?
                };
                let mime = golem_tools::fs::image_mime(&bytes)
                    .ok_or_else(|| anyhow::anyhow!("jde přiložit jen obrázek PNG nebo JPG"))?;
                if bytes.len() > golem_tools::fs::MAX_IMAGE_BYTES {
                    anyhow::bail!("obrázek je větší než 10 MB");
                }
                Ok(ContentPart::Image { blob: store.put(&bytes)?, mime: mime.into() })
            })
            .collect()
    }

    /// Zpráva od uživatele z okna nebo jeho telefonu. `voice` = přišla hlasem a odpověď se bude číst nahlas.
    pub async fn send_with(
        &self,
        session_id: &str,
        text: &str,
        voice: bool,
        images: Vec<ContentPart>,
    ) -> anyhow::Result<()> {
        self.start(session_id, text, voice, images).await
    }

    async fn start(
        &self,
        session_id: &str,
        text: &str,
        voice: bool,
        images: Vec<ContentPart>,
    ) -> anyhow::Result<()> {
        let text = if text.trim().is_empty() && !images.is_empty() { "Co je na obrázku?" } else { text };
        if text.trim().is_empty() {
            anyhow::bail!("prázdná zpráva");
        }
        let hs = self.get(session_id).await?;
        let model = hs.model();
        if model.is_none() && self.status.get().is_some_and(|s| s.borrow()["llm"]["state"] == "missing") {
            anyhow::bail!("lokální model není stažený; stáhni ho v Nastavení, Lokální modely, nebo vyber cloudový");
        }
        let persona = hs.persona();
        let rt = self
            .project_rt(&hs.project, persona.as_ref(), hs.variant.as_deref(), model.as_deref())
            .await?;
        let (llm, limits) = self.chat_model(model.as_deref()).await?;
        // sloty a uložené stavy se týkají jen lokálního modelu
        let local = match &model {
            None => Some(self.llm().await?.0),
            Some(_) => None,
        };
        let mut running = self.running.lock().await;
        if let Some(r) = running.as_ref()
            && !r.task.is_finished()
        {
            return Err(anyhow::Error::new(HubBusy(r.session_id.clone())));
        }
        let mode = hs.mode.lock().map(|m| *m).unwrap_or(PermissionMode::Ask);
        let cfg = RunConfig {
            mode,
            max_turns: persona.as_ref().map(|p| p.max_turns()).unwrap_or(0),
            profile: persona
                .as_ref()
                .filter(|_| !voice)
                .map(|p| p.profile().to_string())
                .unwrap_or_else(|| if voice { "voice" } else { "think" }.into()),
            parallel_readonly_tools: false,
            context: limits,
        };
        let model = hs.model.lock().ok().and_then(|m| m.clone());
        let skills = self.env.with_model(model.as_deref()).skills(&hs.project);
        let at = self.prepare.sent(&hs.id, &hs.project).filter(|_| voice).unwrap_or_else(chrono::Local::now);
        let (mut user, _) = golem_app::setup::with_skill_mentions(&skills, text);
        // zkrácené adresy, ať se dá přiložený obrázek použít v nástrojích (`edit` v image_generate)
        let names: Vec<&str> = images.iter().filter_map(golem_agent::image_blob).filter_map(|b| b.get(..19)).collect();
        if !names.is_empty() {
            user.push_str(&format!("\n\n<obrázky>Přiložené obrázky mají adresy {}.</obrázky>", names.join(", ")));
        }
        {
            let mut s = hs.session.lock().await;
            s.attachments = images;
            // hlas má jazyk daný přepisem řeči
            let language = persona.as_ref().and_then(|p| p.language.clone()).unwrap_or_else(|| self.language());
            if !voice && let Some(note) = golem_context::language_note(text, &language) {
                user = format!("{note}\n\n{user}");
            }
            user = crate::prepare::message(&s.messages, &hs.project, at, voice, &user);
            if let Ok(mut l) = hs.live.lock() {
                *l = Some(LiveRun {
                    messages: crate::branches::session_messages(&s),
                    context_tokens: s.context_tokens,
                    events: Vec::new(),
                });
            }
        }
        // eventy běhu pro klienty, kteří relaci otevřou až během něj
        let collector = {
            let mut rx = self.bus.subscribe();
            let hs = hs.clone();
            tokio::spawn(async move {
                while let Ok(ev) = rx.recv().await {
                    if hs.live.lock().map(|l| l.is_none()).unwrap_or(true) {
                        break; // běh skončil nebo byl zastaven
                    }
                    if ev.session_id.as_ref().map(|s| s.0.as_str()) == Some(hs.id.as_str())
                        && let Ok(mut l) = hs.live.lock()
                        && let Some(l) = l.as_mut()
                    {
                        // souvislé delty textu/přemýšlení sloučit do jedné (paměť)
                        if ev.kind.ends_with(".delta")
                            && let Some(last) = l.events.last_mut()
                            && last.kind == ev.kind
                            && last.agent_id == ev.agent_id
                            && let (Some(a), Some(b)) =
                                (last.payload["text"].as_str(), ev.payload["text"].as_str())
                        {
                            last.payload["text"] = Value::String(format!("{a}{b}"));
                            continue;
                        }
                        l.events.push(ev);
                    }
                }
            })
        };
        let hub = self.me.upgrade().ok_or_else(|| anyhow::anyhow!("hub končí"))?;
        let id = session_id.to_string();
        // název hned, ne až po běhu (seznam chatů)
        {
            let mut record = hs.record.lock().await;
            if record.title.is_none() {
                let title = session::title_from(&golem_agent::user_prompt_text(text));
                if !title.trim().is_empty() && self.store.rename_session(&id, &title).await.unwrap_or(false) {
                    record.title = Some(title);
                }
            }
        }
        let _ = self.out.send(ServerMsg::RunStarted {
            session_id: id.clone(),
        });
        let task = tokio::spawn(async move {
            let mut s = hs.session.lock().await;
            // KV relace do slotu 0, pokud tam je jiná
            if let Some(llm) = &local {
                let file = hs.record.lock().await.kv_slot_file.clone();
                hub.yield_slot(hub.needed_prefix(file.is_some(), &s.messages, &rt).as_deref());
                let mut owner = hub.slot_owner.lock().await;
                hub.claim_slot(&mut owner, llm, Some((&id, file)), &s.messages, &rt, &cfg.profile).await;
            }
            let out = rt.runtime.run(&mut s, &user, &cfg).await;
            collector.abort();
            if let Ok(mut l) = hs.live.lock() {
                *l = None;
            }
            let mut record = hs.record.lock().await;
            if let Err(e) = session::persist(llm.as_ref(), &hub.store, &s, &mut record, local.is_some()).await {
                tracing::warn!("relaci {id} se nepodařilo uložit: {e}");
            }
            drop(record);
            drop(s);
            // běh uvolnit dřív, než se to klienti dozví (jinak pohled relace ukáže „běží“)
            hub.running.lock().await.take_if(|r| r.session_id == id);
            let plan_ready = golem_agent::plan::plan_ready(cfg.mode, &out);
            let completed = matches!(out.stop, golem_agent::StopReason::Completed);
            // jen práce s nástroji; odpověď na otázku nic o postupu neříká
            if out.tool_calls > 0 && !hs.persona().is_some_and(|p| p.is_public()) {
                hub.count_canary(hs.variant.as_deref(), completed && out.tool_errors < 3).await;
            }
            if out.elapsed_s as f64 >= hub.notifier.cfg.min_run_s || !completed || plan_ready {
                let title = hub.session_title(&id).await;
                let (head, level) = if plan_ready {
                    ("Plán je připravený ke schválení", "info")
                } else if completed {
                    ("Agent dokončil úlohu", "info")
                } else {
                    ("Agent skončil předčasně", "warn")
                };
                let text = golem_app::notify::clip(if out.final_text.trim().is_empty() { "(bez odpovědi)" } else { &out.final_text }, 200);
                let body = match title {
                    Some(t) => format!("{} – {text}", golem_app::notify::clip(&t, 60)),
                    None => text,
                };
                hub.notifier.notify(golem_app::notify::Notification::new("run.finished", level, head, body).in_session(id.clone()));
            }
            let _ = hub.out.send(ServerMsg::RunFinished {
                session_id: id.clone(),
                outcome: json!({
                    "stop": format!("{:?}", out.stop), "turns": out.turns,
                    "tool_calls": out.tool_calls, "tool_errors": out.tool_errors,
                    "elapsed_s": out.elapsed_s, "usage": out.usage,
                    "final_text": out.final_text,
                    "plan_ready": plan_ready,
                }),
            });
        });
        *running = Some(Running {
            session_id: session_id.to_string(),
            task,
        });
        Ok(())
    }

    /// Zastaví běh (Esc v UI): zahodí ho, doplní výsledky nedokončených volání, uloží relaci.
    pub async fn cancel(&self, session_id: &str) -> anyhow::Result<()> {
        let mut running = self.running.lock().await;
        let Some(r) = running.take_if(|r| r.session_id == session_id) else {
            anyhow::bail!("v relaci {session_id} nic neběží");
        };
        r.task.abort();
        let _ = r.task.await;
        let hs = self.get(session_id).await?;
        if let Ok(mut l) = hs.live.lock() {
            *l = None;
        }
        // žádosti o schválení zastaveného běhu už neplatí
        let stale: Vec<String> = self
            .approvals
            .lock()
            .map(|mut a| {
                let ids: Vec<String> = a
                    .iter()
                    .filter(|(_, (_, m))| matches!(m, ServerMsg::ApprovalRequest { session_id: Some(s), .. } if s == session_id))
                    .map(|(k, _)| k.clone())
                    .collect();
                for k in &ids {
                    a.remove(k);
                }
                ids
            })
            .unwrap_or_default();
        for request_id in stale {
            let _ = self.out.send(ServerMsg::ApprovalResolved {
                request_id,
                answer: "deny".into(),
            });
        }
        let mut s = hs.session.lock().await;
        s.close_dangling_tool_calls();
        if let Ok(llm) = self.env.llm_client(&self.llm_url, &[]) {
            let mut record = hs.record.lock().await;
            let _ = session::persist(&llm, &self.store, &s, &mut record, false).await;
        }
        let _ = self.out.send(ServerMsg::RunFinished {
            session_id: session_id.to_string(),
            outcome: json!({"stop": "Cancelled"}),
        });
        Ok(())
    }

    /// Obslouží jednu zprávu klienta; vrací odpověď pro něj (nebo chybu).
    pub async fn handle(&self, msg: ClientMsg) -> Option<ServerMsg> {
        let r: anyhow::Result<Option<ServerMsg>> = async {
            Ok(match msg {
                ClientMsg::ListProjects => Some(ServerMsg::Projects {
                    projects: self.projects().await?,
                }),
                ClientMsg::ListSessions { project } => Some(ServerMsg::Sessions {
                    sessions: self.sessions(&project).await?,
                    project,
                }),
                ClientMsg::ListPersonas => Some(ServerMsg::Personas {
                    personas: self.personas(),
                }),
                ClientMsg::Monitor => Some(ServerMsg::Monitor {
                    monitor: self.monitor().await,
                }),
                // fokus a pozdrav obsluhuje spojení (`talk` v lib.rs), sem se nedostane
                ClientMsg::UiFocus { .. } | ClientMsg::Sync => None,
                ClientMsg::Image { hash } => {
                    let data = crate::media::data_url(&self.env, &hash);
                    Some(ServerMsg::Image { hash, data })
                }
                ClientMsg::Memory { req, request } => {
                    let result = match golem_app::memory::ui_request(&self.env, &self.store, request).await {
                        Ok(v) => v,
                        Err(e) => json!({"error": e.to_string()}),
                    };
                    Some(ServerMsg::Memory { req, result })
                }
                ClientMsg::Panel { req, request } => {
                    let result = match self.panel(request).await {
                        Ok(v) => v,
                        Err(e) => json!({"error": e.to_string()}),
                    };
                    Some(ServerMsg::Panel { req, result })
                }
                ClientMsg::MemoryConsolidate { dry_run } => {
                    let (env, store, out) = (self.env.clone(), self.store.clone(), self.out.clone());
                    tokio::spawn(async move {
                        let msg = match golem_app::memory::run_consolidation(&env, dry_run, Some(&store)).await {
                            Ok(r) => ServerMsg::MemoryConsolidated { ok: true, dry_run, report: serde_json::to_value(&r).unwrap_or_default() },
                            Err(e) => ServerMsg::MemoryConsolidated { ok: false, dry_run, report: json!({"error": e.to_string()}) },
                        };
                        let _ = out.send(msg);
                    });
                    None
                }
                ClientMsg::BackupNow => {
                    let cfg = golem_app::backup::BackupConfig::from_env(&self.env);
                    let (store, out) = (self.store.clone(), self.out.clone());
                    let _ = out.send(ServerMsg::BackupStarted);
                    tokio::spawn(async move {
                        let msg = match golem_app::backup::create_recorded(&cfg, &store, "ui").await {
                            Ok(r) => ServerMsg::BackupFinished { ok: true, result: serde_json::to_value(&r).unwrap_or_default() },
                            Err(e) => ServerMsg::BackupFinished { ok: false, result: json!({"error": e.to_string()}) },
                        };
                        let _ = out.send(msg);
                    });
                    None
                }
                ClientMsg::OpenSession {
                    project,
                    session_id,
                    persona,
                    model,
                } => {
                    let mut session = self
                        .open(&project, session_id.as_deref(), persona.as_deref())
                        .await?;
                    if session_id.is_none()
                        && let (Some(model), Some(id)) = (&model, session["id"].as_str())
                    {
                        session = self.set_model(id, Some(model)).await?;
                    }
                    Some(ServerMsg::Session { session })
                }
                ClientMsg::SetMode { session_id, mode } => Some(ServerMsg::Session {
                    session: self.set_mode(&session_id, &mode).await?,
                }),
                ClientMsg::SendMessage { session_id, text, voice, images } => {
                    let cloud = match self.opened(&session_id).await {
                        Some(hs) => hs.model().is_some(),
                        None => false,
                    };
                    let images = self.store_images(&images, cloud)?;
                    self.send_with(&session_id, &text, voice, images).await?;
                    None
                }
                ClientMsg::Prepare { session_id, project, persona, text } => {
                    self.prepare_soon(crate::prepare::Said { session_id, project, persona, text });
                    None
                }
                ClientMsg::NextChat { project, persona } => {
                    self.choose_next_chat(&project, persona);
                    None
                }
                ClientMsg::Cancel { session_id } => {
                    self.cancel(&session_id).await?;
                    None
                }
                ClientMsg::ApprovePlan { session_id, mode } => {
                    self.set_mode(&session_id, &mode).await?;
                    self.send(&session_id, &golem_agent::plan::approved_message(&mode))
                        .await?;
                    // pohled až po spuštění běhu (jinak by UI ukázalo „neběží“)
                    let hs = self.get(&session_id).await?;
                    Some(ServerMsg::Session {
                        session: self.view(&hs).await,
                    })
                }
                ClientMsg::Approve { request_id, answer } => {
                    self.answer(&request_id, &answer).map_err(anyhow::Error::msg)?;
                    None
                }
            })
        }
        .await;
        r.unwrap_or_else(|e| {
            Some(ServerMsg::Error {
                message: e.to_string(),
            })
        })
    }
}

/// Zprávy relace pro UI: bez systémového promptu; u uživatele text bez bloků runtime.
pub fn ui_messages(messages: &[Message]) -> Vec<Value> {
    messages
        .iter()
        .filter(|m| m.role != Role::System)
        .map(|m| {
            let text: String = m
                .content
                .iter()
                .filter_map(|p| match p {
                    ContentPart::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            let text = if m.role == Role::User {
                golem_agent::user_prompt_text(&text)
            } else {
                text
            };
            json!({
                "role": m.role,
                "text": text,
                "reasoning": m.reasoning,
                "tool_calls": m.tool_calls,
                "tool_call_id": m.tool_call_id,
                "images": m.content.iter().filter_map(golem_agent::image_blob).collect::<Vec<_>>(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Osobnost rozdělaného chatu: pokyny se vymění, historie zůstane a volba přežije restart.
    #[tokio::test]
    async fn persona_switches_in_a_running_chat() {
        let dir = std::env::temp_dir().join(format!("golem-persona-{}", ulid::Ulid::new()));
        let project = dir.join("projekt");
        std::fs::create_dir_all(&project).unwrap();
        let store = Arc::new(SqliteStore::open(dir.join("golem.db")).await.unwrap());
        let hub = Hub::new(crate::test_env(&dir), store.clone());
        let project = project.to_string_lossy().to_string();
        let v = hub.open(&project, None, Some("stoik")).await.unwrap();
        let id = v["id"].as_str().unwrap().to_string();
        let prompt = async |hub: &Hub| {
            let hs = hub.get(&id).await.unwrap();
            let s = hs.session.lock().await;
            (serde_json::to_string(&s.messages[0]).unwrap(), s.messages.len())
        };
        {
            let hs = hub.get(&id).await.unwrap();
            let mut s = hs.session.lock().await;
            let hello = serde_json::from_value(json!({"role": "user", "content": [{"type": "text", "text": "Ahoj"}]})).unwrap();
            s.messages.push(hello);
        }
        assert!(prompt(&hub).await.0.contains("stoika"));
        let v = hub.set_persona(&id, "vypravec").await.unwrap();
        assert_eq!(v["persona"]["id"], "vypravec");
        let (text, n) = prompt(&hub).await;
        assert!(!text.contains("stoika") && text.contains("Piš živě a obrazně"), "{text}");
        assert_eq!(n, 2, "historie zůstává");
        assert!(hub.set_persona(&id, "neni").await.is_err());
        assert_eq!(hub.get(&id).await.unwrap().persona().unwrap().id, "vypravec");

        // po restartu Golema
        let again = Hub::new(golem_app::GolemEnv::load_from(dir.clone()).unwrap(), store);
        let v = again.open(&project, Some(&id), None).await.unwrap();
        assert_eq!(v["persona"]["id"], "vypravec");
        assert!(prompt(&again).await.0.contains("Piš živě a obrazně"));

        // rozhovor s cizími lidmi plná oprávnění nedostane
        let public = again.persona_workspace("vypravec").unwrap();
        let v = again.open(&public.to_string_lossy(), None, Some("vypravec")).await.unwrap();
        let e = again.set_persona(v["id"].as_str().unwrap(), "golem").await.unwrap_err().to_string();
        assert!(e.contains("s cizími lidmi"), "{e}");
        assert!(again.model_use("neni").await.is_err());

        // engine se volí u modelu a jen u toho, který ho má na výběr
        let engine = |m: &Value, id: &str| m["items"].as_array().unwrap().iter().find(|i| i["id"] == id).unwrap()["engine"].clone();
        let m = again.model_engine("qwen4-ista", "llama.cpp").await.unwrap();
        assert_eq!((engine(&m, "qwen4-ista")["chosen"].as_str(), engine(&m, "qwen4-q2")), (Some("llama.cpp"), Value::Null));
        let m = again.model_engine("qwen4-ista", "auto").await.unwrap();
        assert_eq!(engine(&m, "qwen4-ista")["chosen"], "auto");
        assert!(again.model_engine("qwen4-q2", "strata").await.is_err());
        assert!(again.model_engine("qwen4-ista", "jiny").await.is_err());
        // model v dočasné složce není stažený, příprava se proto nesmí rozběhnout
        assert!(again.model_engine("qwen4-ista", "strata").await.is_err());
        assert_eq!(again.strata_remove("qwen4-ista").await.unwrap()["download"], Value::Null);
        assert!(!again.restart_requested());
    }

    /// Smazaná složka projektu není při výpisu chatů chyba – okno se ptá i na projekty,
    /// které si jen pamatuje. Otevřít chat v ní dál nejde.
    #[tokio::test]
    async fn deleted_folder_still_lists_its_chats() {
        let dir = std::env::temp_dir().join(format!("golem-smazana-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(dir.join("projekt")).unwrap();
        let project = golem_app::setup::clean_abs(&dir.join("projekt")).unwrap();
        crate::test_env(&dir);
        let store = Arc::new(SqliteStore::open(dir.join("golem.db")).await.unwrap());
        let hub = Hub::new(golem_app::GolemEnv::load_from(dir.clone()).unwrap(), store);
        let path = project.to_string_lossy().to_string();
        hub.open(&path, None, None).await.unwrap();
        std::fs::remove_dir(&project).unwrap();
        assert_eq!(hub.sessions(&path).await.unwrap().len(), 1);
        assert_eq!(hub.sessions(&path.replace('\\', "/")).await.unwrap().len(), 1);
        assert!(hub.sessions(&dir.join("nikdy").to_string_lossy()).await.unwrap().is_empty());
        assert!(hub.open(&path, None, None).await.is_err());
    }

    /// Příprava začátku chatu ustoupí jinému chatu, stejnému ne; volba okna má přednost
    /// před posledním chatem.
    #[tokio::test]
    async fn reading_gives_way_to_another_chat() {
        use axum::{Router, routing::{get, post}};
        let dir = std::env::temp_dir().join(format!("golem-cteni-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(dir.join("projekt")).unwrap();
        let project = golem_app::setup::clean_abs(&dir.join("projekt")).unwrap();
        // server, který čte donekonečna a uložené stavy nemá
        let app = Router::new()
            .route("/health", get(|| async { "ok" }))
            .route("/slots/{id}", post(|| async { axum::http::StatusCode::BAD_REQUEST }))
            .route("/v1/chat/completions", post(|| async {
                use futures::StreamExt;
                let line = "data: {\"choices\":[{\"delta\":{}}],\"prompt_progress\":{\"total\":13000,\"cache\":0,\"processed\":2048}}\n\n";
                let first = futures::stream::once(async move { Ok::<_, std::convert::Infallible>(line) });
                axum::body::Body::from_stream(first.chain(futures::stream::pending()))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await });
        crate::test_env(&dir);
        std::fs::write(dir.join("config/local.toml"), format!("[llm.main]\nport = {port}\n")).unwrap();
        let store = Arc::new(SqliteStore::open(dir.join("golem.db")).await.unwrap());
        let hub = Hub::new(golem_app::GolemEnv::load_from(dir.clone()).unwrap(), store.clone());

        assert!(hub.next_chat().await.unwrap().is_none());
        let path = project.to_string_lossy().to_string();
        hub.open(&path, None, Some("stoik")).await.unwrap();
        assert_eq!(hub.next_chat().await.unwrap().unwrap().1.id, "stoik", "osobnost posledního chatu");
        hub.choose_next_chat(&path, Some("vypravec".into()));
        let (dir_next, persona) = hub.next_chat().await.unwrap().unwrap();
        assert_eq!((dir_next, persona.id.as_str()), (project.clone(), "vypravec"));

        let told = Arc::new(tokio::sync::Notify::new());
        let tell = told.clone();
        let llm = hub.env.llm_client(&hub.llm_url, &[]).unwrap().with_progress(Arc::new(move |done, total| {
            assert_eq!((done, total), (2048, 13000));
            tell.notify_one();
        }));
        let rt = hub.project_rt(&project, Some(&persona), None, None).await.unwrap();
        let system = golem_agent::text_message(Role::System, "Jsi Golem.");
        let need = hub.needed_prefix(false, std::slice::from_ref(&system), &rt).unwrap();
        assert!(hub.needed_prefix(true, std::slice::from_ref(&system), &rt).is_none(), "uložený chat začátek nepotřebuje");
        let mut read = Box::pin(hub.load_prefix(&llm, &system, &rt, "think"));
        tokio::select! {
            _ = &mut read => panic!("čtení nemělo skončit"),
            _ = told.notified() => {}
        }
        hub.yield_slot(Some(&need));
        assert!(tokio::time::timeout(std::time::Duration::from_millis(100), &mut read).await.is_err(), "stejný začátek počká");
        hub.yield_slot(None);
        let e = tokio::time::timeout(std::time::Duration::from_secs(5), read).await.unwrap().unwrap_err();
        assert!(e.is::<GaveWay>(), "{e:#}");
        assert!(hub.reading.lock().unwrap().is_none());
    }

    #[test]
    fn protocol_roundtrip() {
        let m: ClientMsg =
            serde_json::from_str(r#"{"type":"send_message","session_id":"S","text":"ahoj"}"#)
                .unwrap();
        assert!(matches!(m, ClientMsg::SendMessage { .. }));
        let m: ClientMsg = serde_json::from_str(r#"{"type":"open_session","project":"C:/p"}"#).unwrap();
        assert!(matches!(m, ClientMsg::OpenSession { session_id: None, .. }));
        let m: ClientMsg =
            serde_json::from_str(r#"{"type":"open_session","project":"C:/p","persona":"koder"}"#).unwrap();
        assert!(matches!(m, ClientMsg::OpenSession { persona: Some(ref p), .. } if p == "koder"));
        assert!(matches!(serde_json::from_str::<ClientMsg>(r#"{"type":"list_personas"}"#).unwrap(), ClientMsg::ListPersonas));
        assert!(matches!(serde_json::from_str::<ClientMsg>(r#"{"type":"monitor"}"#).unwrap(), ClientMsg::Monitor));
        assert!(matches!(serde_json::from_str::<ClientMsg>(r#"{"type":"backup_now"}"#).unwrap(), ClientMsg::BackupNow));
        let m: ClientMsg = serde_json::from_str(r#"{"type":"memory","req":4,"request":{"op":"browse","filter":{"text":"port","status":"all"}}}"#).unwrap();
        assert!(matches!(m, ClientMsg::Memory { req: 4, request: golem_app::memory::MemoryRequest::Browse { .. } }));
        assert!(serde_json::from_str::<ClientMsg>(r#"{"type":"memory","request":{"op":"drop_all"}}"#).is_err());
        assert!(matches!(serde_json::from_str::<ClientMsg>(r#"{"type":"memory_consolidate","dry_run":true}"#).unwrap(), ClientMsg::MemoryConsolidate { dry_run: true }));
        assert!(serde_json::from_str::<ClientMsg>(r#"{"type":"rm_rf"}"#).is_err());
        let m: ClientMsg = serde_json::from_str(
            r#"{"type":"approve_plan","session_id":"S","mode":"accept-edits"}"#,
        )
        .unwrap();
        assert!(matches!(m, ClientMsg::ApprovePlan { .. }));
        let s = serde_json::to_value(ServerMsg::RunStarted {
            session_id: "S".into(),
        })
        .unwrap();
        assert_eq!(s, json!({"type": "run_started", "session_id": "S"}));
        assert_eq!(parse_mode("accept-edits"), Some(PermissionMode::AcceptEdits));
        assert_eq!(parse_mode("sandbox-yolo"), None, "z UI ne");
    }

    /// Výchozí režim nového chatu platí bez restartu a zvolený režim chatu přežije restart.
    #[tokio::test]
    async fn chat_keeps_its_mode_and_new_one_starts_in_the_default() {
        let dir = std::env::temp_dir().join(format!("golem-rezim-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(dir.join("projekt")).unwrap();
        let project = dir.join("projekt").to_string_lossy().to_string();
        let store = Arc::new(SqliteStore::open(dir.join("golem.db")).await.unwrap());
        let hub = Hub::new(crate::test_env(&dir), store.clone());
        assert_eq!(hub.default_mode(), "ask");
        for (set, now) in [("auto", "auto"), ("sandbox-yolo", "ask"), ("full", "ask")] {
            std::fs::write(dir.join("config/local.toml"), format!("[permissions]\ndefault_mode = \"{set}\"\n")).unwrap();
            assert_eq!(hub.default_mode(), now);
        }
        let id = hub.open(&project, None, None).await.unwrap()["id"].as_str().unwrap().to_string();
        assert_eq!(hub.set_mode(&id, "auto").await.unwrap()["mode"], "auto");
        assert!(hub.set_mode(&id, "full").await.is_err() && hub.set_mode(&id, "sandbox-yolo").await.is_err());
        let again = Hub::new(crate::test_env(&dir), store.clone());
        assert_eq!(again.open(&project, Some(&id), None).await.unwrap()["mode"], "auto");
        // zpřísnění taky zůstane
        assert_eq!(again.set_mode(&id, "ask").await.unwrap()["mode"], "ask");
        let third = Hub::new(crate::test_env(&dir), store);
        assert_eq!(third.open(&project, Some(&id), None).await.unwrap()["mode"], "ask");
    }

    #[test]
    fn ui_messages_hide_runtime_blocks() {
        let msg = |role, t: &str| Message {
            role,
            content: vec![ContentPart::Text { text: t.into() }],
            tool_calls: vec![],
            tool_call_id: None,
            reasoning: None,
        };
        let v = ui_messages(&[
            msg(Role::System, "sys"),
            msg(Role::User, &format!("<prostředí>\nx\n</prostředí>\n\nOprav test.\n\n{VOICE_NOTE}")),
            msg(Role::Assistant, "Hotovo."),
        ]);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0]["text"], "Oprav test.");
        assert_eq!(v[0]["role"], "user");
        assert_eq!(v[1]["text"], "Hotovo.");
    }
}
