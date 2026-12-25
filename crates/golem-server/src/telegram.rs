//! Konektor Telegram (docs/12: „notifikace, schvalování akcí, chat na cestách“).
//!
//! - Bot API dlouhým dotazováním (`getUpdates`), démon neotevírá žádný port.
//! - Pustí jen uživatele z `[connectors.telegram] allowed_user_ids` v soukromém chatu; ostatní
//!   ignoruje (bez odpovědi) a zapíše je do auditu (`telegram.unknown_user`), aby je vlastník
//!   mohl přidat. Zprávy odchází jen na tato ID (docs/11: odesílání ven jen na adresy
//!   z konfigurace, nikdy navržené obsahem).
//! - Chat = agent GOLEMu v projektu (jako desktop), průběh v jedné upravované zprávě, odpověď
//!   zvlášť; schválení plánu tlačítky.
//! - Žádosti o schválení z jakéhokoli běhu (desktop, API, Telegram) jdou jako zpráva
//!   s tlačítky; výsledek se do zprávy dopíše, ať rozhodl kdokoli.
//! - Výsledky naplánovaných úloh (`golem cron`) jako oznámení.
//! - Token bota je ve Windows Credential Manageru (`token_account`), nikdy v souboru ani logu
//!   (chyby HTTP se vypisují bez URL, která token obsahuje).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use golem_bus::EventStore;
use golem_types::Event;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{broadcast, watch};

use crate::hub::{ClientMsg, Hub, HubBusy, ServerMsg};

/// Délka zprávy Telegramu je max. 4096 znaků; necháváme rezervu.
const MAX_LEN: usize = 3900;

#[derive(Debug, Clone)]
pub struct TelegramConfig {
    pub api_url: String,
    pub token: String,
    pub allowed: Vec<i64>,
    pub project: Option<String>,
    pub mode: String,
    pub modes: Vec<String>,
    pub approvals: bool,
    pub notify_tasks: bool,
    pub max_age_s: i64,
    pub poll_s: u64,
    pub state_file: PathBuf,
    /// Veřejný chatbot pro cizí lidi (`[connectors.telegram.public]`).
    pub public: Option<PublicBot>,
}

/// Veřejný chatbot: persona s policy profilem, limity na uživatele.
#[derive(Debug, Clone)]
pub struct PublicBot {
    pub persona: String,
    pub name: String,
    pub description: String,
    /// Prázdné = kdokoli.
    pub users: Vec<i64>,
    pub max_per_hour: usize,
    pub max_chars: usize,
}

impl PublicBot {
    /// `[connectors.telegram.public]`; persona musí mít policy profil (jinak se nezapne).
    fn from_config(hub: &Hub) -> Option<Self> {
        let live = hub.env().live();
        let get = |k: &str| live.get("connectors")?.get("telegram")?.get("public")?.get(k).cloned();
        if !get("enabled").and_then(|v| v.as_bool()).unwrap_or(false) {
            return None;
        }
        let id = get("persona").and_then(|v| v.as_str().map(str::to_string))?;
        let persona = match hub.find_persona(Some(&id)) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!("Telegram: veřejný chatbot vypnut – {e}");
                return None;
            }
        };
        if !persona.is_public() {
            tracing::warn!(
                "Telegram: veřejný chatbot vypnut – persona {id} nemá policy_profile (cizí lidé by dostali plného agenta)"
            );
            return None;
        }
        Some(Self {
            persona: persona.id,
            name: persona.name,
            description: persona.description,
            users: get("users")
                .and_then(|v| v.as_array().cloned())
                .map(|a| a.iter().filter_map(|x| x.as_integer()).collect())
                .unwrap_or_default(),
            max_per_hour: get("max_messages_per_hour").and_then(|v| v.as_integer()).unwrap_or(20).max(1) as usize,
            max_chars: get("max_chars").and_then(|v| v.as_integer()).unwrap_or(2000).max(1) as usize,
        })
    }

    fn admits(&self, user: i64) -> bool {
        self.users.is_empty() || self.users.contains(&user)
    }
}

impl TelegramConfig {
    /// `[connectors.telegram]`; `Ok(None)` = vypnuto.
    pub fn from_config(hub: &Hub, data_dir: &Path) -> anyhow::Result<Option<Self>> {
        // živé nastavení: bota jde zapnout i za běhu démona
        let live = hub.env().live();
        let get = |k: &str| live.get("connectors")?.get("telegram")?.get(k).cloned();
        if !get("enabled").and_then(|v| v.as_bool()).unwrap_or(false) {
            return Ok(None);
        }
        let account = get("token_account")
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "golem-telegram".into());
        let token = golem_app::secrets::get(&account)?.ok_or_else(|| {
            anyhow!("token bota není uložený (účet {account}); připoj ho v Nastavení, Telegram, nebo příkazem `golem telegram token`")
        })?;
        let strs = |k: &str, d: &[&str]| -> Vec<String> {
            get(k)
                .and_then(|v| v.as_array().cloned())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                .unwrap_or_else(|| d.iter().map(|s| s.to_string()).collect())
        };
        Ok(Some(Self {
            api_url: get("api_url")
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_else(|| "https://api.telegram.org".into()),
            token,
            allowed: get("allowed_user_ids")
                .and_then(|v| v.as_array().cloned())
                .map(|a| a.iter().filter_map(|x| x.as_integer()).collect())
                .unwrap_or_default(),
            project: get("project").and_then(|v| v.as_str().map(str::to_string)).filter(|p| !p.trim().is_empty()),
            mode: get("mode")
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_else(|| "ask".into()),
            modes: strs("modes", &["ask", "plan", "accept-edits"]),
            approvals: get("approvals").and_then(|v| v.as_bool()).unwrap_or(true),
            notify_tasks: get("notify_tasks").and_then(|v| v.as_bool()).unwrap_or(true),
            max_age_s: get("max_age_s").and_then(|v| v.as_integer()).unwrap_or(300),
            poll_s: get("poll_s").and_then(|v| v.as_integer()).unwrap_or(30).clamp(1, 50) as u64,
            state_file: data_dir.join("telegram").join("state.json"),
            public: PublicBot::from_config(hub),
        }))
    }
}

/// Druhy notifikací, které Telegram nepřeposílá (bot je řeší sám, nebo patří do UI).
fn telegram_skips(kind: &str) -> bool {
    matches!(kind, "approval" | "task.finished" | "run.finished")
}

/// Volání Bot API.
pub struct BotApi {
    http: reqwest::Client,
    base: String,
}

impl BotApi {
    pub fn new(api_url: &str, token: &str) -> Self {
        Self {
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(15))
                .build()
                .unwrap_or_default(),
            base: format!("{}/bot{token}", api_url.trim_end_matches('/')),
        }
    }

    pub async fn call(&self, method: &str, body: Value, timeout: Duration) -> anyhow::Result<Value> {
        // chyby bez URL – obsahuje token
        let r = self
            .http
            .post(format!("{}/{method}", self.base))
            .json(&body)
            .timeout(timeout)
            .send()
            .await
            .map_err(|e| anyhow!("Telegram {method}: {}", e.without_url()))?;
        let v: Value = r
            .json()
            .await
            .map_err(|e| anyhow!("Telegram {method}: {}", e.without_url()))?;
        if v["ok"].as_bool() != Some(true) {
            bail!(
                "Telegram {method}: {}",
                v["description"].as_str().unwrap_or("neznámá chyba")
            );
        }
        Ok(v["result"].clone())
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct ChatState {
    project: Option<String>,
    session_id: Option<String>,
    mode: Option<String>,
    #[serde(default)]
    persona: Option<String>,
}

/// Odeslaná žádost o schválení (chat, zpráva, text) – po vyřízení se do ní dopíše výsledek.
struct SentApproval {
    chat: i64,
    msg: i64,
    text: String,
}

pub struct TelegramBot {
    cfg: TelegramConfig,
    api: BotApi,
    hub: Arc<Hub>,
    chats: Mutex<HashMap<i64, ChatState>>,
    /// Zprávy se žádostí o schválení: request_id → (chat, zpráva, text).
    approval_msgs: Mutex<HashMap<String, Vec<SentApproval>>>,
    unknown_seen: Mutex<HashSet<i64>>,
    /// Vlastníci: `allowed` z nastavení a kdo se spároval za běhu.
    owners: Mutex<HashSet<i64>>,
    /// Chaty, ve kterých právě běží agent.
    active: Mutex<HashSet<i64>>,
    /// Cizí uživatelé veřejného chatbota, kteří psali (smí dostat odpověď).
    public_chats: Mutex<HashSet<i64>>,
    /// Časy jejich zpráv za poslední hodinu (limit).
    rate: Mutex<HashMap<i64, VecDeque<Instant>>>,
}

/// Kdo s botem mluví.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Who {
    Owner,
    /// Cizí člověk u veřejného chatbota: bez detailů nástrojů, bez chyb, bez schvalování.
    Public,
}

/// Skrytí tajných údajů ve zprávách, které odcházejí na servery Telegramu.
pub use golem_types::redact::redact;

/// Rozdělí text na zprávy do `max` znaků (přednostně na konci řádku).
pub fn split_message(text: &str, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text.trim();
    while rest.chars().count() > max {
        let byte_max = rest.char_indices().nth(max).map(|(i, _)| i).unwrap_or(rest.len());
        let cut = rest[..byte_max]
            .rfind('\n')
            .filter(|&i| i > byte_max / 2)
            .unwrap_or(byte_max);
        out.push(rest[..cut].trim_end().to_string());
        rest = rest[cut..].trim_start();
    }
    if !rest.is_empty() || out.is_empty() {
        out.push(rest.to_string());
    }
    out
}

fn tail_chars(s: &str, n: usize) -> String {
    let count = s.chars().count();
    if count <= n {
        s.to_string()
    } else {
        format!("…{}", s.chars().skip(count - n).collect::<String>())
    }
}

fn head_chars(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}

/// Příkaz ze zprávy: `/projekt@golem_bot C:\x` → (`projekt`, `C:\x`).
pub fn parse_command(text: &str) -> Option<(String, String)> {
    let t = text.trim();
    let rest = t.strip_prefix('/')?;
    let (cmd, arg) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let cmd = cmd.split('@').next().unwrap_or(cmd).to_lowercase();
    Some((cmd, arg.trim().to_string()))
}

/// „1 nástroj“, „3 nástroje“, „7 nástrojů“.
fn tools_count(n: u64) -> String {
    match n {
        1 => "1 nástroj".into(),
        2..=4 => format!("{n} nástroje"),
        _ => format!("{n} nástrojů"),
    }
}

fn answer_label(answer: &str) -> &'static str {
    match answer {
        "once" => "✓ Povoleno jednou",
        "session" => "✓ Povoleno v této relaci",
        _ => "✗ Zamítnuto",
    }
}

fn approval_detail(args: &Value) -> String {
    let s = |k: &str| args[k].as_str();
    let detail = match (s("command"), s("path"), s("content")) {
        (Some(c), _, _) => c.to_string(),
        (None, Some(p), Some(c)) => format!("{p}\n\n{}", head_chars(c, 800)),
        (None, Some(p), None) => p.to_string(),
        _ => serde_json::to_string_pretty(args).unwrap_or_default(),
    };
    redact(&head_chars(&detail, 1500))
}

const WELCOME: &str = "Hotovo, jsme propojení. Napiš mi úkol jako v okně Golema a já ho udělám na tvém počítači.\n\n\
Když budu potřebovat svolení, pošlu ti zprávu s tlačítky. Co dalšího umím, ukáže /help.\n\n\
Odpovídám, jen když je počítač zapnutý a Golem běží.";

const HELP: &str = "GOLEM na Telegramu. Napiš úkol a agent ho udělá v nastaveném projektu.\n\n\
/projekt – ukáže projekt a známé projekty; /projekt <cesta nebo jméno> – přepne\n\
/nova – další zpráva začne novou relaci\n\
/persona – ukáže persony; /persona <id> – přepne (nová relace)\n\
/rezim – ukáže režim; /rezim ask|plan|accept-edits – přepne\n\
/stop – zastaví běžícího agenta\n\
/stav – projekt, relace, režim, běh\n\n\
Žádosti o schválení přijdou jako zpráva s tlačítky.";

impl TelegramBot {
    pub fn new(cfg: TelegramConfig, hub: Arc<Hub>) -> Arc<Self> {
        let chats = std::fs::read_to_string(&cfg.state_file)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Arc::new(Self {
            api: BotApi::new(&cfg.api_url, &cfg.token),
            owners: Mutex::new(cfg.allowed.iter().copied().collect()),
            cfg,
            hub,
            chats: Mutex::new(chats),
            approval_msgs: Mutex::new(HashMap::new()),
            unknown_seen: Mutex::new(HashSet::new()),
            active: Mutex::new(HashSet::new()),
            public_chats: Mutex::new(HashSet::new()),
            rate: Mutex::new(HashMap::new()),
        })
    }

    fn is_owner(&self, id: i64) -> bool {
        self.owners.lock().is_ok_and(|o| o.contains(&id))
    }

    fn owners(&self) -> Vec<i64> {
        self.owners.lock().map(|o| o.iter().copied().collect()).unwrap_or_default()
    }

    /// Projekt chatu: zvolený přes /projekt, jinak z nastavení.
    fn project(&self, st: &ChatState) -> Option<String> {
        st.project.clone().or(self.cfg.project.clone()).or_else(|| self.hub.telegram_project())
    }

    fn chat(&self, id: i64) -> ChatState {
        self.chats
            .lock()
            .ok()
            .and_then(|c| c.get(&id).cloned())
            .unwrap_or_default()
    }

    fn update_chat(&self, id: i64, f: impl FnOnce(&mut ChatState)) {
        if let Ok(mut c) = self.chats.lock() {
            f(c.entry(id).or_default());
            if let Some(dir) = self.cfg.state_file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if let Ok(s) = serde_json::to_string_pretty(&*c) {
                let _ = std::fs::write(&self.cfg.state_file, s);
            }
        }
    }

    async fn audit(&self, kind: &str, payload: Value) {
        let _ = self.hub.store().append(Event::draft(kind, payload)).await;
    }

    /// Odeslání zprávy – jen povoleným uživatelům (soukromý chat má ID uživatele).
    async fn send(&self, chat: i64, text: &str, keyboard: Option<Value>) -> Option<i64> {
        let public = self.public_chats.lock().map(|p| p.contains(&chat)).unwrap_or(false);
        if !self.is_owner(chat) && !public {
            tracing::warn!("Telegram: zpráva pro {chat} mimo allowed_user_ids neodešla");
            return None;
        }
        let mut body = json!({"chat_id": chat, "text": text, "link_preview_options": {"is_disabled": true}});
        if let Some(k) = keyboard {
            body["reply_markup"] = json!({"inline_keyboard": k});
        }
        match self.api.call("sendMessage", body, Duration::from_secs(30)).await {
            Ok(m) => m["message_id"].as_i64(),
            Err(e) => {
                tracing::warn!("{e}");
                None
            }
        }
    }

    async fn send_long(&self, chat: i64, text: &str, last_keyboard: Option<Value>) {
        let parts = split_message(text, MAX_LEN);
        let n = parts.len();
        let mut kb = last_keyboard;
        for (i, p) in parts.into_iter().enumerate() {
            let k = if i + 1 == n { kb.take() } else { None };
            self.send(chat, &p, k).await;
        }
    }

    /// Nabídka příkazů u pole pro zprávu.
    async fn set_commands(&self) {
        let list = [
            ("projekt", "ukázat nebo přepnout projekt"),
            ("nova", "začít novou relaci"),
            ("rezim", "kdy se ptám na svolení"),
            ("stop", "zastavit práci"),
            ("stav", "co právě dělám"),
            ("help", "nápověda"),
        ];
        let commands: Vec<Value> = list.iter().map(|(c, d)| json!({"command": c, "description": d})).collect();
        if let Err(e) = self.api.call("setMyCommands", json!({"commands": commands}), Duration::from_secs(15)).await {
            tracing::debug!("{e}");
        }
    }

    /// „píše…“ v chatu (platí ~5 s).
    async fn typing(&self, chat: i64) {
        let _ = self
            .api
            .call("sendChatAction", json!({"chat_id": chat, "action": "typing"}), Duration::from_secs(10))
            .await;
    }

    async fn edit(&self, chat: i64, msg: i64, text: &str, keyboard: Option<Value>) {
        let mut body = json!({"chat_id": chat, "message_id": msg, "text": head_chars(text, MAX_LEN),
                              "link_preview_options": {"is_disabled": true}});
        body["reply_markup"] = json!({"inline_keyboard": keyboard.unwrap_or_else(|| json!([]))});
        if let Err(e) = self.api.call("editMessageText", body, Duration::from_secs(30)).await
            && !e.to_string().contains("not modified")
        {
            tracing::debug!("{e}");
        }
    }

    /// Hlavní smyčka; skončí, když `shutdown` přejde na `true`.
    pub async fn run(
        self: Arc<Self>,
        mut shutdown: watch::Receiver<bool>,
        tasks: Option<broadcast::Receiver<Value>>,
    ) {
        // bez sítě při startu zkoušet dál; špatný token = vypnout
        let mut backoff = 2u64;
        loop {
            match self.api.call("getMe", json!({}), Duration::from_secs(20)).await {
                Ok(me) => {
                    self.hub.telegram_error(None);
                    tracing::info!(
                        "Telegram: bot @{} pro {} uživatel(e)",
                        me["username"].as_str().unwrap_or("?"),
                        self.cfg.allowed.len()
                    );
                    break;
                }
                Err(e) if e.to_string().contains("Unauthorized") || e.to_string().contains("Not Found") => {
                    tracing::warn!("Telegram vypnut: {e} (token: `golem telegram token`)");
                    self.hub.telegram_error(Some(&e.to_string()));
                    return;
                }
                Err(e) => {
                    tracing::warn!("{e} – další pokus za {backoff} s");
                    self.hub.telegram_error(Some(&e.to_string()));
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}
                        _ = shutdown.changed() => return,
                    }
                    backoff = (backoff * 2).min(300);
                }
            }
        }
        if self.cfg.allowed.is_empty() {
            tracing::warn!(
                "Telegram: allowed_user_ids je prázdné – bot nikoho nepustí; ID uvidíš v logu po první zprávě"
            );
        }
        if self.cfg.approvals {
            self.hub.client_connected();
        }
        let watcher = tokio::spawn(self.clone().watch_hub());
        let notifier = match (tasks, self.cfg.notify_tasks) {
            (Some(rx), true) => Some(tokio::spawn(self.clone().watch_tasks(rx))),
            _ => None,
        };
        // notifikace démonu ([notifications] telegram = true)
        let notes = self
            .hub
            .notifier()
            .cfg
            .telegram
            .then(|| tokio::spawn(self.clone().watch_notifications(self.hub.notifier().subscribe())));
        let mut offset = 0i64;
        let mut backoff = 1u64;
        loop {
            let poll = self.api.call(
                "getUpdates",
                json!({"offset": offset, "timeout": self.cfg.poll_s,
                       "allowed_updates": ["message", "callback_query"]}),
                Duration::from_secs(self.cfg.poll_s + 20),
            );
            let r = tokio::select! {
                r = poll => r,
                _ = shutdown.changed() => break,
            };
            match r {
                Ok(list) => {
                    if backoff > 1 {
                        self.hub.telegram_error(None);
                    }
                    backoff = 1;
                    for u in list.as_array().cloned().unwrap_or_default() {
                        offset = offset.max(u["update_id"].as_i64().unwrap_or(0) + 1);
                        let me = self.clone();
                        tokio::spawn(async move { me.handle_update(u).await });
                    }
                }
                Err(e) => {
                    tracing::warn!("{e} – další pokus za {backoff} s");
                    self.hub.telegram_error(Some(&e.to_string()));
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}
                        _ = shutdown.changed() => break,
                    }
                    backoff = (backoff * 2).min(60);
                }
            }
            if *shutdown.borrow() {
                break;
            }
        }
        if self.cfg.approvals {
            self.hub.client_disconnected();
        }
        watcher.abort();
        if let Some(n) = notifier {
            n.abort();
        }
        if let Some(n) = notes {
            n.abort();
        }
    }

    async fn handle_update(self: Arc<Self>, u: Value) {
        if !u["callback_query"].is_null() {
            self.handle_callback(&u["callback_query"]).await;
        } else if !u["message"].is_null() {
            self.handle_message(&u["message"]).await;
        }
    }

    /// Je odesílatel povolený? Neznámé zapíše (jednou) do logu a auditu.
    async fn allowed(&self, from: &Value) -> bool {
        let id = from["id"].as_i64().unwrap_or(0);
        if self.is_owner(id) {
            return true;
        }
        let first = self.unknown_seen.lock().map(|mut s| s.insert(id)).unwrap_or(false);
        if first {
            let username = from["username"].as_str().unwrap_or("");
            tracing::warn!(
                "Telegram: neznámý uživatel {id} (@{username}) – jestli jsi to ty, přidej ho do [connectors.telegram] allowed_user_ids"
            );
            self.audit("telegram.unknown_user", json!({"user_id": id, "username": username}))
                .await;
        }
        false
    }

    async fn handle_message(self: Arc<Self>, m: &Value) {
        if m["chat"]["type"].as_str() != Some("private") {
            return;
        }
        let from = m["from"]["id"].as_i64().unwrap_or(0);
        // první zpráva po připojení: kód, který Golem ukázal v okně
        if let Some(text) = m["text"].as_str()
            && self.hub.telegram_accept(text, &m["from"]).await
        {
            if let Ok(mut o) = self.owners.lock() {
                o.insert(from);
            }
            self.set_commands().await;
            self.send(from, WELCOME, None).await;
            return;
        }
        if !self.is_owner(from)
            && let Some(public) = self.cfg.public.clone()
            && public.admits(from)
        {
            return self.handle_public(m, &public).await;
        }
        if !self.allowed(&m["from"]).await {
            return;
        }
        let chat = m["chat"]["id"].as_i64().unwrap_or(0);
        let age = chrono::Utc::now().timestamp() - m["date"].as_i64().unwrap_or(0);
        if age > self.cfg.max_age_s {
            self.send(
                chat,
                &format!("Zpráva je stará {} min (démon neběžel) – nic jsem nespustil. Jestli pořád platí, pošli ji znovu.", age / 60),
                None,
            )
            .await;
            return;
        }
        let Some(text) = m["text"].as_str() else {
            self.send(chat, "Zatím umím jen textové zprávy.", None).await;
            return;
        };
        match parse_command(text) {
            Some((cmd, arg)) => self.command(chat, &cmd, &arg).await,
            None => self.run_agent(chat, text.to_string(), None, Who::Owner).await,
        }
    }

    /// Cizí člověk u veřejného chatbota.
    async fn handle_public(self: Arc<Self>, m: &Value, public: &PublicBot) {
        let chat = m["chat"]["id"].as_i64().unwrap_or(0);
        if let Ok(mut p) = self.public_chats.lock() {
            p.insert(chat);
        }
        let age = chrono::Utc::now().timestamp() - m["date"].as_i64().unwrap_or(0);
        if age > self.cfg.max_age_s {
            return; // stará zpráva (bot neběžel) – tiše zahodit
        }
        let Some(text) = m["text"].as_str() else {
            self.send(chat, "Umím jen textové zprávy.", None).await;
            return;
        };
        if let Some((cmd, _)) = parse_command(text) {
            let reply = match cmd.as_str() {
                "start" | "help" | "pomoc" => format!(
                    "Ahoj, jsem {}. {}\n\n/nova – začít novou konverzaci",
                    public.name, public.description
                ),
                "nova" | "nová" | "new" => {
                    self.update_chat(chat, |c| c.session_id = None);
                    "Začínáme znovu.".into()
                }
                _ => "Tenhle příkaz neznám. /help".into(),
            };
            self.send(chat, &reply, None).await;
            return;
        }
        if text.chars().count() > public.max_chars {
            self.send(chat, &format!("Zpráva je moc dlouhá (nejvýš {} znaků).", public.max_chars), None)
                .await;
            return;
        }
        let limited = self
            .rate
            .lock()
            .map(|mut r| {
                let q = r.entry(chat).or_default();
                let hour = Duration::from_secs(3600);
                while q.front().is_some_and(|t| t.elapsed() > hour) {
                    q.pop_front();
                }
                if q.len() >= public.max_per_hour {
                    true
                } else {
                    q.push_back(Instant::now());
                    false
                }
            })
            .unwrap_or(true);
        if limited {
            self.send(chat, "Teď už toho bylo hodně – zkus to prosím za chvíli.", None).await;
            return;
        }
        self.audit(
            "telegram.public_message",
            json!({"user_id": m["from"]["id"], "username": m["from"]["username"],
                   "persona": public.persona, "chars": text.chars().count()}),
        )
        .await;
        self.run_agent(chat, text.to_string(), None, Who::Public).await;
    }

    async fn command(self: Arc<Self>, chat: i64, cmd: &str, arg: &str) {
        let st = self.chat(chat);
        match cmd {
            "start" | "help" | "pomoc" => {
                self.send(chat, HELP, None).await;
            }
            "projekt" if arg.is_empty() => {
                let current = self.project(&st);
                let known = self.hub.projects().await.unwrap_or_default();
                let list: Vec<String> = known
                    .iter()
                    .take(12)
                    .map(|p| format!("• {} – {}", p["name"].as_str().unwrap_or("?"), p["path"].as_str().unwrap_or("")))
                    .collect();
                self.send(
                    chat,
                    &format!(
                        "Projekt: {}\n\nZnámé projekty:\n{}\n\nPřepnutí: /projekt <jméno nebo cesta>",
                        current.as_deref().unwrap_or("není nastavený"),
                        if list.is_empty() { "(žádné)".into() } else { list.join("\n") }
                    ),
                    None,
                )
                .await;
            }
            "projekt" => {
                let known = self.hub.projects().await.unwrap_or_default();
                let by_name = known
                    .iter()
                    .find(|p| p["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(arg)))
                    .and_then(|p| p["path"].as_str().map(str::to_string));
                let path = by_name.unwrap_or_else(|| arg.to_string());
                match golem_app::setup::clean_abs(Path::new(&path)) {
                    Ok(p) if p.is_dir() => {
                        let p = p.to_string_lossy().to_string();
                        self.update_chat(chat, |c| {
                            c.project = Some(p.clone());
                            c.session_id = None;
                        });
                        self.send(chat, &format!("Projekt: {p}\nDalší zpráva začne novou relaci."), None)
                            .await;
                    }
                    _ => {
                        self.send(chat, &format!("Složka {path} neexistuje a takový projekt neznám."), None)
                            .await;
                    }
                }
            }
            "nova" | "nová" | "new" => {
                self.update_chat(chat, |c| c.session_id = None);
                self.send(chat, "Další zpráva začne novou relaci.", None).await;
            }
            "persona" if arg.is_empty() => {
                let current = st.persona.clone();
                let default = self.hub.find_persona(None).map(|p| p.id).unwrap_or_default();
                let list: Vec<String> = self
                    .hub
                    .personas()
                    .iter()
                    .map(|p| {
                        let id = p["id"].as_str().unwrap_or("?");
                        let mark = if current.as_deref().unwrap_or(&default) == id { "▶ " } else { "• " };
                        format!(
                            "{mark}{id} – {}{}",
                            p["name"].as_str().unwrap_or(""),
                            if p["public"].as_bool() == Some(true) { " (veřejná, jen bezpečné nástroje)" } else { "" }
                        )
                    })
                    .collect();
                self.send(chat, &format!("Persony:\n{}\n\nPřepnutí: /persona <id>", list.join("\n")), None)
                    .await;
            }
            "persona" => match self.hub.find_persona(Some(arg)) {
                Ok(p) => {
                    self.update_chat(chat, |c| {
                        c.persona = Some(p.id.clone());
                        c.session_id = None;
                    });
                    let note = if p.is_public() {
                        "\nVeřejná persona: jen bezpečné nástroje, pracuje ve vlastní složce, na nic se neptá."
                    } else {
                        ""
                    };
                    self.send(chat, &format!("Persona: {}. Další zpráva začne novou relaci.{note}", p.name), None)
                        .await;
                }
                Err(e) => {
                    self.send(chat, &e.to_string(), None).await;
                }
            },
            "rezim" | "režim" | "mode" if arg.is_empty() => {
                let mode = st.mode.clone().unwrap_or(self.cfg.mode.clone());
                self.send(
                    chat,
                    &format!("Režim: {mode}\nPovolené: {}", self.cfg.modes.join(", ")),
                    None,
                )
                .await;
            }
            "rezim" | "režim" | "mode" => {
                if self.cfg.modes.iter().any(|m| m == arg) {
                    self.update_chat(chat, |c| c.mode = Some(arg.to_string()));
                    self.send(chat, &format!("Režim: {arg}"), None).await;
                } else {
                    self.send(
                        chat,
                        &format!("Režim {arg} přes Telegram nejde. Povolené: {}", self.cfg.modes.join(", ")),
                        None,
                    )
                    .await;
                }
            }
            "stop" => {
                let msg = match st.session_id {
                    Some(id) if self.hub.running_session().await.as_deref() == Some(id.as_str()) => {
                        match self.hub.cancel(&id).await {
                            Ok(()) => "Zastaveno.".to_string(),
                            Err(e) => e.to_string(),
                        }
                    }
                    _ => "V této relaci nic neběží.".into(),
                };
                self.send(chat, &msg, None).await;
            }
            "stav" | "status" => {
                let running = self.hub.running_session().await;
                let mine = running.is_some() && running == st.session_id;
                self.send(
                    chat,
                    &format!(
                        "Persona: {}\nProjekt: {}\nRelace: {}\nRežim: {}\nAgent: {}",
                        st.persona.as_deref().unwrap_or("výchozí"),
                        self.project(&st).as_deref().unwrap_or("není nastavený"),
                        st.session_id.as_deref().unwrap_or("nová"),
                        st.mode.unwrap_or(self.cfg.mode.clone()),
                        match (mine, running.is_some()) {
                            (true, _) => "pracuje v této relaci",
                            (false, true) => "pracuje jinde (desktop/API)",
                            _ => "volný",
                        }
                    ),
                    None,
                )
                .await;
            }
            _ => {
                self.send(chat, "Neznámý příkaz. /help ukáže, co umím.", None).await;
            }
        }
    }

    async fn handle_callback(self: Arc<Self>, cb: &Value) {
        let id = cb["id"].as_str().unwrap_or_default().to_string();
        let reply = |text: String| {
            let api = &self.api;
            let id = id.clone();
            async move {
                let _ = api
                    .call("answerCallbackQuery", json!({"callback_query_id": id, "text": text}), Duration::from_secs(15))
                    .await;
            }
        };
        if !self.allowed(&cb["from"]).await {
            reply("Nemáš oprávnění.".into()).await;
            return;
        }
        let data = cb["data"].as_str().unwrap_or_default();
        let chat = cb["message"]["chat"]["id"].as_i64().unwrap_or(0);
        let msg = cb["message"]["message_id"].as_i64().unwrap_or(0);
        let parts: Vec<&str> = data.splitn(3, ':').collect();
        match parts.as_slice() {
            ["ap", request_id, answer] => {
                let r = self
                    .hub
                    .handle(ClientMsg::Approve {
                        request_id: request_id.to_string(),
                        answer: answer.to_string(),
                    })
                    .await;
                match r {
                    Some(ServerMsg::Error { message }) => reply(message).await,
                    _ => {
                        self.audit(
                            "telegram.approval",
                            json!({"request_id": request_id, "answer": answer,
                                   "user_id": cb["from"]["id"]}),
                        )
                        .await;
                        reply(answer_label(answer).to_string()).await;
                    }
                }
            }
            ["plan", mode] | ["plan", mode, _] => {
                reply("Ok".into()).await;
                // tlačítka z plánu pryč
                let _ = self
                    .api
                    .call(
                        "editMessageReplyMarkup",
                        json!({"chat_id": chat, "message_id": msg, "reply_markup": {"inline_keyboard": []}}),
                        Duration::from_secs(15),
                    )
                    .await;
                if *mode == "feedback" {
                    self.send(chat, "Napiš připomínky k plánu další zprávou (režim zůstává plan).", None)
                        .await;
                } else if self.cfg.modes.iter().any(|m| m == mode) {
                    self.update_chat(chat, |c| c.mode = Some(mode.to_string()));
                    let text = golem_agent::plan::approved_message(mode);
                    self.run_agent(chat, text, Some(mode.to_string()), Who::Owner).await;
                }
            }
            _ => reply("Neznámá akce.".into()).await,
        }
    }

    /// Zpráva pro agenta: běh v relaci chatu, průběh v jedné upravované zprávě.
    async fn run_agent(
        self: Arc<Self>,
        chat: i64,
        text: String,
        mode_override: Option<String>,
        who: Who,
    ) {
        let st = self.chat(chat);
        // persona: veřejný chatbot má pevnou, vlastník svou zvolenou (jinak výchozí)
        let persona = match who {
            Who::Public => self.cfg.public.as_ref().map(|p| p.persona.clone()),
            Who::Owner => st.persona.clone(),
        };
        let public_persona = match persona.as_deref().map(|p| self.hub.find_persona(Some(p))) {
            Some(Ok(p)) => p.is_public().then_some(p.id),
            Some(Err(e)) => {
                tracing::warn!("Telegram: {e}");
                let msg = if who == Who::Public { "Teď nemůžu odpovědět, zkus to prosím později.".into() } else { e.to_string() };
                self.send(chat, &msg, None).await;
                return;
            }
            None => None,
        };
        // veřejná persona pracuje jen ve své složce, nikdy v projektu vlastníka
        let project = match &public_persona {
            Some(id) => self.hub.persona_workspace(id).ok().map(|p| p.to_string_lossy().to_string()),
            None if who == Who::Public => None,
            None => self.project(&st),
        };
        let Some(project) = project else {
            let msg = match who {
                Who::Owner => "Nejdřív nastav projekt: /projekt <cesta nebo jméno>",
                Who::Public => "Teď nemůžu odpovědět, zkus to prosím později.",
            };
            self.send(chat, msg, None).await;
            return;
        };
        if !self.active.lock().map(|mut a| a.insert(chat)).unwrap_or(false) {
            let msg = match who {
                Who::Owner => "Agent ještě pracuje na předchozí zprávě – /stop ho zastaví.",
                Who::Public => "Ještě odpovídám na předchozí zprávu, chvilku strpení.",
            };
            self.send(chat, msg, None).await;
            return;
        }
        let r = self
            .clone()
            .run_agent_inner(chat, &project, text, mode_override, persona, who)
            .await;
        if let Ok(mut a) = self.active.lock() {
            a.remove(&chat);
        }
        if let Err(e) = r {
            match who {
                Who::Owner => {
                    self.send(chat, &format!("✗ {e}"), None).await;
                }
                Who::Public => {
                    tracing::warn!("Telegram (veřejný chat {chat}): {e}");
                    let msg = if e.downcast_ref::<HubBusy>().is_some() {
                        "Teď mám plné ruce, zkus to prosím za chvíli."
                    } else {
                        "Promiň, teď se mi odpověď nepovedla. Zkus to prosím později."
                    };
                    self.send(chat, msg, None).await;
                }
            }
        }
    }

    async fn run_agent_inner(
        self: Arc<Self>,
        chat: i64,
        project: &str,
        text: String,
        mode_override: Option<String>,
        persona: Option<String>,
        who: Who,
    ) -> anyhow::Result<()> {
        let hub = &self.hub;
        let st = self.chat(chat);
        let quiet = who == Who::Public;
        let session_id = match &st.session_id {
            Some(id) if hub.open(project, Some(id), None).await.is_ok() => id.clone(),
            _ => {
                let view = hub.open(project, None, persona.as_deref()).await?;
                let id = view["id"].as_str().context("relace bez id")?.to_string();
                self.update_chat(chat, |c| c.session_id = Some(id.clone()));
                id
            }
        };
        let mode = if quiet {
            "ask".to_string()
        } else {
            mode_override.or(st.mode).unwrap_or(self.cfg.mode.clone())
        };
        hub.set_mode(&session_id, &mode).await?;
        let mut bus = hub.bus.subscribe();
        let mut out = hub.out.subscribe();
        if let Err(e) = hub.send(&session_id, &text).await {
            if e.downcast_ref::<HubBusy>().is_some() && !quiet {
                bail!("agent teď pracuje jinde (desktop/API) – zkus to za chvíli");
            }
            return Err(e);
        }
        self.audit(
            "telegram.message",
            json!({"chat_id": chat, "session_id": session_id, "project": project, "mode": mode,
                   "chars": text.chars().count()}),
        )
        .await;
        let progress = if quiet {
            self.typing(chat).await;
            None
        } else {
            self.send(chat, "⏳ Pracuji…", None).await
        };
        let started = Instant::now();
        let mut steps: Vec<String> = Vec::new();
        let mut answer = String::new();
        let mut dirty = false;
        let mut tick = tokio::time::interval(Duration::from_secs(3));
        tick.tick().await;
        use tokio::sync::broadcast::error::RecvError;
        let outcome = loop {
            tokio::select! {
                biased;
                ev = bus.recv() => match ev {
                    Ok(ev) if ev.session_id.as_ref().map(|s| s.0.as_str()) == Some(session_id.as_str()) => {
                        let sub = ev.agent_id.as_ref().and_then(|a| a.0.strip_prefix("sub:").map(str::to_string));
                        match ev.kind.as_str() {
                            "message.assistant.delta" if sub.is_none() => {
                                answer.push_str(ev.payload["text"].as_str().unwrap_or_default());
                                dirty = true;
                            }
                            "message.assistant.done" if sub.is_none() => {
                                if !answer.is_empty() && !answer.ends_with("\n\n") {
                                    answer.push_str("\n\n");
                                }
                            }
                            "tool.call.requested" => {
                                let a = &ev.payload["args"];
                                let detail = ["command", "path", "pattern", "query", "url", "description"]
                                    .iter()
                                    .find_map(|k| a[*k].as_str())
                                    .unwrap_or_default();
                                let who = sub.map(|s| format!("{s}: ")).unwrap_or_default();
                                steps.push(format!("🔧 {who}{} {}", ev.payload["tool"].as_str().unwrap_or("?"),
                                                   head_chars(&redact(detail), 80)));
                                dirty = true;
                            }
                            "tool.call.denied" => {
                                steps.push(format!("⛔ zamítnuto: {}", ev.payload["reason"].as_str().unwrap_or("")));
                                dirty = true;
                            }
                            _ => {}
                        }
                    }
                    Ok(_) | Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => break Value::Null,
                },
                m = out.recv() => match m {
                    Ok(ServerMsg::RunFinished { session_id: s, outcome }) if s == session_id => break outcome,
                    Ok(_) | Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => break Value::Null,
                },
                _ = tick.tick() => {
                    if quiet {
                        self.typing(chat).await;
                    }
                    if dirty && let Some(p) = progress {
                        dirty = false;
                        let body = format!(
                            "⏳ Pracuji… ({} s)\n{}{}",
                            started.elapsed().as_secs(),
                            steps.iter().rev().take(8).rev().cloned().collect::<Vec<_>>().join("\n"),
                            if answer.trim().is_empty() { String::new() } else { format!("\n\n{}", redact(&tail_chars(answer.trim(), 600))) }
                        );
                        self.edit(chat, p, &body, None).await;
                    }
                }
            }
        };
        let stop = outcome["stop"].as_str().unwrap_or("Error").to_string();
        let summary = format!(
            "{} · {} · {:.0} s",
            match stop.as_str() {
                "Completed" => "✓ Hotovo".to_string(),
                "Cancelled" => "■ Zastaveno".to_string(),
                s => format!("✗ Skončilo: {s}"),
            },
            tools_count(outcome["tool_calls"].as_u64().unwrap_or(0)),
            outcome["elapsed_s"].as_f64().unwrap_or(started.elapsed().as_secs_f64())
        );
        if let Some(p) = progress {
            let mut body = summary.clone();
            if !steps.is_empty() {
                body.push('\n');
                body.push_str(&steps.iter().rev().take(15).rev().cloned().collect::<Vec<_>>().join("\n"));
            }
            self.edit(chat, p, &body, None).await;
        }
        let final_text = outcome["final_text"].as_str().unwrap_or_default();
        let reply = if !final_text.trim().is_empty() { final_text.to_string() } else { answer };
        if quiet {
            let reply = if reply.trim().is_empty() {
                "Promiň, teď se mi odpověď nepovedla. Zkus to prosím znovu.".to_string()
            } else {
                redact(&reply)
            };
            self.send_long(chat, &reply, None).await;
            return Ok(());
        }
        let keyboard = outcome["plan_ready"].as_bool().unwrap_or(false).then(|| {
            json!([[{"text": "Provést, úpravy bez ptaní", "callback_data": "plan:accept-edits"}],
                   [{"text": "Provést, každou změnu potvrdím", "callback_data": "plan:ask"}],
                   [{"text": "Napíšu připomínky", "callback_data": "plan:feedback"}]])
        });
        if !reply.trim().is_empty() {
            self.send_long(chat, &redact(&reply), keyboard).await;
        } else if keyboard.is_some() {
            self.send(chat, "Plán je hotový.", keyboard).await;
        }
        Ok(())
    }

    /// Žádosti o schválení z hubu → zprávy s tlačítky; vyřízení → dopsat výsledek.
    async fn watch_hub(self: Arc<Self>) {
        use tokio::sync::broadcast::error::RecvError;
        let mut out = self.hub.out.subscribe();
        loop {
            match out.recv().await {
                Ok(ServerMsg::ApprovalRequest { request_id, tool, args, reason, risk, .. })
                    if self.cfg.approvals =>
                {
                    let text = format!(
                        "🔐 Agent žádá o povolení\nNástroj: {tool} (riziko {})\nPravidlo: {reason}\n\n{}",
                        serde_json::to_value(risk).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default(),
                        approval_detail(&args)
                    );
                    let kb = json!([[
                        {"text": "Povolit jednou", "callback_data": format!("ap:{request_id}:once")},
                        {"text": "V relaci", "callback_data": format!("ap:{request_id}:session")},
                        {"text": "Zamítnout", "callback_data": format!("ap:{request_id}:deny")}
                    ]]);
                    let mut sent = Vec::new();
                    for user in self.owners() {
                        if let Some(m) = self.send(user, &text, Some(kb.clone())).await {
                            sent.push(SentApproval { chat: user, msg: m, text: text.clone() });
                        }
                    }
                    if let Ok(mut a) = self.approval_msgs.lock() {
                        a.insert(request_id, sent);
                    }
                }
                Ok(ServerMsg::ApprovalResolved { request_id, answer }) => {
                    let msgs = self
                        .approval_msgs
                        .lock()
                        .ok()
                        .and_then(|mut a| a.remove(&request_id))
                        .unwrap_or_default();
                    for a in msgs {
                        self.edit(a.chat, a.msg, &format!("{}\n\n→ {}", a.text, answer_label(&answer)), None)
                            .await;
                    }
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            }
        }
    }

    /// Výsledky naplánovaných úloh (`golem cron`).
    /// Notifikace démonu vlastníkům bota. Bez druhů, které bot posílá sám (schvalování, cron
    /// úlohy) a bez konce běhu agenta (relace z Telegramu hlásí bot, ostatní patří do UI).
    async fn watch_notifications(self: Arc<Self>, mut rx: broadcast::Receiver<golem_app::notify::Notification>) {
        use tokio::sync::broadcast::error::RecvError;
        loop {
            match rx.recv().await {
                Ok(n) => {
                    if telegram_skips(&n.kind) {
                        continue;
                    }
                    let icon = match n.level.as_str() {
                        "error" => "⛔",
                        "warn" => "⚠️",
                        _ => "🔔",
                    };
                    let text = format!("{icon} {}\n{}", n.title, redact(&head_chars(&n.body, 1000)));
                    for user in self.owners() {
                        self.send(user, &text, None).await;
                    }
                }
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            }
        }
    }

    async fn watch_tasks(self: Arc<Self>, mut rx: broadcast::Receiver<Value>) {
        use tokio::sync::broadcast::error::RecvError;
        loop {
            match rx.recv().await {
                Ok(t) => {
                    let text = format!(
                        "🗓 Úloha {}: {} za {:.0} s\n\n{}",
                        t["name"].as_str().filter(|s| !s.is_empty()).or(t["task_id"].as_str()).unwrap_or("?"),
                        t["status"].as_str().unwrap_or("?"),
                        t["elapsed_s"].as_f64().unwrap_or(0.0),
                        redact(&head_chars(
                            t["final_text"].as_str().filter(|s| !s.trim().is_empty())
                                .or(t["error"].as_str()).unwrap_or(""),
                            3000
                        ))
                    );
                    for user in self.owners() {
                        self.send(user, &text, None).await;
                    }
                }
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands() {
        assert_eq!(parse_command("/projekt C:\\x y"), Some(("projekt".into(), "C:\\x y".into())));
        assert_eq!(parse_command("/STOP@golem_bot"), Some(("stop".into(), String::new())));
        assert_eq!(parse_command("ahoj /stop"), None);
    }

    #[test]
    fn splitting() {
        assert_eq!(split_message("ahoj", 10), vec!["ahoj"]);
        let long = format!("{}\n{}", "a".repeat(8), "b".repeat(8));
        assert_eq!(split_message(&long, 10), vec!["a".repeat(8), "b".repeat(8)]);
        let parts = split_message(&"č".repeat(25), 10);
        assert_eq!(parts.iter().map(|p| p.chars().count()).collect::<Vec<_>>(), vec![10, 10, 5]);
        assert_eq!(split_message("", 10), vec![""]);
    }

    #[test]
    fn redaction() {
        let r = redact("export API_KEY=abc123 a token: xyz; heslo = tajne");
        assert!(!r.contains("abc123") && !r.contains("xyz") && !r.contains("tajne"), "{r}");
        let r = redact("curl -H 'Authorization: Bearer eyJabc.def' https://x");
        assert!(!r.contains("eyJabc"), "{r}");
        let r = redact("klíč sk-proj-AAAAAAAAAAAAAAAAAAAA a ghp_BBBBBBBBBBBBBBBBBBBBBBBB");
        assert!(!r.contains("sk-proj") && !r.contains("ghp_"), "{r}");
        let r = redact("-----BEGIN RSA PRIVATE KEY-----\nMIIabc\n-----END RSA PRIVATE KEY-----\nkonec");
        assert!(!r.contains("MIIabc") && r.contains("konec"), "{r}");
        assert_eq!(redact("cargo test --workspace"), "cargo test --workspace");
    }

    /// Mock Bot API: fronta updatů pro `getUpdates`, záznam ostatních volání.
    #[derive(Default)]
    struct Mock {
        updates: std::sync::Mutex<Vec<Value>>,
        calls: std::sync::Mutex<Vec<(String, Value)>>,
    }

    async fn mock_api() -> (String, Arc<Mock>) {
        use axum::extract::{Path as AxPath, State};
        let mock = Arc::new(Mock::default());
        let app = axum::Router::new()
            .route(
                "/{bot}/{method}",
                axum::routing::post(
                    |State(m): State<Arc<Mock>>, AxPath((bot, method)): AxPath<(String, String)>,
                     axum::Json(body): axum::Json<Value>| async move {
                        if bot != "bottest-token" {
                            return axum::Json(json!({"ok": false, "description": "Unauthorized"}));
                        }
                        let result = match method.as_str() {
                            "getMe" => json!({"id": 1, "username": "golem_test_bot"}),
                            "getUpdates" => {
                                let u: Vec<Value> = std::mem::take(&mut *m.updates.lock().unwrap());
                                if u.is_empty() {
                                    tokio::time::sleep(Duration::from_millis(200)).await;
                                }
                                json!(u)
                            }
                            "sendMessage" => {
                                let n = m.calls.lock().unwrap().len() as i64;
                                m.calls.lock().unwrap().push((method, body.clone()));
                                json!({"message_id": 100 + n, "chat": {"id": body["chat_id"]}})
                            }
                            _ => {
                                m.calls.lock().unwrap().push((method, body));
                                json!(true)
                            }
                        };
                        axum::Json(json!({"ok": true, "result": result}))
                    },
                ),
            )
            .with_state(mock.clone());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        (url, mock)
    }

    const OWNER: i64 = 4242;

    /// Prostředí testu: data v dočasné složce, model na nedosažitelném portu (testy ho nevolají).
    fn test_env(dir: &Path) -> golem_app::GolemEnv {
        let mut env = golem_app::GolemEnv::load().unwrap();
        let t = env.config.as_table_mut().unwrap();
        let app = t.entry("app").or_insert(toml::Value::Table(Default::default()));
        app.as_table_mut().unwrap().insert("data_dir".into(), toml::Value::String(dir.to_string_lossy().to_string()));
        let llm = t.entry("llm").or_insert(toml::Value::Table(Default::default()));
        let main = llm.as_table_mut().unwrap().entry("main").or_insert(toml::Value::Table(Default::default()));
        main.as_table_mut().unwrap().insert("port".into(), toml::Value::Integer(9));
        env
    }

    async fn bot_with_mock() -> (Arc<TelegramBot>, Arc<Mock>, Arc<Hub>, watch::Sender<bool>) {
        bot_with(None).await
    }

    async fn bot_with(public: Option<PublicBot>) -> (Arc<TelegramBot>, Arc<Mock>, Arc<Hub>, watch::Sender<bool>) {
        let (url, mock) = mock_api().await;
        let dir = std::env::temp_dir().join(format!("golem-tg-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Arc::new(golem_store::SqliteStore::open(dir.join("golem.db")).await.unwrap());
        let hub = Hub::new(test_env(&dir), store);
        let cfg = TelegramConfig {
            api_url: url,
            token: "test-token".into(),
            allowed: vec![OWNER],
            project: Some(dir.to_string_lossy().to_string()),
            mode: "ask".into(),
            modes: vec!["ask".into(), "plan".into(), "accept-edits".into()],
            approvals: true,
            notify_tasks: true,
            max_age_s: 300,
            poll_s: 1,
            state_file: dir.join("telegram/state.json"),
            public,
        };
        let bot = TelegramBot::new(cfg, hub.clone());
        let (tx, rx) = watch::channel(false);
        tokio::spawn(bot.clone().run(rx, None));
        (bot, mock, hub, tx)
    }

    fn msg(from: i64, text: &str, age_s: i64) -> Value {
        json!({"update_id": ulid::Ulid::new().0 as u32 as i64, "message": {
            "message_id": 1, "date": chrono::Utc::now().timestamp() - age_s, "text": text,
            "from": {"id": from, "username": "x"}, "chat": {"id": from, "type": "private"}}})
    }

    async fn wait_calls(mock: &Mock, n: usize) -> Vec<(String, Value)> {
        for _ in 0..100 {
            if mock.calls.lock().unwrap().len() >= n {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        mock.calls.lock().unwrap().clone()
    }

    #[tokio::test]
    async fn bot_access_and_commands() {
        let (bot, mock, _hub, stop) = bot_with_mock().await;
        mock.updates.lock().unwrap().extend([
            msg(999, "/rezim plan", 0),                                       // cizí uživatel: nic
            msg(OWNER, "/rezim sandbox-yolo", 0),                             // zakázaný režim
            msg(OWNER, "smaž všechno", 3600),                                 // stará zpráva
        ]);
        wait_calls(&mock, 2).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let calls = mock.calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(calls.iter().all(|(m, b)| m == "sendMessage" && b["chat_id"] == OWNER));
        let texts: Vec<&str> = calls.iter().map(|(_, b)| b["text"].as_str().unwrap()).collect();
        assert!(texts.iter().any(|t| t.contains("sandbox-yolo přes Telegram nejde")), "{texts:?}");
        assert!(texts.iter().any(|t| t.contains("nic jsem nespustil")), "{texts:?}");
        assert!(bot.unknown_seen.lock().unwrap().contains(&999));

        // povolený režim se uloží do stavu chatu (přežije restart)
        mock.updates.lock().unwrap().push(msg(OWNER, "/rezim plan", 0));
        let calls = wait_calls(&mock, 3).await;
        assert_eq!(calls[2].1["text"], "Režim: plan");
        assert_eq!(bot.chat(OWNER).mode.as_deref(), Some("plan"));
        let saved = std::fs::read_to_string(&bot.cfg.state_file).unwrap();
        assert!(saved.contains("\"plan\""), "{saved}");

        // zpráva mimo allowed_user_ids neodejde
        assert_eq!(bot.send(999, "x", None).await, None);
        let _ = stop.send(true);
    }

    #[tokio::test]
    async fn approvals_go_to_owner_and_resolve() {
        let (_bot, mock, hub, stop) = bot_with_mock().await;
        tokio::time::sleep(Duration::from_millis(300)).await; // getMe + odběr hubu
        let _ = hub.out.send(ServerMsg::ApprovalRequest {
            request_id: "R1".into(),
            session_id: None,
            tool: "shell".into(),
            args: json!({"command": "echo token=abc123def"}),
            reason: "shell-write".into(),
            risk: golem_types::Risk::Medium,
        });
        let calls = wait_calls(&mock, 1).await;
        let (m, b) = &calls[0];
        assert_eq!(m, "sendMessage");
        assert_eq!(b["chat_id"], OWNER);
        let text = b["text"].as_str().unwrap();
        assert!(text.contains("shell") && !text.contains("abc123def"), "{text}");
        assert_eq!(b["reply_markup"]["inline_keyboard"][0][0]["callback_data"], "ap:R1:once");

        // cizí uživatel tlačítkem nic neschválí; neplatný požadavek vrátí chybu
        mock.updates.lock().unwrap().push(json!({"update_id": 7, "callback_query": {
            "id": "cb1", "data": "ap:R1:once", "from": {"id": 999},
            "message": {"message_id": 100, "chat": {"id": 999}}}}));
        let calls = wait_calls(&mock, 2).await;
        assert_eq!(calls[1].0, "answerCallbackQuery");
        assert_eq!(calls[1].1["text"], "Nemáš oprávnění.");

        let _ = hub.out.send(ServerMsg::ApprovalResolved { request_id: "R1".into(), answer: "deny".into() });
        let calls = wait_calls(&mock, 3).await;
        assert_eq!(calls[2].0, "editMessageText");
        assert!(calls[2].1["text"].as_str().unwrap().ends_with("→ ✗ Zamítnuto"));
        assert_eq!(calls[2].1["message_id"], 100);
        let _ = stop.send(true);
    }

    #[tokio::test]
    async fn public_chatbot_limits() {
        let public = PublicBot {
            persona: "vypravec".into(),
            name: "Vypravěč".into(),
            description: "Tvůrce příběhů.".into(),
            users: vec![],
            max_per_hour: 1,
            max_chars: 50,
        };
        let (bot, mock, hub, stop) = bot_with(Some(public)).await;
        mock.updates.lock().unwrap().push(msg(555, "/start", 0));
        let calls = wait_calls(&mock, 1).await;
        assert_eq!(calls[0].1["chat_id"], 555);
        assert!(calls[0].1["text"].as_str().unwrap().starts_with("Ahoj, jsem Vypravěč."));
        // vlastníkovy příkazy cizí neprovede
        mock.updates.lock().unwrap().push(msg(555, "/projekt C:\\", 0));
        let calls = wait_calls(&mock, 2).await;
        assert!(calls[1].1["text"].as_str().unwrap().contains("neznám"), "{calls:?}");
        mock.updates.lock().unwrap().push(msg(555, &"x".repeat(60), 0));
        let calls = wait_calls(&mock, 3).await;
        assert!(calls[2].1["text"].as_str().unwrap().contains("moc dlouhá"));
        // zpráva → běh (model tu neběží) → obecná omluva bez detailů chyby
        mock.updates.lock().unwrap().push(msg(555, "Vyprávěj pohádku", 0));
        let calls = wait_calls(&mock, 6).await;
        let texts: Vec<String> = calls.iter().filter(|(m, _)| m == "sendMessage").map(|(_, b)| b["text"].as_str().unwrap().to_string()).collect();
        assert!(texts.iter().any(|t| t.starts_with("Promiň")), "{texts:?}");
        assert!(!texts.iter().any(|t| t.contains("127.0.0.1") || t.contains("model")), "{texts:?}");
        // pracovní složka persony v datech, ne v projektu
        assert!(hub.persona_workspace("vypravec").unwrap().ends_with("personas\\vypravec\\workspace"));
        // limit 1 zpráva/h
        let n = mock.calls.lock().unwrap().len();
        mock.updates.lock().unwrap().push(msg(555, "Ještě jednu", 0));
        let calls = wait_calls(&mock, n + 1).await;
        assert!(calls[n].1["text"].as_str().unwrap().contains("bylo hodně"), "{:?}", &calls[n..]);
        // stará zpráva se tiše zahodí, žádosti o schválení cizímu nejdou
        assert!(bot.public_chats.lock().unwrap().contains(&555));
        let _ = hub.out.send(ServerMsg::ApprovalRequest {
            request_id: "R9".into(), session_id: None, tool: "shell".into(),
            args: json!({"command": "dir"}), reason: "x".into(), risk: golem_types::Risk::Low,
        });
        tokio::time::sleep(Duration::from_millis(400)).await;
        let after = mock.calls.lock().unwrap().clone();
        assert!(after.iter().filter(|(m, _)| m == "sendMessage").all(|(_, b)| b["chat_id"] == 555 || b["chat_id"] == OWNER));
        assert!(after[n + 1..].iter().all(|(_, b)| b["chat_id"] != 555), "{:?}", &after[n + 1..]);
        let _ = stop.send(true);
    }

    #[tokio::test]
    async fn wrong_token_disables_bot() {
        let (url, mock) = mock_api().await;
        let dir = std::env::temp_dir().join(format!("golem-tg-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Arc::new(golem_store::SqliteStore::open(dir.join("golem.db")).await.unwrap());
        let hub = Hub::new(golem_app::GolemEnv::load().unwrap(), store);
        let cfg = TelegramConfig {
            api_url: url, token: "bad".into(), allowed: vec![OWNER], project: None, mode: "ask".into(),
            modes: vec!["ask".into()], approvals: true, notify_tasks: false, max_age_s: 300, poll_s: 1,
            state_file: dir.join("s.json"),
            public: None,
        };
        let (_tx, rx) = watch::channel(false);
        // getMe selže → run skončí sám, nic neposílá
        tokio::time::timeout(Duration::from_secs(5), TelegramBot::new(cfg, hub).run(rx, None)).await.unwrap();
        assert!(mock.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn plural() {
        assert_eq!(tools_count(0), "0 nástrojů");
        assert_eq!(tools_count(1), "1 nástroj");
        assert_eq!(tools_count(3), "3 nástroje");
        assert_eq!(tools_count(12), "12 nástrojů");
    }

    #[test]
    fn approval_text() {
        let d = approval_detail(&json!({"path": "a.txt", "content": "x".repeat(2000)}));
        assert!(d.starts_with("a.txt\n\n") && d.chars().count() < 900);
        assert_eq!(approval_detail(&json!({"command": "git push"})), "git push");
    }
}
