//! Nástroj `todo` (docs/04 kap. 3): seznam úkolů relace, který agent průběžně přepisuje.
//! Bez vedlejších účinků mimo relaci; drží se v `ToolContext::todos` (ukládá se s relací)
//! a UI ho zobrazuje. Pomáhá malému modelu nezapomenout kroky delší úlohy.

use async_trait::async_trait;
use golem_types::Risk;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec, parse_args};

const MAX_ITEMS: usize = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    Pending,
    InProgress,
    Done,
    /// Zrušeno (s důvodem v závěru) – při kontrole před koncem se nepočítá jako otevřené.
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoItem {
    pub text: String,
    pub status: TodoStatus,
}

/// Seznam jako text (pro model i UI): `[x] hotovo`, `[>] rozpracováno`, `[ ] čeká`.
pub fn render_todos(items: &[TodoItem]) -> String {
    if items.is_empty() {
        return "(seznam úkolů je prázdný)".into();
    }
    let done = items
        .iter()
        .filter(|i| i.status == TodoStatus::Done)
        .count();
    let mut out = format!("Úkoly {done}/{}:\n", items.len());
    for i in items {
        let mark = match i.status {
            TodoStatus::Done => "[x]",
            TodoStatus::InProgress => "[>]",
            TodoStatus::Pending => "[ ]",
            TodoStatus::Cancelled => "[-]",
        };
        out.push_str(&format!("{mark} {}\n", i.text));
    }
    out
}

pub struct TodoTool(ToolSpec);

impl TodoTool {
    pub fn new() -> Self {
        Self(ToolSpec {
            name: "todo".into(),
            description:
                "Seznam úkolů této relace. U úloh s 3 a více kroky si na začátku napiš plán \
                          a průběžně ho aktualizuj: vždy pošli CELÝ seznam (nahradí předchozí), \
                          právě jeden úkol `in_progress`, hotové označ `done` hned po dokončení, \
                          zbytečné `cancelled`. \
                          U jednoduchých dotazů nepoužívej."
                    .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "items": {
                        "type": "array",
                        "maxItems": MAX_ITEMS,
                        "items": {
                            "type": "object",
                            "properties": {
                                "text": {"type": "string", "description": "krátký popis kroku"},
                                "status": {"type": "string", "enum": ["pending", "in_progress", "done", "cancelled"]}
                            },
                            "required": ["text", "status"]
                        }
                    }
                },
                "required": ["items"]
            }),
            risk: Risk::None,
            read_only: true,
            taints_context: false,
            core: true,
            timeout_s: 5,
            gpu_lease: None,
        })
    }
}

impl Default for TodoTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Deserialize)]
struct TodoArgs {
    items: Vec<TodoItem>,
}

#[async_trait]
impl Tool for TodoTool {
    fn spec(&self) -> &ToolSpec {
        &self.0
    }

    async fn run(
        &self,
        args: serde_json::Value,
        ctx: &mut ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let a: TodoArgs = parse_args(args)?;
        if a.items.len() > MAX_ITEMS {
            return Err(ToolError::InvalidArgs(format!(
                "nejvýš {MAX_ITEMS} úkolů – slučuj drobné kroky"
            )));
        }
        let items: Vec<TodoItem> = a
            .items
            .into_iter()
            .map(|mut i| {
                i.text = i.text.trim().to_string();
                i
            })
            .filter(|i| !i.text.is_empty())
            .collect();
        let in_progress = items
            .iter()
            .filter(|i| i.status == TodoStatus::InProgress)
            .count();
        ctx.todos = items;
        let mut text = render_todos(&ctx.todos);
        if in_progress > 1 {
            text.push_str("Pozn.: rozpracovaný má být jen jeden úkol.\n");
        }
        Ok(ToolOutput::text(true, text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn replaces_list_and_renders() {
        let mut ctx = ToolContext::new(std::env::temp_dir());
        let t = TodoTool::new();
        let out = t
            .run(
                json!({"items": [
                    {"text": "najít chybu", "status": "done"},
                    {"text": " opravit ", "status": "in_progress"},
                    {"text": "", "status": "pending"},
                    {"text": "spustit testy", "status": "pending"}
                ]}),
                &mut ctx,
            )
            .await
            .unwrap();
        assert_eq!(
            out.as_text(),
            "Úkoly 1/3:\n[x] najít chybu\n[>] opravit\n[ ] spustit testy\n"
        );
        assert_eq!(ctx.todos.len(), 3);
        let out = t
            .run(json!({"items": [{"text": "a", "status": "in_progress"}, {"text": "b", "status": "in_progress"}]}), &mut ctx)
            .await
            .unwrap();
        assert!(out.as_text().contains("jen jeden"));
        assert!(
            t.run(
                json!({"items": [{"text": "a", "status": "hotovo"}]}),
                &mut ctx
            )
            .await
            .is_err()
        );
    }
}
