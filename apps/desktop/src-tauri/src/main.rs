// GOLEM Desktop: okno s UI a ikona u hodin; vše ostatní dělá démon (ws://127.0.0.1:7700/ws).
// Aplikace démona spustí, když neběží. Křížek okno jen schová, úplně Golema vypne
// „Ukončit“ u ikony; s `[app] close_to_tray = false` ho vypne i křížek.
// Bez konzolového okna v release buildu.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod daemon;
mod win;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutEvent, ShortcutState};

#[derive(serde::Serialize)]
struct Connection {
    url: String,
    token: String,
}

/// Kořen GOLEMu: `GOLEM_HOME`, jinak první nadřazená složka programu s `config/golem.toml`,
/// jinak kořen repozitáře, ze kterého byl program sestaven.
fn golem_home() -> PathBuf {
    if let Some(h) = std::env::var_os("GOLEM_HOME") {
        return PathBuf::from(h);
    }
    let marker = |p: &Path| p.join("config").join("golem.toml").is_file();
    if let Ok(exe) = std::env::current_exe()
        && let Some(found) = exe.ancestors().find(|p| marker(p))
    {
        return found.to_path_buf();
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// `config/golem.toml` a navrch místní `config/local.toml`, stejně jako v démonu.
fn config(home: &Path) -> toml::Table {
    fn overlay(base: &mut toml::Table, over: toml::Table) {
        for (k, v) in over {
            match (base.get_mut(&k), v) {
                (Some(toml::Value::Table(b)), toml::Value::Table(o)) => overlay(b, o),
                (_, v) => {
                    base.insert(k, v);
                }
            }
        }
    }
    let read = |f: &str| -> toml::Table {
        std::fs::read_to_string(home.join(f))
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or_default()
    };
    let mut cfg = read("config/golem.toml");
    overlay(&mut cfg, read("config/local.toml"));
    cfg
}

/// Text podle `[app] language`.
fn text(cs: &'static str, en: &'static str) -> &'static str {
    let cfg = config(&golem_home());
    let lang = cfg.get("app").and_then(|a| a.get("language")).and_then(|l| l.as_str());
    if lang == Some("en") { en } else { cs }
}

/// Zůstat po zavření okna u hodin? (`[app] close_to_tray`, výchozí ano; platí hned, bez restartu)
fn close_to_tray() -> bool {
    let cfg = config(&golem_home());
    cfg.get("app").and_then(|a| a.get("close_to_tray")).and_then(|v| v.as_bool()) != Some(false)
}

fn missing(program: &str) -> String {
    format!("{} {program}", text("Chybí program", "Missing program:"))
}

/// Adresa démona `host:port` ([server]).
fn address(cfg: &toml::Table) -> String {
    let get = |k: &str| cfg.get("server").and_then(|s| s.get(k));
    let host = get("host").and_then(|v| v.as_str()).unwrap_or("127.0.0.1");
    let port = get("port").and_then(|v| v.as_integer()).unwrap_or(7700);
    format!("{host}:{port}")
}

static QUITTING: AtomicBool = AtomicBool::new(false);
/// Démon se právě spouští a ještě nemusí odpovídat.
static STARTING: AtomicBool = AtomicBool::new(false);
/// Uživatel Golema otevřel znovu, když se ještě vypínal.
static REOPEN: AtomicBool = AtomicBool::new(false);

/// Spustí démona na pozadí, pokud neběží; při vývoji (`tauri dev`) si ho pouští vývojář.
fn start_daemon() {
    if cfg!(debug_assertions) {
        return;
    }
    if STARTING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        let home = golem_home();
        let started = daemon::ensure(&home, &address(&config(&home)));
        STARTING.store(false, Ordering::SeqCst);
        if let Err(e) = started {
            win::error(&format!("{}\n\n{}", text("Golem se nespustil.", "Golem did not start."), e.trim()));
        }
    });
}

fn show(app: &AppHandle) {
    if QUITTING.load(Ordering::SeqCst) {
        REOPEN.store(true, Ordering::SeqCst);
        return;
    }
    start_daemon();
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// Vypne démona, modely i aplikaci. Okno zmizí hned; když agent pracuje, vrátí se s otázkou.
fn quit(app: &AppHandle) {
    if QUITTING.swap(true, Ordering::SeqCst) {
        return;
    }
    REOPEN.store(false, Ordering::SeqCst);
    let was_visible = app
        .get_webview_window("main")
        .is_some_and(|w| w.is_visible().unwrap_or(false) && w.hide().is_ok());
    let app = app.clone();
    std::thread::spawn(move || {
        let tooltip = |t: &str| {
            if let Some(tray) = app.tray_by_id("golem") {
                let _ = tray.set_tooltip(Some(t));
            }
        };
        tooltip(text("Golem se vypíná…", "Golem is shutting down…"));
        // démona, který se teprve spouští, by vypnutí nenašlo a zůstal by běžet
        while STARTING.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let home = golem_home();
        let addr = address(&config(&home));
        let ask = text(
            "Golem právě pracuje.\n\nPřerušit práci a ukončit ho?",
            "Golem is working.\n\nInterrupt it and quit?",
        );
        let done = match daemon::stop(&home, &addr, false) {
            Ok(daemon::Stopped::Busy) => {
                if was_visible && let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                }
                if win::confirm(ask) {
                    if let Some(w) = app.get_webview_window("main") {
                        let _ = w.hide();
                    }
                    daemon::stop(&home, &addr, true)
                } else {
                    Ok(daemon::Stopped::Busy)
                }
            }
            r => r,
        };
        let mut reopen = was_visible;
        match done {
            Ok(daemon::Stopped::Done) if !REOPEN.load(Ordering::SeqCst) => return app.exit(0),
            Ok(daemon::Stopped::Done) => reopen = true,
            Ok(daemon::Stopped::Busy) => {}
            Err(e) => win::error(&format!(
                "{}\n\n{}",
                text("Golema se nepodařilo vypnout.", "Golem could not be shut down."),
                e.trim()
            )),
        }
        tooltip("Golem");
        QUITTING.store(false, Ordering::SeqCst);
        if reopen {
            show(&app);
        }
    });
}

fn tray(app: &tauri::App) -> tauri::Result<()> {
    let menu = Menu::with_items(
        app,
        &[
            &MenuItem::with_id(app, "show", text("Otevřít Golema", "Open Golem"), true, None::<&str>)?,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, "quit", text("Ukončit Golema", "Quit Golem"), true, None::<&str>)?,
        ],
    )?;
    let mut tray = TrayIconBuilder::with_id("golem")
        .tooltip("Golem")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id().as_ref() {
            "show" => show(app),
            "quit" => quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                show(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// Zkratka „podržet a mluvit“ funguje i mimo okno: stisk a puštění dostane UI jako událost.
/// Obsazená nebo neplatná zkratka aplikaci nezastaví; vrátí se, ať to okno řekne.
fn push_to_talk(app: &tauri::App) -> Option<String> {
    let cfg = config(&golem_home());
    let voice = cfg.get("voice").and_then(|v| v.as_table());
    let get = |k: &str| voice.and_then(|v| v.get(k));
    if get("enabled").and_then(|v| v.as_bool()) != Some(true) {
        return None;
    }
    let keys = get("push_to_talk").and_then(|v| v.as_str())?;
    let on = |app: &tauri::AppHandle, _: &Shortcut, e: ShortcutEvent| {
        let _ = app.emit("push-to-talk", e.state() == ShortcutState::Pressed);
    };
    let e = app.global_shortcut().on_shortcut(keys, on).err()?;
    eprintln!("zkratka {keys} nejde zaregistrovat: {e}");
    Some(keys.to_string())
}

/// Zkratka, kterou se nepovedlo získat (drží ji jiný program).
struct BusyHotkey(Option<String>);

#[tauri::command]
fn busy_hotkey(state: tauri::State<'_, BusyHotkey>) -> Option<String> {
    state.0.clone()
}

/// Otevře odkaz z okna venku; `app` je tentýž cíl přímo v nainstalovaném programu (Telegram).
#[tauri::command]
fn open_link(url: String, app: Option<String>) -> Result<(), String> {
    win::open_link(&url, app.as_deref())
}

/// Adresa a token démona podle `config/golem.toml` ([server] host, port, auth_token_file).
#[tauri::command]
fn connection() -> Result<Connection, String> {
    let home = golem_home();
    let cfg = config(&home);
    let server = cfg.get("server").and_then(|v| v.as_table());
    let get = |k: &str| server.and_then(|s| s.get(k));
    let token_file = home.join(
        get("auth_token_file")
            .and_then(|v| v.as_str())
            .unwrap_or("data/auth.token"),
    );
    // token ještě nemusí existovat (démon ho vytvoří při startu) – UI to zkusí znovu
    let token = std::fs::read_to_string(&token_file)
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    Ok(Connection {
        url: format!("ws://{}/ws", address(&cfg)),
        token,
    })
}

fn main() {
    // `--quit`: ukončit běžící aplikaci (Stop Golem.cmd)
    let quitting = std::env::args().any(|a| a == "--quit");
    let signal = if quitting { win::Signal::Quit } else { win::Signal::Show };
    let Some(instance) = win::Instance::first(&golem_home(), signal) else {
        return;
    };
    if quitting {
        return;
    }
    start_daemon();
    tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .on_window_event(|window, e| {
            if let WindowEvent::CloseRequested { api, .. } = e {
                api.prevent_close();
                if close_to_tray() {
                    let _ = window.hide();
                } else {
                    quit(window.app_handle());
                }
            }
        })
        .setup(move |app| {
            tray(app)?;
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                while let Some(s) = instance.wait() {
                    match s {
                        win::Signal::Show => show(&handle),
                        win::Signal::Quit => quit(&handle),
                    }
                }
            });
            let busy = push_to_talk(app);
            app.manage(BusyHotkey(busy));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![connection, busy_hotkey, open_link])
        .run(tauri::generate_context!())
        .expect("GOLEM Desktop se nepodařilo spustit");
}
