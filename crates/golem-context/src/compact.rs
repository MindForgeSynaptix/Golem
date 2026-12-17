//! Komprese historie (docs/03 kap. 5, docs/04 kap. 6) – čisté funkce bez sítě:
//! kde historii rozdělit, jak ji přepsat do textu pro shrnutí a jak složit výsledek.
//!
//! Zachovává se: systémový prompt (stabilní prefix), první zpráva uživatele (zadání a jeho
//! omezení = „připnuté instrukce“ F1) a poslední tah agenta (assistant + výsledky nástrojů,
//! aby páry tool call ↔ výsledek zůstaly celé). Mezi nimi se vše nahradí souhrnem.

use golem_types::{ContentPart, Message, Role};

/// Rozsah k nahrazení souhrnem: `messages[start..end]`. `None` = není co komprimovat.
pub fn compaction_range(messages: &[Message]) -> Option<(usize, usize)> {
    let first_user = messages.iter().position(|m| m.role == Role::User)?;
    let start = first_user + 1;
    let end = messages.iter().rposition(|m| m.role == Role::Assistant)?;
    (end >= start + 2).then_some((start, end))
}

/// Začátek textu, který nahradil starý výstup nástroje.
pub const PRUNED_MARK: &str = "[starý výstup zkrácen]";

/// Levné ořezání před kompresí modelem (zkušenost z Hermesu): velké výstupy nástrojů starší
/// než posledních `keep_recent` zpráv nahradí jeden řádek – nástroj, argument, první a poslední
/// řádek výstupu. Páry volání ↔ výsledek zůstávají celé. Vrací počet ušetřených znaků.
pub fn prune_tool_outputs(messages: &mut [Message], keep_recent: usize, min_chars: usize) -> usize {
    let limit = messages.len().saturating_sub(keep_recent);
    let mut saved = 0;
    for i in 0..limit {
        if messages[i].role != Role::Tool {
            continue;
        }
        let text = text_of(&messages[i]);
        let chars = text.chars().count();
        if chars < min_chars || text.starts_with(PRUNED_MARK) {
            continue;
        }
        let id = messages[i].tool_call_id.clone();
        let call = messages[..i]
            .iter()
            .rev()
            .flat_map(|m| m.tool_calls.iter())
            .find(|c| Some(&c.id) == id.as_ref());
        let what = call.map_or_else(String::new, |c| {
            let arg = ["command", "path", "pattern", "url", "query"]
                .iter()
                .find_map(|k| {
                    c.arguments
                        .get(*k)
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| c.arguments.to_string());
            format!(" {} {}", c.name, clip_line(&arg, 100))
        });
        let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
        let first = clip_line(lines.next().unwrap_or(""), 120);
        let last = clip_line(
            text.lines()
                .map(str::trim)
                .rfind(|l| !l.is_empty())
                .unwrap_or(""),
            160,
        );
        let stub = format!(
            "{PRUNED_MARK}{what} → {first} … ({} řádků) | poslední: {last}. Celý výstup už v kontextu \
             není; když ho potřebuješ, zopakuj nástroj.",
            text.lines().count()
        );
        saved += chars.saturating_sub(stub.chars().count());
        messages[i].content = vec![ContentPart::Text { text: stub }];
    }
    saved
}

fn clip_line(s: &str, max: usize) -> String {
    let s = s.replace('\n', " ");
    if s.chars().count() <= max {
        s
    } else {
        s.chars().take(max).collect::<String>() + "…"
    }
}

fn text_of(m: &Message) -> String {
    m.content
        .iter()
        .map(|p| match p {
            ContentPart::Text { text } => text.clone(),
            ContentPart::Image { blob, .. } => format!("[obrázek {blob}]"),
            ContentPart::BlobRef { blob, preview } => format!("[{blob}] {preview}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn clip(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_string();
    }
    let half = max / 2;
    let head: String = s.chars().take(half).collect();
    let tail: String = s.chars().skip(n - half).collect();
    format!("{head}\n… [vynecháno {} znaků] …\n{tail}", n - 2 * half)
}

/// Přepis zpráv do textu pro shrnutí. Uvažování se vynechává, výsledky nástrojů se zkracují;
/// celkem nejvýš `max_chars` (zkracuje se uprostřed – začátek i konec bývají nejcennější).
pub fn transcript_text(messages: &[Message], max_chars: usize) -> String {
    let mut out = String::new();
    for m in messages {
        let label = match m.role {
            Role::System => "SYSTÉM",
            Role::User => "UŽIVATEL",
            Role::Assistant => "AGENT",
            Role::Tool => "VÝSLEDEK NÁSTROJE",
        };
        let body = text_of(m);
        let limit = if m.role == Role::Tool { 1500 } else { 4000 };
        out.push_str(&format!("### {label}\n"));
        if !body.trim().is_empty() {
            out.push_str(&clip(body.trim(), limit));
            out.push('\n');
        }
        for c in &m.tool_calls {
            out.push_str(&format!(
                "→ {}({})\n",
                c.name,
                clip(&c.arguments.to_string(), 500)
            ));
        }
        out.push('\n');
    }
    clip(&out, max_chars)
}

/// Zpráva, která v historii nahradí zkomprimovanou část.
pub fn summary_message(summary: &str, transcript_file: Option<&str>, removed: usize) -> Message {
    let link = transcript_file
        .map(|f| {
            format!(
                " Celý přepis vynechané části: {f} (přečti nástrojem read, když potřebuješ detail)."
            )
        })
        .unwrap_or_default();
    Message {
        role: Role::User,
        content: vec![ContentPart::Text {
            text: format!(
                "[runtime] Starší část relace ({removed} zpráv) byla kvůli délce kontextu nahrazena \
                 souhrnem.{link}\n\n{}",
                summary.trim()
            ),
        }],
        tool_calls: vec![],
        tool_call_id: None,
        reasoning: None,
    }
}

/// Složí historii po kompresi: hlava (`..start`) + souhrn + ocas (`end..`).
pub fn apply_compaction(
    messages: &[Message],
    start: usize,
    end: usize,
    summary: Message,
) -> Vec<Message> {
    let mut out = Vec::with_capacity(start + 1 + messages.len() - end);
    out.extend_from_slice(&messages[..start]);
    out.push(summary);
    out.extend_from_slice(&messages[end..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use golem_types::ToolCall;

    fn m(role: Role, t: &str) -> Message {
        Message {
            role,
            content: vec![ContentPart::Text { text: t.into() }],
            tool_calls: vec![],
            tool_call_id: None,
            reasoning: None,
        }
    }

    fn call(name: &str) -> Message {
        Message {
            role: Role::Assistant,
            content: vec![],
            tool_calls: vec![ToolCall {
                id: "c".into(),
                name: name.into(),
                arguments: serde_json::json!({"path": "a.txt"}),
            }],
            tool_call_id: None,
            reasoning: Some("tajné uvažování".into()),
        }
    }

    #[test]
    fn prunes_old_large_tool_outputs_only() {
        let mut h = history();
        let shell = Message {
            role: Role::Tool,
            content: vec![ContentPart::Text {
                text: format!(
                    "exit code: 1 (2.0 s)\n{}FAILED test_x - assert 1 == 2\n",
                    "řádek\n".repeat(400)
                ),
            }],
            tool_calls: vec![],
            tool_call_id: Some("s".into()),
            reasoning: None,
        };
        h.insert(
            4,
            Message {
                role: Role::Assistant,
                content: vec![],
                tool_calls: vec![ToolCall {
                    id: "s".into(),
                    name: "shell".into(),
                    arguments: serde_json::json!({"command": "python -m pytest -q"}),
                }],
                tool_call_id: None,
                reasoning: None,
            },
        );
        h.insert(5, shell);
        let len = h.len();
        let saved = prune_tool_outputs(&mut h, 4, 1000);
        assert!(saved > 3000, "{saved}");
        assert_eq!(h.len(), len);
        let t = text_of(&h[5]);
        assert!(
            t.starts_with(PRUNED_MARK) && t.contains("shell python -m pytest -q"),
            "{t}"
        );
        assert!(
            t.contains("exit code: 1") && t.contains("FAILED test_x"),
            "{t}"
        );
        assert!(text_of(&h[3]).starts_with(PRUNED_MARK)); // starý velký read
        assert_eq!(text_of(&h[len - 1]), "exit code: 0"); // poslední zprávy beze změny
        assert_eq!(prune_tool_outputs(&mut h, 4, 1000), 0, "podruhé už nic");
    }

    fn history() -> Vec<Message> {
        vec![
            m(Role::System, "sys"),
            m(Role::User, "zadání: oprav a.txt"),
            call("read"),
            m(Role::Tool, &"obsah ".repeat(1000)),
            call("edit"),
            m(Role::Tool, "upraveno"),
            call("shell"),
            m(Role::Tool, "exit code: 0"),
        ]
    }

    #[test]
    fn range_keeps_task_and_last_turn() {
        let h = history();
        assert_eq!(compaction_range(&h), Some((2, 6)));
        // krátká historie: není co komprimovat
        assert_eq!(compaction_range(&h[..4]), None);
    }

    #[test]
    fn transcript_skips_reasoning_and_clips_tool_output() {
        let h = history();
        let t = transcript_text(&h[2..6], 100_000);
        assert!(t.contains("→ read({\"path\":\"a.txt\"})"));
        assert!(t.contains("### VÝSLEDEK NÁSTROJE"));
        assert!(t.contains("vynecháno"));
        assert!(!t.contains("tajné uvažování"));
        assert!(transcript_text(&h, 300).chars().count() < 400);
    }

    #[test]
    fn apply_builds_head_summary_tail() {
        let h = history();
        let (s, e) = compaction_range(&h).unwrap();
        let out = apply_compaction(
            &h,
            s,
            e,
            summary_message("## Cíl\noprava", Some("data/x.json"), e - s),
        );
        let roles: Vec<Role> = out.iter().map(|m| m.role).collect();
        assert_eq!(
            roles,
            [
                Role::System,
                Role::User,
                Role::User,
                Role::Assistant,
                Role::Tool
            ]
        );
        let ContentPart::Text { text } = &out[2].content[0] else {
            panic!()
        };
        assert!(
            text.contains("4 zpráv")
                && text.contains("data/x.json")
                && text.ends_with("## Cíl\noprava")
        );
        assert_eq!(out[3].tool_calls[0].name, "shell");
    }
}
