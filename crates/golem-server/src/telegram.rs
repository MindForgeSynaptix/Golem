//! Telegram jako kanál pro [`crate::chatbot`].
//!
//! - Bot API dlouhým dotazováním (`getUpdates`), démon neotevírá žádný port.
//! - Jen soukromé chaty; kdo smí psát, hlídá společná část.
//! - Token bota je ve Windows Credential Manageru (`token_account`), nikdy v souboru ani logu
//!   (chyby HTTP se vypisují bez URL, která token obsahuje).

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::{broadcast, watch};

use crate::chatbot::{Attachment, BotConfig, Buttons, Channel, ChatBot, Sender, commands};
use crate::hub::Hub;
use crate::link::{BotInfo, ChatApp};

pub const API: &str = "https://api.telegram.org";

/// Token z textu, který uživatel vložil; stačí celá zpráva od BotFathera.
pub fn find_token(text: &str) -> Option<&str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-'))).find(|w| {
        w.split_once(':').is_some_and(|(id, key)| {
            (6..=15).contains(&id.len())
                && id.bytes().all(|b| b.is_ascii_digit())
                && (30..=60).contains(&key.len())
                && !key.contains(':')
        })
    })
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
        self.result(method, self.http.post(format!("{}/{method}", self.base)).json(&body).timeout(timeout)).await
    }

    async fn upload(&self, method: &str, field: &str, fields: &[(&str, String)], file: &Attachment) -> anyhow::Result<()> {
        let (kind, body) = file.multipart(fields, field);
        let request = self.http.post(format!("{}/{method}", self.base)).header("content-type", kind).body(body);
        self.result(method, request.timeout(Duration::from_secs(180))).await.map(|_| ())
    }

    async fn result(&self, method: &str, request: reqwest::RequestBuilder) -> anyhow::Result<Value> {
        // chyby bez URL – obsahuje token
        let r = request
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

impl BotApi {
    /// Komu token patří.
    pub async fn me(&self) -> anyhow::Result<BotInfo> {
        let me = self.call("getMe", json!({}), Duration::from_secs(20)).await?;
        let name = me["username"].as_str().context("Telegram neposlal jméno bota")?.to_string();
        Ok(BotInfo { name, ..Default::default() })
    }
}

fn keyboard(buttons: &Buttons) -> Value {
    let rows: Vec<Vec<Value>> =
        buttons.iter().map(|r| r.iter().map(|(text, data)| json!({"text": text, "callback_data": data})).collect()).collect();
    json!({"inline_keyboard": rows})
}

#[async_trait]
impl Channel for BotApi {
    fn app(&self) -> ChatApp {
        ChatApp::Telegram
    }

    /// Zpráva Telegramu má nejvýš 4096 znaků.
    fn max_len(&self) -> usize {
        3900
    }

    async fn send(&self, chat: &str, text: &str, buttons: &Buttons) -> anyhow::Result<String> {
        let chat: i64 = chat.parse()?;
        let mut body = json!({"chat_id": chat, "text": text, "link_preview_options": {"is_disabled": true}});
        if !buttons.is_empty() {
            body["reply_markup"] = keyboard(buttons);
        }
        let m = self.call("sendMessage", body, Duration::from_secs(30)).await?;
        Ok(m["message_id"].as_i64().context("Telegram neposlal ID zprávy")?.to_string())
    }

    async fn edit(&self, chat: &str, msg: &str, text: &str, buttons: &Buttons) -> anyhow::Result<()> {
        let (chat, msg): (i64, i64) = (chat.parse()?, msg.parse()?);
        let body = json!({"chat_id": chat, "message_id": msg, "text": text,
                          "link_preview_options": {"is_disabled": true}, "reply_markup": keyboard(buttons)});
        match self.call("editMessageText", body, Duration::from_secs(30)).await {
            Err(e) if !e.to_string().contains("not modified") => Err(e),
            _ => Ok(()),
        }
    }

    async fn send_file(&self, chat: &str, file: &Attachment, caption: &str) -> anyhow::Result<()> {
        // ID ověřit, ať do formuláře nejde nic jiného než číslo
        let chat: i64 = chat.parse()?;
        let (method, field) = match file.mime {
            // obrázek nad 10 MB Telegram jako fotku nevezme, jako soubor ano
            m if m.starts_with("image/") && file.bytes.len() < 10_000_000 => ("sendPhoto", "photo"),
            "video/mp4" => ("sendVideo", "video"),
            "audio/mpeg" => ("sendAudio", "audio"),
            _ => ("sendDocument", "document"),
        };
        let fields = [("chat_id", chat.to_string()), ("caption", caption.to_string())];
        match self.upload(method, field, &fields, file).await {
            // fotku s neobvyklými rozměry odmítne, jako soubor projde
            Err(_) if method == "sendPhoto" => self.upload("sendDocument", "document", &fields, file).await,
            r => r,
        }
    }

    async fn typing(&self, chat: &str) {
        let Ok(chat) = chat.parse::<i64>() else { return };
        let _ = self.call("sendChatAction", json!({"chat_id": chat, "action": "typing"}), Duration::from_secs(10)).await;
    }

    /// Nabídka příkazů u pole pro zprávu.
    async fn paired(&self, en: bool) {
        let list: Vec<Value> = commands(en).iter().map(|(c, d, _)| json!({"command": c, "description": d})).collect();
        if let Err(e) = self.call("setMyCommands", json!({"commands": list}), Duration::from_secs(15)).await {
            tracing::debug!("{e}");
        }
    }
}

pub struct TelegramBot {
    api: Arc<BotApi>,
    pub bot: Arc<ChatBot>,
    poll_s: u64,
}

fn sender(from: &Value) -> Sender {
    let text = |k: &str| from[k].as_str().unwrap_or("").to_string();
    Sender { id: from["id"].as_i64().unwrap_or(0).to_string(), username: text("username"), name: text("first_name") }
}

impl TelegramBot {
    pub fn new(api_url: &str, token: &str, poll_s: u64, cfg: BotConfig, hub: Arc<Hub>) -> Arc<Self> {
        let api = Arc::new(BotApi::new(api_url, token));
        Arc::new(Self { bot: ChatBot::new(cfg, hub, api.clone()), api, poll_s })
    }

    fn error(&self, e: Option<&str>) {
        self.bot.hub.link_error(ChatApp::Telegram, e);
    }

    /// Hlavní smyčka; skončí, když `shutdown` přejde na `true`.
    pub async fn run(self: Arc<Self>, mut shutdown: watch::Receiver<bool>, tasks: Option<broadcast::Receiver<Value>>) {
        // bez sítě při startu zkoušet dál; špatný token = vypnout
        let mut backoff = 2u64;
        loop {
            match self.api.me().await {
                Ok(me) => {
                    self.error(None);
                    tracing::info!("Telegram: bot @{} pro {} uživatel(e)", me.name, self.bot.cfg.owners.len());
                    break;
                }
                Err(e) if e.to_string().contains("Unauthorized") || e.to_string().contains("Not Found") => {
                    tracing::warn!("Telegram vypnut: {e} (token: `golem telegram token`)");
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
        }
        let _watchers = self.bot.watch(tasks);
        let mut offset = 0i64;
        let mut backoff = 1u64;
        loop {
            let poll = self.api.call(
                "getUpdates",
                json!({"offset": offset, "timeout": self.poll_s, "allowed_updates": ["message", "callback_query"]}),
                Duration::from_secs(self.poll_s + 20),
            );
            let r = tokio::select! {
                r = poll => r,
                _ = shutdown.changed() => break,
            };
            match r {
                Ok(list) => {
                    if backoff > 1 {
                        self.error(None);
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
                    self.error(Some(&e.to_string()));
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
    }

    async fn handle_update(&self, u: Value) {
        let (cb, m) = (&u["callback_query"], &u["message"]);
        if !cb.is_null() {
            let from = sender(&cb["from"]);
            let done = self.bot.action(&from, cb["data"].as_str().unwrap_or_default()).await;
            let body = json!({"callback_query_id": cb["id"], "text": done.text});
            let _ = self.api.call("answerCallbackQuery", body, Duration::from_secs(15)).await;
            if done.clear {
                let body = json!({"chat_id": cb["message"]["chat"]["id"], "message_id": cb["message"]["message_id"],
                                  "reply_markup": {"inline_keyboard": []}});
                let _ = self.api.call("editMessageReplyMarkup", body, Duration::from_secs(15)).await;
            }
        } else if m["chat"]["type"].as_str() == Some("private") {
            let age = chrono::Utc::now().timestamp() - m["date"].as_i64().unwrap_or(0);
            self.bot.message(&sender(&m["from"]), m["text"].as_str(), age).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::chatbot::PublicBot;
    use crate::hub::ServerMsg;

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
                     body: axum::body::Bytes| async move {
                        let body: Value = serde_json::from_slice(&body)
                            .unwrap_or_else(|_| json!({"form": String::from_utf8_lossy(&body)}));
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
        let mut env = crate::test_env(dir);
        let t = env.config.as_table_mut().unwrap();
        let app = t.entry("app").or_insert(toml::Value::Table(Default::default()));
        app.as_table_mut().unwrap().insert("data_dir".into(), toml::Value::String(dir.to_string_lossy().to_string()));
        let llm = t.entry("llm").or_insert(toml::Value::Table(Default::default()));
        let main = llm.as_table_mut().unwrap().entry("main").or_insert(toml::Value::Table(Default::default()));
        main.as_table_mut().unwrap().insert("port".into(), toml::Value::Integer(9));
        env
    }

    async fn bot_with_mock() -> (Arc<ChatBot>, Arc<Mock>, Arc<Hub>, watch::Sender<bool>) {
        bot_with(None).await
    }

    async fn bot_with(public: Option<PublicBot>) -> (Arc<ChatBot>, Arc<Mock>, Arc<Hub>, watch::Sender<bool>) {
        bot_waiting(public, 0).await
    }

    async fn bot_waiting(public: Option<PublicBot>, approvals_after_s: u64) -> (Arc<ChatBot>, Arc<Mock>, Arc<Hub>, watch::Sender<bool>) {
        bot_asking(public, true, approvals_after_s).await
    }

    async fn bot_asking(public: Option<PublicBot>, approvals: bool, approvals_after_s: u64) -> (Arc<ChatBot>, Arc<Mock>, Arc<Hub>, watch::Sender<bool>) {
        let (url, mock) = mock_api().await;
        let dir = std::env::temp_dir().join(format!("golem-tg-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Arc::new(golem_store::SqliteStore::open(dir.join("golem.db")).await.unwrap());
        // bez skutečných oznámení Windows
        let hub = Hub::new_with_notifier(test_env(&dir), store, golem_app::notify::Notifier::for_tests(Default::default()));
        let cfg = BotConfig {
            owners: vec![OWNER.to_string()],
            notify_all: false,
            project: Some(dir.to_string_lossy().to_string()),
            mode: "ask".into(),
            modes: vec!["ask".into(), "plan".into(), "accept-edits".into()],
            approvals,
            approvals_after_s,
            notify_tasks: true,
            max_age_s: 300,
            state_file: dir.join("telegram/state.json"),
            public,
        };
        let bot = TelegramBot::new(&url, "test-token", 1, cfg, hub.clone());
        let (tx, rx) = watch::channel(false);
        tokio::spawn(bot.clone().run(rx, None));
        (bot.bot.clone(), mock, hub, tx)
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

    /// Bot mluví jazykem aplikace, příkazy ale platí v obou jazycích.
    #[tokio::test]
    async fn bot_speaks_the_app_language() {
        let (_bot, mock, hub, stop) = bot_with_mock().await;
        std::fs::write(hub.env().root.join("config/local.toml"), "[app]\nlanguage = \"en\"\n").unwrap();
        for (n, (text, want)) in [
            ("/mode plan", "Mode: plan"),
            ("/rezim sandbox-yolo", "Mode sandbox-yolo isn't available via Telegram. Allowed: ask, plan, accept-edits"),
            ("/new", "The next message starts a new chat."),
            ("/what", "Unknown command. /help shows what I can do."),
        ]
        .into_iter()
        .enumerate()
        {
            mock.updates.lock().unwrap().push(msg(OWNER, text, 0));
            assert_eq!(wait_calls(&mock, n + 1).await[n].1["text"], want);
        }
        for (n, command) in ["/status", "/project", "/persona", "/help"].into_iter().enumerate() {
            mock.updates.lock().unwrap().push(msg(OWNER, command, 0));
            let text = wait_calls(&mock, n + 5).await[n + 4].1["text"].as_str().unwrap().to_string();
            assert!(!["Projekt", "Relace", "Režim", "Přepnutí", "Znám"].iter().any(|w| text.contains(w)), "{text}");
        }
        let _ = stop.send(true);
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
        assert!(bot.unknown_seen.lock().unwrap().contains("999"));

        // povolený režim se uloží do stavu chatu (přežije restart)
        mock.updates.lock().unwrap().push(msg(OWNER, "/rezim plan", 0));
        let calls = wait_calls(&mock, 3).await;
        assert_eq!(calls[2].1["text"], "Režim: plan");
        assert_eq!(bot.chat(&OWNER.to_string()).mode.as_deref(), Some("plan"));
        let saved = std::fs::read_to_string(&bot.cfg.state_file).unwrap();
        assert!(saved.contains("\"plan\""), "{saved}");

        // zpráva mimo allowed_user_ids neodejde
        assert_eq!(bot.send("999", "x", None).await, None);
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

    /// Vypnuté žádosti platí pro práci odjinud. Úkol zadaný z Telegramu se tam ptá dál: 28. 12. 2026
    /// jinak na povolení mlčky čekal, dokud ho uživatel nezastavil.
    #[tokio::test]
    async fn work_from_the_chat_always_asks_there() {
        let (bot, mock, hub, stop) = bot_asking(None, false, 0).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let owner = OWNER.to_string();
        bot.update_chat(&owner, |c| c.session_id = Some("moje".into()));
        bot.active.lock().unwrap().insert(owner);
        for (id, session) in [("R1", "z-okna"), ("R2", "moje")] {
            let _ = hub.out.send(ServerMsg::ApprovalRequest {
                request_id: id.into(),
                session_id: Some(session.into()),
                tool: "shell".into(),
                args: json!({"command": "dir"}),
                reason: "x".into(),
                risk: golem_types::Risk::Medium,
            });
        }
        wait_calls(&mock, 1).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let calls = mock.calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0].1["reply_markup"]["inline_keyboard"][0][0]["callback_data"], "ap:R2:once");
        let _ = stop.send(true);
    }

    /// Obrázek z odpovědi přijde jako fotka, zvuk jako skladba.
    #[tokio::test]
    async fn pictures_and_sounds_are_sent_as_files() {
        let (url, mock) = mock_api().await;
        let api = BotApi::new(&url, "test-token");
        let file = |name: &str, mime| Attachment { name: name.into(), mime, bytes: b"OBSAH".to_vec() };
        api.send_file("42", &file("a.png", "image/png"), "Plocha").await.unwrap();
        api.send_file("42", &file("b.mp3", "audio/mpeg"), "").await.unwrap();
        assert!(api.send_file("x\r\ny", &file("a.png", "image/png"), "").await.is_err());
        let calls = mock.calls.lock().unwrap().clone();
        assert_eq!(calls.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["sendPhoto", "sendAudio"]);
        let form = calls[0].1["form"].as_str().unwrap();
        for part in ["name=\"chat_id\"\r\n\r\n42\r\n", "Plocha", "name=\"photo\"; filename=\"a.png\"", "image/png\r\n\r\nOBSAH\r\n--golem"] {
            assert!(form.contains(part), "{part}: {form}");
        }
    }

    /// Na co uživatel odpoví v okně, to do Telegramu nechodí; co zůstane viset, přijde.
    #[tokio::test]
    async fn answered_requests_stay_in_the_window() {
        let (_bot, mock, hub, stop) = bot_waiting(None, 1).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let ask = |command: &str| {
            let (hub, args) = (hub.clone(), json!({"command": command}));
            tokio::spawn(async move {
                hub.ask(&golem_agent::ApprovalRequest { tool: "shell".into(), args, reason: "x".into(), risk: golem_types::Risk::Medium, scope: String::new() }).await
            })
        };
        let pending = |hub: &Hub| hub.pending_approvals().into_iter().find_map(|m| match m {
            ServerMsg::ApprovalRequest { request_id, .. } => Some(request_id),
            _ => None,
        });
        let quick = ask("dir");
        tokio::time::sleep(Duration::from_millis(200)).await;
        hub.answer(&pending(&hub).unwrap(), "once").unwrap();
        assert!(quick.await.unwrap());
        tokio::time::sleep(Duration::from_millis(1300)).await;
        assert!(mock.calls.lock().unwrap().is_empty(), "vyřízeno v okně");

        let slow = ask("git push");
        let calls = wait_calls(&mock, 1).await;
        assert!(calls[0].1["text"].as_str().unwrap().contains("git push"));
        hub.answer(&pending(&hub).unwrap(), "deny").unwrap();
        assert!(!slow.await.unwrap());
        let calls = wait_calls(&mock, 2).await;
        assert!(calls[1].1["text"].as_str().unwrap().ends_with("→ ✗ Zamítnuto"));
        let _ = stop.send(true);
    }

    /// Start bez kódu: bot řekne, co dál, a napíše znovu, až uživatel v okně odpoví.
    #[tokio::test]
    async fn plain_start_is_confirmed_in_the_window() {
        let (bot, mock, hub, stop) = bot_with(None).await;
        mock.updates.lock().unwrap().push(msg(777, "/start", 0));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(mock.calls.lock().unwrap().is_empty(), "mimo párování cizímu neodpoví");
        hub.link_new_code(ChatApp::Telegram).unwrap();
        mock.updates.lock().unwrap().push(msg(777, "/start", 0));
        let calls = wait_calls(&mock, 1).await;
        assert!(calls[0].1["text"].as_str().unwrap().contains("Potvrď tam propojení"), "{calls:?}");
        assert!(!bot.is_owner("777"));
        let state = hub.link_answer(ChatApp::Telegram, "777", false).await.unwrap();
        assert_eq!(state["asking"], json!([]));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!bot.is_owner("777") && mock.calls.lock().unwrap().len() == 1, "odmítnutý nic nedostane");
        // druhý pokus uživatel potvrdí: bot ho pustí a přivítá
        mock.updates.lock().unwrap().push(msg(777, "/start", 0));
        wait_calls(&mock, 2).await;
        hub.link_answer(ChatApp::Telegram, "777", true).await.unwrap();
        for _ in 0..100 {
            if mock.calls.lock().unwrap().iter().any(|(_, b)| b["text"].as_str().is_some_and(|t| t.starts_with("Hotovo"))) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let calls = mock.calls.lock().unwrap().clone();
        assert!(calls.iter().any(|(_, b)| b["chat_id"] == 777 && b["text"].as_str().is_some_and(|t| t.starts_with("Hotovo"))), "{calls:?}");
        assert!(bot.is_owner("777"));
        // přístup se zapsal do nastavení testu, ne do skutečného
        assert!(hub.env().root.starts_with(std::env::temp_dir()));
        assert_eq!(hub.link_users(ChatApp::Telegram), ["777"]);
        stop.send(true).unwrap();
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
        assert!(bot.public_chats.lock().unwrap().contains("555"));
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
        // bez skutečných oznámení Windows
        let hub = Hub::new_with_notifier(test_env(&dir), store, golem_app::notify::Notifier::for_tests(Default::default()));
        let cfg = BotConfig {
            owners: vec![OWNER.to_string()], notify_all: false, project: None, mode: "ask".into(),
            modes: vec!["ask".into()], approvals: true, approvals_after_s: 0, notify_tasks: false, max_age_s: 300,
            state_file: dir.join("s.json"),
            public: None,
        };
        let (_tx, rx) = watch::channel(false);
        // getMe selže → run skončí sám, nic neposílá
        tokio::time::timeout(Duration::from_secs(5), TelegramBot::new(&url, "bad", 1, cfg, hub).run(rx, None)).await.unwrap();
        assert!(mock.calls.lock().unwrap().is_empty());
    }
}
