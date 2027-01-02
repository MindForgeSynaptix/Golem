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
    /// Připojené MCP servery (`connect_mcp`); jejich nástroje přidá `tool_registry`.
    pub mcp: Option<Arc<golem_mcp::McpHub>>,
    /// Sdílený prohlížeč nástrojů `browser_*` (vznikne při prvním `tool_registry`).
    pub browser: Arc<std::sync::OnceLock<Option<Arc<golem_tools::browser::BrowserHub>>>>,
    /// Ovládání oken Windows (`screen_*`); jeden pomocný program pro všechny relace.
    pub screen: Arc<std::sync::OnceLock<Option<Arc<golem_tools::screen::ScreenHub>>>>,
    /// Jazykové servery podle projektu (nástroje `lsp_*`, diagnostika po editu).
    pub lsp:
        Arc<std::sync::Mutex<std::collections::HashMap<PathBuf, Arc<golem_tools::lsp::LspHub>>>>,
    /// Hlas (`voice()`), jeden program na proces.
    pub(crate) voice: Arc<std::sync::OnceLock<Option<golem_media::VoiceEngine>>>,
    /// Zvolená persona (`with_persona`): prompt, nástroje, policy profil. `None` = bez persony
    /// (eval – měří harness a model, ne osobnost).
    pub persona: Option<Arc<crate::persona::Persona>>,
    /// Cloudový model chatu (`anthropic/claude-opus-5-6`); `None` = lokální. Podle něj se vybírá prompt,
    /// pojistky, dovednosti a MCP servery.
    pub model: Option<Arc<str>>,
    /// Vrstva souborů varianty RSI (`evolve`): co v ní je, má přednost před kořenem.
    pub layer: Option<Arc<PathBuf>>,
}

/// Stav jednoho souboru s MCP servery.
pub struct McpFileStatus {
    pub file: PathBuf,
    pub exists: bool,
    pub trusted: bool,
    pub error: Option<String>,
    pub servers: Vec<(String, golem_mcp::McpServerConfig)>,
}

/// Přepíše v `base` jen hodnoty, které `over` uvádí; tabulky se slučují, pole nahrazují celá.
fn overlay(base: &mut toml::Value, over: toml::Value) {
    match (base, over) {
        (toml::Value::Table(b), toml::Value::Table(o)) => {
            for (k, v) in o {
                match b.get_mut(&k) {
                    Some(x) => overlay(x, v),
                    None => {
                        b.insert(k, v);
                    }
                }
            }
        }
        (b, o) => *b = o,
    }
}

/// Nabídnout nástroj modelu? Jen když ho výchozí politika povoluje bez ptaní; pravidlo projektu
/// „ptát se“ ho nechá v nabídce (zeptá se až volání), „zakázat“ ho skryje.
fn offers(
    policy: &golem_policy::PolicyEngine<golem_policy::PolicyMatcher>,
    tool: &str,
    args: &serde_json::Value,
) -> bool {
    use golem_types::Decision;
    let call = golem_policy::CallContext {
        tool,
        args,
        mode: golem_types::PermissionMode::Ask,
        tainted: false,
    };
    policy.evaluate_core(&call) == Decision::Allow
        && !matches!(policy.evaluate(&call), Decision::Deny { .. })
}

/// Konfigurace `file` s místním nastavením z `<root>/config/local.toml` navrch (nepovinné, git ho
/// nesleduje): text pro profily a rozebraná hodnota.
pub fn read_config(root: &Path, file: &Path) -> anyhow::Result<(String, toml::Value)> {
    let text = std::fs::read_to_string(file).with_context(|| file.display().to_string())?;
    let mut config: toml::Value = toml::from_str(&text)?;
    let local = root.join("config/local.toml");
    let over: Option<toml::Value> = match local.is_file() {
        true => Some(
            toml::from_str(&std::fs::read_to_string(&local)?)
                .with_context(|| format!("místní nastavení {}", local.display()))?,
        ),
        false => None,
    };
    // zvolený model z katalogu přináší svoje volby [llm.main]; ruční nastavení má přednost
    let preset = [over.as_ref(), Some(&config)]
        .into_iter()
        .flatten()
        .find_map(|c| c.get("llm")?.get("main")?.get("preset")?.as_str().map(String::from));
    let model = preset.as_ref().and_then(|p| crate::catalog::model(root, p));
    if over.is_none() && model.is_none() {
        return Ok((text, config));
    }
    let (launch, efforts) = model.as_ref().map(|m| (m.launch.clone(), m.efforts.clone())).unwrap_or_default();
    if let Some(main) = config.get_mut("llm").and_then(|l| l.get_mut("main")) {
        overlay(main, toml::Value::Table(launch));
    }
    if let Some(over) = over {
        overlay(&mut config, over);
    }
    // engine zvoleného modelu; volby ostatních modelů běžícího Golema nemění
    let engine = preset.zip(model.as_ref()).map(|(p, m)| crate::strata::engine(&config, &p, m));
    if let Some(llm) = config.get_mut("llm").and_then(|l| l.as_table_mut()) {
        llm.remove("engines");
        if let (Some(e), Some(main)) = (engine, llm.get_mut("main").and_then(|m| m.as_table_mut())) {
            main.insert("engine".into(), e.into());
        }
    }
    // stupeň, který šablona modelu nezná, by skončil chybou při každém dotazu
    let profiles = config.get_mut("llm").and_then(|l| l.get_mut("profiles")?.as_table_mut());
    for (_, p) in profiles.into_iter().flatten() {
        if let Some(e) = p.get_mut("chat_template_kwargs").and_then(|k| k.get_mut("reasoning_effort"))
            && let Some(known) = e.as_str().and_then(|e| efforts.get(e))
        {
            *e = toml::Value::String(known.clone());
        }
    }
    Ok((toml::to_string(&config)?, config))
}

impl GolemEnv {
    pub fn load() -> anyhow::Result<Self> {
        Self::load_from(golem_root()?)
    }

    pub fn load_from(root: PathBuf) -> anyhow::Result<Self> {
        let (config_text, config) = read_config(&root, &root.join("config/golem.toml"))?;
        Ok(Self {
            root,
            config_text,
            config,
            mcp: None,
            browser: Arc::new(std::sync::OnceLock::new()),
            screen: Arc::new(std::sync::OnceLock::new()),
            lsp: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            voice: Arc::default(),
            persona: None,
            model: None,
            layer: None,
        })
    }

    /// Kopie prostředí, která soubory z `dir` čte místo souborů v kořeni.
    pub fn with_layer(&self, dir: &Path) -> anyhow::Result<Self> {
        let mut env = self.clone();
        let config = dir.join("config/golem.toml");
        if config.is_file() {
            (env.config_text, env.config) = read_config(&self.root, &config)?;
        }
        env.layer = Some(Arc::new(dir.to_path_buf()));
        Ok(env)
    }

    /// Cesta k souboru GOLEMu: z vrstvy varianty, jinak z kořene.
    pub fn layered(&self, rel: &str) -> PathBuf {
        self.layer
            .as_ref()
            .map(|l| l.join(rel))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| self.root.join(rel))
    }

    /// Persony z `config/personas` a varování k vadným souborům.
    pub fn personas(&self) -> (Vec<crate::persona::Persona>, Vec<String>) {
        crate::persona::load_all(&self.root)
    }

    /// Persona podle id; `None` = `[agent] default_persona` (výchozí `golem`).
    pub fn find_persona(&self, id: Option<&str>) -> anyhow::Result<crate::persona::Persona> {
        let id = id
            .map(str::to_string)
            .or_else(|| {
                // volba v Nastavení platí hned
                self.live()
                    .get("agent")
                    .and_then(|a| a.get("default_persona"))
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "golem".into());
        if !crate::persona::valid_id(&id) {
            bail!("neplatné id persony {id}");
        }
        let path = self.root.join("config/personas").join(format!("{id}.toml"));
        if !path.is_file() {
            let known: Vec<String> = self.personas().0.into_iter().map(|p| p.id).collect();
            bail!("persona {id} neexistuje (známé: {})", known.join(", "));
        }
        crate::persona::load_file(&path)
    }

    /// Kopie prostředí s personou.
    pub fn with_persona(&self, persona: Option<crate::persona::Persona>) -> Self {
        let mut env = self.clone();
        env.persona = persona.map(Arc::new);
        env
    }

    /// Pracovní složka veřejné persony (chatbot pro cizí lidi): prázdná, mimo projekty.
    pub fn persona_workspace(&self, id: &str) -> anyhow::Result<PathBuf> {
        if !crate::persona::valid_id(id) {
            bail!("neplatné id persony {id}");
        }
        let dir = self.data_dir().join("personas").join(id).join("workspace");
        std::fs::create_dir_all(&dir)?;
        clean_abs(&dir)
    }

    pub fn persona_allows(&self, tool: &str) -> bool {
        self.persona.as_ref().is_none_or(|p| p.allows_tool(tool))
    }

    fn public_persona(&self) -> bool {
        self.persona.as_ref().is_some_and(|p| p.is_public())
    }

    pub fn get(&self, path: &[&str]) -> Option<&toml::Value> {
        path.iter().try_fold(&self.config, |v, k| v.get(k))
    }

    /// Nastavení přečtené znovu z disku: volby, které platí hned bez restartu (limity, poradce).
    pub fn live(&self) -> toml::Value {
        read_config(&self.root, &self.layered("config/golem.toml"))
            .map(|(_, c)| c)
            .unwrap_or_else(|_| self.config.clone())
    }

    /// Jazyk rozhraní, odpovědí a hlasu (`[app] language`); mění se za běhu.
    pub fn language(&self) -> String {
        self.live()
            .get("app")
            .and_then(|a| a.get("language"))
            .and_then(|l| l.as_str())
            .unwrap_or("cs")
            .to_string()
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
        let llm = self.llm_client(url, profiles_needed)?;
        if !llm.health().await.unwrap_or(false) && !llm.wait_ready().await? {
            bail!("model na {url} neběží – spusť Golema (golem-desktop nebo golem-daemon)");
        }
        Ok(llm)
    }

    /// Klient modelu bez ověření, že model běží (otevření historie ho nepotřebuje).
    pub fn llm_client(&self, url: &str, profiles_needed: &[&str]) -> anyhow::Result<OpenAiClient> {
        let profiles = profiles_from_toml(&self.config_text)?;
        for p in profiles_needed {
            if !profiles.contains_key(*p) {
                bail!(
                    "neznámý profil {p:?}; dostupné: {:?}",
                    profiles.keys().collect::<Vec<_>>()
                );
            }
        }
        let mut llm = OpenAiClient::new("llm-main", url, profiles)?.with_blobs(self.data_dir().join("blobs"));
        if url == self.llm_url(None) {
            llm = llm.with_gate(std::sync::Arc::new(crate::gate::DaemonGate::from_env(self)));
        }
        Ok(llm)
    }

    /// Čtečka PDF a dokumentů Office (`golem-doc` vedle programu).
    pub fn docs(&self) -> Option<golem_tools::doc::DocReader> {
        let dll = self.get(&["docs", "pdfium"]).and_then(|v| v.as_str()).unwrap_or("model/bin/pdfium/bin/pdfium.dll");
        golem_tools::doc::DocReader::beside_exe(self.root.join(dll))
    }

    /// Hlavní model vidí obrázky (má stažený projektor a démon ho s ním spouští).
    pub fn vision(&self) -> bool {
        let on = self.get(&["supervisor", "vision"]).and_then(|v| v.as_bool()).unwrap_or(true);
        let file = self.get(&["llm", "main", "mmproj"]).and_then(|v| v.as_str());
        on && file.is_some_and(|f| self.root.join(f).is_file())
    }

    /// Stabilní prefix relace: systémový prompt + instrukce projektu.
    pub fn system_prompt(&self, project: &Path, mode_name: &str) -> anyhow::Result<String> {
        let mut tools = self.tool_registry(project)?.names();
        // `memory` přidává až `runtime()` (potřebuje model a úložiště), prompt ho zmíní už teď
        if self.memory_tool_enabled(project)? {
            tools.push("memory".into());
        }
        let agents = self.runnable_agents(project);
        if self.subagents_enabled(project)? && !agents.is_empty() {
            tools.push("task".into());
            if agents
                .iter()
                .any(|a| a.isolation == golem_agent::Isolation::Worktree)
            {
                tools.push("subagent_merge".into());
            }
            if !self.usable_teams(project).is_empty() {
                tools.push("team".into());
            }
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
        let file = if self.model.is_some() { "prompts/system/golem-cloud.md" } else { "prompts/system/golem.md" };
        let template = std::fs::read_to_string(self.layered(file))?;
        // persona jen hlavnímu agentovi; subagent dostane její jazyk
        let persona = self.persona.as_deref();
        let mut system = render_system_prompt(
            &template,
            &SystemVars {
                mode: Some(mode_name.into()),
                tools: Some(tools.to_vec()),
                persona_name: persona.filter(|_| role.is_none()).map(|p| p.name.clone()),
                persona_rules: persona
                    .filter(|_| role.is_none())
                    .and_then(|p| p.rules.clone()),
                language: persona
                    .and_then(|p| p.language.as_deref())
                    .map(String::from)
                    .or_else(|| Some(self.language()))
                    .map(|l| crate::persona::language_word(&l)),
                // subagent vzpomínky nedostává (vybavuje se jen v hlavním běhu)
                memory: role.is_none() && self.memory_active(),
            },
        )
        .map_err(anyhow::Error::msg)?;
        if self.public_persona() {
            // veřejný chatbot: bez instrukcí projektu a skillů vlastníka
            system.push_str("\n\n");
            system.push_str(crate::persona::PUBLIC_BLOCK);
            return Ok(system);
        }
        if let Some((name, instructions)) = role {
            system.push_str(&format!(
                "\n\n# Role: subagent `{name}`\n{instructions}\n\nJsi subagent: zadání dostáváš od \
                 hlavního agenta, ne přímo od uživatele, a uživatele se nemůžeš doptat. Pracuj jen na \
                 zadané podúloze a skonči shrnutím výsledku."
            ));
        }
        if role.is_none()
            && let Some(profile) = self.user_profile_text()
        {
            system.push_str(&format!(
                "\n\n# Uživatel\nCo víš o uživateli z dřívějších relací (profil z paměti). Řiď se tím, \
                 při použití cituj [m:id]; aktuální pokyn uživatele má přednost a když si s profilem \
                 odporuje, řekni to.\n{profile}"
            ));
        }
        if tools.iter().any(|t| t == "skill") {
            let section = if self.model.is_some() { "cloud" } else { "context" };
            let max_tokens = self
                .get(&[section, "skills_index_max_tokens"])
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
    /// Pojistky smyčky agenta (`[agent.guards]`); chybějící klíče = výchozí hodnoty.
    pub fn guards(&self) -> golem_agent::Guards {
        let mut g = golem_agent::Guards::default();
        // silný cloudový model má v `[agent.guards.cloud]` vlastní hodnoty, zbytek platí společně
        let value = |k: &str| {
            let own = self.model.as_ref().and_then(|_| self.get(&["agent", "guards", "cloud", k]));
            own.or_else(|| self.get(&["agent", "guards", k]))
        };
        let int = |k: &str| value(k).and_then(|v| v.as_integer()).map(|n| n.max(0) as u32);
        let flag = |k: &str| value(k).and_then(|v| v.as_bool());
        if let Some(n) = int("stall_nudges") {
            g.stall_nudges = n;
        }
        if let Some(b) = flag("verify_on_stop") {
            g.verify_on_stop = b;
        }
        if let Some(n) = int("verify_nudges") {
            g.verify_nudges = n;
        }
        if let Some(b) = flag("plan_gate") {
            g.plan_gate = b;
        }
        if let Some(n) = int("plan_min_items") {
            g.plan_min_items = n as usize;
        }
        if let Some(n) = int("model_retries") {
            g.model_retries = n;
        }
        if let Some(n) = int("model_retry_delay_ms") {
            g.model_retry_delay_ms = n as u64;
        }
        if let Some(n) = int("same_call_warn") {
            g.same_call_warn = n.max(1);
        }
        if let Some(n) = int("same_call_stop") {
            g.same_call_stop = n.max(2);
        }
        if let Some(n) = int("same_error_warn") {
            g.same_error_warn = n.max(1);
        }
        if let Some(n) = int("same_error_stop") {
            g.same_error_stop = n.max(2);
        }
        g
    }

    pub async fn context_limits(&self, llm: &OpenAiClient) -> ContextLimits {
        let (n_ctx, slots) = llm.slot_info().await.unwrap_or((None, None));
        self.limits(n_ctx, slots)
    }

    /// Meze cloudového modelu: okno se drží menší, dlouhá historie se platí v každém kroku.
    pub fn cloud_limits(&self, model: &golem_llm::cloud::CloudModel) -> ContextLimits {
        let cap = crate::cloud::num_at(&self.live(), &["cloud", "context_tokens"])
            .filter(|n| *n >= 16_000.0)
            .unwrap_or(200_000.0) as u32;
        let mut l = self.limits(Some(model.context.min(cap)), Some(4));
        l.summary_slot = None;
        l
    }

    fn limits(&self, n_ctx: Option<u32>, slots: Option<u32>) -> ContextLimits {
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
            .unwrap_or("summary")
            .to_string();
        let prompt = std::fs::read_to_string(self.layered("prompts/context/compaction.md"))
            .ok()
            .and_then(|t| render_template(&t, &[("target_tokens", target.to_string())]).ok());
        ContextLimits {
            ctx_size,
            compact_at_ratio: ratio,
            compaction_prompt: prompt,
            compact_profile: profile,
            // Pomocný slot 1 jen tehdy, když ho server má (jinak by požadavek selhal).
            summary_slot: slots.filter(|n| *n >= 2).map(|_| 1),
            // sloty 1..n pro subagenty, nejvýš `[agent] subagent_max_concurrent`
            subagent_slots: (1..slots.unwrap_or(1))
                .take(
                    self.get(&["agent", "subagent_max_concurrent"])
                        .and_then(|v| v.as_integer())
                        .unwrap_or(2)
                        .max(1) as usize,
                )
                .collect(),
            transcript_dir: Some(self.data_dir().join("sessions")),
        }
    }

    /// Jazykové servery projektu z `[lsp]` (`None` = vypnuté). Jeden hub na projekt.
    pub fn lsp_hub(&self, project: &Path) -> Option<Arc<golem_tools::lsp::LspHub>> {
        let get = |k: &str| self.get(&["lsp", k]);
        if get("enabled").and_then(|v| v.as_bool()) == Some(false) {
            return None;
        }
        let key = golem_tools::normalize_path(project);
        let mut hubs = self.lsp.lock().ok()?;
        if let Some(h) = hubs.get(&key) {
            return Some(h.clone());
        }
        // Huby projektů, které už žádný registr nástrojů nedrží (eval: projekt na úlohu),
        // uvolníme – s nimi skončí i jejich jazykové servery.
        hubs.retain(|_, h| Arc::strong_count(h) > 1);
        let d = golem_tools::lsp::LspConfig::default();
        let allow_build = get("allow_build")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let int = |k: &str| get(k).and_then(|v| v.as_integer()).filter(|n| *n > 0);
        let disabled: Vec<String> = get("disabled")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let servers = golem_tools::lsp::default_servers(allow_build)
            .into_iter()
            .filter(|s| !disabled.contains(&s.name))
            .collect();
        let hub = golem_tools::lsp::LspHub::new(
            &key,
            golem_tools::lsp::LspConfig {
                servers,
                allow_build,
                startup_timeout_s: int("startup_timeout_s")
                    .map(|n| n as u64)
                    .unwrap_or(d.startup_timeout_s),
                request_timeout_s: int("request_timeout_s")
                    .map(|n| n as u64)
                    .unwrap_or(d.request_timeout_s),
                after_edit: get("diagnostics_after_edit")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(d.after_edit),
                after_edit_wait_ms: int("after_edit_wait_ms")
                    .map(|n| n as u64)
                    .unwrap_or(d.after_edit_wait_ms),
            },
        );
        hubs.insert(key, hub.clone());
        Some(hub)
    }

    /// Kontrola pravopisu ze zapnutého modulu Pravopis, s vlastními slovy z `[spelling] words`.
    pub fn spelling(&self) -> Option<Arc<golem_tools::spell::Speller>> {
        let dir = crate::modules::spelling_dir(&self.root)?;
        let words: Vec<String> = self
            .get(&["spelling", "words"])
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        golem_tools::spell::shared(&dir, &words)
            .inspect_err(|e| tracing::warn!("kontrola pravopisu: {e}"))
            .ok()
    }

    /// Prohlížeč z `[browser]` (`None` = vypnutý nebo Chrome/Edge není nainstalovaný).
    pub fn browser_hub(&self) -> Option<Arc<golem_tools::browser::BrowserHub>> {
        self.browser
            .get_or_init(|| {
                let get = |k: &str| self.get(&["browser", k]);
                if get("enabled").and_then(|v| v.as_bool()) == Some(false) {
                    return None;
                }
                let d = golem_tools::browser::BrowserConfig::default();
                let int = |k: &str| get(k).and_then(|v| v.as_integer()).filter(|n| *n > 0);
                golem_tools::browser::BrowserHub::new(golem_tools::browser::BrowserConfig {
                    executable: get("executable")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(PathBuf::from),
                    headless: get("headless")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(d.headless),
                    max_chars: int("max_chars").map(|n| n as usize).unwrap_or(d.max_chars),
                    timeout_s: int("timeout_s").map(|n| n as u64).unwrap_or(d.timeout_s),
                })
            })
            .clone()
    }

    /// Ovládání oken z `[screen]` (`None` = vypnuté nebo chybí program `golem-screen`).
    pub fn screen_hub(&self) -> Option<Arc<golem_tools::screen::ScreenHub>> {
        if self.get(&["screen", "enabled"]).and_then(|v| v.as_bool()) == Some(false) {
            return None;
        }
        self.screen
            .get_or_init(|| {
                let blocked = self
                    .get(&["screen", "blocked"])
                    .and_then(|v| v.as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect();
                golem_tools::screen::ScreenHub::beside_exe(blocked)
            })
            .clone()
    }

    /// Nastavení nástroje `web` z `[web]`; `None` = vypnutý.
    pub fn web_config(&self) -> Option<golem_tools::web::WebConfig> {
        use golem_tools::web::{SearchProvider, WebConfig};
        let get = |k: &str| self.get(&["web", k]);
        if get("enabled").and_then(|v| v.as_bool()) == Some(false) {
            return None;
        }
        let d = WebConfig::default();
        let search = match get("search")
            .and_then(|v| v.as_str())
            .unwrap_or("duckduckgo")
        {
            "searxng" => match get("searxng_url").and_then(|v| v.as_str()) {
                Some(url) if !url.trim().is_empty() => SearchProvider::Searxng {
                    url: url.trim().to_string(),
                },
                _ => SearchProvider::Disabled {
                    reason: "[web] search = \"searxng\" bez searxng_url".into(),
                },
            },
            "brave" => {
                let var = get("brave_api_key_env")
                    .and_then(|v| v.as_str())
                    .unwrap_or("BRAVE_API_KEY");
                match std::env::var(var) {
                    Ok(key) if !key.trim().is_empty() => SearchProvider::Brave {
                        api_key: key.trim().to_string(),
                        base_url: "https://api.search.brave.com".into(),
                    },
                    _ => SearchProvider::Disabled {
                        reason: format!(
                            "proměnná prostředí {var} s klíčem Brave API není nastavená"
                        ),
                    },
                }
            }
            "off" => SearchProvider::Disabled {
                reason: "[web] search = \"off\"".into(),
            },
            _ => d.search.clone(),
        };
        let int = |k: &str| get(k).and_then(|v| v.as_integer()).filter(|n| *n > 0);
        Some(WebConfig {
            search,
            allow_private: get("allow_private")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            timeout_s: int("timeout_s").map(|n| n as u64).unwrap_or(d.timeout_s),
            max_chars: int("max_chars").map(|n| n as usize).unwrap_or(d.max_chars),
            max_bytes: int("max_mb")
                .map(|n| n as usize * 1024 * 1024)
                .unwrap_or(d.max_bytes),
            docs: self.docs(),
            ..d
        })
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
        let todo_allowed = offers(&policy, "todo", &serde_json::json!({"items": []}));
        if todo_allowed {
            tools.add(Arc::new(golem_tools::todo::TodoTool::new()));
        }
        // `skill` jen když ho policy povolí bez ptaní (jinak by každé načtení postupu
        // čekalo na schválení) a když nějaké skilly existují.
        let skill_allowed = offers(&policy, "skill", &serde_json::json!({"name": "x"}));
        let skills = self.skills(project);
        if skill_allowed && !skills.skills.is_empty() {
            tools.add(Arc::new(golem_tools::skill::SkillTool::new(skills)));
        }
        // `web` jen když je zapnutý a policy ho povolí bez ptaní (pravidlo `web-read`).
        let web_allowed = offers(&policy, "web", &serde_json::json!({"action": "search", "query": "x"}));
        if web_allowed && let Some(cfg) = self.web_config() {
            let t = golem_tools::web::WebTool::new(cfg)
                .map_err(|e| anyhow::anyhow!("nástroj web: {e}"))?;
            tools.add(Arc::new(t));
        }
        // `kb` jen když je knowledge base zapnutá a policy dovolí hledání bez ptaní (pravidlo
        // `kb-read`); dokumenty přidává uživatel (`golem kb add`), agent je jen čte.
        let kb_allowed = offers(&policy, "kb", &serde_json::json!({"op": "search", "query": "x"}));
        if kb_allowed && let Some(k) = crate::kb::KbSettings::from_env(self) {
            tools.add(Arc::new(crate::kb::KbTool::new(k)));
        }
        // `image_generate`, když je model stažený. Ptá se podle policy (výchozí `ask`); v evalu není.
        if let Some(images) = crate::media::Images::from_env(self)
            && images.engine.available()
        {
            tools.add(Arc::new(crate::media::ImageTool::new(Arc::new(images), self.vision())));
        }
        for t in crate::sounds::Sounds::from_env(self).map(|s| s.tools()).unwrap_or_default() {
            tools.add(t);
        }
        let voice = self.voice().filter(|v| v.config().missing().is_empty());
        if let Some(engine) = crate::video::from_env(self) {
            for t in crate::video::tools(engine, voice.clone(), self.vision()) {
                tools.add(t);
            }
        }
        if let Some(voice) = voice {
            tools.add(Arc::new(crate::voice::SpeakTool::new(self, voice)));
        }
        if let Some(hub) = self.lsp_hub(project) {
            for t in golem_tools::lsp::lsp_tools(hub.clone()) {
                tools.add(t);
            }
            for name in ["edit", "write"] {
                tools.wrap(name, |t| golem_tools::lsp::with_diagnostics(t, hub.clone()));
            }
        }
        if let Some(hub) = self.browser_hub() {
            for t in golem_tools::browser::browser_tools(hub) {
                tools.add(t);
            }
        }
        if let Some(hub) = self.screen_hub() {
            for t in golem_tools::screen::screen_tools(hub) {
                tools.add(t);
            }
        }
        if let Some(hub) = &self.mcp {
            for t in hub.tools() {
                tools.add(t);
            }
        }
        if self.persona.is_some() {
            let names: Vec<String> = tools
                .names()
                .into_iter()
                .filter(|n| self.persona_allows(n))
                .collect();
            tools = tools.subset(&names);
        }
        Ok(tools)
    }

    /// Smí relace používat subagenty (`task`)? Policy pravidlo + persona (veřejná nikdy).
    pub fn subagents_enabled(&self, project: &Path) -> anyhow::Result<bool> {
        Ok(!self.public_persona() && self.persona_allows("task") && self.task_allowed(project)?)
    }

    /// Smí se `task` (subagenti) používat bez ptaní? Bez pravidla policy se nástroj neregistruje.
    pub fn task_allowed(&self, project: &Path) -> anyhow::Result<bool> {
        let policy = load_policy(&self.root, project).map_err(anyhow::Error::msg)?;
        Ok(offers(&policy, "task", &serde_json::json!({"agent": "x", "prompt": "x"})))
    }

    /// Definice agentů: projekt `.golem/agents/` > GOLEM `config/agents/`.
    pub fn agents(&self, project: &Path) -> Vec<golem_agent::AgentDefinition> {
        golem_agent::subagent::load_agents(&[
            project.join(".golem").join("agents"),
            self.root.join("config").join("agents"),
        ])
        .0
    }

    /// Týmy: projekt `.golem/teams/` > GOLEM `config/teams/`.
    pub fn teams(&self, project: &Path) -> Vec<golem_agent::team::TeamDefinition> {
        golem_agent::team::load_teams(&[
            project.join(".golem").join("teams"),
            self.root.join("config").join("teams"),
        ])
        .0
    }

    /// Týmy, jejichž agenty lze v projektu všechny spustit.
    pub fn usable_teams(&self, project: &Path) -> Vec<golem_agent::team::TeamDefinition> {
        let agents = self.runnable_agents(project);
        self.teams(project)
            .into_iter()
            .filter(|t| {
                t.stages
                    .iter()
                    .flatten()
                    .all(|n| agents.iter().any(|a| &a.name == n))
            })
            .collect()
    }

    /// Spustitelní agenti: izolace `context` vždy, `worktree` jen v git repozitáři.
    pub fn runnable_agents(&self, project: &Path) -> Vec<golem_agent::AgentDefinition> {
        let in_git = project.ancestors().any(|d| d.join(".git").exists());
        self.agents(project)
            .into_iter()
            .filter(|a| match a.isolation {
                golem_agent::Isolation::Context => true,
                golem_agent::Isolation::Worktree => in_git,
                _ => false,
            })
            .collect()
    }

    /// Skilly v pořadí priority: projekt `.golem/skills/` > GOLEM `[skills] dirs` >
    /// `[skills] external_dirs` (relativní cesty od kořene GOLEMu). Filtr `agents:` = golem.
    /// Jen ty, které jsou pro zvolený model.
    pub fn skills(&self, project: &Path) -> Arc<FsSkills> {
        Arc::new(FsSkills::scan_for(&self.skill_sources(project), "golem", &self.model_tags()))
    }

    /// Dovednosti pro všechny modely (přehled v okně).
    pub fn all_skills(&self, project: &Path) -> FsSkills {
        FsSkills::scan(&self.skill_sources(project), "golem")
    }

    /// Prostředí pro chat s cloudovým modelem; `None` = lokální model.
    pub fn with_model(&self, id: Option<&str>) -> Self {
        Self { model: id.map(Arc::from), ..self.clone() }
    }

    /// Značky, podle kterých se vybírají dovednosti a MCP servery (`models:`).
    pub fn model_tags(&self) -> Vec<String> {
        match self.model.as_deref() {
            None => {
                let preset = self.get(&["llm", "main", "preset"]).and_then(|v| v.as_str()).unwrap_or("");
                ["local", preset].iter().filter(|t| !t.is_empty()).map(|t| t.to_string()).collect()
            }
            Some(id) => {
                let (provider, name) = id.split_once('/').unwrap_or(("", id));
                let family = if provider == "anthropic" { "claude" } else { provider };
                ["cloud", family, name].iter().filter(|t| !t.is_empty()).map(|t| t.to_string()).collect()
            }
        }
    }

    fn skill_sources(&self, project: &Path) -> Vec<(PathBuf, SkillSource)> {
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
        sources.extend(crate::modules::skill_dirs(&self.root).into_iter().map(|d| (d, SkillSource::External)));
        // dovednosti, které si uživatel uložil pro Claude Code, zná Claude i v Golemovi
        let claude = self.model.as_deref().is_some_and(|m| m.starts_with("anthropic/"))
            && self.get(&["skills", "claude_code"]).and_then(|v| v.as_bool()) == Some(true);
        if claude && let Some(home) = std::env::home_dir() {
            sources.push((home.join(".claude/skills"), SkillSource::External));
        }
        sources
    }

    /// Soubory s hooky: GOLEM `config/hooks.toml`, projekt `.golem/hooks.toml`.
    pub fn hook_files(&self, project: &Path) -> Vec<PathBuf> {
        let mut files = vec![self.root.join("config").join("hooks.toml")];
        let proj = project.join(".golem").join("hooks.toml");
        if !files.contains(&proj) {
            files.push(proj);
        }
        files
    }

    /// Záznamy důvěry k hookům (`data/audit/` – agent tam nesmí zapisovat, viz immutable-core).
    pub fn hook_trust(&self) -> golem_plugins::hooks::TrustStore {
        golem_plugins::hooks::TrustStore::new(self.data_dir().join("audit").join("trust.json"))
    }

    /// Potvrzené hooky projektu (`[hooks] enabled = false` je vypne).
    pub fn hooks(&self, project: &Path) -> golem_plugins::hooks::HookSet {
        let enabled = self
            .get(&["hooks", "enabled"])
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        if !enabled {
            return golem_plugins::hooks::HookSet::empty();
        }
        let golem = self.root.to_string_lossy().replace('\\', "/");
        golem_plugins::hooks::HookSet::load_with(
            &self.hook_files(project),
            &self.hook_trust(),
            &[("golem", golem)],
        )
    }

    /// Soubory s MCP servery: GOLEM `config/mcp.json` a místní `config/mcp.local.json` (git ho
    /// nesleduje – patří tam servery s cestami tohohle počítače), moduly z obchodu
    /// ([`crate::modules`]), projekt `.golem/mcp.json`.
    pub fn mcp_files(&self, project: &Path) -> Vec<PathBuf> {
        let config = self.root.join("config");
        let mut files = vec![config.join("mcp.json"), config.join("mcp.local.json"), crate::modules::mcp_file(&self.root)];
        let proj = project.join(".golem").join("mcp.json");
        if !files.contains(&proj) {
            files.push(proj);
        }
        files
    }

    /// Stav souborů s MCP servery (potvrzení stejné jako u hooků: `golem mcp trust`).
    pub fn mcp_status(&self, project: &Path) -> Vec<McpFileStatus> {
        let trust = self.hook_trust();
        self.mcp_files(project)
            .into_iter()
            .map(|file| {
                let mut st = McpFileStatus {
                    exists: file.is_file(),
                    trusted: trust.is_trusted(&file),
                    error: None,
                    servers: vec![],
                    file,
                };
                if st.exists {
                    match std::fs::read_to_string(&st.file)
                        .map_err(|e| e.to_string())
                        .and_then(|t| {
                            golem_mcp::McpConfig::from_json(&t).map_err(|e| e.to_string())
                        }) {
                        Ok(c) => st.servers = c.sorted(),
                        Err(e) => st.error = Some(e),
                    }
                }
                st
            })
            .collect()
    }

    /// Připojí zapnuté servery z potvrzených souborů (`[mcp] enabled = false` vše vypne);
    /// vrací varování (nepotvrzené soubory, servery, které se nepřipojily).
    pub async fn connect_mcp(&mut self, project: &Path) -> Vec<String> {
        let enabled = self
            .get(&["mcp", "enabled"])
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        if !enabled {
            return vec![];
        }
        let mut warnings = Vec::new();
        let mut servers: Vec<(String, golem_mcp::McpServerConfig)> = Vec::new();
        for st in self.mcp_status(project) {
            if let Some(e) = &st.error {
                warnings.push(format!("{}: {e}", st.file.display()));
                continue;
            }
            let active: Vec<_> = st
                .servers
                .into_iter()
                .filter(|(_, c)| c.enabled && golem_skills::fs::for_model(&c.models, &self.model_tags()))
                .collect();
            if active.is_empty() {
                continue;
            }
            if !st.trusted {
                warnings.push(format!(
                    "{}: MCP servery nepotvrzeny (zkontroluj soubor a spusť `golem mcp trust`)",
                    st.file.display()
                ));
                continue;
            }
            for (name, cfg) in active {
                if servers.iter().any(|(n, _)| n == &name) {
                    warnings.push(format!(
                        "MCP server {name} je definovaný dvakrát – platí první"
                    ));
                } else {
                    servers.push((name, cfg));
                }
            }
        }
        if servers.is_empty() {
            return warnings;
        }
        let timeout = self
            .get(&["mcp", "connect_timeout_s"])
            .and_then(|v| v.as_integer())
            .unwrap_or(30)
            .max(1) as u64;
        let vars = [
            ("golem", self.root.to_string_lossy().replace('\\', "/")),
            ("project", project.to_string_lossy().replace('\\', "/")),
            ("PATH", std::env::var("PATH").unwrap_or_default()),
        ];
        let (hub, w) = golem_mcp::McpHub::connect(
            servers,
            &vars,
            project,
            std::time::Duration::from_secs(timeout),
        )
        .await;
        warnings.extend(w);
        if !hub.is_empty() {
            self.mcp = Some(Arc::new(hub));
        }
        warnings
    }

    /// Kopie prostředí bez hooků (eval: měří harness a model, ne místní hooky uživatele).
    pub fn without_hooks(&self) -> Self {
        let mut env = self.clone();
        if let Some(t) = env.config.as_table_mut() {
            let mut hooks = toml::map::Map::new();
            hooks.insert("enabled".into(), toml::Value::Boolean(false));
            t.insert("hooks".into(), toml::Value::Table(hooks));
        }
        env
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
        let hooks = Arc::new(self.hooks(project));
        // jedna evidence na proces: sdílí ji i nástroj shell (příkazy na pozadí)
        let background = golem_agent::background::BackgroundTasks::global();
        let spelling = self.spelling();
        let mut tools = self.tool_registry(project)?;
        let agents = self.runnable_agents(project);
        let policy_profile = match self
            .persona
            .as_ref()
            .and_then(|p| p.policy_profile.as_deref())
        {
            Some(pp) => Some(Arc::new(crate::persona::load_profile_policy(
                &self.root, project, pp,
            )?)),
            None => None,
        };
        if self.subagents_enabled(project)? && !agents.is_empty() {
            let env = self.with_persona(None);
            let prompt: golem_agent::subagent::SubagentPrompt =
                Arc::new(move |def, available, mode, proj| {
                    let mode_name = serde_json::to_value(mode)
                        .ok()
                        .and_then(|v| v.as_str().map(String::from))
                        .unwrap_or_else(|| "ask".into());
                    env.system_prompt_with(
                        proj,
                        &mode_name,
                        available,
                        Some((&def.name, &def.prompt)),
                    )
                    .unwrap_or_else(|e| format!("Jsi subagent {}. (prompt: {e})", def.name))
                });
            let worktree = agents
                .iter()
                .any(|a| a.isolation == golem_agent::Isolation::Worktree);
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
                slots: golem_agent::subagent::SlotPool::new(limits.subagent_slots.clone()),
                worktrees_dir: Some(self.data_dir().join("worktrees")),
                policy_for: Some(self.worktree_policy(project)),
                hooks: hooks.clone(),
                background: background.clone(),
                guards: self.guards(),
                spelling: spelling.clone(),
            };
            let sub = Arc::new(sub);
            tools.add(Arc::new(golem_agent::subagent::TaskTool::new(sub.clone())));
            if let Some(team) = golem_agent::team::TeamTool::new(sub.clone(), self.teams(project)) {
                tools.add(Arc::new(team));
            }
            if worktree {
                tools.add(Arc::new(golem_agent::subagent::SubagentMergeTool::new(
                    policy.clone(),
                    approver.clone(),
                )));
            }
        }
        // paměť NCM: vybavení před během, zápis po něm; nástroj `memory` jen když ho policy
        // povolí bez ptaní (jako `skill` a `web`) a persona ho smí
        let memory = crate::memory::AppMemory::new(
            self,
            project,
            llm.clone(),
            limits.summary_slot,
            store.clone(),
            bus.clone(),
        )
        .map(Arc::new);
        if let Some(m) = &memory
            && self.memory_tool_enabled(project)?
        {
            tools.add(Arc::new(crate::memory::MemoryTool::new(m.clone())));
        }
        if llm.is_local()
            && !self.public_persona()
            && self.persona_allows(crate::advisor::TOOL)
            && let Some(a) = crate::advisor::AdvisorTool::new(self)
        {
            tools.add(Arc::new(a));
        }
        Ok(AgentRuntime {
            llm,
            tools,
            policy,
            approver,
            store,
            bus,
            agent_id: AgentId("main".into()),
            hooks,
            background,
            policy_profile,
            guards: self.guards(),
            spelling,
            memory: memory.map(|m| m as Arc<dyn golem_agent::MemoryHooks>),
        })
    }

    /// Policy pracovní kopie subagenta s pravidly původního projektu.
    fn worktree_policy(&self, project: &Path) -> golem_agent::subagent::PolicyFactory {
        let (root, source) = (self.root.clone(), project.to_path_buf());
        Arc::new(move |copy: &Path| {
            golem_policy::load_policy_from(&root, copy, &source).map(Arc::new)
        })
    }

    /// Dostane agent nástroj `memory`? Paměť zapnutá, persona ho smí a policy (zpřísněná
    /// profilem persony) povolí `memory search` bez ptaní (pravidlo `memory-use`).
    pub fn memory_tool_enabled(&self, project: &Path) -> anyhow::Result<bool> {
        if !self.memory_active() || !self.persona_allows("memory") {
            return Ok(false);
        }
        let policy = load_policy(&self.root, project).map_err(anyhow::Error::msg)?;
        let profile = match self
            .persona
            .as_ref()
            .and_then(|p| p.policy_profile.as_deref())
        {
            Some(pp) => Some(crate::persona::load_profile_policy(
                &self.root, project, pp,
            )?),
            None => None,
        };
        let call = golem_policy::CallContext {
            tool: "memory",
            args: &serde_json::json!({"op": "search", "query": "x"}),
            mode: golem_types::PermissionMode::Ask,
            tainted: false,
        };
        Ok(offers(&policy, call.tool, call.args)
            && profile.is_none_or(|p| p.evaluate(&call) == golem_types::Decision::Allow))
    }

    /// Je paměť pro tuto relaci zapnutá (`[memory] enabled` a persona ji nevypíná)?
    pub fn memory_active(&self) -> bool {
        crate::memory::MemorySettings::from_env(self).is_some()
            && self
                .persona
                .as_ref()
                .is_none_or(|p| p.memory_scope.as_deref() != Some("none"))
    }

    /// Profil uživatele z paměti pro systémový prompt (docs/06 kap. 12). Ne u veřejné persony
    /// ani u persony s vlastní pamětí (`memory_scope = "persona"` vzpomínky uživatele nevidí).
    pub fn user_profile_text(&self) -> Option<String> {
        if !self.memory_active() || self.public_persona() {
            return None;
        }
        if self
            .persona
            .as_ref()
            .is_some_and(|p| p.memory_scope.as_deref() == Some("persona"))
        {
            return None;
        }
        let settings = crate::memory::MemorySettings::from_env(self)?;
        if settings.cfg.profile_items == 0 {
            return None;
        }
        let text = std::fs::read_to_string(settings.profile_path()?).ok()?;
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_string())
    }

    /// Kopie s pamětí v zadané databázi a bez knowledge base: eval vícerelačních úloh (každý
    /// pokus začíná s prázdnou pamětí, vzpomínky uživatele do něj nepatří).
    pub fn with_memory_db(&self, db: &Path) -> Self {
        let mut env = self.without_memory();
        if let Some(m) = env
            .config
            .as_table_mut()
            .and_then(|t| t.get_mut("memory"))
            .and_then(|m| m.as_table_mut())
        {
            m.insert("enabled".into(), toml::Value::Boolean(true));
            m.insert(
                "db".into(),
                toml::Value::String(db.to_string_lossy().to_string()),
            );
        }
        env
    }

    /// Kopie s vypnutou pamětí a knowledge base (eval: úlohy se nesmí ovlivňovat přes
    /// vzpomínky ani dokumenty uživatele).
    pub fn without_memory(&self) -> Self {
        let mut env = self.clone();
        if let Some(t) = env.config.as_table_mut() {
            let mem = t
                .entry("memory")
                .or_insert_with(|| toml::Value::Table(Default::default()));
            if let Some(m) = mem.as_table_mut() {
                m.insert("enabled".into(), toml::Value::Boolean(false));
            }
            // knowledge base taky: výsledek úlohy nesmí záviset na dokumentech uživatele
            let kb = t
                .entry("kb")
                .or_insert_with(|| toml::Value::Table(Default::default()));
            if let Some(k) = kb.as_table_mut() {
                k.insert("enabled".into(), toml::Value::Boolean(false));
            }
            // ani sahat na okna uživatele
            if let Some(s) = t.get_mut("screen").and_then(|s| s.as_table_mut()) {
                s.insert("enabled".into(), toml::Value::Boolean(false));
            }
            // a média: eval nesmí odkládat měřený model kvůli GPU ani měnit sadu nástrojů
            for part in ["image", "audio", "video"] {
                if let Some(i) = t.get_mut("media").and_then(|m| m.get_mut(part))
                    && let Some(i) = i.as_table_mut()
                {
                    i.insert("enabled".into(), toml::Value::Boolean(false));
                }
            }
            // ani ptát se silnějšího modelu
            t.insert("advisor".into(), toml::Value::Table([("enabled".to_string(), toml::Value::Boolean(false))].into_iter().collect()));
            if let Some(v) = t.get_mut("voice").and_then(|v| v.as_table_mut()) {
                v.insert("enabled".into(), toml::Value::Boolean(false));
            }
        }
        env.voice = Arc::default();
        env
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_follows_its_model() {
        let env = GolemEnv::load().unwrap();
        let project = std::env::temp_dir();
        let opus = env.with_model(Some("anthropic/claude-opus-5-6"));
        assert_eq!(opus.model_tags(), ["cloud", "claude", "claude-opus-5-6"]);
        assert_eq!(env.model_tags()[0], "local");
        assert_eq!(env.with_model(Some("openai/astra")).model_tags(), ["cloud", "openai", "astra"]);
        assert!(env.guards().plan_gate && !opus.guards().plan_gate);
        assert_eq!(opus.guards().same_call_stop, env.guards().same_call_stop);
        let (local, cloud) = (env.system_prompt(&project, "ask").unwrap(), opus.system_prompt(&project, "ask").unwrap());
        assert!(local.contains("aspoň 3 položky") && !cloud.contains("aspoň 3 položky"));
        // zpátky na lokální model dostane chat přesně stejný začátek jako předtím
        assert_eq!(opus.with_model(None).system_prompt(&project, "ask").unwrap(), local);
    }

    #[test]
    fn reasoning_level_unknown_to_the_model_is_replaced() {
        let dir = std::env::temp_dir().join(format!("golem-stupen-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("config")).unwrap();
        let main = dir.join("config/golem.toml");
        let write = |f: &str, t: &str| std::fs::write(dir.join("config").join(f), t).unwrap();
        write(
            "golem.toml",
            "[llm.main]\npreset='a'\nmodel='z'\n[llm.profiles.think.chat_template_kwargs]\nreasoning_effort='high'\n\
             [llm.profiles.fast.chat_template_kwargs]\nreasoning_effort='off'\n",
        );
        write(
            "downloads.toml",
            "[a]\nkind='model'\nlaunch={model='a'}\nefforts={high='medium'}\n[b]\nkind='model'\nlaunch={model='b'}\n",
        );
        let level = |p: &str| {
            let (_, c) = read_config(&dir, &main).unwrap();
            c["llm"]["profiles"][p]["chat_template_kwargs"]["reasoning_effort"].as_str().unwrap().to_string()
        };
        assert_eq!((level("think").as_str(), level("fast").as_str()), ("medium", "off"));
        write("local.toml", "[llm.main]\npreset='b'\n");
        assert_eq!(level("think"), "high");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn local_settings_override_only_what_they_name() {
        let root = std::env::temp_dir().join(format!("golem-local-{}", golem_types::JobId::new()));
        std::fs::create_dir_all(root.join("config")).unwrap();
        let main = root.join("config/golem.toml");
        std::fs::write(&main, "[evolve]\nenabled = false\nmax_hours = 6\n[llm.main]\nport = 1\n").unwrap();
        let (text, _) = read_config(&root, &main).unwrap();
        assert!(text.contains("max_hours = 6"), "bez místního souboru beze změny");
        std::fs::write(
            root.join("config/local.toml"),
            "[evolve]\nenabled = true\n[moje]\nx = [1]\n",
        )
        .unwrap();
        let (text, c) = read_config(&root, &main).unwrap();
        assert_eq!(c["evolve"]["enabled"].as_bool(), Some(true));
        assert_eq!(c["evolve"]["max_hours"].as_integer(), Some(6));
        assert_eq!(c["llm"]["main"]["port"].as_integer(), Some(1));
        assert_eq!(toml::from_str::<toml::Value>(&text).unwrap(), c);
        std::fs::write(root.join("config/local.toml"), "rozbité =").unwrap();
        let e = format!("{:#}", read_config(&root, &main).unwrap_err());
        assert!(e.contains("local.toml"), "{e}");
        let _ = std::fs::remove_dir_all(root);
    }

    /// Persona mění prompt (jméno, pravidla, jazyk) a nástroje; veřejná persona nemá soubory,
    /// shell ani subagenty a nevidí instrukce projektu.
    #[test]
    fn persona_prompt_and_tools() {
        let env = GolemEnv::load().unwrap();
        let project =
            std::env::temp_dir().join(format!("golem-persona-proj-{}", std::process::id()));
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("GOLEM.md"), "TAJNÁ INSTRUKCE PROJEKTU").unwrap();

        let plain = env.system_prompt(&project, "ask").unwrap();
        assert!(!plain.contains("# Persona") && plain.contains("TAJNÁ INSTRUKCE"));

        let golem = env.with_persona(Some(env.find_persona(None).unwrap()));
        let p = golem.system_prompt(&project, "ask").unwrap();
        assert!(
            p.contains("Jsi GOLEM") && p.contains("# Persona\nBuď přímý"),
            "{p}"
        );
        assert!(
            golem
                .tool_registry(&project)
                .unwrap()
                .names()
                .contains(&"shell".to_string())
        );

        let bot = env.with_persona(Some(env.find_persona(Some("vypravec")).unwrap()));
        let names = bot.tool_registry(&project).unwrap().names();
        for forbidden in [
            "shell", "read", "write", "edit", "glob", "grep", "todo", "skill",
        ] {
            assert!(!names.contains(&forbidden.to_string()), "{names:?}");
        }
        assert!(!bot.subagents_enabled(&project).unwrap());
        let p = bot.system_prompt(&project, "ask").unwrap();
        assert!(
            p.contains("Jsi Vypravěč") && p.contains("# Veřejný chat"),
            "{p}"
        );
        assert!(!p.contains("TAJNÁ INSTRUKCE"), "{p}");
        assert!(
            env.find_persona(Some("neni"))
                .unwrap_err()
                .to_string()
                .contains("známé")
        );
    }

    /// Pravidlo `memory-use` (schváleno 17. 12. 2026): search/list/remember/pin bez ptaní,
    /// forget dál ask (`memory-forget`), neznámá operace = výchozí ask.
    #[test]
    fn memory_rules_in_core_policy() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let policy = load_policy(&root, &std::env::temp_dir()).unwrap();
        let decide = |op: &str| {
            policy.evaluate(&golem_policy::CallContext {
                tool: "memory",
                args: &serde_json::json!({"op": op, "query": "x", "id": "m:ABC123"}),
                mode: golem_types::PermissionMode::Ask,
                tainted: false,
            })
        };
        for op in ["search", "list", "remember", "pin"] {
            assert!(matches!(decide(op), golem_types::Decision::Allow), "{op}");
        }
        for op in ["forget", "wipe"] {
            assert!(
                matches!(decide(op), golem_types::Decision::Ask { .. }),
                "{op}"
            );
        }
        let env = GolemEnv::load().unwrap();
        let project = std::env::temp_dir();
        assert!(env.memory_tool_enabled(&project).unwrap());
        assert!(!env.without_memory().memory_tool_enabled(&project).unwrap());
        let prompt = env.system_prompt(&project, "ask").unwrap();
        assert!(prompt.contains("# Paměť") && prompt.contains("Nástroj `memory`"));
    }

    /// Pravidlo `kb-read` (schváleno 17. 12. 2026): KB jen čtení bez ptaní, jiná operace =
    /// výchozí ask; nástroj je v sadě agenta, v evalu ne.
    #[test]
    fn kb_rule_in_core_policy() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let policy = load_policy(&root, &std::env::temp_dir()).unwrap();
        let decide = |op: &str| {
            policy.evaluate(&golem_policy::CallContext {
                tool: "kb",
                args: &serde_json::json!({"op": op, "query": "x", "id": "kb:ABC123"}),
                mode: golem_types::PermissionMode::Ask,
                tainted: false,
            })
        };
        for op in ["search", "read", "list"] {
            assert!(matches!(decide(op), golem_types::Decision::Allow), "{op}");
        }
        for op in ["add", "remove"] {
            assert!(
                matches!(decide(op), golem_types::Decision::Ask { .. }),
                "{op}"
            );
        }
        let env = GolemEnv::load().unwrap();
        let project = std::env::temp_dir();
        assert!(
            env.tool_registry(&project)
                .unwrap()
                .names()
                .contains(&"kb".to_string())
        );
        assert!(
            !env.without_memory()
                .tool_registry(&project)
                .unwrap()
                .names()
                .contains(&"kb".to_string())
        );
    }

    fn todo_decision(golem_root: &Path) -> golem_types::Decision {
        let policy = load_policy(golem_root, &std::env::temp_dir()).unwrap();
        policy.evaluate(&golem_policy::CallContext {
            tool: "todo",
            args: &serde_json::json!({"items": []}),
            mode: golem_types::PermissionMode::Ask,
            tainted: false,
        })
    }

    /// Pravidla projektu: zakázaný nástroj model nedostane, „ptát se“ ho nechá v nabídce;
    /// pracovní kopie subagenta je bere z původního projektu a chyba v souboru běh nepustí.
    #[test]
    fn project_policy_shapes_tools_and_worktrees() {
        let env = GolemEnv::load().unwrap();
        let base = std::env::temp_dir().join(format!("golem-projpol-{}", std::process::id()));
        let project = base.join("projekt");
        std::fs::create_dir_all(project.join(".golem")).unwrap();
        let write = |rules: &str| {
            let text = format!("version = 1\n{rules}");
            std::fs::write(project.join(".golem/policy.toml"), text).unwrap();
        };
        let names = || env.tool_registry(&project).map(|t| t.names());
        write("[[rule]]\nid = \"a\"\ntool = \"skill|task\"\naction = \"ask\"\n");
        assert!(names().unwrap().contains(&"skill".to_string()));
        assert!(env.task_allowed(&project).unwrap());
        write("[[rule]]\nid = \"a\"\ntool = \"skill|task|write\"\naction = \"deny\"\n");
        assert!(!names().unwrap().contains(&"skill".to_string()));
        assert!(!env.task_allowed(&project).unwrap());

        let copy = base.join("kopie");
        let decision = env.worktree_policy(&project)(&copy).unwrap().evaluate(
            &golem_policy::CallContext {
                tool: "write",
                args: &serde_json::json!({"path": "a.txt"}),
                mode: golem_types::PermissionMode::Auto,
                tainted: false,
            },
        );
        assert!(matches!(decision, golem_types::Decision::Deny { .. }));

        write("[[rule]]\nid = \"a\"\naction = \"allow\"\n");
        assert!(names().is_err() && env.worktree_policy(&project)(&copy).is_err());
        let _ = std::fs::remove_dir_all(base);
    }

    /// Pravidlo `session-internal` (schváleno 14. 12. 2026) povoluje `todo` bez ptaní →
    /// nástroj se zaregistruje a systémový prompt ho zmíní. Bez pravidla (dočasná kopie policy)
    /// by spadl do výchozího `ask` a nezaregistroval by se.
    #[test]
    fn todo_enabled_by_policy_rule() {
        let root = golem_root().unwrap();
        assert!(matches!(todo_decision(&root), golem_types::Decision::Allow));
        let text = std::fs::read_to_string(root.join("config/policy/default.toml")).unwrap();
        let without: String = text.replace("tool = \"todo|shell_job\"", "tool = \"todo_disabled\"");
        assert_ne!(
            without, text,
            "pravidlo session-internal se změnilo – uprav test"
        );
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
                .contains("plán v `todo`")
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

    /// Pravidlo `teams` (schváleno 15. 12. 2026): nástroj `team` projde bez ptaní ve všech
    /// režimech kromě `plan` (není jen pro čtení); akce členů týmu hodnotí policy zvlášť.
    #[test]
    fn teams_rule_allows_team_tool() {
        use golem_types::{Decision, PermissionMode::*};
        let root = golem_root().unwrap();
        let policy = load_policy(&root, &std::env::temp_dir()).unwrap();
        for mode in [Ask, AcceptEdits, Auto, SandboxYolo] {
            let d = policy.evaluate(&golem_policy::CallContext {
                tool: "team",
                args: &serde_json::json!({"team": "feature", "prompt": "x"}),
                mode,
                tainted: false,
            });
            assert!(matches!(d, Decision::Allow), "{mode:?}: {d:?}");
        }
    }

    /// Pravidlo `subagent-merge` (schváleno 15. 12. 2026): přenos změn worktree subagenta se
    /// chová jako zápis do projektu – v `ask` se ptá, v accept-edits/auto/sandbox-yolo projde;
    /// s nedůvěryhodným kontextem se zpřísní stejně jako ostatní zápisy.
    #[test]
    fn subagent_merge_rule_like_project_write() {
        use golem_types::{Decision, PermissionMode::*};
        let root = golem_root().unwrap();
        let policy = load_policy(&root, &std::env::temp_dir()).unwrap();
        let decide = |mode, tainted| {
            policy.evaluate(&golem_policy::CallContext {
                tool: "subagent_merge",
                args: &serde_json::json!({"branch": "golem/coder-abc"}),
                mode,
                tainted,
            })
        };
        assert!(matches!(decide(Ask, false), Decision::Ask { .. }));
        for mode in [AcceptEdits, Auto, SandboxYolo] {
            assert!(matches!(decide(mode, false), Decision::Allow), "{mode:?}");
        }
        assert!(!matches!(decide(Plan, false), Decision::Allow));
        let write = |mode, tainted| {
            policy.evaluate(&golem_policy::CallContext {
                tool: "write",
                args: &serde_json::json!({"path": std::env::temp_dir().join("a.txt")}),
                mode,
                tainted,
            })
        };
        // s nedůvěryhodným kontextem pravidlo přenos pustí, ale zápis souboru se zpřísní –
        // tu kontrolu dělá nástroj sám po souborech (SubagentMergeTool, test v golem-agent)
        assert!(matches!(decide(Auto, true), Decision::Allow));
        assert!(matches!(write(Auto, true), Decision::Ask { .. }));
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

    /// `web` je v registru (pravidlo `web-read`), výstup je taint a fetch nesmí do LAN.
    #[test]
    fn web_tool_registered_from_config() {
        let env = GolemEnv::load().unwrap();
        let cfg = env.web_config().expect("[web] enabled");
        assert!(!cfg.allow_private);
        assert!(matches!(
            cfg.search,
            golem_tools::web::SearchProvider::DuckDuckGo { .. }
        ));
        let tools = env.tool_registry(&std::env::temp_dir()).unwrap();
        let web = tools.get("web").expect("web v registru");
        assert!(web.spec().taints_context);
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
