//! Tajné údaje (docs/11, vrstva 4): Windows Credential Manager přes `keyring`, služba `golem`.
//! Konfigurace drží jen jméno účtu (např. `token_account = "golem-telegram"`), nikdy hodnotu.
//! Proměnná prostředí `GOLEM_SECRET_<ÚČET>` (velká písmena, `-` → `_`) má přednost – pro testy
//! a prostředí bez Credential Manageru.

const SERVICE: &str = "golem";

/// Jméno proměnné prostředí pro účet (`golem-telegram` → `GOLEM_SECRET_GOLEM_TELEGRAM`).
pub fn env_name(account: &str) -> String {
    let up: String = account
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' })
        .collect();
    format!("GOLEM_SECRET_{up}")
}

/// Hodnota tajného údaje (`None` = není uložený).
pub fn get(account: &str) -> anyhow::Result<Option<String>> {
    if let Ok(v) = std::env::var(env_name(account))
        && !v.trim().is_empty()
    {
        return Ok(Some(v.trim().to_string()));
    }
    match keyring::Entry::new(SERVICE, account)?.get_password() {
        Ok(v) => Ok(Some(v)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn set(account: &str, value: &str) -> anyhow::Result<()> {
    keyring::Entry::new(SERVICE, account)?.set_password(value.trim())?;
    Ok(())
}

/// Smaže uložený údaj; `false` = nebyl uložený.
pub fn delete(account: &str) -> anyhow::Result<bool> {
    match keyring::Entry::new(SERVICE, account)?.delete_credential() {
        Ok(()) => Ok(true),
        Err(keyring::Error::NoEntry) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_names() {
        assert_eq!(env_name("golem-telegram"), "GOLEM_SECRET_GOLEM_TELEGRAM");
    }
}
