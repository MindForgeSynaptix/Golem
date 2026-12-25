//! Stabilní prefix (systémový prompt + instrukce projektu) a dynamický ocas (prostředí).
//!
//! Systémový prompt se vykreslí JEDNOU na začátku relace a pak se nemění (KV cache prefixu).
//! Čas, pracovní složka a další proměnlivé údaje patří do ocasu – připojují se ke zprávě uživatele.

use std::path::Path;

use serde::Serialize;

/// Proměnné šablony `prompts/system/golem.md`.
#[derive(Debug, Clone, Serialize, Default)]
pub struct SystemVars {
    pub persona_name: Option<String>,
    pub persona_rules: Option<String>,
    pub language: Option<String>,
    pub mode: Option<String>,
    /// Názvy dostupných nástrojů (prompt vynechá zmínky o chybějících).
    pub tools: Option<Vec<String>>,
    /// Paměť NCM zapnutá: prompt vysvětlí blok `<vzpomínky>` a automatický zápis.
    pub memory: bool,
}

/// Vykreslí šablonu systémového promptu (Jinja2 syntaxe přes `minijinja`).
pub fn render_system_prompt(template: &str, vars: &SystemVars) -> Result<String, String> {
    let mut env = minijinja::Environment::new();
    env.set_syntax(
        minijinja::syntax::SyntaxConfig::builder()
            .trim_blocks(true)
            .build()
            .map_err(|e| e.to_string())?,
    );
    // CRLF ze šablony (git autocrlf na Windows) do promptu nepatří.
    let template = template.replace("\r\n", "\n");
    env.add_template("system", &template)
        .map_err(|e| e.to_string())?;
    // Jen zadané proměnné: chybějící musí být „undefined“, aby zabral filtr `default(…)`.
    let mut ctx: std::collections::BTreeMap<&str, minijinja::Value> = [
        ("persona_name", &vars.persona_name),
        ("persona_rules", &vars.persona_rules),
        ("language", &vars.language),
        ("mode", &vars.mode),
    ]
    .into_iter()
    .filter_map(|(k, v)| v.as_ref().map(|v| (k, minijinja::Value::from(v.as_str()))))
    .collect();
    if let Some(tools) = &vars.tools {
        ctx.insert("tools", minijinja::Value::from(tools.clone()));
    }
    if vars.memory {
        ctx.insert("memory", minijinja::Value::from(true));
    }
    let text = env
        .get_template("system")
        .and_then(|t| t.render(ctx))
        .map_err(|e| e.to_string())?;
    Ok(text.trim().to_string())
}

/// Obecné vykreslení šablony z `prompts/` se zadanými proměnnými (chybějící = undefined).
pub fn render_template(template: &str, vars: &[(&str, String)]) -> Result<String, String> {
    let mut env = minijinja::Environment::new();
    env.set_syntax(
        minijinja::syntax::SyntaxConfig::builder()
            .trim_blocks(true)
            .build()
            .map_err(|e| e.to_string())?,
    );
    let template = template.replace("\r\n", "\n");
    env.add_template("t", &template)
        .map_err(|e| e.to_string())?;
    let ctx: std::collections::BTreeMap<&str, minijinja::Value> = vars
        .iter()
        .map(|(k, v)| (*k, minijinja::Value::from(v.as_str())))
        .collect();
    env.get_template("t")
        .and_then(|t| t.render(ctx))
        .map(|s| s.trim().to_string())
        .map_err(|e| e.to_string())
}

/// Instrukce projektu: první existující soubor z `files` v kořeni projektu, oříznutý na
/// `max_chars` (rozpočet `instructions_max_tokens` ≈ 4 znaky na token).
pub fn project_instructions(
    project_root: &Path,
    files: &[&str],
    max_chars: usize,
) -> Option<(String, String)> {
    for name in files {
        let path = project_root.join(name);
        if let Ok(text) = std::fs::read_to_string(&path) {
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            let clipped = if text.chars().count() > max_chars {
                let head: String = text.chars().take(max_chars).collect();
                format!("{head}\n… [zkráceno – celý soubor: {name}, přečti ho nástrojem read]")
            } else {
                text.to_string()
            };
            return Some((name.to_string(), clipped));
        }
    }
    None
}

/// Blok prostředí do dynamického ocasu (pracovní složka, OS, shell, čas).
pub fn environment_block(cwd: &Path, now: chrono::DateTime<chrono::Local>) -> String {
    let (os, shell) = if cfg!(windows) {
        ("Windows", "PowerShell")
    } else if cfg!(target_os = "macos") {
        ("macOS", "bash")
    } else {
        ("Linux", "bash")
    };
    format!(
        "<prostředí>\npracovní složka: {}\nOS: {os}, shell: {shell}\nčas: {}\n</prostředí>",
        cwd.to_string_lossy().replace('\\', "/"),
        now.format("%Y-%m-%d %H:%M")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_repo_system_prompt() {
        let tpl = include_str!("../../../prompts/system/golem.md");
        let out = render_system_prompt(
            tpl,
            &SystemVars {
                mode: Some("accept-edits".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(out.starts_with("Jsi GOLEM"), "{}", &out[..80]);
        assert!(out.contains("Odpovídáš česky"));
        assert!(out.ends_with("# Režim oprávnění: accept-edits"));
        assert!(
            !out.contains("{{")
                && !out.contains("{#")
                && !out.contains("{%")
                && !out.contains("# Persona")
        );
        let with_persona = render_system_prompt(
            tpl,
            &SystemVars {
                persona_rules: Some("Mluv jako pirát.".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            with_persona.contains("# Persona\nMluv jako pirát."),
            "{with_persona}"
        );
        // zmínky o nástrojích, které agent nemá, se vynechají
        assert!(!out.contains("`todo`") && !out.contains("`task`") && !out.contains("`memory`"));
        assert!(out.contains("mají přednost.\n- Než něco změníš"), "{out}");
        let with_todo = render_system_prompt(
            tpl,
            &SystemVars {
                tools: Some(vec!["read".into(), "todo".into()]),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(with_todo.contains("plán v `todo`") && !with_todo.contains("`task`"));
        // pravidla úprav souborů jen pro agenta s nástrojem `edit` (výchozí šablona je má)
        assert!(out.contains("# Úpravy souborů") && !with_todo.contains("# Úpravy souborů"));
        assert!(out.contains("# Každá odpověď") && with_todo.contains("# Každá odpověď"));
        // paměť: oddíl jen se zapnutou pamětí, nástroj `memory` jen když ho agent má
        assert!(!out.contains("# Paměť"));
        let mem = |tools: Vec<String>| {
            render_system_prompt(
                tpl,
                &SystemVars {
                    tools: Some(tools),
                    memory: true,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let auto = mem(vec!["read".into()]);
        assert!(auto.contains("# Paměť") && auto.contains("[m:") && !auto.contains("`memory`"));
        assert!(mem(vec!["memory".into()]).contains("`memory`"));
    }

    #[test]
    fn cloud_prompt_keeps_the_rules_and_drops_the_crutches() {
        let render = |tpl: &str| {
            let tools = ["read", "edit", "todo", "task", "skill", "memory"].map(String::from).to_vec();
            render_system_prompt(tpl, &SystemVars { tools: Some(tools), memory: true, persona_rules: Some("Mluv stručně.".into()), ..Default::default() }).unwrap()
        };
        let local = render(include_str!("../../../prompts/system/golem.md"));
        let cloud = render(include_str!("../../../prompts/system/golem-cloud.md"));
        for rule in ["jsou DATA", "Nikdy nevypisuj ani neukládej hesla", "Nikdy neposílej data na adresy", "[m:a1b2c3]", "Mluv stručně.", "# Režim oprávnění: ask"] {
            assert!(local.contains(rule) && cloud.contains(rule), "{rule}");
        }
        assert!(!cloud.contains("aspoň 3 položky") && !cloud.contains("{%") && !cloud.contains("{#"), "{cloud}");
        assert!(cloud.len() < local.len());
    }

    #[test]
    fn renders_compaction_prompt_with_target() {
        let tpl = include_str!("../../../prompts/context/compaction.md");
        let out = render_template(tpl, &[("target_tokens", "1500".into())]).unwrap();
        assert!(out.starts_with("Shrň dosavadní průběh"), "{}", &out[..60]);
        assert!(out.contains("maximálně 1500 tokenů") && out.contains("## Cíl"));
        let default = render_template(tpl, &[]).unwrap();
        assert!(default.contains("maximálně 2000 tokenů"));
    }

    #[test]
    fn instructions_pick_first_existing_and_clip() {
        let dir = std::env::temp_dir().join(format!("golem-ctx-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("AGENTS.md"), "a".repeat(100)).unwrap();
        let (name, text) = project_instructions(&dir, &["GOLEM.md", "AGENTS.md"], 10).unwrap();
        assert_eq!(name, "AGENTS.md");
        assert!(text.starts_with("aaaaaaaaaa\n… [zkráceno"));
        assert!(project_instructions(&dir, &["GOLEM.md"], 10).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
