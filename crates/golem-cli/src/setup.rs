//! Sdílená příprava agenta pro headless běh i eval runner: kořen GOLEMu, konfigurace, model,
//! systémový prompt (stabilní prefix) a sestavení `AgentRuntime`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, bail};
use golem_agent::{AgentRuntime, Approver, ContextLimits, load_policy};
use golem_bus::{EventBus, EventStore};
use golem_context::{SystemVars, project_instructions, render_system_prompt, render_template};
use golem_llm::{LlmBackend, OpenAiClient, profiles_from_toml};
use golem_tools::ToolRegistry;
use golem_types::AgentId;

/// Kořen GOLEMu: `GOLEM_HOME`, jinak hledání `config/golem.toml` nahoru od programu a od cwd.
pub fn golem_root() -> anyhow::Result<PathBuf> {
    if let Some(home) = std::env::var_os("GOLEM_HOME") {
        return clean_abs(Path::new(&home));
    }
    let mut starts = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        starts.push(exe);
    }
    if let Ok(cwd) = std::env::current_dir() {
        starts.push(cwd);
    }
    for start in starts {
        for dir in start.ancestors() {
            if dir.join("config/golem.toml").is_file() && dir.join("prompts").is_dir() {
                return clean_abs(dir);
            }
        }
    }
    bail!("nenašel jsem kořen GOLEMu (config/golem.toml) – nastav proměnnou GOLEM_HOME")
}

/// Absolutní cesta bez Windows prefixu `\\?\` (ten by se propsal do promptu i policy).
pub fn clean_abs(p: &Path) -> anyhow::Result<PathBuf> {
    let abs =
        std::fs::canonicalize(p).with_context(|| format!("složka {} neexistuje", p.display()))?;
    let s = abs.to_string_lossy();
    Ok(PathBuf::from(
        s.strip_prefix(r"\\?\").unwrap_or(&s).to_string(),
    ))
}

/// Načtená konfigurace GOLEMu.
pub struct GolemEnv {
    pub root: PathBuf,
    pub config_text: String,
    pub config: toml::Value,
}

impl GolemEnv {
    pub fn load() -> anyhow::Result<Self> {
        let root = golem_root()?;
        let config_text = std::fs::read_to_string(root.join("config/golem.toml"))?;
        let config: toml::Value = toml::from_str(&config_text)?;
        Ok(Self {
            root,
            config_text,
            config,
        })
    }

    pub fn get(&self, path: &[&str]) -> Option<&toml::Value> {
        path.iter().try_fold(&self.config, |v, k| v.get(k))
    }

    pub fn data_dir(&self) -> PathBuf {
        let d = self
            .get(&["app", "data_dir"])
            .and_then(|v| v.as_str())
            .unwrap_or("data");
        self.root.join(d)
    }

    pub fn llm_url(&self, override_url: Option<&str>) -> String {
        if let Some(u) = override_url {
            return u.to_string();
        }
        let host = self
            .get(&["llm", "main", "host"])
            .and_then(|v| v.as_str())
            .unwrap_or("127.0.0.1");
        let port = self
            .get(&["llm", "main", "port"])
            .and_then(|v| v.as_integer())
            .unwrap_or(7701);
        format!("http://{host}:{port}")
    }

    /// Klient hlavního modelu; ověří, že profil existuje a server odpovídá.
    pub async fn llm(&self, url: &str, profiles_needed: &[&str]) -> anyhow::Result<OpenAiClient> {
        let profiles = profiles_from_toml(&self.config_text)?;
        for p in profiles_needed {
            if !profiles.contains_key(*p) {
                bail!(
                    "neznámý profil {p:?}; dostupné: {:?}",
                    profiles.keys().collect::<Vec<_>>()
                );
            }
        }
        let llm = OpenAiClient::new("llm-main", url, profiles)?;
        if !llm.health().await.unwrap_or(false) {
            bail!("model na {url} neběží – spusť: python scripts/start_llm.py --detach");
        }
        Ok(llm)
    }

    /// Stabilní prefix relace: systémový prompt + instrukce projektu.
    pub fn system_prompt(&self, project: &Path, mode_name: &str) -> anyhow::Result<String> {
        let template = std::fs::read_to_string(self.root.join("prompts/system/golem.md"))?;
        let mut system = render_system_prompt(
            &template,
            &SystemVars {
                mode: Some(mode_name.into()),
                ..Default::default()
            },
        )
        .map_err(anyhow::Error::msg)?;
        let files: Vec<String> = self
            .get(&["context", "instruction_files"])
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_else(|| vec!["GOLEM.md".into(), "AGENTS.md".into(), "CLAUDE.md".into()]);
        let file_refs: Vec<&str> = files.iter().map(String::as_str).collect();
        let max_tokens = self
            .get(&["context", "instructions_max_tokens"])
            .and_then(|v| v.as_integer())
            .unwrap_or(2000);
        if let Some((name, text)) =
            project_instructions(project, &file_refs, max_tokens as usize * 4)
        {
            system.push_str(&format!("\n\n# Instrukce projektu ({name})\n{text}"));
        }
        Ok(system)
    }

    /// Rozpočet okna a komprese: skutečné okno slotu ze serveru (`/props`), jinak konfigurace.
    pub async fn context_limits(&self, llm: &OpenAiClient) -> ContextLimits {
        let (n_ctx, slots) = llm.slot_info().await.unwrap_or((None, None));
        let ctx_size = n_ctx.or_else(|| {
            self.get(&["llm", "main", "ctx_size"])
                .and_then(|v| v.as_integer())
                .map(|n| n as u32)
        });
        let ratio = self
            .get(&["context", "compact_at_ratio"])
            .and_then(|v| v.as_float())
            .unwrap_or(0.75) as f32;
        let target = self
            .get(&["context", "compact_target_tokens"])
            .and_then(|v| v.as_integer())
            .unwrap_or(2000);
        let profile = self
            .get(&["context", "compact_profile"])
            .and_then(|v| v.as_str())
            .unwrap_or("fast")
            .to_string();
        let prompt = std::fs::read_to_string(self.root.join("prompts/context/compaction.md"))
            .ok()
            .and_then(|t| render_template(&t, &[("target_tokens", target.to_string())]).ok());
        ContextLimits {
            ctx_size,
            compact_at_ratio: ratio,
            compaction_prompt: prompt,
            compact_profile: profile,
            // Pomocný slot 1 jen tehdy, když ho server má (jinak by požadavek selhal).
            summary_slot: slots.filter(|n| *n >= 2).map(|_| 1),
            transcript_dir: Some(self.data_dir().join("sessions")),
        }
    }

    pub fn runtime(
        &self,
        project: &Path,
        llm: Arc<dyn LlmBackend>,
        approver: Arc<dyn Approver>,
        store: Option<Arc<dyn EventStore>>,
        bus: EventBus,
    ) -> anyhow::Result<AgentRuntime> {
        let policy = load_policy(&self.root, project).map_err(anyhow::Error::msg)?;
        Ok(AgentRuntime {
            llm,
            tools: ToolRegistry::core(),
            policy: Arc::new(policy),
            approver,
            store,
            bus,
            agent_id: AgentId("main".into()),
        })
    }
}
