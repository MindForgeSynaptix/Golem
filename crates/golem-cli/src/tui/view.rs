//! Vykreslení TUI: záhlaví, transcript, vstup, stavový řádek, schvalovací okno.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};
use unicode_width::UnicodeWidthChar;

use super::app::{App, Entry, Level, ToolStatus};

const SPINNER: [&str; 8] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"];

/// Zalomí řádek na šířku `width` (sloupce terminálu); zalamuje na mezerách, dlouhá slova láme.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(4);
    let mut out = vec![];
    for raw in text.split('\n') {
        let raw = raw.replace('\t', "    ");
        let mut line = String::new();
        let mut w = 0usize;
        let mut last_space: Option<(usize, usize)> = None; // (byte idx v line, šířka do ní)
        for c in raw.chars() {
            let cw = c.width().unwrap_or(0);
            if c == ' ' && w + cw > width {
                // mezera přesně na hranici: zalomit tady a mezeru zahodit
                out.push(std::mem::take(&mut line));
                w = 0;
                last_space = None;
                continue;
            }
            if w + cw > width {
                if let Some((idx, wd)) = last_space.filter(|(_, wd)| *wd > 0) {
                    let rest = line[idx + 1..].to_string();
                    line.truncate(idx);
                    out.push(std::mem::take(&mut line));
                    w -= wd + 1;
                    line = rest;
                } else {
                    out.push(std::mem::take(&mut line));
                    w = 0;
                }
                last_space = None;
            }
            if c == ' ' {
                last_space = Some((line.len(), w));
            }
            line.push(c);
            w += cw;
        }
        out.push(line);
    }
    out
}

fn styled(lines: &mut Vec<Line<'static>>, text: &str, width: usize, style: Style, indent: &str) {
    let w = width.saturating_sub(indent.chars().count());
    for l in wrap(text, w) {
        lines.push(Line::from(vec![
            Span::raw(indent.to_string()),
            Span::styled(l, style),
        ]));
    }
}

/// Celý transcript jako zalomené řádky.
pub fn transcript_lines(app: &App, width: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = vec![];
    let dim = Style::default().fg(Color::DarkGray);
    for e in &app.entries {
        match e {
            Entry::User(t) => {
                lines.push(Line::raw(""));
                styled(
                    &mut lines,
                    t,
                    width,
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                    "› ",
                );
            }
            Entry::Assistant(t) => {
                for raw in t.split('\n') {
                    let style = if raw.starts_with('#') {
                        Style::default().add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                    };
                    styled(&mut lines, raw, width, style, "  ");
                }
            }
            Entry::Thinking(t) => {
                if app.show_thinking {
                    styled(
                        &mut lines,
                        t.trim(),
                        width,
                        dim.add_modifier(Modifier::ITALIC),
                        "  ┆ ",
                    );
                } else {
                    lines.push(Line::styled(
                        format!(
                            "  ┆ přemýšlení ({} znaků) · Ctrl+T zobrazí",
                            t.chars().count()
                        ),
                        dim,
                    ));
                }
            }
            Entry::Tool {
                tool,
                args,
                status,
                detail,
                ms,
                ..
            } => {
                let (icon, color) = match status {
                    ToolStatus::Pending => ("○", Color::DarkGray),
                    ToolStatus::Running => ("◐", Color::Yellow),
                    ToolStatus::Ok => ("✓", Color::Green),
                    ToolStatus::Failed => ("✗", Color::Red),
                    ToolStatus::Denied => ("⛔", Color::Yellow),
                };
                let head = format!("{tool} {args}");
                let head: String = if head.chars().count() > width.saturating_sub(14) {
                    head.chars()
                        .take(width.saturating_sub(15))
                        .collect::<String>()
                        + "…"
                } else {
                    head
                };
                let mut spans = vec![
                    Span::raw("  "),
                    Span::styled(format!("{icon} "), Style::default().fg(color)),
                    Span::styled(head, Style::default().add_modifier(Modifier::BOLD)),
                ];
                if let Some(ms) = ms {
                    spans.push(Span::styled(format!("  {ms} ms"), dim));
                }
                lines.push(Line::from(spans));
                let detail_lines: Vec<&str> =
                    detail.lines().filter(|l| !l.trim().is_empty()).collect();
                let max = if tool == "todo" {
                    32
                } else if *status == ToolStatus::Ok {
                    3
                } else {
                    6
                };
                for (i, l) in detail_lines.iter().take(max).enumerate() {
                    let prefix = if i == 0 { "    ⎿ " } else { "      " };
                    let l: String = l.chars().take(width.saturating_sub(8)).collect();
                    lines.push(Line::styled(format!("{prefix}{l}"), dim));
                }
                if detail_lines.len() > max {
                    lines.push(Line::styled(
                        format!("      … +{} řádků", detail_lines.len() - max),
                        dim,
                    ));
                }
            }
            Entry::Notice(level, t) => {
                let color = match level {
                    Level::Info => Color::Blue,
                    Level::Warn => Color::Yellow,
                    Level::Error => Color::Red,
                };
                styled(&mut lines, t, width, Style::default().fg(color), "  ");
            }
        }
    }
    lines
}

fn k(n: u32) -> String {
    if n >= 1000 {
        format!("{:.1}K", n as f32 / 1000.0)
    } else {
        n.to_string()
    }
}

pub fn render(f: &mut Frame, app: &App) {
    let area = f.area();
    let input_lines = app.input.text.split('\n').count().clamp(1, 6) as u16;
    let [header, body, input, status] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(input_lines + 2),
        Constraint::Length(1),
    ])
    .areas(area);

    // záhlaví
    let h = &app.header;
    let ctx = match h.ctx_size {
        Some(size) if app.context_tokens > 0 => format!(
            "kontext {}/{} ({} %)",
            k(app.context_tokens),
            k(size),
            app.context_tokens * 100 / size.max(1)
        ),
        Some(size) => format!("okno {}", k(size)),
        None => String::new(),
    };
    let short_id: String = h
        .session
        .chars()
        .rev()
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let header_line = Line::from(vec![
        Span::styled(
            " GOLEM ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!(
            " {} │ režim {} │ profil {} │ {} │ relace …{}",
            h.project, h.mode, h.profile, ctx, short_id
        )),
    ]);
    f.render_widget(Paragraph::new(header_line), header);

    // transcript (zalomený ručně → víme přesnou výšku a umíme sledovat konec)
    let lines = transcript_lines(app, body.width as usize);
    let height = body.height as usize;
    let max_back = lines.len().saturating_sub(height);
    let back = app.scroll_back.min(max_back);
    let end = lines.len() - back;
    let start = end.saturating_sub(height);
    let visible: Vec<Line> = lines[start..end].to_vec();
    f.render_widget(Paragraph::new(visible), body);

    // vstup
    let title = if app.running() {
        " zpráva · Esc přeruší agenta "
    } else {
        " zpráva · Enter odeslat · Alt+Enter nový řádek · /help "
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(if app.running() {
            Color::DarkGray
        } else {
            Color::Cyan
        }))
        .title(title);
    let inner_w = input.width.saturating_sub(2) as usize;
    let (row, col) = app.input.cursor_pos();
    let skip = row.saturating_sub(input_lines as usize - 1);
    let text: Vec<Line> = app
        .input
        .text
        .split('\n')
        .skip(skip)
        .map(|l| {
            // vodorovně posunout, aby byl kurzor vidět
            let chars: Vec<char> = l.chars().collect();
            let off = if col >= inner_w { col + 1 - inner_w } else { 0 };
            Line::raw(chars.iter().skip(off).collect::<String>())
        })
        .collect();
    f.render_widget(Paragraph::new(text).block(block), input);
    if app.approval.is_none() {
        let before: String = app
            .input
            .text
            .split('\n')
            .nth(row)
            .unwrap_or("")
            .chars()
            .take(col)
            .collect();
        let cw: usize = before.chars().map(|c| c.width().unwrap_or(0)).sum();
        let x = input.x + 1 + cw.min(inner_w.saturating_sub(1)) as u16;
        let y = input.y + 1 + (row - skip) as u16;
        f.set_cursor_position((x, y));
    }

    // stav
    let status_text = if let Some(since) = app.running_since {
        format!(
            " {} pracuje {:.0} s{} · Esc = přerušit",
            SPINNER[app.spinner % SPINNER.len()],
            since.elapsed().as_secs_f32(),
            if app.gen_tok_s > 0.0 {
                format!(" · {:.1} tok/s", app.gen_tok_s)
            } else {
                String::new()
            }
        )
    } else if let Some(last) = &app.last_run {
        format!(" {last} · PgUp/PgDn posun · Ctrl+C konec")
    } else {
        " připraven · PgUp/PgDn posun · Ctrl+T přemýšlení · Ctrl+C konec".to_string()
    };
    f.render_widget(
        Paragraph::new(status_text).style(Style::default().fg(Color::DarkGray)),
        status,
    );

    if let Some(p) = &app.approval {
        render_approval(f, body, p);
    } else if app.plan_review {
        render_plan_review(f, body);
    }
}

/// Dialog schválení plánu (plán samotný je nad ním v konverzaci).
fn render_plan_review(f: &mut Frame, area: Rect) {
    let key = |k: &'static str, c: Color| {
        Span::styled(k, Style::default().fg(c).add_modifier(Modifier::BOLD))
    };
    let body = vec![
        Line::raw("Plán je hotový (výše). Schválit a provést?"),
        Line::raw(""),
        Line::from(vec![
            key("[a]", Color::Green),
            Span::raw(" provést – úpravy souborů bez ptaní (accept-edits)"),
        ]),
        Line::from(vec![
            key("[k]", Color::Green),
            Span::raw(" provést – každou změnu potvrdím (ask)"),
        ]),
        Line::from(vec![
            key("[n]", Color::Red),
            Span::raw(" upravit plán – napiš připomínky (zůstává režim plan)"),
        ]),
    ];
    let w = area.width.saturating_sub(4).min(70);
    let h = (body.len() as u16 + 2).min(area.height);
    let rect = Rect {
        x: area.x + (area.width.saturating_sub(w)) / 2,
        y: area.y + area.height.saturating_sub(h),
        width: w,
        height: h,
    };
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(body).block(
            Block::default()
                .borders(Borders::ALL)
                .title(" plán ke schválení ")
                .border_style(Style::default().fg(Color::Cyan)),
        ),
        rect,
    );
}

fn render_approval(f: &mut Frame, area: Rect, p: &super::app::PendingApproval) {
    let w = area.width.saturating_sub(4).min(100);
    let args = match p.req.args.get("command").and_then(|v| v.as_str()) {
        Some(cmd) => cmd.to_string(),
        None => serde_json::to_string_pretty(&p.req.args).unwrap_or_default(),
    };
    let mut body: Vec<Line> = vec![
        Line::from(vec![
            Span::raw("Nástroj: "),
            Span::styled(
                p.req.tool.clone(),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw(format!("   riziko: {:?}", p.req.risk)),
        ]),
        Line::raw(format!("Důvod: {}", p.req.reason)),
        Line::raw(""),
    ];
    for l in args.lines().take(12) {
        body.push(Line::styled(
            l.chars().take(w as usize - 4).collect::<String>(),
            Style::default().fg(Color::Yellow),
        ));
    }
    if args.lines().count() > 12 {
        body.push(Line::raw("…"));
    }
    body.push(Line::raw(""));
    body.push(Line::from(vec![
        Span::styled(
            "[a]",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" povolit jednou   "),
        Span::styled(
            "[s]",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" povolit v této relaci   "),
        Span::styled(
            "[n]",
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" zamítnout"),
    ]));
    let h = (body.len() as u16 + 2).min(area.height);
    let rect = Rect {
        x: area.x + (area.width.saturating_sub(w)) / 2,
        y: area.y + (area.height.saturating_sub(h)) / 2,
        width: w,
        height: h,
    };
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(body).wrap(Wrap { trim: false }).block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(Color::Yellow))
                .title(" Schválení akce "),
        ),
        rect,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::app::{Header, PendingApproval};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    #[test]
    fn wrap_breaks_on_spaces_and_long_words() {
        assert_eq!(
            wrap("ahoj světe jak se máš", 10),
            ["ahoj světe", "jak se máš"]
        );
        assert_eq!(wrap("abcdefghijkl", 5), ["abcde", "fghij", "kl"]);
        assert_eq!(wrap("a\n\nb", 10), ["a", "", "b"]);
        assert_eq!(wrap("ab cd ef", 5), ["ab cd", "ef"]);
    }

    fn screen(app: &App, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| render(f, app)).unwrap();
        let buf = t.backend().buffer().clone();
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn header() -> Header {
        Header {
            project: "demo".into(),
            project_root: "C:/demo".into(),
            mode: "ask".into(),
            profile: "think".into(),
            session: "01ABCDEF123456".into(),
            ctx_size: Some(32768),
        }
    }

    #[test]
    fn renders_transcript_status_and_follows_end() {
        let mut app = App::new(header(), false);
        for i in 0..40 {
            app.notice(Level::Info, format!("řádek {i}"));
        }
        app.context_tokens = 16384;
        let s = screen(&app, 100, 20);
        assert!(
            s.contains("GOLEM") && s.contains("kontext 16.4K/32.8K (50 %)"),
            "{s}"
        );
        assert!(s.contains("…123456"));
        assert!(
            s.contains("řádek 39") && !s.contains("řádek 20 "),
            "sleduje konec:\n{s}"
        );
        assert!(s.contains("připraven"));
        app.scroll_back = 10;
        let s = screen(&app, 100, 20);
        assert!(s.contains("řádek 29") && !s.contains("řádek 39"));
    }

    #[test]
    fn renders_approval_dialog() {
        let mut app = App::new(header(), false);
        app.approval = Some(PendingApproval {
            req: golem_agent::ApprovalRequest {
                tool: "shell".into(),
                args: serde_json::json!({"command": "cargo test --workspace"}),
                reason: "spuštění příkazu".into(),
                risk: golem_types::Risk::Medium,
                scope: String::new(),
            },
            reply: None,
        });
        let s = screen(&app, 90, 24);
        assert!(
            s.contains("Schválení akce") && s.contains("cargo test --workspace"),
            "{s}"
        );
        assert!(s.contains("[s] povolit v této relaci"));
    }

    #[test]
    fn renders_plan_review_dialog() {
        let mut app = App::new(header(), false);
        app.plan_review = true;
        let s = screen(&app, 90, 24);
        assert!(s.contains("plán ke schválení") && s.contains("[a] provést"), "{s}");
        assert!(s.contains("[n] upravit plán"), "{s}");
    }
}
