//! Nástroj `skill` (docs/04 kap. 3, docs/08 kap. 1): načte tělo skillu do kontextu.
//! Progresivní odhalování – v systémovém promptu je jen index `name: description`,
//! tělo (a seznam doprovodných souborů) si agent vyžádá podle jména.

use std::sync::Arc;

use async_trait::async_trait;
use golem_skills::FsSkills;
use golem_types::Risk;
use serde::Deserialize;
use serde_json::json;

use crate::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec, parse_args};

pub struct SkillTool {
    spec: ToolSpec,
    skills: Arc<FsSkills>,
}

impl SkillTool {
    pub fn new(skills: Arc<FsSkills>) -> Self {
        Self {
            spec: ToolSpec {
                name: "skill".into(),
                description: "Načte postup (skill) z indexu dovedností podle jména. Použij, když \
                              popis skillu odpovídá úloze – načti ho dřív, než začneš pracovat."
                    .into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "name": {"type": "string", "description": "jméno skillu z indexu"}
                    },
                    "required": ["name"]
                }),
                risk: Risk::Low,
                read_only: true,
                taints_context: false,
                core: true,
                timeout_s: 5,
                gpu_lease: None,
            },
            skills,
        }
    }
}

#[derive(Deserialize)]
struct SkillArgs {
    name: String,
}

#[async_trait]
impl Tool for SkillTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    async fn run(
        &self,
        args: serde_json::Value,
        _ctx: &mut ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let a: SkillArgs = parse_args(args)?;
        let name = a.name.trim().trim_start_matches('@');
        match self.skills.load_body(name) {
            Ok(body) => Ok(ToolOutput::text(true, body)),
            Err(e) => Ok(ToolOutput::text(false, e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use golem_skills::SkillSource;

    #[tokio::test]
    async fn loads_body_and_reports_unknown() {
        let root = std::env::temp_dir().join(format!("golem-skilltool-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("demo")).unwrap();
        std::fs::write(
            root.join("demo/SKILL.md"),
            "---\nname: demo\ndescription: Use when demo\n---\nKrok 1\n",
        )
        .unwrap();
        let skills = Arc::new(FsSkills::scan(
            &[(root.clone(), SkillSource::Golem)],
            "golem",
        ));
        let tool = SkillTool::new(skills);
        let mut ctx = ToolContext::new(&root);
        let out = tool.run(json!({"name": "@demo"}), &mut ctx).await.unwrap();
        assert!(out.ok && out.as_text().contains("Krok 1"));
        let out = tool.run(json!({"name": "x"}), &mut ctx).await.unwrap();
        assert!(!out.ok && out.as_text().contains("dostupné: demo"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
