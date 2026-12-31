//! Notifikace (docs/04 kap. 11 „desktop toast, Telegram, zvuk/TTS“, docs/05 „notifikace“).
//!
//! Jedno centrum v démonu. Zdroje volají `Notifier::notify`:
//! - hub: konec delšího běhu agenta, čekající schválení;
//! - doběhnutí úlohy na pozadí (shell, subagent);
//! - cron úloha;
//! - selhaná záloha;
//! - nová aktualizace;
//! - pád modelu.
//!
//! Kam se notifikace pošle:
//! - **UI** (WS `notification`) vždy – desktop ukáže upozornění v okně.
//! - **Systémová notifikace Windows**, jen když žádné okno desktopu nemá fokus (nebo žádné
//!   neběží). Posílá ji PowerShell přes WinRT (`ToastNotificationManager`), bez nové
//!   závislosti; texty jdou přes proměnné prostředí, ne do skriptu.
//! - **Telegram** (`[notifications] telegram`): konektor předá vlastníkovi druhy, které už
//!   sám neposílá.
//!
//! Stejná notifikace se do 60 s nezopakuje a za minutu jich odejde nejvýš 10.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::GolemEnv;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Notification {
    /// `run.finished`, `approval`, `background.finished`, `task.finished`, `backup.failed`,
    /// `update.available`, `llm.failed`.
    pub kind: String,
    /// `info`, `warn`, `error`.
    pub level: String,
    pub title: String,
    pub body: String,
    pub session_id: Option<String>,
    pub ts: DateTime<Utc>,
}

impl Notification {
    pub fn new(kind: &str, level: &str, title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            level: level.into(),
            title: title.into(),
            body: body.into(),
            session_id: None,
            ts: Utc::now(),
        }
    }

    pub fn in_session(mut self, id: impl Into<String>) -> Self {
        self.session_id = Some(id.into());
        self
    }
}

#[derive(Debug, Clone)]
pub struct NotifyConfig {
    pub enabled: bool,
    pub toast: bool,
    pub sound: bool,
    pub telegram: bool,
    pub discord: bool,
    /// Nadpisy systémových oznámení anglicky (`[app] language`).
    pub english: bool,
    /// Konec běhu agenta hlásit až od takové délky (s).
    pub min_run_s: f64,
    /// Druhy, které se posílají (prázdné = všechny).
    pub kinds: Vec<String>,
}

impl Default for NotifyConfig {
    fn default() -> Self {
        Self { enabled: true, toast: true, sound: true, telegram: false, discord: false, english: false, min_run_s: 30.0, kinds: Vec::new() }
    }
}

impl NotifyConfig {
    pub fn from_env(env: &GolemEnv) -> Self {
        let get = |k: &str| env.get(&["notifications", k]);
        let d = Self::default();
        Self {
            enabled: get("enabled").and_then(|v| v.as_bool()).unwrap_or(d.enabled),
            toast: get("toast").and_then(|v| v.as_bool()).unwrap_or(d.toast),
            sound: get("sound").and_then(|v| v.as_bool()).unwrap_or(d.sound),
            telegram: get("telegram").and_then(|v| v.as_bool()).unwrap_or(d.telegram),
            discord: get("discord").and_then(|v| v.as_bool()).unwrap_or(d.discord),
            english: env.language() == "en",
            min_run_s: get("min_run_s")
                .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)))
                .unwrap_or(d.min_run_s),
            kinds: get("kinds")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                .unwrap_or_default(),
        }
    }

    fn wants(&self, kind: &str) -> bool {
        self.enabled && (self.kinds.is_empty() || self.kinds.iter().any(|k| k == kind))
    }
}

const DEDUP: Duration = Duration::from_secs(60);
const RATE: usize = 10;

pub struct Notifier {
    pub cfg: NotifyConfig,
    tx: tokio::sync::broadcast::Sender<Notification>,
    /// Kolik oken desktopu má fokus.
    focused: AtomicUsize,
    recent: Mutex<VecDeque<(Instant, String)>>,
    /// Testy: místo systémové notifikace jen zapsat.
    toasts: Option<Mutex<Vec<Notification>>>,
}

impl Notifier {
    pub fn new(cfg: NotifyConfig) -> Arc<Self> {
        Arc::new(Self {
            cfg,
            tx: tokio::sync::broadcast::channel(64).0,
            focused: AtomicUsize::new(0),
            recent: Mutex::new(VecDeque::new()),
            toasts: None,
        })
    }

    pub fn from_env(env: &GolemEnv) -> Arc<Self> {
        Self::new(NotifyConfig::from_env(env))
    }

    /// Bez systémových notifikací (testy): co by se ukázalo, je v `toasts_sent`.
    pub fn for_tests(cfg: NotifyConfig) -> Arc<Self> {
        Arc::new(Self {
            cfg,
            tx: tokio::sync::broadcast::channel(64).0,
            focused: AtomicUsize::new(0),
            recent: Mutex::new(VecDeque::new()),
            toasts: Some(Mutex::new(Vec::new())),
        })
    }

    pub fn toasts_sent(&self) -> Vec<Notification> {
        self.toasts.as_ref().and_then(|t| t.lock().ok().map(|t| t.clone())).unwrap_or_default()
    }

    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<Notification> {
        self.tx.subscribe()
    }

    /// Okno desktopu získalo / ztratilo fokus.
    pub fn focus(&self, gained: bool) {
        if gained {
            self.focused.fetch_add(1, Ordering::SeqCst);
        } else {
            // odečíst, ale nepodtéct (MSRV 1.94: bez fetch_update/try_update)
            let mut cur = self.focused.load(Ordering::SeqCst);
            while cur > 0 {
                match self.focused.compare_exchange(cur, cur - 1, Ordering::SeqCst, Ordering::SeqCst) {
                    Ok(_) => break,
                    Err(now) => cur = now,
                }
            }
        }
    }

    pub fn ui_focused(&self) -> bool {
        self.focused.load(Ordering::SeqCst) > 0
    }

    /// Projde filtrem (druh, duplicita, limit za minutu)?
    fn admit(&self, n: &Notification) -> bool {
        if !self.cfg.wants(&n.kind) {
            return false;
        }
        let key = format!("{}|{}|{}", n.kind, n.title, n.body);
        let now = Instant::now();
        let Ok(mut r) = self.recent.lock() else { return true };
        while r.front().is_some_and(|(t, _)| now.duration_since(*t) > DEDUP) {
            r.pop_front();
        }
        if r.iter().any(|(_, k)| *k == key) {
            return false;
        }
        if r.iter().filter(|(t, _)| now.duration_since(*t) < Duration::from_secs(60)).count() >= RATE {
            return false;
        }
        r.push_back((now, key));
        true
    }

    /// Pošle notifikaci; vrací, zda prošla filtrem.
    pub fn notify(&self, n: Notification) -> bool {
        if !self.admit(&n) {
            return false;
        }
        let _ = self.tx.send(n.clone());
        if self.cfg.toast && !self.ui_focused() {
            match &self.toasts {
                Some(t) => {
                    if let Ok(mut t) = t.lock() {
                        t.push(n);
                    }
                }
                None => {
                    let n = if self.cfg.english { n.english() } else { n };
                    toast(&n.title, &n.body, self.cfg.sound);
                }
            }
        }
        true
    }
}

impl Notification {
    /// Anglická podoba pro oznámení Windows a boty; okno si texty překládá samo.
    pub fn english(mut self) -> Self {
        self.title = english(&self.title);
        match self.kind.as_str() {
            "update.available" => {
                for (cs, en) in [
                    (" nových commitů v ", " new commits in "),
                    (" (máš ", " (you have "),
                    (" (nainstalovaný ", " (installed "),
                    (" buildů starší)", " builds behind)"),
                    (", o ", ", "),
                    (". Aktualizuješ v Nastavení, Obecné.", ". Update in Settings, General."),
                ] {
                    self.body = self.body.replace(cs, en);
                }
            }
            "background.finished" => self.body = english_exit(&self.body),
            _ => {}
        }
        self
    }
}

/// „skončil, exit code 1 po 3 s – výstup“ → „finished, exit code 1 after 3 s – výstup“; výstup zůstane, jak je.
fn english_exit(body: &str) -> String {
    let Some((head, tail)) = body.split_once("skončil, exit code ") else { return body.to_string() };
    let (state, output) = tail.split_once(" – ").map_or((tail, None), |(s, o)| (s, Some(o)));
    let output = output.map(|o| format!(" – {o}")).unwrap_or_default();
    format!("{head}finished, exit code {}{output}", state.replacen(" po ", " after ", 1))
}

fn english(title: &str) -> String {
    let task = |end: &str| title.strip_prefix("Úloha „").and_then(|t| t.strip_suffix(end));
    if let Some(name) = task("“ hotová") {
        return format!("Task \u{201c}{name}\u{201d} is done");
    }
    if let Some(name) = task("“ selhala") {
        return format!("Task \u{201c}{name}\u{201d} failed");
    }
    match title {
        "Příkaz na pozadí doběhl" => "Background command finished",
        "Příkaz na pozadí skončil chybou" => "Background command failed",
        "Subagent na pozadí doběhl" => "Background subagent finished",
        "Subagent na pozadí selhal" => "Background subagent failed",
        "Čeká na schválení" => "Waiting for approval",
        "Plán je připravený ke schválení" => "The plan is ready for approval",
        "Agent dokončil úlohu" => "The agent finished the task",
        "Agent skončil předčasně" => "The agent stopped early",
        "Model spadl – restartuji" => "The model crashed, restarting",
        "Model se nepodařilo spustit" => "The model could not be started",
        "Záloha selhala" => "Backup failed",
        "Jsou k dispozici aktualizace" => "Updates are available",
        "Golem navrhuje zlepšení" => "Golem suggests an improvement",
        "Zkoušená změna se osvědčila a platí" => "The change on trial worked and is now in use",
        "Zkoušená změna se neosvědčila" => "The change on trial didn't work out",
        "Trénovací data jsou připravená" => "Training data is ready",
        "Příprava dat se nepovedla" => "Preparing data failed",
        "Model je natrénovaný" => "The model is trained",
        "Trénink se nepovedl" => "Training failed",
        "Nový telefon může ovládat Golema" => "A new phone can control Golem",
        "Model je změřený" => "The model has been measured",
        "Měření se nepovedlo" => "Measuring failed",
        other => other,
    }
    .to_string()
}

const TOAST_PS: &str = r#"
$ErrorActionPreference = 'Stop'
[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null
[Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null
$t = [Security.SecurityElement]::Escape($env:GOLEM_TOAST_TITLE)
$b = [Security.SecurityElement]::Escape($env:GOLEM_TOAST_BODY)
$a = if ($env:GOLEM_TOAST_SILENT -eq '1') { '<audio silent="true"/>' } else { '<audio src="ms-winsoundevent:Notification.Default"/>' }
$x = New-Object Windows.Data.Xml.Dom.XmlDocument
$x.LoadXml("<toast><visual><binding template=`"ToastGeneric`"><text>$t</text><text>$b</text></binding></visual>$a</toast>")
$app = '{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe'
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($app).Show([Windows.UI.Notifications.ToastNotification]::new($x))
"#;

/// Systémová notifikace Windows a počkat na výsledek (`golem notify test`).
pub async fn toast_now(title: &str, body: &str, sound: bool) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("systémové notifikace jsou zatím jen pro Windows".into());
    }
    let mut cmd = toast_command(title, body, sound);
    let o = tokio::time::timeout(Duration::from_secs(20), cmd.output())
        .await
        .map_err(|_| "časový limit".to_string())?
        .map_err(|e| e.to_string())?;
    if o.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&o.stderr).trim().to_string()) }
}

fn toast_command(title: &str, body: &str, sound: bool) -> tokio::process::Command {
    let title = format!("GOLEM · {}", clip(title, 80));
    let body = clip(body, 300);
    let mut cmd = tokio::process::Command::new("powershell.exe");
    cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", TOAST_PS])
        .env("GOLEM_TOAST_TITLE", title)
        .env("GOLEM_TOAST_BODY", body)
        .env("GOLEM_TOAST_SILENT", if sound { "0" } else { "1" })
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    cmd
}

/// Systémová notifikace Windows (na pozadí, bez okna). Jinde nic.
pub fn toast(title: &str, body: &str, sound: bool) {
    if !cfg!(windows) || tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    let mut cmd = toast_command(title, body, sound);
    tokio::spawn(async move {
        match tokio::time::timeout(Duration::from_secs(20), cmd.output()).await {
            Ok(Ok(o)) if !o.status.success() => {
                tracing::warn!("notifikace Windows selhala: {}", String::from_utf8_lossy(&o.stderr).trim())
            }
            Ok(Err(e)) => tracing::warn!("notifikace Windows selhala: {e}"),
            _ => {}
        }
    });
}

/// Zkrátí text na `n` znaků (…).
pub fn clip(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n.saturating_sub(1)).collect::<String>().trim_end())
    }
}

/// Doběhnutí úloh na pozadí celého procesu (relace rodiče, úloha).
pub fn background_events() -> tokio::sync::broadcast::Receiver<(String, golem_tools::background::Finished)> {
    golem_tools::background::BackgroundTasks::global().subscribe()
}

/// Notifikace z doběhlé úlohy na pozadí.
pub fn from_background(parent: &str, f: &golem_tools::background::Finished) -> Option<Notification> {
    if f.quiet {
        return None;
    }
    let text = f.output.as_text();
    // „skončil, exit code 1 po 3 s; poslední výstup:“ + poslední neprázdný řádek výstupu
    let first = text.lines().next().unwrap_or_default().trim_end_matches("; poslední výstup:").to_string();
    let last = text.lines().skip(1).filter(|l| !l.trim().is_empty()).last().map(str::trim).unwrap_or_default();
    let first = if last.is_empty() { first } else { format!("{first} – {}", clip(last, 120)) };
    let (title, level) = match (f.kind.as_str(), f.output.ok) {
        ("shell", true) => ("Příkaz na pozadí doběhl", "info"),
        ("shell", false) => ("Příkaz na pozadí skončil chybou", "warn"),
        (_, true) => ("Subagent na pozadí doběhl", "info"),
        (_, false) => ("Subagent na pozadí selhal", "warn"),
    };
    let body = if f.kind == "shell" { format!("{} ({}): {}", f.label, f.id, first) } else { format!("{} ({})", f.label, f.id) };
    Some(Notification::new("background.finished", level, title, clip(&body, 300)).in_session(parent))
}

/// Notifikace z výsledku cron úlohy (payload plánovače démona).
pub fn from_task(v: &serde_json::Value) -> Notification {
    let name = v["name"].as_str().unwrap_or("úloha");
    let ok = v["status"].as_str() == Some("ok");
    let body = if ok {
        clip(v["final_text"].as_str().unwrap_or(""), 300)
    } else {
        clip(v["error"].as_str().unwrap_or("selhala"), 300)
    };
    let mut n = Notification::new(
        "task.finished",
        if ok { "info" } else { "warn" },
        if ok { format!("Úloha „{name}“ hotová") } else { format!("Úloha „{name}“ selhala") },
        body,
    );
    if let Some(s) = v["session_id"].as_str() {
        n = n.in_session(s);
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_notifications() {
        let n = Notification::new("update.available", "info", "Jsou k dispozici aktualizace", "Golem 1.6.0 (máš 1.5.1). Aktualizuješ v Nastavení, Obecné.").english();
        assert_eq!((n.title.as_str(), n.body.as_str()), ("Updates are available", "Golem 1.6.0 (you have 1.5.1). Update in Settings, General."));
        let n = Notification::new("background.finished", "warn", "Příkaz na pozadí skončil chybou", "build (j1): skončil, exit code 1 po 3 s – jeden po druhém").english();
        assert_eq!((n.title.as_str(), n.body.as_str()), ("Background command failed", "build (j1): finished, exit code 1 after 3 s – jeden po druhém"));
        assert_eq!(english("Úloha „zálohy“ hotová"), "Task \u{201c}zálohy\u{201d} is done");
        assert_eq!(english("vlastní"), "vlastní");
    }

    #[tokio::test]
    async fn routing_dedup_and_filters() {
        let n = Notifier::for_tests(NotifyConfig::default());
        let mut rx = n.subscribe();
        assert!(n.notify(Notification::new("run.finished", "info", "Hotovo", "a")));
        assert_eq!(n.toasts_sent().len(), 1, "bez okna s fokusem → systémová notifikace");
        assert_eq!(rx.recv().await.unwrap().title, "Hotovo", "UI dostane vždy");
        assert!(!n.notify(Notification::new("run.finished", "info", "Hotovo", "a")), "duplicita do 60 s");
        n.focus(true);
        assert!(n.notify(Notification::new("run.finished", "info", "Hotovo", "b")));
        assert_eq!(n.toasts_sent().len(), 1, "okno má fokus → jen v UI");
        n.focus(false);
        n.focus(false); // víc ztrát než zisků nepodteče
        assert!(!n.ui_focused());
        for i in 0..20 {
            n.notify(Notification::new("approval", "warn", "x", i.to_string()));
        }
        assert!(n.toasts_sent().len() <= RATE, "limit za minutu");

        let only = Notifier::for_tests(NotifyConfig { kinds: vec!["backup.failed".into()], ..Default::default() });
        assert!(!only.notify(Notification::new("run.finished", "info", "x", "y")));
        assert!(only.notify(Notification::new("backup.failed", "error", "x", "y")));
        let off = Notifier::for_tests(NotifyConfig { enabled: false, ..Default::default() });
        assert!(!off.notify(Notification::new("backup.failed", "error", "x", "y")));
    }

    #[test]
    fn builders() {
        let f = golem_tools::background::Finished {
            id: "sh-2".into(),
            kind: "shell".into(),
            label: "npm run dev".into(),
            output: golem_tools::ToolOutput::text(false, "skončil, exit code 1 po 3 s; poslední výstup:\nchyba"),
            quiet: false,
        };
        let n = from_background("S", &f).unwrap();
        assert_eq!((n.level.as_str(), n.session_id.as_deref()), ("warn", Some("S")));
        assert_eq!(n.body, "npm run dev (sh-2): skončil, exit code 1 po 3 s – chyba");
        assert!(from_background("S", &golem_tools::background::Finished { quiet: true, ..f }).is_none());
        let t = from_task(&serde_json::json!({"name": "ranní přehled", "status": "failed", "error": "timeout"}));
        assert_eq!(t.title, "Úloha „ranní přehled“ selhala");
        assert_eq!(clip("abcdef", 4), "abc…");
    }
}

#[cfg(test)]
mod policy_tests {
    use golem_types::{Decision, PermissionMode};

    /// shell_job (správa příkazů na pozadí relace) se neptá v žádném režimu; spuštění příkazu
    /// samotné dál hlídají pravidla nástroje shell.
    #[test]
    fn shell_job_is_session_internal() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let policy = golem_policy::load_policy(&root, &root).unwrap();
        for action in ["list", "output", "kill"] {
            let args = serde_json::json!({"action": action, "id": "sh-1"});
            for mode in [PermissionMode::Ask, PermissionMode::AcceptEdits, PermissionMode::Plan, PermissionMode::Auto] {
                let d = policy.evaluate(&golem_policy::CallContext { tool: "shell_job", args: &args, mode, tainted: false });
                assert_eq!(d, Decision::Allow, "{action} v režimu {mode:?}");
            }
        }
    }
}
