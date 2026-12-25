//! Nástroj `golem_setup`: pomoc s nastavením samotného Golema přímo v chatu.
//!
//! `telegram` a `discord` ukážou v chatu průvodce připojením (token jde z jeho pole rovnou do Správce
//! přihlašovacích údajů, model ho nevidí). `modules` ukáže obchod s moduly; instalaci spouští uživatel
//! tlačítkem. `computer` zjistí sestavu a navrhne nastavení; zapíše ho, až uživatel souhlasí.

use async_trait::async_trait;
use golem_tools::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec, parse_args};
use golem_types::Risk;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{GolemEnv, modules, tune};

pub const TOOL: &str = "golem_setup";

const TELEGRAM: &str = "V okně Golema se pod tímhle krokem ukázal průvodce připojením. Skoro všechno udělá Golem sám, \
uživatel jen potvrdí založení bota, to Telegram dovolí jen jemu:\n\
1. V Telegramu otevře @BotFather (tlačítkem nebo QR kódem z průvodce) a pošle /newbot.\n\
2. Napíše jméno bota (třeba Golem) a uživatelské jméno, které končí na „bot“ (návrh je v průvodci).\n\
3. Celou odpověď BotFathera vloží do pole v průvodci. Golem si token najde, ověří, uloží a bota zapne.\n\
4. Otevře svého bota a klepne na Start. Golem telefon pozná podle jednorázového kódu a tím je hotovo.\n\
Průvodce je i v Nastavení, Zprávy z telefonu.\n\n\
Řekni to uživateli krátce a nabídni pomoc, kdyby se zasekl. Token od něj nechtěj a do chatu ať ho nepíše.";

const DISCORD: &str = "V okně Golema se pod tímhle krokem ukázal průvodce připojením. Uživatel v něm udělá čtyři kroky:\n\
1. Na stránce Discordu pro vývojáře (tlačítko v průvodci) stiskne New Application a pojmenuje ji třeba Golem.\n\
2. Vlevo otevře stránku Bot, stiskne Reset Token a token vloží do pole v průvodci. Golem ho ověří, uloží a bota zapne.\n\
3. Tlačítkem v průvodci přidá bota na svůj server (stačí prázdný), jinak mu Discord nedovolí psát.\n\
4. Otevře bota a pošle mu jednorázový kód z průvodce. Tím je hotovo, nikoho jiného Golem nepustí.\n\
Průvodce je i v Nastavení, Zprávy z telefonu.\n\n\
Řekni to uživateli krátce a nabídni pomoc, kdyby se zasekl. Token od něj nechtěj a do chatu ať ho nepíše.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    topic: String,
    #[serde(default)]
    apply: bool,
}

/// Co jde přidat; díky tomu si model na modul vzpomene, když mu nástroj chybí.
fn offer(env: &GolemEnv) -> String {
    let missing: Vec<String> = modules::list(env)
        .unwrap_or_default()
        .iter()
        .filter(|m| m["installed"].is_null() && m["own"] != true)
        .filter_map(|m| Some(format!("{}: {}", m["name"].as_str()?, m["about"].as_str()?)))
        .collect();
    if missing.is_empty() { ".".into() } else { format!(". Když uživatel chce něco z toho, nabídni mu ho: {}", missing.join(" ")) }
}

pub struct SetupTool {
    env: GolemEnv,
    spec: ToolSpec,
}

impl SetupTool {
    pub fn new(env: &GolemEnv) -> Self {
        Self {
            env: env.clone(),
            spec: ToolSpec {
                name: TOOL.into(),
                description: String::from("Nastaví samotného Golema. topic `computer`: zjistí sestavu a vybere model a nastavení, \
                              aby Golem běžel co nejrychleji („nastav se podle počítače“); nejdřív bez `apply` ukaž návrh, \
                              s `apply: true` ho zapiš. topic `telegram` nebo `discord`: psaní Golemovi z telefonu, ukáže průvodce připojením. \
                              topic `modules`: obchod s moduly, které Golemovi přidají nové nástroje{offer}")
                    .replace("{offer}", &offer(env)),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "topic": {"type": "string", "enum": ["computer", "telegram", "discord", "modules"]},
                        "apply": {"type": "boolean", "description": "jen computer: návrh rovnou zapsat"}
                    },
                    "required": ["topic"],
                    "additionalProperties": false
                }),
                risk: Risk::Medium,
                read_only: false,
                taints_context: false,
                core: true,
                timeout_s: 60,
                gpu_lease: None,
            },
        }
    }

    /// Průvodce komunikátorem; připojenému jen krátce, kde se spravuje.
    fn chat_app(&self, id: &str, name: &str, guide: &str) -> String {
        let live = self.env.live();
        let tg = live.get("connectors").and_then(|c| c.get(id));
        let on = tg.and_then(|t| t.get("enabled")).and_then(|v| v.as_bool()) == Some(true);
        let users = tg.and_then(|t| t.get("allowed_user_ids")).and_then(|v| v.as_array()).map_or(0, Vec::len);
        if on && users > 0 {
            return format!(
                "{name} už je připojený, přístup má tolik lidí: {users}. Přidání dalšího, odpojení a chování bota \
                 jsou v průvodci pod tímhle krokem a v Nastavení, Zprávy z telefonu."
            );
        }
        guide.into()
    }

    fn modules(&self) -> anyhow::Result<String> {
        let mut out = String::from("Moduly:\n");
        for m in modules::list(&self.env)? {
            let state = match (m["installed"].is_string(), m["enabled"] == true, m["own"] == true) {
                (true, true, _) | (_, _, true) => "připojený, nástroje a dovednost už máš",
                (true, false, _) => "nainstalovaný, ale vypnutý",
                _ => "není nainstalovaný",
            };
            out.push_str(&format!("- {} ({state}): {}\n", m["name"].as_str().unwrap_or(""), m["about"].as_str().unwrap_or("")));
        }
        out.push_str(
            "\nV okně Golema se pod tímhle krokem ukázala nabídka s tlačítkem Nainstalovat; Golem pak všechno stáhne a zapojí sám. \
             Instalaci spouští uživatel, ty ji nespouštěj ani neobcházej. Krátce mu řekni, co modul umí, a ať po instalaci napíše znovu.",
        );
        Ok(out)
    }

    async fn computer(&self, apply: bool) -> anyhow::Result<String> {
        let plan = tune::plan(&self.env.root, tune::Machine::detect(&self.env.root).await)?;
        let mut out = plan.text();
        let ready = plan.model.as_ref().is_none_or(|m| m.installed);
        if !apply {
            let button = if ready { "tlačítko, které to nastaví a pak restartuje Golema" } else { "tlačítko, které model stáhne a Golema nastaví" };
            out.push_str(&format!(
                "\nNic se zatím nezměnilo. V okně Golema je pod tímhle krokem {button}. Řekni uživateli hlavní věci a zeptej se, \
                 jestli to má Golem nastavit; když ano, zavolej tenhle nástroj s apply: true.",
            ));
            return Ok(out);
        }
        let restart = tune::apply(&self.env, &plan)?;
        out.push_str("\nZapsáno. ");
        if !ready {
            out.push_str("Model se musí nejdřív stáhnout: tlačítkem pod tímhle krokem, v Nastavení, Lokální modely, nebo `golem models install`. ");
        }
        if restart {
            out.push_str("Platí po restartu Golema (tlačítko pod tímhle krokem, nebo zavřít a znovu otevřít). ");
        }
        out.push_str("Vrátit to jde v Nastavení, Lokální modely, nebo příkazem `golem tune --undo`.");
        Ok(out)
    }
}

#[async_trait]
impl Tool for SetupTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn explain(&self, args: &Value) -> Option<(String, String)> {
        (args["apply"] == true).then(|| {
            ("Vybere model a výkonnostní volby podle tohohle počítače a zapíše je do nastavení. Jde to vrátit.".into(), TOOL.into())
        })
    }

    /// Zjistit sestavu a ukázat průvodce nic nemění; na zápis se ptá vždy.
    fn standing_approval(&self, args: &Value) -> Option<String> {
        (args["apply"] != true).then(|| "jen ukáže návrh nebo průvodce".into())
    }

    async fn run(&self, args: Value, _: &mut ToolContext) -> Result<ToolOutput, ToolError> {
        let a: Args = parse_args(args)?;
        let text = match a.topic.as_str() {
            "telegram" => self.chat_app("telegram", "Telegram", TELEGRAM),
            "discord" => self.chat_app("discord", "Discord", DISCORD),
            "modules" => self.modules().map_err(|e| ToolError::Failed(format!("{e:#}")))?,
            "computer" => self.computer(a.apply).await.map_err(|e| ToolError::Failed(format!("{e:#}")))?,
            _ => return Err(ToolError::InvalidArgs("topic musí být `computer`, `telegram`, `discord` nebo `modules`".into())),
        };
        Ok(ToolOutput::text(true, text))
    }
}
