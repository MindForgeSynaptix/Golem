//! Sestavení aplikace GOLEM (docs/01 kap. 3): kořen a konfigurace, model, systémový prompt,
//! `AgentRuntime`, otevření/uložení relace. Sdílí ho CLI/TUI (`golem`), démon (`golem-daemon`,
//! API pro desktop) a později desktop (Tauri).

pub mod backup;
pub mod kb;
pub mod kvslots;
pub mod memory;
pub mod monitor;
pub mod notify;
pub mod update;
pub mod persona;
pub mod secrets;
pub mod session;
pub mod setup;

pub use setup::GolemEnv;
