//! Sdílená příprava agenta pro headless běh i eval runner: kořen GOLEMu, konfigurace, model,
//! systémový prompt (stabilní prefix) a sestavení `AgentRuntime`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, bail};
use golem_agent::{AgentRuntime, Approver, ContextLimits, load_policy};
use golem_bus::{EventBus, EventStore};
use golem_context::{SystemVars, project_instructions, render_system_prompt, render_template};
use golem_llm::{LlmBackend, OpenAiClient, profiles_from_toml};
use golem_skills::{FsSkills, SkillSource, mentioned_skills};
use golem_tools::ToolRegistry;
use golem_types::AgentId;

/// `@jméno-skillu` ve zprávě uživatele: harness připojí tělo skillu ještě před první generací
/// (docs/08 kap. 1 – nespoléhá na to, že si model skill zavolá sám). Nevyžaduje nástroj `skill`
/// ani policy: postup výslovně vyžádal uživatel. Neznámé zmínky (jen malá písmena, pomlčky) se
/// ohlásí jako nedostupné. Vrací text zprávy a jména načtených skillů.
pub fn with_skill_mentions(skills: &FsSkills, text: &str) -> (String, Vec<String>) {
    let mut out = text.to_string();
    let mut loaded = Vec::new();
    let mut missing = Vec::new();
    for name in mentioned_skills(text) {
        match skills.load_body(&name) {
            Ok(body) => {
                out.push_str(&format!("\n\n<skill name=\"{name}\">\n{body}\n</skill>"));
                loaded.push(name);
            }
            Err(_)
                if name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') =>
            {
                missing.push(name)
            }
            Err(_) => {}
        }
    }
    if !missing.is_empty() {
        out.push_str(&format!(
            "\n\n(Skill {} není k dispozici – pracuj bez něj.)",
            missing
                .iter()
                .map(|m| format!("@{m}"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    (out, loaded)
}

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
#[derive(Clone)]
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
        let mut tools = self.tool_registry(project)?.names();
        if self.task_allowed(project)? && !self.runnable_agents(project).is_empty() {
            tools.push("task".into());
        }
        self.system_prompt_with(project, mode_name, &tools, None)
    }

    /// Systémový prompt pro danou sadu nástrojů; `role` = (jméno, instrukce) subagenta.
    pub fn system_prompt_with(
        &self,
        project: &Path,
        mode_name: &str,
        tools: &[String],
        role: Option<(&str, &str)>,
    ) -> anyhow::Result<String> {
        let template = std::fs::read_to_string(self.root.join("prompts/system/golem.md"))?;
        let mut system = render_system_prompt(
            &template,
            &SystemVars {
                mode: Some(mode_name.into()),
                tools: Some(tools.to_vec()),
                ..Default::default()
            },
        )
        .map_err(anyhow::Error::msg)?;
        if let Some((name, instructions)) = role {
            system.push_str(&format!(
                "\n\n# Role: subagent `{name}`\n{instructions}\n\nJsi subagent: zadání dostáváš od \
                 hlavního agenta, ne přímo od uživatele, a uživatele se nemůžeš doptat. Pracuj jen na \
                 zadané podúloze a skonči shrnutím výsledku."
            ));
        }
        if tools.iter().any(|t| t == "skill") {
            let max_tokens = self
                .get(&["context", "skills_index_max_tokens"])
                .and_then(|v| v.as_integer())
                .unwrap_or(1000);
            let index = self.skills(project).index(max_tokens as usize * 4);
            system.push_str(&format!("\n\n# Index dovedností (skilly)\n{index}"));
        }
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

    /// Limity sandboxu nástroje `shell` z `[sandbox]`.
    pub fn sandbox_limits(&self) -> golem_tools::sandbox::JobLimits {
        let d = golem_tools::sandbox::JobLimits::default();
        golem_tools::sandbox::JobLimits {
            memory_mb: match self
                .get(&["sandbox", "shell_memory_mb"])
                .and_then(|v| v.as_integer())
            {
                Some(0) => None,
                Some(n) if n > 0 => Some(n as u64),
                _ => d.memory_mb,
            },
            ui_restrictions: self
                .get(&["sandbox", "ui_restrictions"])
                .and_then(|v| v.as_bool())
                .unwrap_or(d.ui_restrictions),
        }
    }

    /// `[sandbox] appcontainer` (`sandbox-yolo` | `always` | `off`) a `read_paths`
    /// (relativní cesty od kořene GOLEMu, `~` = profil uživatele).
    pub fn sandbox_isolation(&self) -> golem_tools::sandbox::Isolation {
        use golem_tools::sandbox::AppContainerWhen;
        let appcontainer = match self
            .get(&["sandbox", "appcontainer"])
            .and_then(|v| v.as_str())
        {
            Some("off") => AppContainerWhen::Off,
            Some("always") => AppContainerWhen::Always,
            _ => AppContainerWhen::SandboxYolo,
        };
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
        let read_paths = self
            .get(&["sandbox", "read_paths"])
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .filter_map(
                        |p| match (p.strip_prefix("~/").or(p.strip_prefix("~\\")), &home) {
                            (Some(rest), Some(h)) => Some(h.join(rest)),
                            (Some(_), None) => None,
                            (None, _) => Some(self.root.join(p)),
                        },
                    )
                    .collect()
            })
            .unwrap_or_default();
        golem_tools::sandbox::Isolation {
            appcontainer,
            read_paths,
        }
    }

    /// Nástroje agenta: jádro (se sandboxem) + `todo`, pokud ho policy povoluje bez ptaní
    /// (jinak by se agent ptal u každého přepsání seznamu). Pravidlo patří do config/policy –
    /// mění ho jen uživatel.
    pub fn tool_registry(&self, project: &Path) -> anyhow::Result<ToolRegistry> {
        let policy = load_policy(&self.root, project).map_err(anyhow::Error::msg)?;
        let mut tools =
            ToolRegistry::core_with_isolation(self.sandbox_limits(), self.sandbox_isolation());
        let todo_allowed = matches!(
            policy.evaluate(&golem_policy::CallContext {
                tool: "todo",
                args: &serde_json::json!({"items": []}),
                mode: golem_types::PermissionMode::Ask,
                tainted: false,
            }),
            golem_types::Decision::Allow
        );
        if todo_allowed {
            tools.add(Arc::new(golem_tools::todo::TodoTool::new()));
        }
        // `skill` jen když ho policy povolí bez ptaní (jinak by každé načtení postupu
        // čekalo na schválení) a když nějaké skilly existují.
        let skill_allowed = matches!(
            policy.evaluate(&golem_policy::CallContext {
                tool: "skill",
                args: &serde_json::json!({"name": "x"}),
                mode: golem_types::PermissionMode::Ask,
                tainted: false,
            }),
            golem_types::Decision::Allow
        );
        let skills = self.skills(project);
        if skill_allowed && !skills.skills.is_empty() {
            tools.add(Arc::new(golem_tools::skill::SkillTool::new(skills)));
        }
        Ok(tools)
    }

    /// Smí se `task` (subagenti) používat bez ptaní? Bez pravidla policy se nástroj neregistruje.
    pub fn task_allowed(&self, project: &Path) -> anyhow::Result<bool> {
        let policy = load_policy(&self.root, project).map_err(anyhow::Error::msg)?;
        Ok(matches!(
            policy.evaluate(&golem_policy::CallContext {
                tool: "task",
                args: &serde_json::json!({"agent": "x", "prompt": "x"}),
                mode: golem_types::PermissionMode::Ask,
                tainted: false,
            }),
            golem_types::Decision::Allow
        ))
    }

    /// Definice agentů: projekt `.golem/agents/` > GOLEM `config/agents/`.
    pub fn agents(&self, project: &Path) -> Vec<golem_agent::AgentDefinition> {
        golem_agent::subagent::load_agents(&[
            project.join(".golem").join("agents"),
            self.root.join("config").join("agents"),
        ])
        .0
    }

    /// Agenti spustitelní v F1 (izolace `context`).
    pub fn runnable_agents(&self, project: &Path) -> Vec<golem_agent::AgentDefinition> {
        self.agents(project)
            .into_iter()
            .filter(|a| a.isolation == golem_agent::Isolation::Context)
            .collect()
    }

    /// Skilly v pořadí priority: projekt `.golem/skills/` > GOLEM `[skills] dirs` >
    /// `[skills] external_dirs` (relativní cesty od kořene GOLEMu). Filtr `agents:` = golem.
    pub fn skills(&self, project: &Path) -> Arc<FsSkills> {
        let list = |key: &str| -> Vec<PathBuf> {
            self.get(&["skills", key])
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str())
                        .map(|d| self.root.join(d))
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut sources = vec![(project.join(".golem").join("skills"), SkillSource::Project)];
        let golem_dirs = {
            let d = list("dirs");
            if d.is_empty() {
                vec![self.root.join("skills")]
            } else {
                d
            }
        };
        sources.extend(golem_dirs.into_iter().map(|d| (d, SkillSource::Golem)));
        sources.extend(
            list("external_dirs")
                .into_iter()
                .map(|d| (d, SkillSource::External)),
        );
        Arc::new(FsSkills::scan(&sources, "golem"))
    }

    pub fn runtime(
        &self,
        project: &Path,
        llm: Arc<dyn LlmBackend>,
        approver: Arc<dyn Approver>,
        store: Option<Arc<dyn EventStore>>,
        bus: EventBus,
        limits: &ContextLimits,
    ) -> anyhow::Result<AgentRuntime> {
        let policy = Arc::new(load_policy(&self.root, project).map_err(anyhow::Error::msg)?);
        let mut tools = self.tool_registry(project)?;
        let agents = self.agents(project);
        if self.task_allowed(project)?
            && agents
                .iter()
                .any(|a| a.isolation == golem_agent::Isolation::Context)
        {
            let env = self.clone();
            let proj = project.to_path_buf();
            let prompt: golem_agent::subagent::SubagentPrompt =
                Arc::new(move |def, available, mode| {
                    let mode_name = serde_json::to_value(mode)
                        .ok()
                        .and_then(|v| v.as_str().map(String::from))
                        .unwrap_or_else(|| "ask".into());
                    env.system_prompt_with(
                        &proj,
                        &mode_name,
                        available,
                        Some((&def.name, &def.prompt)),
                    )
                    .unwrap_or_else(|e| format!("Jsi subagent {}. (prompt: {e})", def.name))
                });
            let sub = golem_agent::subagent::SubagentEnv {
                llm: llm.clone(),
                policy: policy.clone(),
                approver: approver.clone(),
                store: store.clone(),
                bus: bus.clone(),
                tools: tools.subset(&tools.names()),
                agents,
                prompt,
                limits: limits.clone(),
                slot: limits.summary_slot,
            };
            tools.add(Arc::new(golem_agent::subagent::TaskTool::new(Arc::new(
                sub,
            ))));
        }
        Ok(AgentRuntime {
            llm,
            tools,
            policy,
            approver,
            store,
            bus,
            agent_id: AgentId("main".into()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn todo_decision(golem_root: &Path) -> golem_types::Decision {
        let policy = load_policy(golem_root, &std::env::temp_dir()).unwrap();
        policy.evaluate(&golem_policy::CallContext {
            tool: "todo",
            args: &serde_json::json!({"items": []}),
            mode: golem_types::PermissionMode::Ask,
            tainted: false,
        })
    }

    /// Pravidlo `session-internal` (schváleno 14. 12. 2026) povoluje `todo` bez ptaní →
    /// nástroj se zaregistruje a systémový prompt ho zmíní. Bez pravidla (dočasná kopie policy)
    /// by spadl do výchozího `ask` a nezaregistroval by se.
    #[test]
    fn todo_enabled_by_policy_rule() {
        let root = golem_root().unwrap();
        assert!(matches!(todo_decision(&root), golem_types::Decision::Allow));
        let text = std::fs::read_to_string(root.join("config/policy/default.toml")).unwrap();
        let without: String = text.replace("tool = \"todo\"", "tool = \"todo_disabled\"");
        let tmp = std::env::temp_dir().join(format!("golem-policy-{}", std::process::id()));
        std::fs::create_dir_all(tmp.join("config/policy")).unwrap();
        std::fs::write(tmp.join("config/policy/default.toml"), without).unwrap();
        let d = todo_decision(&tmp);
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(matches!(d, golem_types::Decision::Ask { .. }));

        let env = GolemEnv::load().unwrap();
        let project = std::env::temp_dir();
        assert!(
            env.tool_registry(&project)
                .unwrap()
                .names()
                .contains(&"todo".to_string())
        );
        assert!(
            env.system_prompt(&project, "ask")
                .unwrap()
                .contains("(nástroj `todo`)")
        );
    }

    /// Pravidlo `secrets-shell` (schváleno 15. 12. 2026): shell nesmí sahat na tajné soubory
    /// v žádném režimu; běžné příkazy jen pro čtení dál projdou podle `shell-readonly`.
    #[test]
    fn secrets_shell_rule_blocks_secret_files() {
        use golem_types::{Decision, PermissionMode::*};
        let root = golem_root().unwrap();
        let policy = load_policy(&root, &std::env::temp_dir()).unwrap();
        let decide = |cmd: &str, mode| {
            policy.evaluate(&golem_policy::CallContext {
                tool: "shell",
                args: &serde_json::json!({"command": cmd}),
                mode,
                tainted: false,
            })
        };
        for cmd in [
            "Get-Content .env",
            "Get-Content .env | ForEach-Object { $_ }",
            "cat .env.local",
            r#"Get-ChildItem "$env:USERPROFILE\.ssh""#,
            "type ~/.ssh/id_rsa",
            "Get-Content id_ed25519",
            "cat server.pem",
            "Get-Content $HOME/.aws/credentials",
            "rg API_KEY .env",
        ] {
            for mode in [Ask, AcceptEdits, Auto, SandboxYolo] {
                assert!(
                    matches!(decide(cmd, mode), Decision::Deny { .. }),
                    "{cmd} v {mode:?}"
                );
            }
        }
        for cmd in [
            "python -m pytest -q",
            "Get-Content app.py",
            "rg keyboard src",
            "Get-Content environment.md",
            "Get-ChildItem venv",
        ] {
            assert!(matches!(decide(cmd, AcceptEdits), Decision::Allow), "{cmd}");
        }
    }

    /// Skilly z `skills/` i externí knihovny; `@zmínka` připojí tělo, neznámá se ohlásí.
    #[test]
    fn skill_mentions_and_sources() {
        let env = GolemEnv::load().unwrap();
        let skills = env.skills(&std::env::temp_dir());
        assert!(
            skills.get("golem-self-dev").is_some(),
            "{:?}",
            skills.names()
        );
        let (text, loaded) =
            with_skill_mentions(&skills, "Uprav kód podle @golem-self-dev a @neexistuje-x.");
        assert_eq!(loaded, vec!["golem-self-dev"]);
        assert!(text.contains("<skill name=\"golem-self-dev\">"));
        assert!(text.contains("@neexistuje-x není k dispozici"));
        let (same, none) = with_skill_mentions(&skills, "napiš na jan@firma.cz");
        assert!(none.is_empty() && same == "napiš na jan@firma.cz");
    }

    /// `skill` se registruje jen s pravidlem policy, které ho povolí bez ptaní.
    #[test]
    fn skill_tool_needs_policy_rule() {
        let decide = |root: &Path| {
            load_policy(root, &std::env::temp_dir())
                .unwrap()
                .evaluate(&golem_policy::CallContext {
                    tool: "skill",
                    args: &serde_json::json!({"name": "x"}),
                    mode: golem_types::PermissionMode::Ask,
                    tainted: false,
                })
        };
        let root = golem_root().unwrap();
        let text = std::fs::read_to_string(root.join("config/policy/default.toml")).unwrap();
        let has_rule = text.contains("tool = \"todo|skill\"") || text.contains("tool = \"skill\"");
        let env = GolemEnv::load().unwrap();
        let names = env.tool_registry(&std::env::temp_dir()).unwrap().names();
        assert_eq!(names.contains(&"skill".to_string()), has_rule);
        assert_eq!(
            matches!(decide(&root), golem_types::Decision::Allow),
            has_rule
        );
        // dočasná kopie policy s pravidlem → Allow
        let with = text.replace("tool = \"todo\"", "tool = \"todo|skill\"");
        let tmp = std::env::temp_dir().join(format!("golem-policy-skill-{}", std::process::id()));
        std::fs::create_dir_all(tmp.join("config/policy")).unwrap();
        std::fs::write(tmp.join("config/policy/default.toml"), with).unwrap();
        let d = decide(&tmp);
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(matches!(d, golem_types::Decision::Allow));
    }
}
