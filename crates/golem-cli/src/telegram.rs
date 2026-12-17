//! `golem telegram` – nastavení konektoru Telegram (běží v golem-daemonu, docs/12).
//! Token bota se ukládá do Windows Credential Manageru, nikdy do souboru.

use std::io::{IsTerminal, Read, Write};
use std::time::Duration;

use clap::Subcommand;
use golem_app::GolemEnv;
use serde_json::{Value, json};

#[derive(Subcommand)]
pub enum TelegramAction {
    /// Nastavení, uložený token a spojení s botem (výchozí)
    Status,
    /// Uloží token bota od @BotFather (zadání se neukazuje; jde i přes rouru)
    Token {
        /// Smaže uložený token
        #[arg(long)]
        delete: bool,
    },
    /// Kdo botovi psal – ID pro `allowed_user_ids` (zprávy nespotřebuje)
    Ids,
}

fn section(env: &GolemEnv) -> Option<&toml::Value> {
    env.config.get("connectors").and_then(|c| c.get("telegram"))
}

fn account(env: &GolemEnv) -> String {
    section(env)
        .and_then(|s| s.get("token_account"))
        .and_then(|v| v.as_str())
        .unwrap_or("golem-telegram")
        .to_string()
}

fn api_url(env: &GolemEnv) -> String {
    section(env)
        .and_then(|s| s.get("api_url"))
        .and_then(|v| v.as_str())
        .unwrap_or("https://api.telegram.org")
        .trim_end_matches('/')
        .to_string()
}

/// Čtení bez ozvěny (Enter potvrdí, Esc/Ctrl+C zruší).
fn read_hidden(prompt: &str) -> anyhow::Result<String> {
    use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers, read};
    print!("{prompt}");
    std::io::stdout().flush()?;
    crossterm::terminal::enable_raw_mode()?;
    let mut s = String::new();
    let r = loop {
        match read() {
            Ok(Event::Key(k)) if k.kind != KeyEventKind::Release => match k.code {
                KeyCode::Enter => break Ok(()),
                KeyCode::Esc => break Err(anyhow::anyhow!("zrušeno")),
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    break Err(anyhow::anyhow!("zrušeno"));
                }
                KeyCode::Backspace => {
                    s.pop();
                }
                KeyCode::Char(c) => s.push(c),
                _ => {}
            },
            Ok(Event::Paste(p)) => s.push_str(&p),
            Ok(_) => {}
            Err(e) => break Err(e.into()),
        }
    };
    crossterm::terminal::disable_raw_mode()?;
    println!();
    r.map(|_| s.trim().to_string())
}

async fn call(env: &GolemEnv, token: &str, method: &str, body: Value) -> anyhow::Result<Value> {
    let r = reqwest::Client::new()
        .post(format!("{}/bot{token}/{method}", api_url(env)))
        .json(&body)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("Telegram {method}: {}", e.without_url()))?;
    let v: Value = r
        .json()
        .await
        .map_err(|e| anyhow::anyhow!("Telegram {method}: {}", e.without_url()))?;
    if v["ok"].as_bool() != Some(true) {
        anyhow::bail!("Telegram {method}: {}", v["description"].as_str().unwrap_or("neznámá chyba"));
    }
    Ok(v["result"].clone())
}

fn stored_token(env: &GolemEnv) -> anyhow::Result<String> {
    golem_app::secrets::get(&account(env))?
        .ok_or_else(|| anyhow::anyhow!("token není uložený – `golem telegram token`"))
}

pub async fn cmd(action: Option<&TelegramAction>) -> anyhow::Result<()> {
    let env = GolemEnv::load()?;
    match action.unwrap_or(&TelegramAction::Status) {
        TelegramAction::Token { delete: true } => {
            let gone = golem_app::secrets::delete(&account(&env))?;
            println!("{}", if gone { "Token smazán." } else { "Token nebyl uložený." });
        }
        TelegramAction::Token { delete: false } => {
            let token = if std::io::stdin().is_terminal() {
                read_hidden("Token bota (od @BotFather, zadání se neukazuje): ")?
            } else {
                let mut s = String::new();
                std::io::stdin().read_to_string(&mut s)?;
                s.trim().to_string()
            };
            if token.is_empty() || token.chars().any(char::is_whitespace) {
                anyhow::bail!("prázdný nebo neplatný token");
            }
            let me = call(&env, &token, "getMe", json!({})).await?;
            golem_app::secrets::set(&account(&env), &token)?;
            println!(
                "Uloženo do Credential Manageru (golem/{}). Bot: @{}",
                account(&env),
                me["username"].as_str().unwrap_or("?")
            );
            println!("Napiš botovi zprávu a pak `golem telegram ids` ukáže tvoje ID pro allowed_user_ids.");
        }
        TelegramAction::Status => {
            let s = section(&env);
            let enabled = s.and_then(|s| s.get("enabled")).and_then(|v| v.as_bool()).unwrap_or(false);
            let allowed = s
                .and_then(|s| s.get("allowed_user_ids"))
                .and_then(|v| v.as_array())
                .map(|a| a.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", "))
                .unwrap_or_default();
            println!("Konektor: {}", if enabled { "zapnutý" } else { "vypnutý ([connectors.telegram] enabled)" });
            println!("Povolení uživatelé: {}", if allowed.is_empty() { "nikdo".into() } else { allowed });
            match golem_app::secrets::get(&account(&env))? {
                None => println!("Token: neuložený – `golem telegram token`"),
                Some(t) => match call(&env, &t, "getMe", json!({})).await {
                    Ok(me) => println!("Token: uložený, bot @{}", me["username"].as_str().unwrap_or("?")),
                    Err(e) => println!("Token: uložený, ale nefunguje: {e}"),
                },
            }
        }
        TelegramAction::Ids => {
            let token = stored_token(&env)?;
            // bez offsetu = nic se nepotvrdí, démon zprávy dostane taky
            let list = call(&env, &token, "getUpdates", json!({"timeout": 0, "limit": 100}))
                .await
                .map_err(|e| {
                    if e.to_string().contains("terminated by other getUpdates") {
                        anyhow::anyhow!("bota právě čte golem-daemon – neznámá ID najdeš v jeho logu")
                    } else {
                        e
                    }
                })?;
            let mut seen = std::collections::BTreeMap::new();
            for u in list.as_array().cloned().unwrap_or_default() {
                let from = if u["message"].is_null() { &u["callback_query"]["from"] } else { &u["message"]["from"] };
                if let Some(id) = from["id"].as_i64() {
                    seen.insert(
                        id,
                        format!(
                            "{} {}",
                            from["first_name"].as_str().unwrap_or(""),
                            from["username"].as_str().map(|u| format!("(@{u})")).unwrap_or_default()
                        ),
                    );
                }
            }
            if seen.is_empty() {
                println!("Žádné nepřečtené zprávy – napiš botovi a spusť znovu.");
            }
            for (id, who) in seen {
                println!("{id}  {who}");
            }
        }
    }
    Ok(())
}
