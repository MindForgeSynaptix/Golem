//! `golem-daemon` – skládá moduly, supervisor inferenčních procesů, scheduler (docs/01 kap. 3).
//! F1 (zatím): načte `config/golem.toml`, otevře event store (`data/golem.db`), ověří hash
//! řetěz auditu, zapíše `system.process.started` a spustí bránu s `/health`.

use golem_bus::{EventStore, StoreError};
use golem_store::SqliteStore;
use golem_types::Event;
use serde::Deserialize;

#[derive(Deserialize)]
struct Config {
    app: App,
    server: Server,
}

#[derive(Deserialize)]
struct App {
    data_dir: String,
}

#[derive(Deserialize)]
struct Server {
    host: String,
    port: u16,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("info").init();
    let path = std::env::var("GOLEM_CONFIG").unwrap_or_else(|_| "config/golem.toml".into());
    let cfg: Config = toml::from_str(&std::fs::read_to_string(&path)?)?;

    let db_path = std::path::Path::new(&cfg.app.data_dir).join("golem.db");
    let store = SqliteStore::open(&db_path).await?;
    match store.verify_chain().await {
        Ok(()) => tracing::info!(
            "event store {} OK ({} eventů)",
            db_path.display(),
            store.count().await?
        ),
        // Porušený audit nezastaví start (data se dají zachránit), ale musí být vidět.
        Err(StoreError::BrokenChain(seq)) => {
            tracing::error!(
                "POZOR: hash řetěz auditu porušen u eventu {seq} ({})",
                db_path.display()
            )
        }
        Err(e) => return Err(e.into()),
    }
    store
        .append(Event::draft(
            "system.process.started",
            serde_json::json!({
                "process": "golem-daemon",
                "version": env!("CARGO_PKG_VERSION"),
                "pid": std::process::id(),
            }),
        ))
        .await?;

    let addr = format!("{}:{}", cfg.server.host, cfg.server.port);
    tracing::info!("GOLEM démon na http://{addr} (config {path})");
    // F1 dál: supervisor llama-serveru ([llm.main]), agent runtime, WS API.
    golem_server::serve(&addr).await?;
    Ok(())
}
