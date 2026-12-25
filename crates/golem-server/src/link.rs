//! Připojení komunikátorů z aplikace: ověření tokenu bota, spárování uživatele jednorázovým kódem
//! a zapnutí nebo vypnutí bota za běhu démona. Stejné pro Telegram i Discord.
//!
//! Token jde z pole v okně rovnou do Správce přihlašovacích údajů; model, log ani config ho nevidí.
//! Do `allowed_user_ids` se dostane jen ten, kdo botovi pošle kód zobrazený v okně Golema, nebo koho
//! uživatel v okně potvrdí (stiskl Start bez kódu, protože bota otevřel jinak než odkazem z okna).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use golem_app::{secrets, settings};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{broadcast, oneshot, watch};

use crate::Hub;
use crate::chatbot::{BotConfig, Sender};
use crate::settings::Secret;
use crate::{discord, telegram};

const PAIR_FOR: Duration = Duration::from_secs(30 * 60);
/// Kolik lidí smí najednou čekat na potvrzení v okně.
const MAX_ASKING: usize = 5;
/// Znaky kódu: bez těch, které jdou splést.
const ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";

/// Komunikátor, přes který jde s Golemem psát.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatApp {
    Telegram,
    Discord,
}

impl ChatApp {
    pub const ALL: [Self; 2] = [Self::Telegram, Self::Discord];

    /// Jméno v configu (`[connectors.<id>]`), v datech a v auditu.
    pub fn id(self) -> &'static str {
        match self {
            Self::Telegram => "telegram",
            Self::Discord => "discord",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Telegram => "Telegram",
            Self::Discord => "Discord",
        }
    }

    /// Token v textu, který uživatel vložil.
    fn find_token(self, text: &str) -> anyhow::Result<&str> {
        match self {
            Self::Telegram => telegram::find_token(text)
                .context("tohle není token bota; vypadá jako 1234567890:AAE… a pošle ho BotFather"),
            Self::Discord => discord::find_token(text).context(
                "tohle není token bota; je to dlouhý řetězec se dvěma tečkami, ukáže ho stránka Bot po stisknutí Reset Token",
            ),
        }
    }

    fn default_url(self) -> &'static str {
        match self {
            Self::Telegram => telegram::API,
            Self::Discord => discord::API,
        }
    }

    /// Chyba služby srozumitelně.
    fn explain(self, e: &str) -> String {
        match self {
            Self::Telegram if e.contains("Unauthorized") || e.contains("Not Found") => {
                "Telegram tenhle token nezná. Zkopíruj ho od BotFathera znovu.".into()
            }
            Self::Telegram if e.contains("Conflict") => {
                "Stejného bota právě používá jiný program. Založ pro Golema vlastního bota.".into()
            }
            Self::Discord if e.contains("Unauthorized") => {
                "Discord tenhle token nezná. Na stránce Bot stiskni Reset Token a zkopíruj nový.".into()
            }
            _ => e.into(),
        }
    }
}

/// Co o botovi řekla služba, když se ověřil token.
#[derive(Default, Clone, Serialize, Deserialize)]
pub struct BotInfo {
    pub name: String,
    #[serde(default)]
    pub id: String,
    /// ID aplikace na Discordu (pro odkaz s pozvánkou).
    #[serde(default)]
    pub app: String,
}

#[derive(Default)]
pub struct Links {
    /// Výsledky naplánovaných úloh pro boty.
    tasks: OnceLock<broadcast::Sender<Value>>,
    telegram: Link,
    discord: Link,
}

impl Links {
    fn of(&self, app: ChatApp) -> &Link {
        match app {
            ChatApp::Telegram => &self.telegram,
            ChatApp::Discord => &self.discord,
        }
    }
}

#[derive(Default)]
struct Link {
    runner: tokio::sync::Mutex<Option<Runner>>,
    pairing: Mutex<Option<Pairing>>,
    error: Mutex<Option<String>>,
}

struct Runner {
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

struct Pairing {
    code: String,
    until: Instant,
    /// Kdo stiskl Start bez kódu; bot čeká, jestli ho uživatel v okně potvrdí.
    asking: Vec<(Sender, oneshot::Sender<()>)>,
}

/// Jména pro okno (`data/<kanál>/link.json`); o přístupu rozhoduje jen `allowed_user_ids`.
#[derive(Default, Serialize, Deserialize)]
struct Known {
    #[serde(default)]
    bot: Option<String>,
    #[serde(default)]
    info: BotInfo,
    #[serde(default)]
    users: BTreeMap<String, String>,
}

/// Náhodný kód ze znaků, které nejdou splést.
fn random(n: usize) -> anyhow::Result<String> {
    let mut bytes = vec![0u8; n];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("náhodný kód: {e}"))?;
    Ok(bytes.iter().map(|b| ALPHABET[(b % 32) as usize] as char).collect())
}

impl Hub {
    pub(crate) fn link_get(&self, app: ChatApp, key: &str) -> Option<toml::Value> {
        self.env().live().get("connectors")?.get(app.id())?.get(key).cloned()
    }

    fn link_account(&self, app: ChatApp) -> String {
        self.link_get(app, "token_account")
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_else(|| format!("golem-{}", app.id()))
    }

    pub(crate) fn link_users(&self, app: ChatApp) -> Vec<String> {
        self.link_get(app, "allowed_user_ids")
            .and_then(|v| v.as_array().map(|a| a.iter().filter_map(|x| x.as_integer().map(|n| n.to_string())).collect()))
            .unwrap_or_default()
    }

    fn link_known_file(&self, app: ChatApp) -> PathBuf {
        self.env().data_dir().join(app.id()).join("link.json")
    }

    fn link_known(&self, app: ChatApp) -> Known {
        std::fs::read_to_string(self.link_known_file(app))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn link_remember(&self, app: ChatApp, f: impl FnOnce(&mut Known)) {
        let mut k = self.link_known(app);
        f(&mut k);
        let file = self.link_known_file(app);
        if let Some(d) = file.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(s) = serde_json::to_string_pretty(&k) {
            let _ = std::fs::write(file, s);
        }
    }

    fn link_url(&self, app: ChatApp) -> String {
        self.link_get(app, "api_url").and_then(|v| v.as_str().map(String::from)).unwrap_or_else(|| app.default_url().into())
    }

    /// Odkud mají boti dostávat výsledky naplánovaných úloh.
    pub fn link_tasks(&self, tasks: broadcast::Sender<Value>) {
        let _ = self.links.tasks.set(tasks);
    }

    /// Zapne bota podle nastavení; běžícího nejdřív zastaví. Vypnutý konektor = nic.
    pub fn link_start(&self, app: ChatApp) -> futures::future::BoxFuture<'_, ()> {
        // pevný typ: bot volá server a server bota, bez něj překladač typ neodvodí
        Box::pin(async move {
            let mut runner = self.links.of(app).runner.lock().await;
            stop(runner.take()).await;
            self.link_error(app, None);
            let Some(hub) = self.me().upgrade() else { return };
            if self.link_get(app, "enabled").and_then(|v| v.as_bool()) != Some(true) {
                return;
            }
            let account = self.link_account(app);
            let token = match secrets::get(&account) {
                Ok(Some(t)) => t,
                Ok(None) => {
                    tracing::warn!("{} vypnut: token bota není uložený (účet {account})", app.name());
                    return self.link_error(app, Some("Token bota chybí. Připoj bota znovu."));
                }
                Err(e) => {
                    tracing::warn!("{} vypnut: {e}", app.name());
                    return self.link_error(app, Some(&e.to_string()));
                }
            };
            let (tx, rx) = watch::channel(false);
            let tasks = self.links.tasks.get().map(|t| t.subscribe());
            let (url, cfg) = (self.link_url(app), BotConfig::from_config(&hub, app, &self.env().data_dir()));
            let task = match app {
                ChatApp::Telegram => {
                    let poll_s = self.link_get(app, "poll_s").and_then(|v| v.as_integer()).unwrap_or(30).clamp(1, 50) as u64;
                    tokio::spawn(telegram::TelegramBot::new(&url, &token, poll_s, cfg, hub).run(rx, tasks))
                }
                ChatApp::Discord => tokio::spawn(discord::DiscordBot::new(&url, &token, cfg, hub).run(rx, tasks)),
            };
            *runner = Some(Runner { stop: tx, task });
        })
    }

    pub async fn link_stop(&self, app: ChatApp) {
        stop(self.links.of(app).runner.lock().await.take()).await;
    }

    /// Poslední potíž bota pro okno; `None` = spojení funguje.
    pub(crate) fn link_error(&self, app: ChatApp, e: Option<&str>) {
        *self.links.of(app).error.lock().unwrap_or_else(|e| e.into_inner()) = e.map(|e| app.explain(e));
    }

    pub(crate) fn link_new_code(&self, app: ChatApp) -> anyhow::Result<()> {
        let code = random(8)?;
        *self.links.of(app).pairing.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(Pairing { code, until: Instant::now() + PAIR_FOR, asking: Vec::new() });
        Ok(())
    }

    /// Stav pro průvodce v okně.
    pub(crate) async fn link_state(&self, app: ChatApp) -> Value {
        let known = self.link_known(app);
        let running = self.links.of(app).runner.lock().await.as_ref().is_some_and(|r| !r.task.is_finished());
        let has_token = secrets::get(&self.link_account(app)).ok().flatten().is_some();
        let (code, asking) = {
            let mut p = self.links.of(app).pairing.lock().unwrap_or_else(|e| e.into_inner());
            if p.as_ref().is_some_and(|p| p.until < Instant::now()) {
                *p = None;
            }
            match p.as_ref() {
                Some(p) => {
                    let asking: Vec<Value> = p.asking.iter().map(|(s, _)| json!({"id": s.id, "name": s.label()})).collect();
                    (Some(p.code.clone()), asking)
                }
                None => (None, vec![]),
            }
        };
        let users: Vec<Value> = self
            .link_users(app)
            .into_iter()
            .map(|id| json!({"name": known.users.get(&id), "id": id}))
            .collect();
        json!({
            "token": has_token,
            "bot": known.bot.filter(|_| has_token),
            "bot_id": known.info.id,
            "app_id": known.info.app,
            "enabled": self.link_get(app, "enabled").and_then(|v| v.as_bool()) == Some(true),
            "running": running,
            "users": users,
            "code": code,
            "asking": asking,
            "project": self.link_project(app),
            "error": *self.links.of(app).error.lock().unwrap_or_else(|e| e.into_inner()),
        })
    }

    /// Projekt, ve kterém bot pracuje, dokud si uživatel v chatu nezvolí jiný.
    pub(crate) fn link_project(&self, app: ChatApp) -> Option<String> {
        self.link_get(app, "project").and_then(|v| v.as_str().map(String::from)).filter(|p| !p.trim().is_empty())
    }

    /// Ověří token, uloží ho, zapne bota a připraví kód pro spárování.
    pub(crate) async fn link_connect(&self, app: ChatApp, text: &Secret) -> anyhow::Result<Value> {
        let token = app.find_token(text.expose())?;
        let url = self.link_url(app);
        let info = match app {
            ChatApp::Telegram => telegram::BotApi::new(&url, token).me().await,
            ChatApp::Discord => discord::Api::new(&url, token).me().await,
        }
        .map_err(|e| anyhow::anyhow!(app.explain(&e.to_string())))?;
        let bot = info.name.clone();
        secrets::set(&self.link_account(app), token)?;
        self.link_remember(app, |k| {
            k.bot = Some(bot.clone());
            k.info = info;
        });
        settings::set(&self.env().root, &format!("connectors.{}.enabled", app.id()), true.into())?;
        self.audit(&format!("{}.connected", app.id()), json!({"bot": bot})).await;
        if self.link_users(app).is_empty() {
            self.link_new_code(app)?;
        }
        self.link_start(app).await;
        Ok(self.link_state(app).await)
    }

    /// Nový kód, třeba pro další telefon.
    pub(crate) async fn link_pair(&self, app: ChatApp) -> anyhow::Result<Value> {
        if secrets::get(&self.link_account(app))?.is_none() {
            bail!("nejdřív připoj bota tokenem");
        }
        self.link_new_code(app)?;
        settings::set(&self.env().root, &format!("connectors.{}.enabled", app.id()), true.into())?;
        self.link_start(app).await;
        Ok(self.link_state(app).await)
    }

    /// Poslal odesílatel platný kód? Když ano, dostane přístup a kód přestane platit.
    pub(crate) async fn link_accept(&self, app: ChatApp, text: &str, from: &Sender) -> bool {
        let sent = text.trim().strip_prefix("/start").unwrap_or(text).trim().to_ascii_uppercase();
        {
            let mut p = self.links.of(app).pairing.lock().unwrap_or_else(|e| e.into_inner());
            if !p.as_ref().is_some_and(|p| p.code == sent && p.until >= Instant::now()) {
                return false;
            }
            *p = None;
        }
        self.link_grant(app, from).await
    }

    /// Start bez kódu: zařadí odesílatele mezi čekající na potvrzení v okně. Příjemce se ozve, až ho
    /// uživatel potvrdí; `None` = Golem teď nikoho nepáruje.
    pub(crate) fn link_ask(&self, app: ChatApp, from: &Sender) -> Option<oneshot::Receiver<()>> {
        let mut p = self.links.of(app).pairing.lock().unwrap_or_else(|e| e.into_inner());
        let p = p.as_mut().filter(|p| p.until >= Instant::now())?;
        p.asking.retain(|(s, _)| s.id != from.id);
        if p.asking.len() >= MAX_ASKING {
            return None;
        }
        let (tx, rx) = oneshot::channel();
        p.asking.push((from.clone(), tx));
        Some(rx)
    }

    /// Odpověď z okna na čekajícího: `yes` mu dá přístup a kód přestane platit.
    pub(crate) async fn link_answer(&self, app: ChatApp, id: &str, yes: bool) -> anyhow::Result<Value> {
        let (from, done) = {
            let mut p = self.links.of(app).pairing.lock().unwrap_or_else(|e| e.into_inner());
            let asking = p.as_mut().filter(|p| p.until >= Instant::now()).map(|p| &mut p.asking);
            let found = asking.and_then(|a| a.iter().position(|(s, _)| s.id == id).map(|i| a.remove(i)));
            let found = found.context("tahle žádost už neplatí, stiskni v chatu s botem Start znovu")?;
            if yes {
                *p = None;
            }
            found
        };
        if yes && self.link_grant(app, &from).await {
            let _ = done.send(());
        }
        Ok(self.link_state(app).await)
    }

    /// Dá odesílateli přístup.
    async fn link_grant(&self, app: ChatApp, from: &Sender) -> bool {
        let id = &from.id;
        let mut users = self.link_users(app);
        if !users.contains(id) {
            users.push(id.clone());
        }
        if let Err(e) = settings::set(&self.env().root, &format!("connectors.{}.allowed_user_ids", app.id()), ids(&users)) {
            tracing::warn!("{}: spárovaný uživatel se neuložil: {e:#}", app.name());
            self.link_error(app, Some(&format!("{e:#}")));
            return false;
        }
        self.link_remember(app, |k| {
            k.users.insert(id.clone(), from.label());
        });
        // bez projektu by bot na první úkol odpověděl jen dotazem na složku
        if self.link_project(app).is_none()
            && let Some(p) = self
                .projects()
                .await
                .unwrap_or_default()
                .iter()
                .filter_map(|p| p["path"].as_str())
                .find(|p| {
                    let dir = std::path::Path::new(p);
                    dir.is_dir() && !p.contains("personas") && !dir.starts_with(std::env::temp_dir())
                })
        {
            let _ = settings::set(&self.env().root, &format!("connectors.{}.project", app.id()), json!(p));
        }
        self.audit(&format!("{}.paired", app.id()), json!({"user_id": id})).await;
        true
    }

    /// Odebere jednomu uživateli přístup.
    pub(crate) async fn link_unpair(&self, app: ChatApp, id: &str) -> anyhow::Result<Value> {
        let users: Vec<String> = self.link_users(app).into_iter().filter(|u| u != id).collect();
        settings::set(&self.env().root, &format!("connectors.{}.allowed_user_ids", app.id()), ids(&users))?;
        self.link_remember(app, |k| {
            k.users.remove(id);
        });
        self.audit(&format!("{}.unpaired", app.id()), json!({"user_id": id})).await;
        self.link_start(app).await;
        Ok(self.link_state(app).await)
    }

    /// Vypne bota a zapomene token i spárované lidi.
    pub(crate) async fn link_disconnect(&self, app: ChatApp) -> anyhow::Result<Value> {
        self.link_stop(app).await;
        *self.links.of(app).pairing.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.link_error(app, None);
        secrets::delete(&self.link_account(app))?;
        for k in ["enabled", "allowed_user_ids"] {
            settings::set(&self.env().root, &format!("connectors.{}.{k}", app.id()), Value::Null)?;
        }
        let _ = std::fs::remove_file(self.link_known_file(app));
        self.audit(&format!("{}.disconnected", app.id()), json!({})).await;
        Ok(self.link_state(app).await)
    }
}

/// ID do configu jako celá čísla; vejdou se i ta z Discordu.
fn ids(users: &[String]) -> Value {
    json!(users.iter().filter_map(|u| u.parse::<i64>().ok()).collect::<Vec<_>>())
}

async fn stop(r: Option<Runner>) {
    if let Some(r) = r {
        let _ = r.stop.send(true);
        let _ = r.task.await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telegram_token_is_found_in_the_whole_message() {
        let find_token = telegram::find_token;
        let t = format!("123456789:{}", "A".repeat(35));
        let msg = format!("Done! Congratulations.\n\nUse this token to access the HTTP API:\n{t}\nKeep your token secure");
        assert_eq!(find_token(&msg), Some(t.as_str()));
        assert_eq!(find_token(&format!("  {t} ")), Some(t.as_str()));
        assert_eq!(find_token("123:abc"), None);
        assert_eq!(find_token("https://t.me/BotFather 12:30:45"), None);
    }

    #[test]
    fn discord_token_is_found() {
        let t = format!("{}.GaBcDe.{}", "M".repeat(26), "x_-9".repeat(9) + "ab");
        assert_eq!(discord::find_token(&format!(" Token: {t}\n")), Some(t.as_str()));
        assert_eq!(discord::find_token("https://discord.com/developers/applications"), None);
        assert_eq!(discord::find_token("aaa.bbb.ccc"), None);
        // číslo z Telegramu není token Discordu a naopak
        assert_eq!(discord::find_token(&format!("123456789:{}", "A".repeat(35))), None);
        assert_eq!(telegram::find_token(&t), None);
    }

    /// Spárování zapisuje do nastavení, proto má test vlastní složku Golema.
    #[tokio::test]
    async fn only_the_shown_code_lets_a_user_in() {
        let root = std::env::temp_dir().join(format!("golem-tglink-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(root.join("config")).unwrap();
        let repo = golem_app::GolemEnv::load().unwrap().root;
        std::fs::copy(repo.join("config/golem.toml"), root.join("config/golem.toml")).unwrap();
        let store = std::sync::Arc::new(golem_store::SqliteStore::open(root.join("golem.db")).await.unwrap());
        let hub = Hub::new(golem_app::GolemEnv::load_from(root.clone()).unwrap(), store);
        let user = |id: &str, name: &str| Sender { id: id.into(), username: name.to_lowercase(), name: name.into() };
        // ID z Discordu je delší, než unese číslo v JavaScriptu; nesmí se zaokrouhlit
        for (app, id) in [(ChatApp::Telegram, "4242"), (ChatApp::Discord, "1187612345678901235")] {
            let from = user(id, "Eva");
            assert!(!hub.link_accept(app, "/start ABCDEFGH", &from).await, "bez vydaného kódu nikdo");
            hub.link_new_code(app).unwrap();
            let code = hub.link_state(app).await["code"].as_str().unwrap().to_string();
            assert!(!hub.link_accept(app, "/start XXXXXXXX", &from).await);
            // kód jednoho komunikátoru neplatí v druhém
            let other = if app == ChatApp::Telegram { ChatApp::Discord } else { ChatApp::Telegram };
            assert!(!hub.link_accept(other, &code, &from).await);
            assert!(hub.link_accept(app, &format!("/start {}", code.to_lowercase()), &from).await);
            assert_eq!(hub.link_users(app), [id]);
            let user = hub.link_state(app).await["users"][0].clone();
            assert_eq!((user["name"].as_str(), user["id"].as_str()), (Some("Eva (@eva)"), Some(id)));
            // kód platí jednou
            assert!(!hub.link_accept(app, &code, &Sender { id: "5".into(), ..Default::default() }).await);
            assert_eq!(hub.link_users(app), [id]);
            hub.link_unpair(app, id).await.unwrap();
            assert!(hub.link_users(app).is_empty());
        }
        let local = std::fs::read_to_string(root.join("config/local.toml")).unwrap();
        assert!(!local.contains("allowed_user_ids"), "{local}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Start bez kódu nikoho nepustí sám; rozhodne až potvrzení v okně.
    #[tokio::test]
    async fn start_without_a_code_waits_for_the_window() {
        let root = std::env::temp_dir().join(format!("golem-tgask-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(root.join("config")).unwrap();
        let repo = golem_app::GolemEnv::load().unwrap().root;
        std::fs::copy(repo.join("config/golem.toml"), root.join("config/golem.toml")).unwrap();
        let store = std::sync::Arc::new(golem_store::SqliteStore::open(root.join("golem.db")).await.unwrap());
        let hub = Hub::new(golem_app::GolemEnv::load_from(root.clone()).unwrap(), store);
        let user = |id: &str| Sender { id: id.into(), username: format!("u{id}"), name: String::new() };
        let app = ChatApp::Telegram;
        assert!(hub.link_ask(app, &user("1")).is_none(), "bez párování se nikdo neptá");
        hub.link_new_code(app).unwrap();
        let (stranger, me) = (hub.link_ask(app, &user("1")).unwrap(), hub.link_ask(app, &user("2")).unwrap());
        let _again = hub.link_ask(app, &user("1")).unwrap();
        assert!(stranger.await.is_err(), "opakovaný Start nahradí předchozí");
        assert_eq!(hub.link_state(app).await["asking"].as_array().unwrap().len(), 2);
        assert!(hub.link_users(app).is_empty());
        let v = hub.link_answer(app, "1", false).await.unwrap();
        assert_eq!(v["asking"], json!([{"id": "2", "name": "@u2"}]));
        assert!(hub.link_answer(app, "1", true).await.is_err(), "odmítnutý už neplatí");
        let v = hub.link_answer(app, "2", true).await.unwrap();
        assert!(me.await.is_ok());
        assert_eq!(hub.link_users(app), ["2"]);
        assert!(v["code"].is_null() && v["asking"] == json!([]));
        hub.link_new_code(app).unwrap();
        let waiting: Vec<_> = (0..9).filter_map(|n| hub.link_ask(app, &user(&format!("9{n}")))).collect();
        assert_eq!(waiting.len(), MAX_ASKING);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn codes_are_readable_and_differ() {
        let (a, b) = (random(8).unwrap(), random(8).unwrap());
        assert_eq!(a.len(), 8);
        assert_ne!(a, b);
        assert!(a.bytes().all(|c| ALPHABET.contains(&c)));
    }
}
