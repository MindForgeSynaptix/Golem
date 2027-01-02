//! Sestavení aplikace GOLEM (docs/01 kap. 3): kořen a konfigurace, model, systémový prompt,
//! `AgentRuntime`, otevření/uložení relace. Sdílí ho CLI/TUI (`golem`), démon (`golem-daemon`,
//! API pro desktop) a později desktop (Tauri).

pub mod advisor;
pub mod backup;
pub mod catalog;
pub mod cloud;
pub mod evolve;
pub mod fillers;
pub mod gate;
pub mod gpulease;
pub mod hf;
pub mod kb;
pub mod kvslots;
pub mod media;
pub mod modules;
pub mod sounds;
pub mod video;
pub mod voice;
pub mod memory;
pub mod monitor;
pub mod notify;
pub mod update;
pub mod persona;
pub mod scan;
pub mod secrets;
pub mod session;
pub mod settings;
pub mod setup;
pub mod setup_tool;
pub mod skills;
pub mod strata;
pub mod train;
pub mod tune;

pub use golem_gpu as gpu;
pub use setup::GolemEnv;
