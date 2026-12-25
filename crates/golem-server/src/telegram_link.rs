//! Připojení Telegramu z aplikace: ověření tokenu od BotFathera, spárování uživatele jednorázovým
//! kódem a zapnutí nebo vypnutí bota za běhu démona.
//!
//! Token jde z pole v okně rovnou do Správce přihlašovacích údajů; model, log ani config ho nevidí.
//! Do `allowed_user_ids` se dostane jen ten, kdo botovi pošle kód zobrazený v okně Golema.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use golem_app::{secrets, settings};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{broadcast, watch};

use crate::Hub;
use crate::settings::Secret;
use crate::telegram::{BotApi, TelegramBot, TelegramConfig};

const PAIR_FOR: Duration = Duration::from_secs(30 * 60);
/// Znaky kódu: bez těch, které jdou splést.
const ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";

#[derive(Default)]
pub struct TelegramLink {
    /// Výsledky naplánovaných úloh pro bota.
    tasks: OnceLock<broadcast::Sender<Value>>,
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
}

/// Jména pro okno (`data/telegram/link.json`); o přístupu rozhoduje jen `allowed_user_ids`.
#[derive(Default, Serialize, Deserialize)]
struct Known {
    #[serde(default)]
    bot: Option<String>,
    #[serde(default)]
    users: BTreeMap<String, String>,
}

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

fn random(n: usize) -> anyhow::Result<String> {
    let mut bytes = vec![0u8; n];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("náhodný kód: {e}"))?;
    Ok(bytes.iter().map(|b| ALPHABET[(b % 32) as usize] as char).collect())
}

/// Chyba Telegramu srozumitelně.
fn explain(e: &str) -> String {
    if e.contains("Unauthorized") || e.contains("Not Found") {
        "Telegram tenhle token nezná. Zkopíruj ho od BotFathera znovu.".into()
    } else if e.contains("Conflict") {
        "Stejného bota právě používá jiný program. Založ pro Golema vlastního bota.".into()
    } else {
        e.into()
    }
}

impl Hub {
    fn telegram_get(&self, key: &str) -> Option<toml::Value> {
        self.env().live().get("connectors")?.get("telegram")?.get(key).cloned()
    }

    fn telegram_account(&self) -> String {
        self.telegram_get("token_account")
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_else(|| "golem-telegram".into())
    }

    fn telegram_users(&self) -> Vec<i64> {
        self.telegram_get("allowed_user_ids")
            .and_then(|v| v.as_array().map(|a| a.iter().filter_map(|x| x.as_integer()).collect()))
            .unwrap_or_default()
    }

    fn telegram_known_file(&self) -> PathBuf {
        self.env().data_dir().join("telegram").join("link.json")
    }

    fn telegram_known(&self) -> Known {
        std::fs::read_to_string(self.telegram_known_file())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn telegram_remember(&self, f: impl FnOnce(&mut Known)) {
        let mut k = self.telegram_known();
        f(&mut k);
        let file = self.telegram_known_file();
        if let Some(d) = file.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(s) = serde_json::to_string_pretty(&k) {
            let _ = std::fs::write(file, s);
        }
    }

    /// Odkud má bot dostávat výsledky naplánovaných úloh.
    pub fn telegram_tasks(&self, tasks: broadcast::Sender<Value>) {
        let _ = self.telegram.tasks.set(tasks);
    }

    /// Zapne bota podle nastavení; běžícího nejdřív zastaví. Vypnutý konektor = nic.
    pub fn telegram_start(&self) -> futures::future::BoxFuture<'_, ()> {
        // pevný typ: bot volá server a server bota, bez něj překladač typ neodvodí
        Box::pin(async move {
            let mut runner = self.telegram.runner.lock().await;
            stop(runner.take()).await;
            self.telegram_error(None);
            let Some(hub) = self.me().upgrade() else { return };
            match TelegramConfig::from_config(&hub, &self.env().data_dir()) {
                Ok(Some(c)) => {
                    let (tx, rx) = watch::channel(false);
                    let tasks = self.telegram.tasks.get().map(|t| t.subscribe());
                    let task = tokio::spawn(TelegramBot::new(c, hub).run(rx, tasks));
                    *runner = Some(Runner { stop: tx, task });
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!("Telegram vypnut: {e}");
                    self.telegram_error(Some(&e.to_string()));
                }
            }
        })
    }

    pub async fn telegram_stop(&self) {
        stop(self.telegram.runner.lock().await.take()).await;
    }

    /// Poslední potíž bota pro okno; `None` = spojení funguje.
    pub(crate) fn telegram_error(&self, e: Option<&str>) {
        *self.telegram.error.lock().unwrap_or_else(|e| e.into_inner()) = e.map(explain);
    }

    fn telegram_new_code(&self) -> anyhow::Result<()> {
        let code = random(8)?;
        *self.telegram.pairing.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(Pairing { code, until: Instant::now() + PAIR_FOR });
        Ok(())
    }

    /// Stav pro průvodce v okně.
    pub(crate) async fn telegram_state(&self) -> Value {
        let known = self.telegram_known();
        let running = self.telegram.runner.lock().await.as_ref().is_some_and(|r| !r.task.is_finished());
        let has_token = secrets::get(&self.telegram_account()).ok().flatten().is_some();
        let code = {
            let mut p = self.telegram.pairing.lock().unwrap_or_else(|e| e.into_inner());
            if p.as_ref().is_some_and(|p| p.until < Instant::now()) {
                *p = None;
            }
            p.as_ref().map(|p| p.code.clone())
        };
        let users: Vec<Value> = self
            .telegram_users()
            .into_iter()
            .map(|id| json!({"id": id, "name": known.users.get(&id.to_string())}))
            .collect();
        json!({
            "token": has_token,
            "bot": known.bot.filter(|_| has_token),
            "enabled": self.telegram_get("enabled").and_then(|v| v.as_bool()) == Some(true),
            "running": running,
            "users": users,
            "code": code,
            "project": self.telegram_project(),
            "error": *self.telegram.error.lock().unwrap_or_else(|e| e.into_inner()),
        })
    }

    /// Projekt, ve kterém bot pracuje, dokud si uživatel v chatu nezvolí jiný.
    pub(crate) fn telegram_project(&self) -> Option<String> {
        self.telegram_get("project").and_then(|v| v.as_str().map(String::from)).filter(|p| !p.trim().is_empty())
    }

    /// Ověří token, uloží ho, zapne bota a připraví kód pro spárování.
    pub(crate) async fn telegram_connect(&self, text: &Secret) -> anyhow::Result<Value> {
        let token = find_token(text.expose())
            .context("tohle není token bota; vypadá jako 1234567890:AAE… a pošle ho BotFather")?;
        let url = self
            .telegram_get("api_url")
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_else(|| "https://api.telegram.org".into());
        let me = BotApi::new(&url, token)
            .call("getMe", json!({}), Duration::from_secs(15))
            .await
            .map_err(|e| anyhow::anyhow!(explain(&e.to_string())))?;
        let bot = me["username"].as_str().context("Telegram neposlal jméno bota")?.to_string();
        secrets::set(&self.telegram_account(), token)?;
        self.telegram_remember(|k| k.bot = Some(bot.clone()));
        settings::set(&self.env().root, "connectors.telegram.enabled", true.into())?;
        self.audit("telegram.connected", json!({"bot": bot})).await;
        if self.telegram_users().is_empty() {
            self.telegram_new_code()?;
        }
        self.telegram_start().await;
        Ok(self.telegram_state().await)
    }

    /// Nový kód, třeba pro další telefon.
    pub(crate) async fn telegram_pair(&self) -> anyhow::Result<Value> {
        if secrets::get(&self.telegram_account())?.is_none() {
            bail!("nejdřív připoj bota tokenem od BotFathera");
        }
        self.telegram_new_code()?;
        settings::set(&self.env().root, "connectors.telegram.enabled", true.into())?;
        self.telegram_start().await;
        Ok(self.telegram_state().await)
    }

    /// Poslal odesílatel platný kód? Když ano, dostane přístup a kód přestane platit.
    pub(crate) async fn telegram_accept(&self, text: &str, from: &Value) -> bool {
        let Some(id) = from["id"].as_i64() else { return false };
        let sent = text.trim().strip_prefix("/start").unwrap_or(text).trim().to_ascii_uppercase();
        {
            let mut p = self.telegram.pairing.lock().unwrap_or_else(|e| e.into_inner());
            if !p.as_ref().is_some_and(|p| p.code == sent && p.until >= Instant::now()) {
                return false;
            }
            *p = None;
        }
        let mut users = self.telegram_users();
        if !users.contains(&id) {
            users.push(id);
        }
        if let Err(e) = settings::set(&self.env().root, "connectors.telegram.allowed_user_ids", json!(users)) {
            tracing::warn!("Telegram: spárovaný uživatel se neuložil: {e:#}");
            self.telegram_error(Some(&format!("{e:#}")));
            return false;
        }
        let first = from["first_name"].as_str().unwrap_or("").trim();
        let name = match from["username"].as_str() {
            Some(u) if first.is_empty() => format!("@{u}"),
            Some(u) => format!("{first} (@{u})"),
            None => first.to_string(),
        };
        self.telegram_remember(|k| {
            k.users.insert(id.to_string(), name);
        });
        // bez projektu by bot na první úkol odpověděl jen dotazem na složku
        if self.telegram_project().is_none()
            && let Some(p) = self
                .projects()
                .await
                .unwrap_or_default()
                .iter()
                .filter_map(|p| p["path"].as_str())
                .find(|p| std::path::Path::new(p).is_dir() && !p.contains("personas"))
        {
            let _ = settings::set(&self.env().root, "connectors.telegram.project", json!(p));
        }
        self.audit("telegram.paired", json!({"user_id": id})).await;
        true
    }

    /// Odebere jednomu uživateli přístup.
    pub(crate) async fn telegram_unpair(&self, id: i64) -> anyhow::Result<Value> {
        let users: Vec<i64> = self.telegram_users().into_iter().filter(|u| *u != id).collect();
        settings::set(&self.env().root, "connectors.telegram.allowed_user_ids", json!(users))?;
        self.telegram_remember(|k| {
            k.users.remove(&id.to_string());
        });
        self.audit("telegram.unpaired", json!({"user_id": id})).await;
        self.telegram_start().await;
        Ok(self.telegram_state().await)
    }

    /// Vypne bota a zapomene token i spárované lidi.
    pub(crate) async fn telegram_disconnect(&self) -> anyhow::Result<Value> {
        self.telegram_stop().await;
        *self.telegram.pairing.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.telegram_error(None);
        secrets::delete(&self.telegram_account())?;
        for k in ["enabled", "allowed_user_ids"] {
            settings::set(&self.env().root, &format!("connectors.telegram.{k}"), Value::Null)?;
        }
        let _ = std::fs::remove_file(self.telegram_known_file());
        self.audit("telegram.disconnected", json!({})).await;
        Ok(self.telegram_state().await)
    }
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
    fn token_is_found_in_the_whole_message() {
        let t = format!("123456789:{}", "A".repeat(35));
        let msg = format!("Done! Congratulations.\n\nUse this token to access the HTTP API:\n{t}\nKeep your token secure");
        assert_eq!(find_token(&msg), Some(t.as_str()));
        assert_eq!(find_token(&format!("  {t} ")), Some(t.as_str()));
        assert_eq!(find_token("123:abc"), None);
        assert_eq!(find_token("https://t.me/BotFather 12:30:45"), None);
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
        let from = json!({"id": 4242, "first_name": "Eva", "username": "eva"});
        assert!(!hub.telegram_accept("/start ABCDEFGH", &from).await, "bez vydaného kódu nikdo");
        hub.telegram_new_code().unwrap();
        let code = hub.telegram_state().await["code"].as_str().unwrap().to_string();
        assert!(!hub.telegram_accept("/start XXXXXXXX", &from).await);
        assert!(hub.telegram_accept(&format!("/start {}", code.to_lowercase()), &from).await);
        assert_eq!(hub.telegram_users(), [4242]);
        assert_eq!(hub.telegram_state().await["users"][0]["name"], "Eva (@eva)");
        // kód platí jednou
        assert!(!hub.telegram_accept(&code, &json!({"id": 5})).await);
        assert_eq!(hub.telegram_users(), [4242]);
        hub.telegram_unpair(4242).await.unwrap();
        assert!(hub.telegram_users().is_empty());
        let local = std::fs::read_to_string(root.join("config/local.toml")).unwrap();
        assert!(!local.contains("allowed_user_ids"), "{local}");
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
