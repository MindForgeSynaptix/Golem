// GOLEM Desktop: okno s UI; vše ostatní dělá démon (ws://127.0.0.1:7700/ws).
// Bez konzolového okna v release buildu.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};

use tauri::{Emitter, Manager};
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

fn config(home: &Path) -> toml::Table {
    std::fs::read_to_string(home.join("config/golem.toml"))
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or_default()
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

/// Adresa a token démona podle `config/golem.toml` ([server] host, port, auth_token_file).
#[tauri::command]
fn connection() -> Result<Connection, String> {
    let home = golem_home();
    let cfg = config(&home);
    let server = cfg.get("server").and_then(|v| v.as_table());
    let get = |k: &str| server.and_then(|s| s.get(k));
    let host = get("host").and_then(|v| v.as_str()).unwrap_or("127.0.0.1");
    let port = get("port").and_then(|v| v.as_integer()).unwrap_or(7700);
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
        url: format!("ws://{host}:{port}/ws"),
        token,
    })
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .setup(|app| {
            let busy = push_to_talk(app);
            app.manage(BusyHotkey(busy));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![connection, busy_hotkey])
        .run(tauri::generate_context!())
        .expect("GOLEM Desktop se nepodařilo spustit");
}
