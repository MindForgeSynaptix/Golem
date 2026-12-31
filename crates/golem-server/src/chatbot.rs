//! Golem v komunikátoru (docs/12: „notifikace, schvalování akcí, chat na cestách“): společná část
//! pro Telegram a Discord. Přijetí a odeslání zprávy řeší [`Channel`], všechno ostatní je tady.
//!
//! - Pustí jen spárované vlastníky; ostatní ignoruje (bez odpovědi) a zapíše je do auditu
//!   (`<kanál>.unknown_user`). Zprávy odchází jen vlastníkům (docs/11: odesílání ven jen na adresy
//!   z konfigurace, nikdy navržené obsahem), u veřejného chatbota i tomu, kdo napsal.
//! - Chat = agent GOLEMu v projektu (jako desktop), průběh v jedné upravované zprávě, odpověď
//!   zvlášť; schválení plánu tlačítky.
//! - Žádosti o schválení z jakéhokoli běhu (desktop, API, komunikátor) jdou jako zpráva
//!   s tlačítky; výsledek se do zprávy dopíše, ať rozhodl kdokoli.
//! - Výsledky naplánovaných úloh (`golem cron`) a ostatní oznámení.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use async_trait::async_trait;
use golem_bus::EventStore;
use golem_types::Event;
/// Skrytí tajných údajů ve zprávách, které odcházejí na cizí servery.
pub use golem_types::redact::redact;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::hub::{ClientMsg, Hub, HubBusy, ServerMsg};
use crate::link::ChatApp;

/// Řádky tlačítek: (popisek, akce pro [`ChatBot::action`]).
pub type Buttons = Vec<Vec<(String, String)>>;

/// Jeden komunikátor. `chat` je ID uživatele, protože bot mluví jen v soukromých zprávách.
#[async_trait]
pub trait Channel: Send + Sync {
    fn app(&self) -> ChatApp;
    /// Nejdelší zpráva ve znacích, s rezervou.
    fn max_len(&self) -> usize;
    /// Odešle zprávu a vrátí její ID.
    async fn send(&self, chat: &str, text: &str, buttons: &Buttons) -> anyhow::Result<String>;
    async fn edit(&self, chat: &str, msg: &str, text: &str, buttons: &Buttons) -> anyhow::Result<()>;
    /// Pošle obrázek, zvuk nebo video s popiskem.
    async fn send_file(&self, chat: &str, file: &Attachment, caption: &str) -> anyhow::Result<()>;
    /// „píše…“
    async fn typing(&self, chat: &str);
    /// Někdo se právě spároval (třeba nabídka příkazů).
    async fn paired(&self, _en: bool) {}
}

/// Soubor ke zprávě.
#[derive(Debug, Clone, PartialEq)]
pub struct Attachment {
    pub name: String,
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

impl Attachment {
    /// Tělo `multipart/form-data` (typ obsahu, bajty): textová pole a soubor v poli `field`.
    pub(crate) fn multipart(&self, fields: &[(&str, String)], field: &str) -> (String, Vec<u8>) {
        let boundary = format!("golem{}", ulid::Ulid::new());
        let mut body = Vec::with_capacity(self.bytes.len() + 512);
        for (name, value) in fields {
            body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").bytes());
        }
        body.extend(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n",
                self.name, self.mime
            )
            .bytes(),
        );
        body.extend(&self.bytes);
        body.extend(format!("\r\n--{boundary}--\r\n").bytes());
        (format!("multipart/form-data; boundary={boundary}"), body)
    }
}

/// Obrázky a nahrávky, které agent ukazuje v odpovědi (`![popis](b3:…)`, `![popis](golem-media:…)`): text
/// bez nich a soubory s popisem. Jen to, co ukáže i okno: obrázky z chatu a knihovna médií, jiné cesty ne.
fn attachments(text: &str, blobs: &Path, library: &Path) -> (String, Vec<(Attachment, String)>) {
    use golem_app::media::{MEDIA_SCHEME, chat_image, media_file};
    let (mut out, mut files, mut rest) = (String::new(), Vec::new(), text);
    while let Some(start) = rest.find("![") {
        let tail = &rest[start + 2..];
        let part = tail.split_once("](").and_then(|(alt, t)| Some((alt, t.split_once(')')?)));
        let Some((alt, (src, after))) = part.filter(|(alt, (src, _))| !alt.contains('\n') && !src.contains('\n')) else {
            out.push_str(&rest[..start + 2]);
            rest = tail;
            continue;
        };
        let path = match (src.strip_prefix("b3:"), src.strip_prefix(MEDIA_SCHEME)) {
            (Some(hex), _) => chat_image(blobs, hex),
            (_, Some(rel)) => media_file(library, rel),
            _ => None,
        };
        let file = path.and_then(|p| std::fs::read(&p).ok().map(|b| (p, b))).and_then(|(p, bytes)| {
            let (ext, mime) = match golem_tools::fs::image_mime(&bytes) {
                Some("image/png") => ("png", "image/png"),
                Some("image/jpeg") => ("jpg", "image/jpeg"),
                _ => match p.extension()?.to_str()? {
                    "mp4" => ("mp4", "video/mp4"),
                    "mp3" => ("mp3", "audio/mpeg"),
                    "wav" => ("wav", "audio/wav"),
                    _ => return None,
                },
            };
            Some(Attachment { name: format!("golem-{}.{ext}", files.len() + 1), mime, bytes })
        });
        match file {
            Some(f) => {
                out.push_str(&rest[..start]);
                files.push((f, alt.trim().to_string()));
            }
            None => out.push_str(&rest[..rest.len() - after.len()]),
        }
        rest = after;
    }
    out.push_str(rest);
    (out, files)
}

/// Kdo zprávu poslal.
#[derive(Debug, Clone, Default)]
pub struct Sender {
    pub id: String,
    /// Jméno bez `@`.
    pub username: String,
    /// Zobrazované jméno.
    pub name: String,
}

impl Sender {
    pub fn label(&self) -> String {
        match (self.name.trim(), self.username.trim()) {
            (n, "") => n.into(),
            ("", u) => format!("@{u}"),
            (n, u) => format!("{n} (@{u})"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct BotConfig {
    pub project: Option<String>,
    pub mode: String,
    pub modes: Vec<String>,
    pub approvals: bool,
    /// Po kolika sekundách bez odpovědi přijde i žádost z chatu, který nevede tenhle bot (0 = hned).
    pub approvals_after_s: u64,
    pub notify_tasks: bool,
    /// Posílat i ostatní oznámení Golema (`[notifications] telegram|discord`)?
    pub notify_all: bool,
    pub max_age_s: i64,
    pub owners: Vec<String>,
    pub state_file: PathBuf,
    /// Veřejný chatbot pro cizí lidi (jen Telegram, `[connectors.telegram.public]`).
    pub public: Option<PublicBot>,
}

impl BotConfig {
    /// `[connectors.<kanál>]`; volá se se živým nastavením, takže bota jde zapnout za běhu démona.
    pub fn from_config(hub: &Hub, app: ChatApp, data_dir: &Path) -> Self {
        let get = |k: &str| hub.link_get(app, k);
        let text = |k: &str| get(k).and_then(|v| v.as_str().map(str::to_string));
        let flag = |k: &str| get(k).and_then(|v| v.as_bool());
        let notes = &hub.notifier().cfg;
        Self {
            project: hub.link_project(app),
            mode: text("mode").unwrap_or_else(|| "ask".into()),
            modes: get("modes")
                .and_then(|v| v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()))
                .unwrap_or_else(|| ["ask", "plan", "accept-edits"].map(String::from).to_vec()),
            approvals: flag("approvals").unwrap_or(true),
            approvals_after_s: get("approvals_after_s").and_then(|v| v.as_integer()).map_or(60, |n| n.clamp(0, 540) as u64),
            notify_tasks: flag("notify_tasks").unwrap_or(true),
            notify_all: match app {
                ChatApp::Telegram => notes.telegram,
                ChatApp::Discord => notes.discord,
            },
            max_age_s: get("max_age_s").and_then(|v| v.as_integer()).unwrap_or(300),
            owners: hub.link_users(app),
            state_file: data_dir.join(app.id()).join("state.json"),
            public: (app == ChatApp::Telegram).then(|| PublicBot::from_config(hub)).flatten(),
        }
    }
}

/// Veřejný chatbot: persona s policy profilem, limity na uživatele.
#[derive(Debug, Clone)]
pub struct PublicBot {
    pub persona: String,
    pub name: String,
    pub description: String,
    /// Prázdné = kdokoli.
    pub users: Vec<String>,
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
                .map(|a| a.iter().filter_map(|x| x.as_integer().map(|n| n.to_string())).collect())
                .unwrap_or_default(),
            max_per_hour: get("max_messages_per_hour").and_then(|v| v.as_integer()).unwrap_or(20).max(1) as usize,
            max_chars: get("max_chars").and_then(|v| v.as_integer()).unwrap_or(2000).max(1) as usize,
        })
    }

    fn admits(&self, user: &str) -> bool {
        self.users.is_empty() || self.users.iter().any(|u| u == user)
    }
}

/// Druhy notifikací, které komunikátor nepřeposílá (bot je řeší sám, nebo patří do UI).
fn skips(kind: &str) -> bool {
    matches!(kind, "approval" | "task.finished" | "run.finished")
}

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

pub(crate) fn head_chars(s: &str, n: usize) -> String {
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

/// Text podle jazyka aplikace (`[app] language`).
fn pick<'a>(en: bool, cs: &'a str, english: &'a str) -> &'a str {
    if en { english } else { cs }
}

/// „1 nástroj“, „3 nástroje“, „7 nástrojů“.
fn tools_count(n: u64, en: bool) -> String {
    match n {
        1 if en => "1 tool".into(),
        _ if en => format!("{n} tools"),
        1 => "1 nástroj".into(),
        2..=4 => format!("{n} nástroje"),
        _ => format!("{n} nástrojů"),
    }
}

fn answer_label(answer: &str, en: bool) -> &'static str {
    match answer {
        "once" => pick(en, "✓ Povoleno jednou", "✓ Allowed once"),
        "session" => pick(en, "✓ Povoleno v této relaci", "✓ Allowed in this chat"),
        _ => pick(en, "✗ Zamítnuto", "✗ Denied"),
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

const CONFIRM: &str = "Golem se teď na tebe ptá v okně na počítači. Potvrď tam propojení, nebo mi sem pošli kód, který okno ukazuje.";
const WELCOME: &str = "Hotovo, jsme propojení. Napiš mi úkol jako v okně Golema a já ho udělám na tvém počítači.\n\n\
Když budu potřebovat svolení, pošlu ti zprávu s tlačítky. Co dalšího umím, ukáže /help.\n\n\
Odpovídám, jen když je počítač zapnutý a Golem běží.";

const CONFIRM_EN: &str = "Golem is asking about you in its window on the computer. Confirm the link there, or send me the code shown in the window.";
const WELCOME_EN: &str = "Done, we're connected. Write me a task just like in the Golem window and I'll do it on your computer.\n\n\
When I need permission, I'll send you a message with buttons. See /help for what else I can do.\n\n\
I only answer while the computer is on and Golem is running.";

fn help(app: &str, en: bool) -> String {
    if en {
        return format!(
            "GOLEM via {app}. Write a task and the agent will do it in the chosen project.\n\n\
             /project – shows the project and known projects; /project <path or name> – switches\n\
             /new – the next message starts a new chat\n\
             /persona – shows personas; /persona <id> – switches (new chat)\n\
             /mode – shows the mode; /mode ask|plan|accept-edits – switches\n\
             /stop – stops the running agent\n\
             /status – project, chat, mode, activity\n\n\
             Permission requests arrive as messages with buttons."
        );
    }
    format!(
        "GOLEM přes {app}. Napiš úkol a agent ho udělá v nastaveném projektu.\n\n\
         /projekt – ukáže projekt a známé projekty; /projekt <cesta nebo jméno> – přepne\n\
         /nova – další zpráva začne novou relaci\n\
         /persona – ukáže persony; /persona <id> – přepne (nová relace)\n\
         /rezim – ukáže režim; /rezim ask|plan|accept-edits – přepne\n\
         /stop – zastaví běžícího agenta\n\
         /stav – projekt, relace, režim, běh\n\n\
         Žádosti o schválení přijdou jako zpráva s tlačítky."
    )
}

/// Příkazy pro nabídku u pole pro zprávu: jméno, popis a případný parametr.
const COMMANDS: [Command; 7] = [
    ("projekt", "ukázat nebo přepnout projekt", Some("jméno nebo cesta")),
    ("nova", "začít novou relaci", None),
    ("rezim", "kdy se ptám na svolení", Some("ask, plan nebo accept-edits")),
    ("persona", "ukázat nebo přepnout personu", Some("id persony")),
    ("stop", "zastavit práci", None),
    ("stav", "co právě dělám", None),
    ("help", "nápověda", None),
];
const COMMANDS_EN: [Command; 7] = [
    ("project", "show or switch the project", Some("name or path")),
    ("new", "start a new chat", None),
    ("mode", "when I ask for permission", Some("ask, plan or accept-edits")),
    ("persona", "show or switch the persona", Some("persona id")),
    ("stop", "stop the work", None),
    ("status", "what I'm doing right now", None),
    ("help", "help", None),
];

/// Jméno, popis a případný parametr.
type Command = (&'static str, &'static str, Option<&'static str>);

/// Nabídka v jazyce aplikace; příkazy samy fungují v obou jazycích.
pub fn commands(en: bool) -> &'static [Command] {
    if en { &COMMANDS_EN } else { &COMMANDS }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub(crate) struct ChatState {
    project: Option<String>,
    pub(crate) session_id: Option<String>,
    pub(crate) mode: Option<String>,
    #[serde(default)]
    persona: Option<String>,
}

/// Odeslaná žádost o schválení (chat, zpráva, text) – po vyřízení se do ní dopíše výsledek.
struct SentApproval {
    chat: String,
    msg: String,
    text: String,
}

/// Kdo s botem mluví.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Who {
    Owner,
    /// Cizí člověk u veřejného chatbota: bez detailů nástrojů, bez chyb, bez schvalování.
    Public,
}

pub struct ChatBot {
    pub cfg: BotConfig,
    pub hub: Arc<Hub>,
    channel: Arc<dyn Channel>,
    chats: Mutex<HashMap<String, ChatState>>,
    /// Zprávy se žádostí o schválení: request_id → kam odešly.
    approval_msgs: Mutex<HashMap<String, Vec<SentApproval>>>,
    pub(crate) unknown_seen: Mutex<HashSet<String>>,
    /// Vlastníci: z nastavení a kdo se spároval za běhu.
    owners: Mutex<HashSet<String>>,
    /// Chaty, ve kterých právě běží agent.
    pub(crate) active: Mutex<HashSet<String>>,
    /// Cizí uživatelé veřejného chatbota, kteří psali (smí dostat odpověď).
    pub(crate) public_chats: Mutex<HashSet<String>>,
    /// Časy jejich zpráv za poslední hodinu (limit).
    rate: Mutex<HashMap<String, VecDeque<Instant>>>,
}

/// Výsledek stisknutí tlačítka.
pub struct Pressed {
    pub text: String,
    pub ok: bool,
    /// Tlačítka ze zprávy pryč.
    pub clear: bool,
}

/// Odběry hubu, dokud je bot připojený.
pub struct Watchers {
    tasks: Vec<tokio::task::JoinHandle<()>>,
    /// Bot přijímá žádosti o schválení, pro agenta je to připojený klient.
    client: Option<Arc<Hub>>,
}

/// Po dobu práce zadané z chatu má agent koho se zeptat, i když je okno zavřené a žádosti
/// odjinud se do chatu neposílají.
struct Present(Arc<Hub>);

impl Present {
    fn new(hub: &Arc<Hub>) -> Self {
        hub.client_connected();
        Self(hub.clone())
    }
}

impl Drop for Present {
    fn drop(&mut self) {
        self.0.client_disconnected();
    }
}

impl Drop for Watchers {
    fn drop(&mut self) {
        self.tasks.iter().for_each(|t| t.abort());
        if let Some(h) = &self.client {
            h.client_disconnected();
        }
    }
}

impl ChatBot {
    pub fn new(cfg: BotConfig, hub: Arc<Hub>, channel: Arc<dyn Channel>) -> Arc<Self> {
        let chats = std::fs::read_to_string(&cfg.state_file)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Arc::new(Self {
            owners: Mutex::new(cfg.owners.iter().cloned().collect()),
            cfg,
            hub,
            channel,
            chats: Mutex::new(chats),
            approval_msgs: Mutex::new(HashMap::new()),
            unknown_seen: Mutex::new(HashSet::new()),
            active: Mutex::new(HashSet::new()),
            public_chats: Mutex::new(HashSet::new()),
            rate: Mutex::new(HashMap::new()),
        })
    }

    fn name(&self) -> &'static str {
        self.channel.app().name()
    }

    /// Aplikace je nastavená anglicky.
    pub(crate) fn en(&self) -> bool {
        self.hub.env().language() == "en"
    }

    /// Text v jazyce aplikace.
    pub(crate) fn t(&self, cs: &'static str, english: &'static str) -> &'static str {
        pick(self.en(), cs, english)
    }

    /// Druh záznamu v auditu, třeba `telegram.message`.
    fn kind(&self, what: &str) -> String {
        format!("{}.{what}", self.channel.app().id())
    }

    /// Začne vlastníkům posílat žádosti o svolení a oznámení.
    pub fn watch(self: &Arc<Self>, tasks: Option<broadcast::Receiver<Value>>) -> Watchers {
        let mut w = Watchers { tasks: vec![tokio::spawn(self.clone().watch_hub())], client: None };
        if self.cfg.approvals {
            self.hub.client_connected();
            w.client = Some(self.hub.clone());
        }
        if let Some(rx) = tasks.filter(|_| self.cfg.notify_tasks) {
            w.tasks.push(tokio::spawn(self.clone().watch_tasks(rx)));
        }
        if self.cfg.notify_all {
            w.tasks.push(tokio::spawn(self.clone().watch_notifications(self.hub.notifier().subscribe())));
        }
        w
    }

    pub(crate) fn is_owner(&self, id: &str) -> bool {
        self.owners.lock().is_ok_and(|o| o.contains(id))
    }

    fn owners(&self) -> Vec<String> {
        self.owners.lock().map(|o| o.iter().cloned().collect()).unwrap_or_default()
    }

    /// Projekt chatu: zvolený přes /projekt, jinak z nastavení.
    fn project(&self, st: &ChatState) -> Option<String> {
        st.project.clone().or(self.cfg.project.clone()).or_else(|| self.hub.link_project(self.channel.app()))
    }

    pub(crate) fn chat(&self, id: &str) -> ChatState {
        self.chats.lock().ok().and_then(|c| c.get(id).cloned()).unwrap_or_default()
    }

    pub(crate) fn update_chat(&self, id: &str, f: impl FnOnce(&mut ChatState)) {
        if let Ok(mut c) = self.chats.lock() {
            f(c.entry(id.to_string()).or_default());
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

    /// Odeslání zprávy – jen vlastníkům a tomu, kdo napsal veřejnému chatbotovi.
    pub(crate) async fn send(&self, chat: &str, text: &str, buttons: Option<Buttons>) -> Option<String> {
        let public = self.public_chats.lock().map(|p| p.contains(chat)).unwrap_or(false);
        if !self.is_owner(chat) && !public {
            tracing::warn!("{}: zpráva pro {chat} neodešla, není to spárovaný uživatel", self.name());
            return None;
        }
        let text = head_chars(text, self.channel.max_len());
        match self.channel.send(chat, &text, &buttons.unwrap_or_default()).await {
            Ok(id) => Some(id),
            Err(e) => {
                tracing::warn!("{e}");
                None
            }
        }
    }

    async fn send_long(&self, chat: &str, text: &str, last: Option<Buttons>) {
        let parts = split_message(text, self.channel.max_len());
        let n = parts.len();
        let mut last = last;
        for (i, p) in parts.into_iter().enumerate() {
            let b = if i + 1 == n { last.take() } else { None };
            self.send(chat, &p, b).await;
        }
    }

    async fn typing(&self, chat: &str) {
        self.channel.typing(chat).await;
    }

    async fn edit(&self, chat: &str, msg: &str, text: &str, buttons: Option<Buttons>) {
        let text = head_chars(text, self.channel.max_len());
        if let Err(e) = self.channel.edit(chat, msg, &text, &buttons.unwrap_or_default()).await {
            tracing::debug!("{e}");
        }
    }

    /// Je odesílatel povolený? Neznámé zapíše (jednou) do logu a auditu.
    pub async fn allowed(&self, from: &Sender) -> bool {
        if self.is_owner(&from.id) {
            return true;
        }
        let first = self.unknown_seen.lock().map(|mut s| s.insert(from.id.clone())).unwrap_or(false);
        if first {
            tracing::warn!("{}: neznámý uživatel {} (@{}) – přístup dostane, jen když se spáruje kódem z Nastavení", self.name(), from.id, from.username);
            self.audit(&self.kind("unknown_user"), json!({"user_id": from.id, "username": from.username})).await;
        }
        false
    }

    async fn welcome(&self, from: &Sender) {
        if let Ok(mut o) = self.owners.lock() {
            o.insert(from.id.clone());
        }
        self.channel.paired(self.en()).await;
        self.send(&from.id, self.t(WELCOME, WELCOME_EN), None).await;
    }

    /// Soukromá zpráva; `text` chybí u obrázků a podobně, `age_s` = stáří v sekundách.
    pub async fn message(&self, from: &Sender, text: Option<&str>, age_s: i64) {
        // první zpráva po připojení: kód, který Golem ukázal v okně
        if let Some(text) = text
            && self.hub.link_accept(self.channel.app(), text, from).await
        {
            return self.welcome(from).await;
        }
        if !self.is_owner(&from.id)
            && let Some(public) = &self.cfg.public
            && public.admits(&from.id)
        {
            return self.handle_public(from, text, age_s, public).await;
        }
        // Start bez kódu (bota otevřel jinak než odkazem z okna): rozhodne uživatel v okně
        if !self.is_owner(&from.id)
            && text.is_some_and(|t| t.trim() == "/start")
            && let Some(answer) = self.hub.link_ask(self.channel.app(), from)
        {
            // `send` nespárovaným nepíše; výjimkou je jen tahle pevná věta tomu, kdo čeká na potvrzení
            if let Err(e) = self.channel.send(&from.id, self.t(CONFIRM, CONFIRM_EN), &vec![]).await {
                tracing::warn!("{e}");
            }
            if answer.await.is_ok() {
                self.welcome(from).await;
            }
            return;
        }
        if !self.allowed(from).await {
            return;
        }
        let chat = from.id.as_str();
        if age_s > self.cfg.max_age_s {
            let min = age_s / 60;
            let msg = if self.en() {
                format!("The message is {min} min old (Golem wasn't running), so I didn't start anything. If it still applies, send it again.")
            } else {
                format!("Zpráva je stará {min} min (démon neběžel) – nic jsem nespustil. Jestli pořád platí, pošli ji znovu.")
            };
            self.send(chat, &msg, None).await;
            return;
        }
        let Some(text) = text.filter(|t| !t.trim().is_empty()) else {
            self.send(chat, self.t("Zatím umím jen textové zprávy.", "I can only read text messages for now."), None).await;
            return;
        };
        match parse_command(text) {
            Some((cmd, arg)) => {
                let reply = self.command(chat, &cmd, &arg).await;
                self.send_long(chat, &reply, None).await;
            }
            None => self.run_agent(chat, text.to_string(), None, Who::Owner).await,
        }
    }

    /// Stisknuté tlačítko. Na práci agenta po schválení plánu nečeká.
    pub async fn action(self: &Arc<Self>, from: &Sender, data: &str) -> Pressed {
        let refused = |text: &str| Pressed { text: text.into(), ok: false, clear: false };
        if !self.allowed(from).await {
            return refused(self.t("Nemáš oprávnění.", "You don't have permission."));
        }
        let parts: Vec<&str> = data.splitn(3, ':').collect();
        match parts.as_slice() {
            ["ap", request_id, answer] => {
                let r = self
                    .hub
                    .handle(ClientMsg::Approve { request_id: request_id.to_string(), answer: answer.to_string() })
                    .await;
                if let Some(ServerMsg::Error { message }) = r {
                    return refused(&message);
                }
                let who = json!({"request_id": request_id, "answer": answer, "user_id": from.id});
                self.audit(&self.kind("approval"), who).await;
                Pressed { text: answer_label(answer, self.en()).into(), ok: true, clear: false }
            }
            ["plan", mode] | ["plan", mode, _] => {
                let (me, chat, mode) = (self.clone(), from.id.clone(), mode.to_string());
                tokio::spawn(async move {
                    if mode == "feedback" {
                        me.send(&chat, me.t("Napiš připomínky k plánu další zprávou (režim zůstává plan).", "Write your comments on the plan in the next message (the mode stays plan)."), None).await;
                    } else if me.cfg.modes.contains(&mode) {
                        me.update_chat(&chat, |c| c.mode = Some(mode.clone()));
                        let text = golem_agent::plan::approved_message(&mode);
                        me.run_agent(&chat, text, Some(mode), Who::Owner).await;
                    }
                });
                Pressed { text: "Ok".into(), ok: true, clear: true }
            }
            _ => refused(self.t("Neznámá akce.", "Unknown action.")),
        }
    }

    /// Cizí člověk u veřejného chatbota.
    async fn handle_public(&self, from: &Sender, text: Option<&str>, age_s: i64, public: &PublicBot) {
        let chat = from.id.as_str();
        if let Ok(mut p) = self.public_chats.lock() {
            p.insert(chat.to_string());
        }
        if age_s > self.cfg.max_age_s {
            return; // stará zpráva (bot neběžel) – tiše zahodit
        }
        let Some(text) = text else {
            self.send(chat, self.t("Umím jen textové zprávy.", "I can only read text messages."), None).await;
            return;
        };
        if let Some((cmd, _)) = parse_command(text) {
            let reply = match cmd.as_str() {
                "start" | "help" | "pomoc" if self.en() => {
                    format!("Hi, I'm {}. {}\n\n/new – start a new conversation", public.name, public.description)
                }
                "start" | "help" | "pomoc" => format!(
                    "Ahoj, jsem {}. {}\n\n/nova – začít novou konverzaci",
                    public.name, public.description
                ),
                "nova" | "nová" | "new" => {
                    self.update_chat(chat, |c| c.session_id = None);
                    self.t("Začínáme znovu.", "Starting over.").into()
                }
                _ => self.t("Tenhle příkaz neznám. /help", "I don't know this command. /help").into(),
            };
            self.send(chat, &reply, None).await;
            return;
        }
        if text.chars().count() > public.max_chars {
            let max = public.max_chars;
            let msg = if self.en() {
                format!("The message is too long ({max} characters at most).")
            } else {
                format!("Zpráva je moc dlouhá (nejvýš {max} znaků).")
            };
            self.send(chat, &msg, None).await;
            return;
        }
        let limited = self
            .rate
            .lock()
            .map(|mut r| {
                let q = r.entry(chat.to_string()).or_default();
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
            self.send(chat, self.t("Teď už toho bylo hodně – zkus to prosím za chvíli.", "That was a lot for now. Please try again in a while."), None).await;
            return;
        }
        self.audit(
            &self.kind("public_message"),
            json!({"user_id": from.id, "username": from.username,
                   "persona": public.persona, "chars": text.chars().count()}),
        )
        .await;
        self.run_agent(chat, text.to_string(), None, Who::Public).await;
    }

    /// Příkaz vlastníka (`/projekt`, `/stav`, …); vrací odpověď.
    pub async fn command(&self, chat: &str, cmd: &str, arg: &str) -> String {
        let st = self.chat(chat);
        let en = self.en();
        match cmd {
            "start" | "help" | "pomoc" => {
                help(self.name(), en)
            }
            "projekt" | "project" if arg.is_empty() => {
                let current = self.project(&st);
                let known = self.hub.projects().await.unwrap_or_default();
                let list: Vec<String> = known
                    .iter()
                    .take(12)
                    .map(|p| format!("• {} – {}", p["name"].as_str().unwrap_or("?"), p["path"].as_str().unwrap_or("")))
                    .collect();
                let current = current.as_deref().unwrap_or(pick(en, "není nastavený", "not set"));
                let list = if list.is_empty() { pick(en, "(žádné)", "(none)").to_string() } else { list.join("\n") };
                if en {
                    format!("Project: {current}\n\nKnown projects:\n{list}\n\nTo switch: /project <name or path>")
                } else {
                    format!("Projekt: {current}\n\nZnámé projekty:\n{list}\n\nPřepnutí: /projekt <jméno nebo cesta>")
                }
            }
            "projekt" | "project" => {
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
                        if en {
                            format!("Project: {p}\nThe next message starts a new chat.")
                        } else {
                            format!("Projekt: {p}\nDalší zpráva začne novou relaci.")
                        }
                    }
                    _ if en => format!("The folder {path} doesn't exist and I don't know such a project."),
                    _ => {
                        format!("Složka {path} neexistuje a takový projekt neznám.")
                    }
                }
            }
            "nova" | "nová" | "new" => {
                self.update_chat(chat, |c| c.session_id = None);
                pick(en, "Další zpráva začne novou relaci.", "The next message starts a new chat.").into()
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
                            if p["public"].as_bool() == Some(true) { pick(en, " (veřejná, jen bezpečné nástroje)", " (public, safe tools only)") } else { "" }
                        )
                    })
                    .collect();
                format!("{}:\n{}\n\n{}: /persona <id>", pick(en, "Persony", "Personas"), list.join("\n"), pick(en, "Přepnutí", "To switch"))
            }
            "persona" => match self.hub.find_persona(Some(arg)) {
                Ok(p) => {
                    self.update_chat(chat, |c| {
                        c.persona = Some(p.id.clone());
                        c.session_id = None;
                    });
                    let note = if p.is_public() {
                        pick(
                            en,
                            "\nVeřejná persona: jen bezpečné nástroje, pracuje ve vlastní složce, na nic se neptá.",
                            "\nPublic persona: safe tools only, works in its own folder and never asks.",
                        )
                    } else {
                        ""
                    };
                    format!("Persona: {}. {}{note}", p.name, pick(en, "Další zpráva začne novou relaci.", "The next message starts a new chat."))
                }
                Err(e) => {
                    e.to_string()
                }
            },
            "rezim" | "režim" | "mode" if arg.is_empty() => {
                let mode = st.mode.clone().unwrap_or(self.cfg.mode.clone());
                format!("{}: {mode}\n{}: {}", pick(en, "Režim", "Mode"), pick(en, "Povolené", "Allowed"), self.cfg.modes.join(", "))
            }
            "rezim" | "režim" | "mode" => {
                if self.cfg.modes.iter().any(|m| m == arg) {
                    self.update_chat(chat, |c| c.mode = Some(arg.to_string()));
                    format!("{}: {arg}", pick(en, "Režim", "Mode"))
                } else if en {
                    format!("Mode {arg} isn't available via {}. Allowed: {}", self.name(), self.cfg.modes.join(", "))
                } else {
                    format!("Režim {arg} přes {} nejde. Povolené: {}", self.name(), self.cfg.modes.join(", "))
                }
            }
            "stop" => {
                match st.session_id {
                    Some(id) if self.hub.running_session().await.as_deref() == Some(id.as_str()) => {
                        match self.hub.cancel(&id).await {
                            Ok(()) => pick(en, "Zastaveno.", "Stopped.").to_string(),
                            Err(e) => e.to_string(),
                        }
                    }
                    _ => pick(en, "V této relaci nic neběží.", "Nothing is running in this chat.").into(),
                }
            }
            "stav" | "status" => {
                let running = self.hub.running_session().await;
                let mine = running.is_some() && running == st.session_id;
                format!(
                    "Persona: {}\n{}: {}\n{}: {}\n{}: {}\nAgent: {}",
                    st.persona.as_deref().unwrap_or(pick(en, "výchozí", "default")),
                    pick(en, "Projekt", "Project"),
                    self.project(&st).as_deref().unwrap_or(pick(en, "není nastavený", "not set")),
                    pick(en, "Relace", "Chat"),
                    st.session_id.as_deref().unwrap_or(pick(en, "nová", "new")),
                    pick(en, "Režim", "Mode"),
                    st.mode.unwrap_or(self.cfg.mode.clone()),
                    match (mine, running.is_some()) {
                        (true, _) => pick(en, "pracuje v této relaci", "working in this chat"),
                        (false, true) => pick(en, "pracuje jinde (desktop/API)", "working elsewhere (desktop/API)"),
                        _ => pick(en, "volný", "idle"),
                    }
                )
            }
            _ => {
                pick(en, "Neznámý příkaz. /help ukáže, co umím.", "Unknown command. /help shows what I can do.").into()
            }
        }
    }

    /// Zpráva pro agenta: běh v relaci chatu, průběh v jedné upravované zprávě.
    async fn run_agent(
        &self,
        chat: &str,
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
                tracing::warn!("{}: {e}", self.name());
                let msg = if who == Who::Public { self.t("Teď nemůžu odpovědět, zkus to prosím později.", "I can't answer right now, please try later.").into() } else { e.to_string() };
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
                Who::Owner => self.t("Nejdřív nastav projekt: /projekt <cesta nebo jméno>", "Set a project first: /project <path or name>"),
                Who::Public => self.t("Teď nemůžu odpovědět, zkus to prosím později.", "I can't answer right now, please try later."),
            };
            self.send(chat, msg, None).await;
            return;
        };
        if !self.active.lock().map(|mut a| a.insert(chat.to_string())).unwrap_or(false) {
            let msg = match who {
                Who::Owner => self.t("Agent ještě pracuje na předchozí zprávě – /stop ho zastaví.", "The agent is still working on the previous message; /stop stops it."),
                Who::Public => self.t("Ještě odpovídám na předchozí zprávu, chvilku strpení.", "I'm still answering the previous message, one moment please."),
            };
            self.send(chat, msg, None).await;
            return;
        }
        let present = (who == Who::Owner).then(|| Present::new(&self.hub));
        let r = self
            .run_agent_inner(chat, &project, text, mode_override, persona, who)
            .await;
        drop(present);
        if let Ok(mut a) = self.active.lock() {
            a.remove(chat);
        }
        if let Err(e) = r {
            match who {
                Who::Owner => {
                    self.send(chat, &format!("✗ {e}"), None).await;
                }
                Who::Public => {
                    tracing::warn!("{} (veřejný chat {chat}): {e}", self.name());
                    let msg = if e.downcast_ref::<HubBusy>().is_some() {
                        self.t("Teď mám plné ruce, zkus to prosím za chvíli.", "I'm busy right now, please try again in a while.")
                    } else {
                        self.t("Promiň, teď se mi odpověď nepovedla. Zkus to prosím později.", "Sorry, I couldn't answer that. Please try later.")
                    };
                    self.send(chat, msg, None).await;
                }
            }
        }
    }

    async fn run_agent_inner(
        &self,
        chat: &str,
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
                bail!(self.t("agent teď pracuje jinde (desktop/API) – zkus to za chvíli", "the agent is working elsewhere (desktop/API), try again in a while"));
            }
            return Err(e);
        }
        self.audit(
            &self.kind("message"),
            json!({"chat_id": chat, "session_id": session_id, "project": project, "mode": mode,
                   "chars": text.chars().count()}),
        )
        .await;
        let progress = if quiet {
            self.typing(chat).await;
            None
        } else {
            self.send(chat, self.t("⏳ Pracuji…", "⏳ Working…"), None).await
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
                            // opravený pravopis nahradí konec už napsaného textu
                            "message.assistant.corrected" if sub.is_none() => {
                                let drop = ev.payload["replace_chars"].as_u64().unwrap_or(0) as usize;
                                let keep = answer.chars().count().saturating_sub(drop);
                                answer = answer.chars().take(keep).collect();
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
                                steps.push(format!("⛔ {}: {}", self.t("zamítnuto", "denied"), ev.payload["reason"].as_str().unwrap_or("")));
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
                    if dirty && let Some(p) = &progress {
                        dirty = false;
                        let body = format!(
                            "{} ({} s)\n{}{}",
                            self.t("⏳ Pracuji…", "⏳ Working…"),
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
                "Completed" => self.t("✓ Hotovo", "✓ Done").to_string(),
                "Cancelled" => self.t("■ Zastaveno", "■ Stopped").to_string(),
                s => format!("✗ {}: {s}", self.t("Skončilo", "Ended")),
            },
            tools_count(outcome["tool_calls"].as_u64().unwrap_or(0), self.en()),
            outcome["elapsed_s"].as_f64().unwrap_or(started.elapsed().as_secs_f64())
        );
        if let Some(p) = &progress {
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
                self.t("Promiň, teď se mi odpověď nepovedla. Zkus to prosím znovu.", "Sorry, I couldn't answer that. Please try again.").to_string()
            } else {
                redact(&reply)
            };
            self.send_long(chat, &reply, None).await;
            return Ok(());
        }
        let keyboard = outcome["plan_ready"].as_bool().unwrap_or(false).then(|| {
            vec![
                vec![(self.t("Provést, úpravy bez ptaní", "Do it, edit without asking").to_string(), "plan:accept-edits".to_string())],
                vec![(self.t("Provést, každou změnu potvrdím", "Do it, I'll confirm each change").into(), "plan:ask".into())],
                vec![(self.t("Napíšu připomínky", "I have comments").into(), "plan:feedback".into())],
            ]
        });
        let env = hub.env();
        let (reply, files) = attachments(&reply, &env.data_dir().join("blobs"), &golem_app::media::media_dir(env));
        let mut failed = String::new();
        for (file, about) in &files {
            if let Err(e) = self.channel.send_file(chat, file, &head_chars(&redact(about), 900)).await {
                tracing::warn!("{e}");
                let about = head_chars(about, 80);
                failed = if self.en() {
                    format!("\n\n(The attachment \u{201c}{about}\u{201d} couldn't be sent, you'll find it in the Golem window.)")
                } else {
                    format!("\n\n(Přílohu „{about}“ se nepodařilo poslat, najdeš ji v okně Golema.)")
                };
            }
        }
        let reply = format!("{}{failed}", reply.trim_end());
        if !reply.trim().is_empty() {
            self.send_long(chat, &redact(&reply), keyboard).await;
        } else if keyboard.is_some() {
            self.send(chat, self.t("Plán je hotový.", "The plan is ready."), keyboard).await;
        }
        Ok(())
    }

    /// Žádosti o schválení z hubu → zprávy s tlačítky; vyřízení → dopsat výsledek.
    async fn watch_hub(self: Arc<Self>) {
        use tokio::sync::broadcast::error::RecvError;
        let mut out = self.hub.out.subscribe();
        loop {
            match out.recv().await {
                Ok(m @ ServerMsg::ApprovalRequest { .. }) => {
                    // Práce zadaná odsud se ptá tady vždycky, jinak by mlčky čekala. Na ostatní odpoví,
                    // kdo sedí u okna; sem přijde, jen co zůstalo viset, a jen když to uživatel chce.
                    let wait = self.cfg.approvals_after_s;
                    if self.runs(&m) || (self.cfg.approvals && wait == 0) {
                        self.send_approval(m).await;
                    } else if self.cfg.approvals {
                        let me = self.clone();
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_secs(wait)).await;
                            if let ServerMsg::ApprovalRequest { request_id, .. } = &m
                                && me.hub.approval_waits(request_id)
                            {
                                let id = request_id.clone();
                                me.send_approval(m).await;
                                // vyřízená během odesílání: výsledek už nikdo nedopíše
                                if !me.hub.approval_waits(&id) {
                                    me.close_approval(&id, me.t("→ vyřízeno jinde", "→ handled elsewhere")).await;
                                }
                            }
                        });
                    }
                }
                Ok(ServerMsg::ApprovalResolved { request_id, answer }) => {
                    self.close_approval(&request_id, &format!("→ {}", answer_label(&answer, self.en()))).await;
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            }
        }
    }

    /// Vede chat, který se ptá, právě tenhle bot?
    fn runs(&self, m: &ServerMsg) -> bool {
        let ServerMsg::ApprovalRequest { session_id: Some(id), .. } = m else { return false };
        let active = self.active.lock().map(|a| a.clone()).unwrap_or_default();
        active.iter().any(|c| self.chat(c).session_id.as_ref() == Some(id))
    }

    async fn close_approval(&self, request_id: &str, result: &str) {
        let msgs = self.approval_msgs.lock().ok().and_then(|mut a| a.remove(request_id)).unwrap_or_default();
        for a in msgs {
            self.edit(&a.chat, &a.msg, &format!("{}\n\n{result}", a.text), None).await;
        }
    }

    async fn send_approval(&self, m: ServerMsg) {
        let ServerMsg::ApprovalRequest { request_id, tool, args, reason, risk, .. } = m else { return };
        let text = format!(
            "🔐 {}\n{}: {tool} ({} {})\n{}: {reason}\n\n{}",
            self.t("Agent žádá o povolení", "The agent asks for permission"),
            self.t("Nástroj", "Tool"),
            self.t("riziko", "risk"),
            serde_json::to_value(risk).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default(),
            self.t("Pravidlo", "Rule"),
            approval_detail(&args)
        );
        let kb: Buttons = vec![
            [(self.t("Povolit jednou", "Allow once"), "once"), (self.t("V relaci", "In this chat"), "session"), (self.t("Zamítnout", "Deny"), "deny")]
                .map(|(label, answer)| (label.to_string(), format!("ap:{request_id}:{answer}")))
                .to_vec(),
        ];
        let mut sent = Vec::new();
        for user in self.owners() {
            if let Some(m) = self.send(&user, &text, Some(kb.clone())).await {
                sent.push(SentApproval { chat: user, msg: m, text: text.clone() });
            }
        }
        if let Ok(mut a) = self.approval_msgs.lock() {
            a.insert(request_id, sent);
        }
    }

    /// Notifikace démonu vlastníkům bota. Bez druhů, které bot posílá sám (schvalování, cron
    /// úlohy) a bez konce běhu agenta (relace odsud hlásí bot, ostatní patří do UI).
    async fn watch_notifications(self: Arc<Self>, mut rx: broadcast::Receiver<golem_app::notify::Notification>) {
        use tokio::sync::broadcast::error::RecvError;
        loop {
            match rx.recv().await {
                Ok(n) => {
                    if skips(&n.kind) {
                        continue;
                    }
                    let icon = match n.level.as_str() {
                        "error" => "⛔",
                        "warn" => "⚠️",
                        _ => "🔔",
                    };
                    let n = if self.en() { n.english() } else { n };
                    let text = format!("{icon} {}\n{}", n.title, redact(&head_chars(&n.body, 1000)));
                    for user in self.owners() {
                        self.send(&user, &text, None).await;
                    }
                }
                Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            }
        }
    }

    /// Výsledky naplánovaných úloh (`golem cron`).
    async fn watch_tasks(self: Arc<Self>, mut rx: broadcast::Receiver<Value>) {
        use tokio::sync::broadcast::error::RecvError;
        loop {
            match rx.recv().await {
                Ok(t) => {
                    let text = format!(
                        "🗓 {} {}: {} {} {:.0} s\n\n{}",
                        self.t("Úloha", "Task"),
                        t["name"].as_str().filter(|s| !s.is_empty()).or(t["task_id"].as_str()).unwrap_or("?"),
                        t["status"].as_str().unwrap_or("?"),
                        self.t("za", "in"),
                        t["elapsed_s"].as_f64().unwrap_or(0.0),
                        redact(&head_chars(
                            t["final_text"].as_str().filter(|s| !s.trim().is_empty())
                                .or(t["error"].as_str()).unwrap_or(""),
                            3000
                        ))
                    );
                    for user in self.owners() {
                        self.send_long(&user, &text, None).await;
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
    fn command_parsing() {
        assert_eq!(parse_command("/projekt C:\\x y"), Some(("projekt".into(), "C:\\x y".into())));
        assert_eq!(parse_command("/STOP@golem_bot"), Some(("stop".into(), String::new())));
        assert_eq!(parse_command("ahoj /stop"), None);
    }

    /// Nabídka má v obou jazycích stejné příkazy a Telegram bere jen malá písmena bez diakritiky.
    #[test]
    fn commands_in_both_languages() {
        for en in [false, true] {
            assert!(commands(en).iter().all(|(name, about, _)| name.bytes().all(|b| b.is_ascii_lowercase()) && !about.is_empty()));
            for (name, _, _) in commands(en) {
                assert!(help("Telegram", en).contains(&format!("/{name}")) || *name == "help", "{name}");
            }
        }
        let czech = |t: &str| t.chars().any(|c| "ěščřžýáíéúůťďň".contains(c));
        assert!(!czech(&help("Telegram", true)) && !czech(WELCOME_EN) && !czech(CONFIRM_EN));
        assert!(!commands(true).iter().any(|(_, about, arg)| czech(about) || arg.is_some_and(czech)));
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

    #[test]
    fn plural() {
        assert_eq!(tools_count(0, false), "0 nástrojů");
        assert_eq!(tools_count(1, false), "1 nástroj");
        assert_eq!(tools_count(3, false), "3 nástroje");
        assert_eq!(tools_count(12, false), "12 nástrojů");
        assert_eq!(tools_count(1, true), "1 tool");
        assert_eq!(tools_count(3, true), "3 tools");
    }

    /// Obrázky z odpovědi se posílají jako soubory; co v knihovně není nebo vede jinam, zůstane textem.
    #[test]
    fn pictures_in_the_answer_become_files() {
        let dir = std::env::temp_dir().join(format!("golem-att-{}", ulid::Ulid::new()));
        let (hash, png) = ("ab".repeat(32), b"\x89PNG\r\n\x1a\nobsah");
        let (blobs, library) = (dir.join("blobs"), dir.join("media"));
        std::fs::create_dir_all(blobs.join("ab/ab")).unwrap();
        std::fs::create_dir_all(library.join("2026-12")).unwrap();
        std::fs::write(blobs.join("ab/ab").join(&hash), png).unwrap();
        std::fs::write(library.join("2026-12/a.mp3"), "ID3").unwrap();
        std::fs::write(dir.join("tajne.png"), png).unwrap();
        let text = format!(
            "Tady je plocha:\n\n![Plocha](b3:{})\n\na písnička ![ píseň ](golem-media:2026-12/a.mp3). Konec ![x](../tajne.png) ![y](b3:0123456789ab) ![",
            &hash[..12]
        );
        let (rest, files) = attachments(&text, &blobs, &library);
        assert_eq!(rest, "Tady je plocha:\n\n\n\na písnička . Konec ![x](../tajne.png) ![y](b3:0123456789ab) ![");
        let got: Vec<_> = files.iter().map(|(f, about)| (f.name.as_str(), f.mime, about.as_str())).collect();
        assert_eq!(got, [("golem-1.png", "image/png", "Plocha"), ("golem-2.mp3", "audio/mpeg", "píseň")]);
        assert_eq!(files[0].0.bytes, png);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn approval_text() {
        let d = approval_detail(&json!({"path": "a.txt", "content": "x".repeat(2000)}));
        assert!(d.starts_with("a.txt\n\n") && d.chars().count() < 900);
        assert_eq!(approval_detail(&json!({"command": "git push"})), "git push");
    }
}
