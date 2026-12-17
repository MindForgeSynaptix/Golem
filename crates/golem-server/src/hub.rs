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

/// Zprávy klienta (UI → démon).
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMsg {
    ListProjects,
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
    },
    SendMessage { session_id: String, text: String },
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
    Hello { version: String, running: Option<String> },
    Projects { projects: Vec<Value> },
    Personas { personas: Vec<Value> },
    Monitor { monitor: Value },
    BackupStarted,
    BackupFinished { ok: bool, result: Value },
    /// Odpověď na `memory` (při chybě `result.error`).
    Memory { req: u64, result: Value },
    MemoryConsolidated { ok: bool, dry_run: bool, report: Value },
    Notification { notification: golem_app::notify::Notification },
    Sessions { project: String, sessions: Vec<Value> },
    Session { session: Value },
    Event { event: golem_types::Event },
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
    format!("{}|{detail}", req.tool)
}

/// Klíč runtime: (projekt, id persony).
type RtKey = (PathBuf, Option<String>);

struct ProjectRt {
    runtime: Arc<AgentRuntime>,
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
    pub persona: Option<Arc<Persona>>,
    live: std::sync::Mutex<Option<LiveRun>>,
    pub session: Arc<Mutex<Session>>,
    record: Mutex<SessionRecord>,
    mode: std::sync::Mutex<PermissionMode>,
    allowed: std::sync::Mutex<HashSet<String>>,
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
    /// Runtime podle (projekt, persona).
    projects: Mutex<HashMap<RtKey, Arc<ProjectRt>>>,
    sessions: Mutex<HashMap<String, Arc<HubSession>>>,
    running: Mutex<Option<Running>>,
    /// Čekající schválení: odpověď + zpráva pro klienty připojené později.
    approvals: std::sync::Mutex<HashMap<String, (oneshot::Sender<String>, ServerMsg)>>,
    /// Relace, jejíž KV je teď ve slotu 0.
    slot_owner: Mutex<Option<String>>,
    clients: std::sync::atomic::AtomicUsize,
    monitor: golem_app::monitor::Monitor,
    notifier: Arc<golem_app::notify::Notifier>,
    started: std::time::Instant,
    me: Weak<Hub>,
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
        Arc::new_cyclic(|me| Hub {
            env,
            store,
            bus: EventBus::new(8192),
            out,
            llm_url,
            llm: Mutex::new(None),
            projects: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            running: Mutex::new(None),
            approvals: std::sync::Mutex::new(HashMap::new()),
            slot_owner: Mutex::new(None),
            clients: std::sync::atomic::AtomicUsize::new(0),
            monitor,
            notifier,
            started: std::time::Instant::now(),
            me: me.clone(),
        })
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
        snap
    }

    pub async fn running_session(&self) -> Option<String> {
        self.running.lock().await.as_ref().map(|r| r.session_id.clone())
    }

    /// Dotaz na schválení: všem klientům; bez klienta, po 10 min nebo bez odpovědi = ne.
    async fn ask(&self, req: &ApprovalRequest) -> bool {
        let session_id = self.running_session().await;
        let hs = match &session_id {
            Some(id) => self.sessions.lock().await.get(id).cloned(),
            None => None,
        };
        // veřejná persona (cizí lidé): nikoho se neptá, co by se ptalo, se zamítne
        if hs.as_ref().and_then(|h| h.persona.as_ref()).is_some_and(|p| p.is_public()) {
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

    fn answer(&self, request_id: &str, answer: &str) -> Result<(), String> {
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
    async fn llm(&self) -> anyhow::Result<(Arc<OpenAiClient>, ContextLimits)> {
        let mut g = self.llm.lock().await;
        if let Some((l, c)) = g.as_ref() {
            return Ok((l.clone(), c.clone()));
        }
        let profiles = ["think", "think-deep", "fast", "precise"];
        let llm = self.env.llm(&self.llm_url, &profiles).await?;
        let limits = self.env.context_limits(&llm).await;
        let llm = Arc::new(llm);
        *g = Some((llm.clone(), limits.clone()));
        Ok((llm, limits))
    }

    async fn project_rt(
        &self,
        project: &Path,
        persona: Option<&Arc<Persona>>,
    ) -> anyhow::Result<Arc<ProjectRt>> {
        let key = (project.to_path_buf(), persona.map(|p| p.id.clone()));
        if let Some(p) = self.projects.lock().await.get(&key) {
            return Ok(p.clone());
        }
        let (llm, limits) = self.llm().await?;
        let mut env = self.env.with_persona(persona.map(|p| (**p).clone()));
        for w in env.connect_mcp(project).await {
            tracing::warn!("{w}");
        }
        let event_store: Arc<dyn EventStore> = self.store.clone();
        let runtime = env.runtime(
            project,
            llm,
            Arc::new(HubApprover {
                hub: self.me.clone(),
            }),
            Some(event_store),
            self.bus.clone(),
            &limits,
        )?;
        for w in &runtime.hooks.warnings {
            tracing::warn!("{w}");
        }
        let p = Arc::new(ProjectRt {
            runtime: Arc::new(runtime),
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
        all.iter().map(Persona::summary).collect()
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

    pub async fn sessions(&self, project: &str) -> anyhow::Result<Vec<Value>> {
        // stejný tvar cesty jako při ukládání (C:\… s normalizovanými lomítky)
        let project = golem_app::setup::clean_abs(Path::new(project))?;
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
        if let Some(id) = session_id
            && let Some(hs) = self.sessions.lock().await.get(id).cloned()
        {
            return Ok(self.view(&hs).await);
        }
        let (llm, _) = self.llm().await?;
        let resumed = match session_id {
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
        self.project_rt(&project, persona.as_ref()).await?;
        // KV slot obnoví až běh (slot 0 může mít jiná relace)
        let env = self.env.with_persona(persona.as_ref().map(|p| (**p).clone()));
        let opened = session::open(&env, llm.as_ref(), &project, resumed, "ask", None).await?;
        if opened.resumed {
            *self.slot_owner.lock().await = Some(opened.session.id.to_string());
        }
        let id = opened.session.id.to_string();
        let mut record = opened.record;
        if !opened.resumed {
            // nová relace se uloží hned (objeví se v seznamu)
            session::persist(llm.as_ref(), &self.store, &opened.session, &mut record, false)
                .await?;
        }
        let hs = Arc::new(HubSession {
            id: id.clone(),
            project,
            persona,
            live: std::sync::Mutex::new(None),
            session: Arc::new(Mutex::new(opened.session)),
            record: Mutex::new(record),
            mode: std::sync::Mutex::new(PermissionMode::Ask),
            allowed: std::sync::Mutex::new(HashSet::new()),
        });
        self.sessions.lock().await.insert(id, hs.clone());
        Ok(self.view(&hs).await)
    }

    async fn view(&self, hs: &HubSession) -> Value {
        let running = self.running_session().await;
        let ctx_size = self.llm.lock().await.as_ref().and_then(|(_, l)| l.ctx_size);
        let mode = hs.mode.lock().map(|m| *m).unwrap_or(PermissionMode::Ask);
        // běžící relaci drží běh → stav z doby před během + jeho dosavadní eventy
        let (messages, context_tokens, live_events) = match hs.session.try_lock() {
            Ok(s) => (json!(ui_messages(&s.messages)), s.context_tokens, Value::Null),
            Err(_) => match hs.live.lock().ok().and_then(|l| {
                l.as_ref()
                    .map(|l| (l.messages.clone(), l.context_tokens, json!(l.events)))
            }) {
                Some(v) => v,
                None => {
                    let s = hs.session.lock().await;
                    (json!(ui_messages(&s.messages)), s.context_tokens, Value::Null)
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
            "persona": hs.persona.as_ref().map(|p| json!({
                "id": p.id, "name": p.name, "public": p.is_public(),
                "default": self.env.find_persona(None).is_ok_and(|d| d.id == p.id),
            })),
            "title": title,
            "parent_id": parent_id,
            "mode": golem_policy::mode_name(mode),
            "running": running.as_deref() == Some(hs.id.as_str()),
            "context_tokens": context_tokens,
            "ctx_size": ctx_size,
            "messages": messages,
            "live_events": live_events,
        })
    }

    pub async fn set_mode(&self, session_id: &str, mode: &str) -> anyhow::Result<Value> {
        let m = parse_mode(mode)
            .ok_or_else(|| anyhow::anyhow!("režim {mode} z UI nejde (ask, accept-edits, plan, auto)"))?;
        let hs = self.get(session_id).await?;
        if let Ok(mut g) = hs.mode.lock() {
            *g = m;
        }
        Ok(self.view(&hs).await)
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
        if text.trim().is_empty() {
            anyhow::bail!("prázdná zpráva");
        }
        let hs = self.get(session_id).await?;
        let rt = self.project_rt(&hs.project, hs.persona.as_ref()).await?;
        let (llm, limits) = self.llm().await?;
        let mut running = self.running.lock().await;
        if let Some(r) = running.as_ref()
            && !r.task.is_finished()
        {
            return Err(anyhow::Error::new(HubBusy(r.session_id.clone())));
        }
        let mode = hs.mode.lock().map(|m| *m).unwrap_or(PermissionMode::Ask);
        let cfg = RunConfig {
            mode,
            max_turns: hs.persona.as_ref().map(|p| p.max_turns()).unwrap_or(40),
            profile: hs
                .persona
                .as_ref()
                .map(|p| p.profile().to_string())
                .unwrap_or_else(|| "think".into()),
            parallel_readonly_tools: false,
            context: limits,
        };
        let skills = self.env.skills(&hs.project);
        let (mut user, _) = golem_app::setup::with_skill_mentions(&skills, text);
        {
            let s = hs.session.lock().await;
            if !s.messages.iter().any(|m| m.role == Role::User) {
                user = format!(
                    "{}\n\n{user}",
                    golem_context::environment_block(&hs.project, chrono::Local::now())
                );
            }
            if let Ok(mut l) = hs.live.lock() {
                *l = Some(LiveRun {
                    messages: json!(ui_messages(&s.messages)),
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
        let _ = self.out.send(ServerMsg::RunStarted {
            session_id: id.clone(),
        });
        let task = tokio::spawn(async move {
            let mut s = hs.session.lock().await;
            // KV relace do slotu 0, pokud tam je jiná
            {
                let mut owner = hub.slot_owner.lock().await;
                if owner.as_deref() != Some(&id) {
                    if let Some(file) = hs.record.lock().await.kv_slot_file.clone() {
                        let _ = llm.slot_restore(0, &file).await;
                    }
                    *owner = Some(id.clone());
                }
            }
            let out = rt.runtime.run(&mut s, &user, &cfg).await;
            collector.abort();
            if let Ok(mut l) = hs.live.lock() {
                *l = None;
            }
            let mut record = hs.record.lock().await;
            if let Err(e) = session::persist(llm.as_ref(), &hub.store, &s, &mut record, true).await {
                tracing::warn!("relaci {id} se nepodařilo uložit: {e}");
            }
            drop(record);
            drop(s);
            // běh uvolnit dřív, než se to klienti dozví (jinak pohled relace ukáže „běží“)
            hub.running.lock().await.take_if(|r| r.session_id == id);
            let plan_ready = golem_agent::plan::plan_ready(cfg.mode, &out);
            let completed = matches!(out.stop, golem_agent::StopReason::Completed);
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
        if let Ok((llm, _)) = self.llm().await {
            let mut record = hs.record.lock().await;
            let _ = session::persist(llm.as_ref(), &self.store, &s, &mut record, false).await;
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
                // fokus obsluhuje spojení (`client` v lib.rs), sem se nedostane
                ClientMsg::UiFocus { .. } => None,
                ClientMsg::Memory { req, request } => {
                    let result = match golem_app::memory::ui_request(&self.env, &self.store, request).await {
                        Ok(v) => v,
                        Err(e) => json!({"error": e.to_string()}),
                    };
                    Some(ServerMsg::Memory { req, result })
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
                } => Some(ServerMsg::Session {
                    session: self
                        .open(&project, session_id.as_deref(), persona.as_deref())
                        .await?,
                }),
                ClientMsg::SetMode { session_id, mode } => Some(ServerMsg::Session {
                    session: self.set_mode(&session_id, &mode).await?,
                }),
                ClientMsg::SendMessage { session_id, text } => {
                    self.send(&session_id, &text).await?;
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
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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
            msg(Role::User, "<prostředí>\nx\n</prostředí>\n\nOprav test."),
            msg(Role::Assistant, "Hotovo."),
        ]);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0]["text"], "Oprav test.");
        assert_eq!(v[0]["role"], "user");
        assert_eq!(v[1]["text"], "Hotovo.");
    }
}
