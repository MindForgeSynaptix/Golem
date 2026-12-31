//! Discord jako kanál pro [`crate::chatbot`].
//!
//! - Zprávy přicházejí přes Gateway (odchozí WebSocket), démon neotevírá žádný port. Bot odebírá jen
//!   soukromé zprávy (`DIRECT_MESSAGES`); jejich text Discord posílá i bez zvláštního oprávnění.
//!   Kdo smí psát, hlídá společná část.
//! - Odpovědi, tlačítka a příkazy `/projekt`, `/stav`, … jdou přes REST.
//! - Token bota je ve Windows Credential Manageru (`token_account`), nikdy v souboru ani logu.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use async_trait::async_trait;
use futures::{SinkExt, StreamExt};
use reqwest::Method;
use rustls_platform_verifier::BuilderVerifierExt;
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::{broadcast, watch};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

use crate::chatbot::{Attachment, BotConfig, Buttons, Channel, ChatBot, Sender, commands, split_message};
use crate::hub::Hub;
use crate::link::{BotInfo, ChatApp};

pub const API: &str = "https://discord.com/api/v10";
const MAX_LEN: usize = 1900;
/// Odebírané události: jen soukromé zprávy.
const INTENTS: u32 = 1 << 12;
/// Bez náhledů odkazů.
const SUPPRESS_EMBEDS: u32 = 1 << 2;
/// Odpověď vidí jen ten, kdo tlačítko stiskl.
const EPHEMERAL: u32 = 1 << 6;

/// Token z textu, který uživatel vložil: tři části oddělené tečkou.
pub fn find_token(text: &str) -> Option<&str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))).find(|w| {
        let p: Vec<usize> = w.split('.').map(str::len).collect();
        matches!(p[..], [id, time, key] if (20..=40).contains(&id) && (5..=8).contains(&time) && (25..=80).contains(&key))
    })
}

/// REST API Discordu.
pub struct Api {
    http: reqwest::Client,
    base: String,
    token: String,
    /// Uživatel → jeho soukromý kanál s botem.
    channels: Mutex<HashMap<String, String>>,
}

impl Api {
    pub fn new(api_url: &str, token: &str) -> Self {
        Self {
            http: reqwest::Client::builder().connect_timeout(Duration::from_secs(15)).build().unwrap_or_default(),
            base: api_url.trim_end_matches('/').into(),
            token: token.into(),
            channels: Mutex::new(HashMap::new()),
        }
    }

    /// `path` se do chyb nepíše: u odpovědí na příkazy obsahuje jednorázový token.
    async fn call(&self, method: Method, what: &str, path: &str, body: Option<Value>) -> anyhow::Result<Value> {
        self.request(method, what, path, |r| match &body {
            Some(b) => r.json(b),
            None => r,
        })
        .await
    }

    async fn request(
        &self,
        method: Method,
        what: &str,
        path: &str,
        fill: impl Fn(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
    ) -> anyhow::Result<Value> {
        for attempt in 0.. {
            let r = self
                .http
                .request(method.clone(), format!("{}{path}", self.base))
                .header("Authorization", format!("Bot {}", self.token))
                .header("User-Agent", concat!("DiscordBot (https://github.com/MindForgeSynaptix/Golem, ", env!("CARGO_PKG_VERSION"), ")"))
                .timeout(Duration::from_secs(30));
            let r = fill(r).send().await.map_err(|e| anyhow!("Discord {what}: {}", e.without_url()))?;
            let status = r.status();
            if status.as_u16() == 204 {
                return Ok(Value::Null);
            }
            let v: Value = r.json().await.unwrap_or_default();
            if status.is_success() {
                return Ok(v);
            }
            if status.as_u16() == 429 && attempt < 3 {
                let wait = v["retry_after"].as_f64().unwrap_or(1.0).clamp(0.1, 30.0);
                tokio::time::sleep(Duration::from_secs_f64(wait)).await;
                continue;
            }
            bail!("Discord {what}: {}", v["message"].as_str().map_or_else(|| status.to_string(), |m| format!("{m} ({})", status.as_u16())));
        }
        unreachable!("smyčka končí návratem")
    }

    /// Komu token patří a ID aplikace pro pozvánku.
    pub async fn me(&self) -> anyhow::Result<BotInfo> {
        let me = self.call(Method::GET, "účet bota", "/users/@me", None).await?;
        let app = self.call(Method::GET, "aplikace", "/applications/@me", None).await?;
        let text = |v: &Value, k: &str| v[k].as_str().map(String::from).with_context(|| format!("Discord neposlal {k} bota"));
        Ok(BotInfo { name: text(&me, "username")?, id: text(&me, "id")?, app: text(&app, "id")? })
    }

    /// Nabídka příkazů po napsání `/`, jen v soukromém chatu s botem.
    async fn register_commands(&self, app: &str, en: bool) -> anyhow::Result<()> {
        let list: Vec<Value> = commands(en)
            .iter()
            .map(|(name, about, arg)| {
                let options: Vec<Value> =
                    arg.iter().map(|a| json!({"type": 3, "name": if en { "value" } else { "hodnota" }, "description": a, "required": false})).collect();
                json!({"type": 1, "name": name, "description": about, "options": options, "contexts": [1], "integration_types": [0]})
            })
            .collect();
        self.call(Method::PUT, "nabídka příkazů", &format!("/applications/{app}/commands"), Some(json!(list))).await?;
        Ok(())
    }

    fn remember(&self, user: &str, channel: &str) {
        if let Ok(mut c) = self.channels.lock() {
            c.insert(user.into(), channel.into());
        }
    }

    async fn channel(&self, user: &str) -> anyhow::Result<String> {
        if let Some(c) = self.channels.lock().ok().and_then(|c| c.get(user).cloned()) {
            return Ok(c);
        }
        let v = self.call(Method::POST, "soukromý chat", "/users/@me/channels", Some(json!({"recipient_id": user}))).await?;
        let id = v["id"].as_str().context("Discord neposlal ID chatu")?.to_string();
        self.remember(user, &id);
        Ok(id)
    }

    async fn respond(&self, i: &Value, body: Value) {
        let (Some(id), Some(token)) = (i["id"].as_str(), i["token"].as_str()) else { return };
        if let Err(e) = self.call(Method::POST, "odpověď na příkaz", &format!("/interactions/{id}/{token}/callback"), Some(body)).await {
            tracing::warn!("{e}");
        }
    }
}

fn components(buttons: &Buttons) -> Value {
    json!(
        buttons
            .iter()
            .map(|row| {
                let row: Vec<Value> = row
                    .iter()
                    .map(|(label, data)| {
                        // zelené povolení, červené zamítnutí, ostatní šedé
                        let style = if data.ends_with(":once") { 3 } else if data.ends_with(":deny") { 4 } else { 2 };
                        json!({"type": 2, "style": style, "label": label, "custom_id": data})
                    })
                    .collect();
                json!({"type": 1, "components": row})
            })
            .collect::<Vec<_>>()
    )
}

#[async_trait]
impl Channel for Api {
    fn app(&self) -> ChatApp {
        ChatApp::Discord
    }

    /// Zpráva Discordu má nejvýš 2000 znaků.
    fn max_len(&self) -> usize {
        MAX_LEN
    }

    async fn send(&self, chat: &str, text: &str, buttons: &Buttons) -> anyhow::Result<String> {
        let channel = self.channel(chat).await?;
        // text od agenta nesmí nikoho označit
        let body = json!({"content": text, "components": components(buttons), "flags": SUPPRESS_EMBEDS, "allowed_mentions": {"parse": []}});
        let m = self.call(Method::POST, "zpráva", &format!("/channels/{channel}/messages"), Some(body)).await?;
        Ok(m["id"].as_str().context("Discord neposlal ID zprávy")?.to_string())
    }

    async fn edit(&self, chat: &str, msg: &str, text: &str, buttons: &Buttons) -> anyhow::Result<()> {
        let channel = self.channel(chat).await?;
        let body = json!({"content": text, "components": components(buttons), "allowed_mentions": {"parse": []}});
        self.call(Method::PATCH, "úprava zprávy", &format!("/channels/{channel}/messages/{msg}"), Some(body)).await?;
        Ok(())
    }

    async fn send_file(&self, chat: &str, file: &Attachment, caption: &str) -> anyhow::Result<()> {
        let channel = self.channel(chat).await?;
        let about = json!({"content": caption, "allowed_mentions": {"parse": []}});
        let (kind, body) = file.multipart(&[("payload_json", about.to_string())], "files[0]");
        self.request(Method::POST, "příloha", &format!("/channels/{channel}/messages"), |r| {
            r.header("content-type", kind.as_str()).body(body.clone()).timeout(Duration::from_secs(180))
        })
        .await
        .map(|_| ())
    }

    async fn typing(&self, chat: &str) {
        if let Ok(channel) = self.channel(chat).await {
            let _ = self.call(Method::POST, "píše", &format!("/channels/{channel}/typing"), None).await;
        }
    }
}

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Přihlášení, na které jde po výpadku navázat; Discord pak doručí i zprávy z mezičasu.
struct Session {
    id: String,
    url: String,
}

/// Proč spojení skončilo.
enum End {
    Shutdown,
    /// Připojit znovu; `resume` = navázat na předchozí přihlášení.
    Again { resume: bool, why: String },
    /// Další pokus nemá smysl.
    Fatal(String),
}

fn again(why: impl ToString) -> End {
    End::Again { resume: true, why: why.to_string() }
}

/// Kódy zavření podle dokumentace Gateway.
fn closed(frame: Option<CloseFrame>) -> End {
    let Some(f) = frame else { return again("spojení se přerušilo") };
    match u16::from(f.code) {
        4004 => End::Fatal("Unauthorized".into()),
        c @ 4010..=4014 => End::Fatal(format!("Discord spojení odmítl ({c} {})", f.reason)),
        c @ (4007 | 4009) => End::Again { resume: false, why: format!("Discord ukončil přihlášení ({c})") },
        c => again(format!("Discord zavřel spojení ({c})")),
    }
}

async fn connect(url: &str) -> anyhow::Result<Socket> {
    let url = format!("{}/?v=10&encoding=json", url.trim_end_matches('/'));
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_platform_verifier()?
        .with_no_client_auth();
    let open = tokio_tungstenite::connect_async_tls_with_config(url, None, false, Some(Connector::Rustls(Arc::new(tls))));
    let (ws, _) = tokio::time::timeout(Duration::from_secs(20), open)
        .await
        .map_err(|_| anyhow!("Discord neodpovídá"))?
        .map_err(|e| anyhow!("Discord: spojení se nepovedlo: {e}"))?;
    Ok(ws)
}

pub struct DiscordBot {
    api: Arc<Api>,
    pub bot: Arc<ChatBot>,
    app: Mutex<String>,
}

fn sender(user: &Value) -> Sender {
    let text = |k: &str| user[k].as_str().unwrap_or("").to_string();
    Sender { id: text("id"), username: text("username"), name: text("global_name") }
}

/// Náhodný díl 0–1, ať se po výpadku nehlásí všichni ve stejnou chvíli.
fn jitter() -> f64 {
    let mut b = [0u8; 1];
    let _ = getrandom::fill(&mut b);
    f64::from(b[0]) / 255.0
}

impl DiscordBot {
    pub fn new(api_url: &str, token: &str, cfg: BotConfig, hub: Arc<Hub>) -> Arc<Self> {
        let api = Arc::new(Api::new(api_url, token));
        Arc::new(Self { bot: ChatBot::new(cfg, hub, api.clone()), api, app: Mutex::default() })
    }

    fn error(&self, e: Option<&str>) {
        self.bot.hub.link_error(ChatApp::Discord, e);
    }

    /// Hlavní smyčka; skončí, když `shutdown` přejde na `true`.
    pub async fn run(self: Arc<Self>, mut shutdown: watch::Receiver<bool>, tasks: Option<broadcast::Receiver<Value>>) {
        // bez sítě při startu zkoušet dál; špatný token = vypnout
        let mut backoff = 2u64;
        let gateway = loop {
            match self.start().await {
                Ok(url) => break url,
                Err(e) if e.to_string().contains("Unauthorized") => {
                    tracing::warn!("Discord vypnut: {e}");
                    self.error(Some(&e.to_string()));
                    return;
                }
                Err(e) => {
                    tracing::warn!("{e} – další pokus za {backoff} s");
                    self.error(Some(&e.to_string()));
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}
                        _ = shutdown.changed() => return,
                    }
                    backoff = (backoff * 2).min(300);
                }
            }
        };
        let _watchers = self.bot.watch(tasks);
        let mut session: Option<Session> = None;
        let mut seq = Value::Null;
        let mut backoff = 1u64;
        while !*shutdown.borrow() {
            let mut ready = false;
            match self.listen(&gateway, &mut session, &mut seq, &mut ready, &mut shutdown).await {
                End::Shutdown => return,
                End::Fatal(e) => {
                    tracing::warn!("Discord vypnut: {e}");
                    self.error(Some(&e));
                    return;
                }
                End::Again { resume, why } => {
                    if !resume {
                        session = None;
                    }
                    if ready {
                        backoff = 1;
                    } else {
                        // jednotlivé přepojení je běžný provoz, hlásit až opakovaný neúspěch
                        self.error(Some(&why));
                    }
                    tracing::debug!("{why} – další pokus za {backoff} s");
                    let wait = Duration::from_secs_f64(backoff as f64 + jitter());
                    tokio::select! {
                        _ = tokio::time::sleep(wait) => {}
                        _ = shutdown.changed() => return,
                    }
                    backoff = (backoff * 2).min(60);
                }
            }
        }
    }

    /// Ověří token, nahraje příkazy a vrátí adresu Gateway.
    async fn start(&self) -> anyhow::Result<String> {
        let me = self.api.me().await?;
        if let Err(e) = self.api.register_commands(&me.app, self.bot.en()).await {
            tracing::warn!("{e}");
        }
        let g = self.api.call(Method::GET, "adresa spojení", "/gateway/bot", None).await?;
        let url = g["url"].as_str().context("Discord neposlal adresu spojení")?.to_string();
        // denní limit přihlášení; jeho překročení by zneplatnilo token
        if g["session_start_limit"]["remaining"].as_i64() == Some(0) {
            bail!("Discord dnes další přihlášení nepovolí, zkusím to později");
        }
        tracing::info!("Discord: bot {} pro {} uživatel(e)", me.name, self.bot.cfg.owners.len());
        *self.app.lock().unwrap_or_else(|e| e.into_inner()) = me.app;
        Ok(url)
    }

    /// Jedno spojení s Gateway od přihlášení po konec.
    async fn listen(
        self: &Arc<Self>,
        gateway: &str,
        session: &mut Option<Session>,
        seq: &mut Value,
        ready: &mut bool,
        shutdown: &mut watch::Receiver<bool>,
    ) -> End {
        let url = session.as_ref().map_or(gateway, |s| s.url.as_str());
        let mut ws = tokio::select! {
            r = connect(url) => match r {
                Ok(ws) => ws,
                // na adrese pro navázání nemusí být nikdo; příště znovu od začátku
                Err(e) => return End::Again { resume: false, why: e.to_string() },
            },
            _ = shutdown.changed() => return End::Shutdown,
        };
        let mut beat = tokio::time::interval(Duration::from_secs(3600));
        beat.tick().await;
        // první zpráva musí přijít hned, pak hlídá spojení potvrzování tepu
        let mut acked = true;
        let mut hello = false;
        let deadline = tokio::time::sleep(Duration::from_secs(20));
        tokio::pin!(deadline);
        loop {
            let msg = tokio::select! {
                m = ws.next() => m,
                _ = beat.tick() => {
                    if !acked {
                        // tiché spojení; jiný kód než 1000, aby šlo navázat
                        let _ = ws.close(Some(CloseFrame { code: 4000.into(), reason: "".into() })).await;
                        return again("Discord přestal odpovídat");
                    }
                    acked = false;
                    if let Err(e) = ws.send(Message::text(json!({"op": 1, "d": seq}).to_string())).await {
                        return again(e);
                    }
                    continue;
                }
                _ = &mut deadline, if !hello => return again("Discord neodpovídá"),
                _ = shutdown.changed() => {
                    let _ = ws.close(None).await;
                    return End::Shutdown;
                }
            };
            let text = match msg {
                Some(Ok(Message::Text(t))) => t,
                Some(Ok(Message::Close(f))) => return closed(f),
                Some(Ok(_)) => continue,
                Some(Err(e)) => return again(e),
                None => return again("spojení se přerušilo"),
            };
            let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
            if v["s"].is_number() {
                *seq = v["s"].clone();
            }
            let d = &v["d"];
            match v["op"].as_u64() {
                Some(10) => {
                    hello = true;
                    let every = Duration::from_millis(d["heartbeat_interval"].as_u64().unwrap_or(41_250).max(100));
                    beat = tokio::time::interval_at(tokio::time::Instant::now() + every.mul_f64(jitter()), every);
                    let login = match session {
                        Some(s) => json!({"op": 6, "d": {"token": self.api.token, "session_id": s.id, "seq": seq}}),
                        None => json!({"op": 2, "d": {"token": self.api.token, "intents": INTENTS,
                                       "properties": {"os": std::env::consts::OS, "browser": "golem", "device": "golem"}}}),
                    };
                    if let Err(e) = ws.send(Message::text(login.to_string())).await {
                        return again(e);
                    }
                }
                Some(11) => acked = true,
                Some(1) => {
                    if let Err(e) = ws.send(Message::text(json!({"op": 1, "d": seq}).to_string())).await {
                        return again(e);
                    }
                }
                Some(7) => {
                    let _ = ws.close(Some(CloseFrame { code: 4000.into(), reason: "".into() })).await;
                    return again("Discord žádá o nové spojení");
                }
                Some(9) => return End::Again { resume: d.as_bool() == Some(true), why: "Discord přihlášení nepřijal".into() },
                Some(0) => {
                    let kind = v["t"].as_str().unwrap_or("");
                    if kind == "READY" {
                        *session = d["session_id"].as_str().map(|id| Session {
                            id: id.into(),
                            url: d["resume_gateway_url"].as_str().unwrap_or(gateway).into(),
                        });
                    }
                    if matches!(kind, "READY" | "RESUMED") {
                        *ready = true;
                        self.error(None);
                        continue;
                    }
                    let (me, kind, d) = (self.clone(), kind.to_string(), d.clone());
                    tokio::spawn(async move {
                        match kind.as_str() {
                            "MESSAGE_CREATE" => me.message(&d).await,
                            "INTERACTION_CREATE" => me.interaction(&d).await,
                            _ => {}
                        }
                    });
                }
                _ => {}
            }
        }
    }

    async fn message(&self, m: &Value) {
        // jen lidé v soukromém chatu, obyčejná zpráva nebo odpověď na zprávu
        if !m["guild_id"].is_null() || m["author"]["bot"] == true || !matches!(m["type"].as_i64(), Some(0 | 19)) {
            return;
        }
        let from = sender(&m["author"]);
        if let Some(c) = m["channel_id"].as_str() {
            self.api.remember(&from.id, c);
        }
        let age = m["timestamp"]
            .as_str()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .map_or(0, |t| (chrono::Utc::now() - t.with_timezone(&chrono::Utc)).num_seconds());
        self.bot.message(&from, m["content"].as_str().filter(|t| !t.is_empty()), age).await;
    }

    /// Příkaz z nabídky nebo tlačítko pod zprávou. Discord čeká na odpověď 3 sekundy.
    async fn interaction(&self, i: &Value) {
        if !i["guild_id"].is_null() {
            return;
        }
        let from = sender(&i["user"]);
        if let Some(c) = i["channel_id"].as_str() {
            self.api.remember(&from.id, c);
        }
        match i["type"].as_i64() {
            Some(2) => {
                if !self.bot.allowed(&from).await {
                    return self.api.respond(i, json!({"type": 4, "data": {"content": self.bot.t("Nemáš oprávnění.", "You don't have permission."), "flags": EPHEMERAL}})).await;
                }
                self.api.respond(i, json!({"type": 5})).await;
                let arg = i["data"]["options"][0]["value"].as_str().unwrap_or("").trim();
                let reply = self.bot.command(&from.id, i["data"]["name"].as_str().unwrap_or(""), arg).await;
                let mut parts = split_message(&reply, MAX_LEN).into_iter();
                let app = self.app.lock().map(|a| a.clone()).unwrap_or_default();
                let path = format!("/webhooks/{app}/{}/messages/@original", i["token"].as_str().unwrap_or(""));
                let body = json!({"content": parts.next(), "allowed_mentions": {"parse": []}});
                if let Err(e) = self.api.call(Method::PATCH, "odpověď na příkaz", &path, Some(body)).await {
                    tracing::warn!("{e}");
                }
                for p in parts {
                    let _ = self.api.send(&from.id, &p, &vec![]).await;
                }
            }
            Some(3) => {
                let done = self.bot.action(&from, i["data"]["custom_id"].as_str().unwrap_or("")).await;
                let body = match (done.ok, done.clear) {
                    (true, true) => json!({"type": 7, "data": {"components": []}}),
                    // výsledek dopíše do zprávy společná část
                    (true, false) => json!({"type": 6}),
                    _ => json!({"type": 4, "data": {"content": done.text, "flags": EPHEMERAL}}),
                };
                self.api.respond(i, body).await;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::ServerMsg;
    use axum::extract::ws::{Message as Ws, WebSocketUpgrade};
    use axum::extract::{Path, State};

    const OWNER: &str = "1187612345678901235";

    /// Náhradní Discord: REST si volání zapisuje, Gateway posílá, co mu test předá.
    struct Mock {
        calls: Mutex<Vec<(String, Value)>>,
        /// Co bot poslal do Gateway.
        sent: Mutex<Vec<Value>>,
        push: broadcast::Sender<Value>,
        url: Mutex<String>,
    }

    impl Mock {
        async fn calls(&self, n: usize) -> Vec<(String, Value)> {
            for _ in 0..100 {
                if self.calls.lock().unwrap().len() >= n {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
            self.calls.lock().unwrap().clone()
        }

        async fn op(&self, op: u64, n: usize) -> Vec<Value> {
            let get = || self.sent.lock().unwrap().iter().filter(|v| v["op"] == op).cloned().collect::<Vec<_>>();
            for _ in 0..200 {
                if get().len() >= n {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
            get()
        }
    }

    async fn mock() -> Arc<Mock> {
        let m = Arc::new(Mock { calls: Mutex::default(), sent: Mutex::default(), push: broadcast::channel(32).0, url: Mutex::default() });
        let rest = |State(m): State<Arc<Mock>>, method: axum::http::Method, Path(path): Path<String>, headers: axum::http::HeaderMap, body: String| async move {
            use axum::http::StatusCode;
            if headers["authorization"] != "Bot test-token" {
                return (StatusCode::UNAUTHORIZED, axum::Json(json!({"message": "401: Unauthorized", "code": 0})));
            }
            let body: Value = serde_json::from_str(&body).unwrap_or_default();
            let gateway = m.url.lock().unwrap().replace("http", "ws") + "/ws";
            let v = match (method.as_str(), path.as_str()) {
                ("GET", "users/@me") => json!({"id": "77", "username": "golem_bot"}),
                ("GET", "applications/@me") => json!({"id": "88"}),
                ("GET", "gateway/bot") => json!({"url": gateway, "session_start_limit": {"remaining": 5}}),
                _ => {
                    let mut c = m.calls.lock().unwrap();
                    c.push((format!("{method} {path}"), body));
                    json!({"id": format!("m{}", c.len())})
                }
            };
            (StatusCode::OK, axum::Json(v))
        };
        let gateway = |State(m): State<Arc<Mock>>, up: WebSocketUpgrade| async move {
            up.on_upgrade(move |mut ws| async move {
                let mut push = m.push.subscribe();
                let send = |v: Value| Ws::Text(v.to_string().into());
                ws.send(send(json!({"op": 10, "d": {"heartbeat_interval": 400}}))).await.unwrap();
                loop {
                    tokio::select! {
                        r = ws.recv() => {
                            let Some(Ok(Ws::Text(t))) = r else { return };
                            let v: Value = serde_json::from_str(&t).unwrap();
                            m.sent.lock().unwrap().push(v.clone());
                            let url = m.url.lock().unwrap().replace("http", "ws") + "/ws";
                            let answer = match v["op"].as_u64().unwrap() {
                                1 => json!({"op": 11}),
                                2 => json!({"op": 0, "s": 1, "t": "READY", "d": {"session_id": "S1", "resume_gateway_url": url}}),
                                _ => json!({"op": 0, "s": 9, "t": "RESUMED", "d": {}}),
                            };
                            if ws.send(send(answer)).await.is_err() { return }
                        }
                        Ok(v) = push.recv() => {
                            if let Some(code) = v["close"].as_u64() {
                                let _ = ws.send(Ws::Close(Some(axum::extract::ws::CloseFrame { code: code as u16, reason: "".into() }))).await;
                                // dočíst, co klient ještě poslal; jinak systém spojení utne i s důvodem konce
                                while let Some(Ok(_)) = ws.recv().await {}
                                return;
                            }
                            if ws.send(send(v)).await.is_err() { return }
                        }
                    }
                }
            })
        };
        let app = axum::Router::new().route("/ws/", axum::routing::get(gateway)).route("/api/{*path}", axum::routing::any(rest)).with_state(m.clone());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        *m.url.lock().unwrap() = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        m
    }

    async fn start(m: &Mock, token: &str) -> (Arc<DiscordBot>, Arc<Hub>, watch::Sender<bool>, tokio::task::JoinHandle<()>) {
        let dir = std::env::temp_dir().join(format!("golem-dc-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Arc::new(golem_store::SqliteStore::open(dir.join("golem.db")).await.unwrap());
        let hub = Hub::new(crate::test_env(&dir), store);
        let cfg = BotConfig {
            project: Some(dir.to_string_lossy().to_string()),
            mode: "ask".into(),
            modes: vec!["ask".into(), "plan".into()],
            approvals: true,
            approvals_after_s: 0,
            notify_tasks: false,
            notify_all: false,
            max_age_s: 300,
            owners: vec![OWNER.into()],
            state_file: dir.join("discord/state.json"),
            public: None,
        };
        let url = format!("{}/api", m.url.lock().unwrap());
        let bot = DiscordBot::new(&url, token, cfg, hub.clone());
        let (tx, rx) = watch::channel(false);
        let task = tokio::spawn(bot.clone().run(rx, None));
        (bot, hub, tx, task)
    }

    fn message(from: &str, text: &str, extra: Value) -> Value {
        let mut d = json!({"type": 0, "channel_id": format!("dm{from}"), "content": text, "timestamp": chrono::Utc::now().to_rfc3339(),
                           "author": {"id": from, "username": "eva", "global_name": "Eva"}});
        d.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        json!({"op": 0, "s": 5, "t": "MESSAGE_CREATE", "d": d})
    }

    #[tokio::test]
    async fn answers_only_the_owner_in_private() {
        let m = mock().await;
        let (bot, hub, stop, task) = start(&m, "test-token").await;
        let login = &m.op(2, 1).await[0]["d"];
        assert_eq!((login["intents"].as_u64(), login["token"].as_str()), (Some(4096), Some("test-token")));
        // nabídka příkazů jen pro soukromý chat s botem
        let (path, commands) = m.calls(1).await[0].clone();
        assert_eq!(path, "PUT applications/88/commands");
        assert!(commands.as_array().unwrap().iter().all(|c| c["contexts"] == json!([1]) && c["description"].as_str().unwrap().len() <= 100));

        tokio::time::sleep(Duration::from_millis(100)).await;
        for v in [
            message("999", "/rezim plan", json!({})),
            message(OWNER, "/rezim plan", json!({"guild_id": "1"})),
            message(OWNER, "/rezim plan", json!({"author": {"id": OWNER, "bot": true}})),
            message(OWNER, "/rezim bypass", json!({})),
        ] {
            m.push.send(v).unwrap();
        }
        let calls = m.calls(2).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(m.calls.lock().unwrap().len(), 2, "{calls:?}");
        assert_eq!(calls[1].0, format!("POST channels/dm{OWNER}/messages"));
        assert!(calls[1].1["content"].as_str().unwrap().contains("bypass přes Discord nejde"), "{calls:?}");
        assert_eq!(calls[1].1["allowed_mentions"], json!({"parse": []}));
        assert!(bot.bot.unknown_seen.lock().unwrap().contains("999"));

        // příkaz z nabídky: potvrdit hned, odpověď dopsat
        let slash = |from: &str, id: &str| json!({"op": 0, "s": 6, "t": "INTERACTION_CREATE", "d": {"id": id, "token": "tok", "type": 2, "channel_id": format!("dm{from}"),
            "user": {"id": from, "username": "x"}, "data": {"name": "rezim", "options": [{"name": "hodnota", "value": "plan"}]}}});
        m.push.send(slash(OWNER, "i1")).unwrap();
        let calls = m.calls(4).await;
        assert_eq!((calls[2].0.as_str(), &calls[2].1), ("POST interactions/i1/tok/callback", &json!({"type": 5})));
        assert_eq!((calls[3].0.as_str(), calls[3].1["content"].as_str()), ("PATCH webhooks/88/tok/messages/@original", Some("Režim: plan")));
        assert_eq!(bot.bot.chat(OWNER).mode.as_deref(), Some("plan"));
        m.push.send(slash("999", "i2")).unwrap();
        assert_eq!(m.calls(5).await[4].1["data"]["content"], "Nemáš oprávnění.");

        // žádost o svolení: tlačítka, cizí nic neschválí, výsledek se dopíše
        let _ = hub.out.send(ServerMsg::ApprovalRequest {
            request_id: "R1".into(),
            session_id: None,
            tool: "shell".into(),
            args: json!({"command": "echo token=abc123def"}),
            reason: "shell-write".into(),
            risk: golem_types::Risk::Medium,
        });
        let calls = m.calls(6).await;
        assert!(!calls[5].1["content"].as_str().unwrap().contains("abc123def"));
        assert_eq!(calls[5].1["components"][0]["components"][0]["custom_id"], "ap:R1:once");
        m.push.send(json!({"op": 0, "s": 7, "t": "INTERACTION_CREATE", "d": {"id": "i3", "token": "tok", "type": 3, "channel_id": "dm999",
            "user": {"id": "999"}, "data": {"custom_id": "ap:R1:once"}}})).unwrap();
        assert_eq!(m.calls(7).await[6].1["data"]["content"], "Nemáš oprávnění.");
        let _ = hub.out.send(ServerMsg::ApprovalResolved { request_id: "R1".into(), answer: "deny".into() });
        let calls = m.calls(8).await;
        assert_eq!(calls[7].0, format!("PATCH channels/dm{OWNER}/messages/m6"));
        assert!(calls[7].1["content"].as_str().unwrap().ends_with("→ ✗ Zamítnuto") && calls[7].1["components"] == json!([]));

        stop.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(5), task).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn keeps_the_connection_and_resumes() {
        let m = mock().await;
        let (_bot, _hub, stop, task) = start(&m, "test-token").await;
        assert_eq!(m.op(2, 1).await.len(), 1);
        assert!(m.op(1, 2).await.len() >= 2, "tep");
        // výpadek: naváže na stejné přihlášení od poslední události
        m.push.send(json!({"op": 0, "s": 5, "t": "TYPING_START", "d": {}})).unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        m.push.send(json!({"close": 4000})).unwrap();
        let d = m.op(6, 1).await[0]["d"].clone();
        assert_eq!((d["session_id"].as_str(), d["seq"].as_u64()), (Some("S1"), Some(5)));
        // neplatné přihlášení: znovu od začátku
        tokio::time::sleep(Duration::from_millis(100)).await;
        m.push.send(json!({"op": 9, "d": false})).unwrap();
        assert_eq!(m.op(2, 2).await.len(), 2);
        // odvolaný token: konec bez dalších pokusů
        tokio::time::sleep(Duration::from_millis(100)).await;
        m.push.send(json!({"close": 4004})).unwrap();
        tokio::time::timeout(Duration::from_secs(5), task).await.unwrap().unwrap();
        assert_eq!(m.op(2, 2).await.len(), 2);
        drop(stop);
    }

    /// Skutečná adresa Discordu bez přihlášení: TLS, certifikát a první zpráva.
    /// `cargo test -p golem-server real_gateway -- --ignored`
    #[tokio::test]
    #[ignore = "potřebuje internet"]
    async fn real_gateway_says_hello() {
        let mut ws = connect("wss://gateway.discord.gg").await.unwrap();
        let Some(Ok(Message::Text(t))) = ws.next().await else { panic!("žádná zpráva") };
        let v: Value = serde_json::from_str(&t).unwrap();
        assert_eq!(v["op"], 10);
        assert!(v["d"]["heartbeat_interval"].as_u64().unwrap() > 1000);
    }

    #[tokio::test]
    async fn wrong_token_stops_the_bot() {
        let m = mock().await;
        let (_bot, hub, _stop, task) = start(&m, "bad").await;
        tokio::time::timeout(Duration::from_secs(5), task).await.unwrap().unwrap();
        assert!(m.sent.lock().unwrap().is_empty() && m.calls.lock().unwrap().is_empty());
        let e = hub.link_state(ChatApp::Discord).await["error"].as_str().unwrap().to_string();
        assert!(e.contains("Discord tenhle token nezná"), "{e}");
    }
}
