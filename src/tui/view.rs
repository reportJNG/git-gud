//! Drawing the TUI: `render(frame, &App)` and nothing else.
//!
//! Responsibility: turn the [`App`] state into ratatui widgets, using only the design system in
//! [`theme`]. It reads state and never changes it (apart from the viewer's scroll bound, a `Cell`
//! that only the drawing code can know). The main screen is a header, a notice row, two panes
//! (navigation on the left; Git status and recent Claude tasks on the right) and a footer of
//! shortcut hints.
//!
//! Layout is computed from the frame size on every draw ([`theme::classify`]), so a terminal resize
//! needs nothing but a redraw. The whole frame is first painted with the application background, so
//! no cell is ever transparent. Everything is truncated, wrapped or dropped to fit; the footer is
//! packed into whole hints, so a shortcut is never cut in half.
//!
//! Callers: `tui::mod`. Tests render into ratatui's `TestBackend` (bottom of this file).

use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

use crate::services::repo_scan::SyncStatus;
use crate::services::workspace_store::Status as WsStatus;
use crate::tui::app::{App, Mode, Screen, WsRow, SHORTCUTS};
use crate::tui::theme::{self, SizeClass};
use crate::ui::truncate_chars;

// Shims for the dialogs and full screens (restyled in the next steps).
const SPINNER: [&str; 4] = theme::SPINNER;
fn dim() -> Style {
    theme::muted()
}
fn bold() -> Style {
    theme::strong()
}
fn selected() -> Style {
    theme::selected()
}
use theme::status_style;
use theme::wrap_line;
fn centered(area: Rect, width: u16, height: u16) -> Rect {
    theme::dialog_rect(area, width, height)
}

/// Draw the whole UI.
pub fn render(frame: &mut Frame, app: &App) {
    let area = frame.area();
    // Paint every cell first: nothing below may rely on the terminal's own background.
    frame.render_widget(Block::default().style(theme::base()), area);
    if theme::classify(area.width, area.height) == SizeClass::TooSmall {
        frame.render_widget(
            Paragraph::new("Terminal too small: enlarge the window (Q quits).")
                .style(theme::base()),
            area,
        );
        return;
    }
    match &app.screen {
        Screen::Main
        | Screen::Picker { .. }
        | Screen::Input(_)
        | Screen::Select(_)
        | Screen::Confirm(_)
        | Screen::Paths(_) => {
            draw_main(frame, app, area);
            match &app.screen {
                Screen::Picker { cursor } => draw_picker(frame, app, *cursor, area),
                Screen::Input(i) => draw_input(frame, i, area),
                Screen::Select(s) => draw_select(frame, s, area),
                Screen::Confirm(c) => draw_confirm(frame, c, area),
                Screen::Paths(p) => draw_paths(frame, p, area),
                _ => {}
            }
        }
        Screen::Help => draw_help(frame, area),
        Screen::History(h) => draw_history(frame, app, h, area),
        Screen::Viewer(v) => draw_viewer(frame, v, area),
        Screen::Busy(b) => draw_busy(frame, app, b, area),
        Screen::Result(r) => draw_result(frame, r, area),
    }
}

// ───────────────────────────── main screen ─────────────────────────────

/// The pinned hints of the main screen: always visible, however narrow the terminal is.
const PINNED: [(&str, &str); 3] = [("?", "help"), ("Esc", "back"), ("Q", "quit")];

fn draw_main(frame: &mut Frame, app: &App, area: Rect) {
    let class = theme::classify(area.width, area.height);
    let hints: Vec<(&str, &str)> = SHORTCUTS
        .iter()
        .filter(|s| !s.workspaces_only || app.mode == Mode::Workspaces)
        .filter(|s| !matches!(s.key, "?" | "Q" | "Esc"))
        .map(|s| theme::split_hint(s.short))
        .collect();
    let max_lines = if class == SizeClass::Compact { 2 } else { 3 };
    let footer = theme::footer(&hints, &PINNED, area.width as usize, max_lines);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(footer.len() as u16),
        ])
        .split(area);
    frame.render_widget(
        Paragraph::new(header_line(app, area.width as usize)).style(theme::title_bar()),
        rows[0],
    );
    frame.render_widget(
        Paragraph::new(notice_line(app, area.width as usize)).style(theme::base()),
        rows[1],
    );

    let body = rows[2];
    // Which panes fit: two side by side, stacked, or the navigation alone.
    let (left, right) = if area.width >= 80 {
        let left_pct = if class == SizeClass::Wide { 50 } else { 55 };
        let panes = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(left_pct),
                Constraint::Percentage(100 - left_pct),
            ])
            .split(body);
        (panes[0], Some(panes[1]))
    } else if body.height >= 16 {
        let panes = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
            .split(body);
        (panes[0], Some(panes[1]))
    } else {
        (body, None)
    };
    match app.mode {
        Mode::Files => draw_tree(frame, app, left),
        Mode::Workspaces => draw_workspaces(frame, app, left),
    }
    if let Some(right) = right {
        draw_side(frame, app, right);
    }
    frame.render_widget(Paragraph::new(footer).style(theme::base()), rows[3]);
}

/// The right-hand column: Git status (or workspace details) above, recent Claude tasks below when
/// there is room for both.
fn draw_side(frame: &mut Frame, app: &App, area: Rect) {
    if area.height >= 12 {
        let task_rows = app.tasks.len().clamp(1, 4) as u16;
        let parts = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(5), Constraint::Length(task_rows + 2)])
            .split(area);
        match app.mode {
            Mode::Files => draw_status(frame, app, parts[0]),
            Mode::Workspaces => draw_workspace_detail(frame, app, parts[0]),
        }
        draw_tasks(frame, app, parts[1]);
    } else {
        match app.mode {
            Mode::Files => draw_status(frame, app, area),
            Mode::Workspaces => draw_workspace_detail(frame, app, area),
        }
    }
}

fn header_line(app: &App, width: usize) -> Line<'static> {
    let bar = theme::title_bar();
    let mut spans = vec![Span::styled(
        " WORK ",
        Style::default()
            .fg(theme::BG)
            .bg(theme::ACCENT)
            .add_modifier(Modifier::BOLD),
    )];
    match app.repo() {
        Some(repo) => {
            spans.push(Span::styled(
                format!("  {} ", repo.name),
                bar.add_modifier(Modifier::BOLD),
            ));
            if let Some(branch) = &app.view.branch {
                spans.push(Span::styled(
                    format!("on {branch} "),
                    bar.fg(theme::ACCENT).add_modifier(Modifier::BOLD),
                ));
            }
            if app.view.ahead > 0 || app.view.behind > 0 {
                spans.push(Span::styled(
                    format!("↑{} ↓{} ", app.view.ahead, app.view.behind),
                    bar.fg(theme::MUTED),
                ));
            }
            let changes = app.view.changes.len();
            if changes > 0 {
                spans.push(Span::styled(
                    format!("{}{changes} changed ", theme::SEP.trim_start()),
                    bar.fg(theme::WARN),
                ));
            } else if app.view.error.is_none() {
                spans.push(Span::styled("· clean ", bar.fg(theme::OK)));
            }
        }
        None => spans.push(Span::styled(
            "  no repository registered: press A ",
            bar.fg(theme::WARN),
        )),
    }
    let (current, old) = app.ws_counts();
    let right = format!("workspaces {current} current / {old} old ");
    let left_w: usize = spans.iter().map(|s| s.content.chars().count()).sum();
    if left_w + right.chars().count() < width {
        spans.push(Span::styled(
            " ".repeat(width - left_w - right.chars().count()),
            bar,
        ));
        spans.push(Span::styled(right, bar.fg(theme::MUTED)));
    }
    Line::from(spans)
}

/// The row under the header: a notice or update result if there is one, then what needs attention
/// (dependencies), otherwise the path of the repository.
fn notice_line(app: &App, width: usize) -> Line<'static> {
    let (text, color) = if let Some(n) = app.notice.clone().or_else(|| app.startup_note.clone()) {
        (n, theme::WARN)
    } else {
        match (app.view.sync, app.repo()) {
            (Some(SyncStatus::NeedsSync), _) => (
                "Dependencies changed since the last setup: press 6 to sync.".to_string(),
                theme::WARN,
            ),
            (Some(SyncStatus::NeverPrepared), _) => (
                "Not prepared yet: press 5 to run Claude Project Setup.".to_string(),
                theme::MUTED,
            ),
            (_, Some(repo)) => (repo.path.clone(), theme::MUTED),
            (_, None) => (
                "Press A to register a repository, or P to set the directories.".to_string(),
                theme::MUTED,
            ),
        }
    };
    Line::from(Span::styled(
        format!(" {}", truncate_chars(&text, width.saturating_sub(2))),
        Style::default().fg(color).bg(theme::BG),
    ))
}

/// Style of a Git status label (` M`, `??`, `D `...).
fn change_style(label: &str) -> Style {
    if label.contains('D') {
        theme::err()
    } else if label.contains('?') || label.contains('A') {
        theme::ok()
    } else {
        theme::warn()
    }
}

fn draw_tree(frame: &mut Frame, app: &App, area: Rect) {
    let title = app
        .repo()
        .map(|r| format!("{} · files", r.name))
        .unwrap_or_else(|| "files".to_string());
    let block = theme::panel(&title, true);
    if app.tree.nodes.is_empty() {
        let hint = if app.repo().is_none() {
            "No repository selected.\n\nPress A to register one, or Tab to switch."
        } else {
            "This folder is empty."
        };
        frame.render_widget(
            Paragraph::new(hint)
                .style(theme::muted())
                .wrap(Wrap { trim: false })
                .block(block),
            area,
        );
        return;
    }
    let changed: std::collections::HashMap<&str, &str> = app
        .view
        .changes
        .iter()
        .map(|(l, p)| (p.as_str(), l.as_str()))
        .collect();
    let root = app.tree.root.clone();
    let inner_w = area.width.saturating_sub(3) as usize;
    let items: Vec<ListItem> = app
        .tree
        .nodes
        .iter()
        .map(|n| {
            let indent = "  ".repeat(n.depth);
            let marker = if n.filler || !n.is_dir {
                " "
            } else if n.expanded {
                theme::OPEN
            } else {
                theme::CLOSED
            };
            let rel = n
                .path
                .strip_prefix(&root)
                .unwrap_or(&n.path)
                .to_string_lossy()
                .replace('\\', "/");
            let status: Option<(String, Style)> = if n.is_dir {
                let prefix = format!("{rel}/");
                app.view
                    .changes
                    .iter()
                    .any(|(_, p)| p.starts_with(&prefix))
                    .then(|| ("•".to_string(), theme::warn()))
            } else {
                changed
                    .get(rel.as_str())
                    .map(|s| (s.trim().to_string(), change_style(s)))
            };
            let name = format!(
                "{indent}{marker} {}{}",
                n.name,
                if n.is_dir { "/" } else { "" }
            );
            let name_style = if n.filler {
                theme::muted()
            } else if n.is_dir {
                theme::accent().remove_modifier(Modifier::BOLD)
            } else {
                theme::text()
            };
            let mut spans = vec![Span::styled(
                truncate_chars(&name, inner_w.saturating_sub(4)),
                name_style,
            )];
            if let Some((s, style)) = status {
                spans.push(Span::styled(format!("  {s}"), style));
            }
            ListItem::new(Line::from(spans))
        })
        .collect();
    let mut state = ListState::default();
    state.select(Some(app.tree.selected));
    frame.render_stateful_widget(
        List::new(items)
            .block(block)
            .highlight_style(selected())
            .highlight_symbol("▌"),
        area,
        &mut state,
    );
}

fn draw_status(frame: &mut Frame, app: &App, area: Rect) {
    let width = area.width.saturating_sub(4) as usize;
    let mut lines: Vec<Line> = Vec::new();
    if let Some(err) = &app.view.error {
        lines.push(Line::from(Span::styled(
            truncate_chars(err, width),
            theme::err(),
        )));
    }
    match (&app.view.branch, app.view.changes.is_empty()) {
        (Some(b), clean) => {
            let mut spans = vec![Span::styled(truncate_chars(b, width / 2), theme::accent())];
            spans.push(if clean {
                Span::styled("  working tree clean", theme::ok())
            } else {
                Span::styled(
                    format!("  {} changed", app.view.changes.len()),
                    theme::warn(),
                )
            });
            lines.push(Line::from(spans));
        }
        (None, _) => lines.push(Line::from(Span::styled(
            "detached HEAD or not a Git repository",
            theme::muted(),
        ))),
    }
    if let Some(up) = &app.view.upstream {
        lines.push(Line::from(Span::styled(
            truncate_chars(
                &format!("tracks {up}  ↑{} ↓{}", app.view.ahead, app.view.behind),
                width,
            ),
            theme::muted(),
        )));
    }
    if !app.view.changes.is_empty() {
        lines.push(Line::default());
    }
    // rows left after the header lines and the borders; always show at least a few
    let room = (area.height as usize)
        .saturating_sub(lines.len() + 3)
        .max(1);
    for (label, path) in app.view.changes.iter().take(room) {
        lines.push(Line::from(vec![
            Span::styled(format!("{:<3}", label.trim()), change_style(label)),
            Span::styled(truncate_chars(path, width.saturating_sub(3)), theme::text()),
        ]));
    }
    if app.view.changes.len() > room {
        lines.push(Line::from(Span::styled(
            format!("… {} more", app.view.changes.len() - room),
            theme::muted(),
        )));
    }
    frame.render_widget(
        Paragraph::new(lines).block(theme::panel("Git status", false)),
        area,
    );
}

fn draw_tasks(frame: &mut Frame, app: &App, area: Rect) {
    let width = area.width.saturating_sub(4) as usize;
    let mut lines: Vec<Line> = Vec::new();
    if app.tasks.is_empty() {
        lines.push(Line::from(Span::styled(
            "No Claude tasks yet: press 2 to run one.",
            theme::muted(),
        )));
    }
    let room = area.height.saturating_sub(2) as usize;
    for t in app.tasks.iter().take(room) {
        let summary = t
            .summary_en
            .as_deref()
            .and_then(|s| s.lines().next())
            .unwrap_or(&t.prompt);
        lines.push(Line::from(vec![
            Span::styled(format!("{:<11}", t.status), status_style(&t.status)),
            Span::styled(format!("{:<8}", t.task_type), theme::muted()),
            Span::styled(
                truncate_chars(summary, width.saturating_sub(19)),
                theme::text(),
            ),
        ]));
    }
    frame.render_widget(
        Paragraph::new(lines).block(theme::panel("Claude tasks · H all", false)),
        area,
    );
}

fn draw_workspaces(frame: &mut Frame, app: &App, area: Rect) {
    let (current, old) = app.ws_counts();
    let rows = app.ws_rows();
    let block = theme::panel("workspaces", true);
    if rows.is_empty() {
        frame.render_widget(
            Paragraph::new("No task workspaces yet.\n\nPress N to create one.")
                .style(theme::muted())
                .block(block),
            area,
        );
        return;
    }
    let items: Vec<ListItem> = rows
        .iter()
        .map(|row| match row {
            WsRow::Header(status) => {
                let (name, count) = if *status == WsStatus::Current {
                    ("CURRENT", current)
                } else {
                    ("OLD", old)
                };
                let arrow = if app.collapsed.contains(status.as_str()) {
                    theme::CLOSED
                } else {
                    theme::OPEN
                };
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{arrow} {name}"), theme::accent()),
                    Span::styled(format!("  {count}"), theme::muted()),
                ]))
            }
            WsRow::Workspace(i) => {
                let ws = &app.workspaces[*i];
                let arrow = if app.expanded_ws.contains(&ws.id) {
                    theme::OPEN
                } else {
                    theme::CLOSED
                };
                let n = ws.repos.len();
                ListItem::new(Line::from(vec![
                    Span::styled(format!("  {arrow} {}", ws.name), theme::strong()),
                    Span::styled(
                        format!("   {n} project{}", if n == 1 { "" } else { "s" }),
                        theme::muted(),
                    ),
                ]))
            }
            WsRow::Repo(w, r) => {
                let repo = &app.workspaces[*w].repos[*r];
                ListItem::new(Line::from(vec![
                    Span::styled(format!("      {}", repo.project_name), theme::text()),
                    Span::styled(format!("  {}", repo.branch), theme::muted()),
                ]))
            }
        })
        .collect();
    let mut state = ListState::default();
    state.select(Some(app.ws_cursor.min(rows.len() - 1)));
    frame.render_stateful_widget(
        List::new(items)
            .block(block)
            .highlight_style(selected())
            .highlight_symbol("▌"),
        area,
        &mut state,
    );
}

fn draw_workspace_detail(frame: &mut Frame, app: &App, area: Rect) {
    let width = area.width.saturating_sub(4) as usize;
    let mut lines: Vec<Line> = Vec::new();
    match app.selected_workspace() {
        None => {
            lines.push(Line::from(Span::styled(
                "No workspace selected.",
                theme::strong(),
            )));
            lines.push(Line::default());
            lines.push(Line::from(Span::styled(
                "N creates a task: one directory, several repositories,",
                theme::muted(),
            )));
            lines.push(Line::from(Span::styled(
                "matching branches generated from each project's prefix.",
                theme::muted(),
            )));
        }
        Some(ws) => {
            lines.push(Line::from(Span::styled(ws.name.clone(), theme::accent())));
            lines.push(Line::from(Span::styled(
                truncate_chars(&ws.path, width),
                theme::muted(),
            )));
            lines.push(Line::from(vec![
                Span::styled(ws.status.as_str().to_string(), theme::ok()),
                Span::styled(format!("  ·  created {}", ws.created_at), theme::muted()),
            ]));
            lines.push(Line::default());
            for r in &ws.repos {
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("{:<18}", truncate_chars(&r.project_name, 18)),
                        theme::strong(),
                    ),
                    Span::styled(
                        truncate_chars(&r.branch, width.saturating_sub(18)),
                        theme::text(),
                    ),
                ]));
                lines.push(Line::from(Span::styled(
                    format!("  {}", truncate_chars(&r.path, width.saturating_sub(2))),
                    theme::muted(),
                )));
            }
        }
    }
    frame.render_widget(
        Paragraph::new(lines).block(theme::panel("details", false)),
        area,
    );
}

// ───────────────────────────── overlays ─────────────────────────────

fn overlay(frame: &mut Frame, rect: Rect, title: &str) -> Rect {
    frame.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(format!(" {title} "));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    inner
}

fn draw_picker(frame: &mut Frame, app: &App, cursor: usize, area: Rect) {
    let rect = centered(area, 60, (app.repos.len() as u16 + 4).min(area.height));
    let inner = overlay(
        frame,
        rect,
        "Switch repository (Enter selects, Esc cancels)",
    );
    let items: Vec<ListItem> = app
        .repos
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let mark = if app.current == Some(i) { "●" } else { " " };
            ListItem::new(format!(
                "{mark} {:<24} {}",
                truncate_chars(&r.name, 24),
                truncate_chars(&r.path, 40)
            ))
        })
        .collect();
    let mut state = ListState::default();
    state.select(Some(cursor.min(app.repos.len().saturating_sub(1))));
    frame.render_stateful_widget(
        List::new(items).highlight_style(selected()),
        inner,
        &mut state,
    );
}

fn draw_input(frame: &mut Frame, input: &crate::tui::app::InputState, area: Rect) {
    let height = if input.multiline { 14 } else { 7 };
    let rect = centered(area, area.width.saturating_sub(8).clamp(30, 90), height);
    let inner = overlay(frame, rect, &input.title);
    let mut lines = vec![
        Line::from(Span::styled(input.hint.clone(), dim())),
        Line::default(),
    ];
    let mut text = input.text.clone();
    text.push('▏');
    for l in text.split('\n') {
        lines.push(Line::from(l.to_string()));
    }
    if let Some(e) = &input.error {
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(
            e.clone(),
            Style::default().fg(Color::Red),
        )));
    }
    // keep the end of long input visible
    let visible = inner.height as usize;
    let skip = lines.len().saturating_sub(visible);
    frame.render_widget(
        Paragraph::new(lines.split_off(skip)).wrap(Wrap { trim: false }),
        inner,
    );
}

fn draw_select(frame: &mut Frame, s: &crate::tui::app::SelectState, area: Rect) {
    let rect = centered(area, 72, (s.items.len() as u16 + 9).min(area.height));
    let inner = overlay(frame, rect, "CREATE NEW TASK");
    let selected_count = s.items.iter().filter(|i| i.checked).count();
    let mut lines = vec![
        Line::from(vec![
            Span::raw("Task name: "),
            Span::styled(s.task.clone(), bold()),
        ]),
        Line::default(),
        Line::from(Span::styled("SELECT PROJECTS", bold())),
    ];
    for (i, item) in s.items.iter().enumerate() {
        let mark = if item.checked { "[✓]" } else { "[ ]" };
        let branch = match &item.prefix {
            Some(p) => format!("→ {p}-{}", s.number),
            None => "→ (no prefix configured)".to_string(),
        };
        let style = if i == s.cursor {
            selected()
        } else {
            Style::default()
        };
        lines.push(Line::from(vec![
            Span::styled(
                format!("{mark} {:<26}", truncate_chars(&item.name, 26)),
                style,
            ),
            Span::styled(format!(" {branch}"), dim()),
        ]));
    }
    lines.push(Line::default());
    lines.push(Line::from(format!(
        "Selected: {selected_count} project{}",
        if selected_count == 1 { "" } else { "s" }
    )));
    lines.push(Line::from(Span::styled(
        "[Space] toggle  [A] all  [Enter] Create  [Esc] Cancel",
        dim(),
    )));
    if let Some(e) = &s.error {
        lines.push(Line::from(Span::styled(
            e.clone(),
            Style::default().fg(Color::Red),
        )));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn draw_confirm(frame: &mut Frame, c: &crate::tui::app::ConfirmState, area: Rect) {
    let rect = centered(
        area,
        area.width.saturating_sub(8).clamp(40, 100),
        (c.lines.len() as u16 + 6).min(area.height),
    );
    let inner = overlay(frame, rect, &c.title);
    let mut lines: Vec<Line> = c.lines.iter().map(|l| Line::from(l.clone())).collect();
    lines.push(Line::default());
    lines.push(Line::from(Span::styled(
        "[Enter / Y] Continue    [Esc / N] Cancel",
        bold(),
    )));
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn draw_paths(frame: &mut Frame, f: &crate::tui::app::PathsForm, area: Rect) {
    let rect = centered(area, area.width.saturating_sub(8).clamp(40, 100), 14);
    let title = if f.first_run {
        "Welcome — choose your directories (Enter accepts the defaults)"
    } else {
        "Directories and update settings"
    };
    let inner = overlay(frame, rect, title);
    let field = |i: usize, label: &str, value: String| {
        let style = if f.field == i {
            selected()
        } else {
            Style::default()
        };
        Line::from(vec![
            Span::styled(format!("{label:<22}"), bold()),
            Span::styled(format!(" {value} "), style),
        ])
    };
    let mut lines = vec![
        field(
            0,
            "Main repositories",
            format!("{}{}", f.main_dir, if f.field == 0 { "▏" } else { "" }),
        ),
        field(
            1,
            "Working directories",
            format!("{}{}", f.working_dir, if f.field == 1 { "▏" } else { "" }),
        ),
        field(
            2,
            "Update on startup",
            if f.auto_update {
                "[✓] on".to_string()
            } else {
                "[ ] off".to_string()
            },
        ),
        field(
            3,
            "Offline mode",
            if f.offline {
                "[✓] on (no network)".to_string()
            } else {
                "[ ] off".to_string()
            },
        ),
        Line::default(),
        Line::from(Span::styled(
            "Main repositories hold the permanent copy of each project; task folders are",
            dim(),
        )),
        Line::from(Span::styled(
            "created in the working directory as Git worktrees of them.",
            dim(),
        )),
        Line::default(),
        Line::from(Span::styled(
            "↑/↓ field · type to edit · Space toggles · Enter saves · Esc cancels",
            dim(),
        )),
    ];
    if let Some(e) = &f.error {
        lines.push(Line::from(Span::styled(
            e.clone(),
            Style::default().fg(Color::Red),
        )));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

// ───────────────────────────── full screens ─────────────────────────────

fn full(frame: &mut Frame, area: Rect, title: &str) -> Rect {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(format!(" {title} "));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    inner
}

fn draw_help(frame: &mut Frame, area: Rect) {
    let inner = full(frame, area, "Help — any key closes");
    let mut lines = vec![
        Line::from(Span::styled("SHORTCUTS", bold())),
        Line::default(),
    ];
    for s in SHORTCUTS {
        let scope = if s.workspaces_only {
            "  (workspace tree)"
        } else {
            ""
        };
        lines.push(Line::from(vec![
            Span::styled(format!("{:<8}", s.key), bold()),
            Span::raw(format!("{}{scope}", s.what)),
        ]));
    }
    lines.push(Line::default());
    lines.push(Line::from(Span::styled(
        "Every Claude task is saved in <repository>/.work/history/ and listed under H.",
        dim(),
    )));
    lines.push(Line::from(Span::styled(
        "Ship, Rebase and Workspace ask their questions in the terminal, then return here.",
        dim(),
    )));
    frame.render_widget(Paragraph::new(lines), inner);
}

fn draw_history(frame: &mut Frame, _app: &App, h: &crate::tui::app::HistoryState, area: Rect) {
    let title = format!(
        "History — {} (Enter opens · Tab filter · Esc back)",
        if h.only_current {
            "this repository"
        } else {
            "all repositories"
        }
    );
    let inner = full(frame, area, &title);
    if h.tasks.is_empty() {
        frame.render_widget(
            Paragraph::new("No Claude tasks recorded yet. Press 2 on the main screen to run one."),
            inner,
        );
        return;
    }
    let items: Vec<ListItem> = h
        .tasks
        .iter()
        .map(|t| {
            let summary = t
                .summary_en
                .as_deref()
                .and_then(|s| s.lines().next())
                .unwrap_or(&t.prompt);
            ListItem::new(Line::from(vec![
                Span::styled(format!("#{:<4}", t.id), dim()),
                Span::raw(format!(
                    "{} ",
                    truncate_chars(&t.started_at.replace('T', " ").replace('Z', ""), 16)
                )),
                Span::styled(format!("{:<11}", t.status), status_style(&t.status)),
                Span::raw(format!("{:<8}", t.task_type)),
                Span::styled(format!("{:<16}", truncate_chars(&t.repo_name, 16)), bold()),
                Span::raw(truncate_chars(
                    summary,
                    (inner.width as usize).saturating_sub(64),
                )),
            ]))
        })
        .collect();
    let mut state = ListState::default();
    state.select(Some(h.cursor.min(h.tasks.len() - 1)));
    frame.render_stateful_widget(
        List::new(items).highlight_style(selected()),
        inner,
        &mut state,
    );
}

fn draw_viewer(frame: &mut Frame, v: &crate::tui::app::ViewerState, area: Rect) {
    let inner = full(
        frame,
        area,
        &format!("{} (↑/↓ PgUp/PgDn Home/End · Esc back)", v.title),
    );
    let width = inner.width.max(1) as usize;
    let display: Vec<String> = v.lines.iter().flat_map(|l| wrap_line(l, width)).collect();
    let max = display.len().saturating_sub(inner.height as usize);
    v.max_scroll.set(max);
    let top = v.scroll.min(max);
    let visible: Vec<Line> = display
        .iter()
        .skip(top)
        .take(inner.height as usize)
        .map(|l| Line::from(l.clone()))
        .collect();
    frame.render_widget(Paragraph::new(visible), inner);
}

fn draw_busy(frame: &mut Frame, app: &App, b: &crate::tui::app::BusyState, area: Rect) {
    let inner = full(frame, area, &b.title);
    let secs = b.started.elapsed().as_secs();
    let head = if b.cancelling {
        format!(
            "{} stopping… {secs}s (the output so far is kept)",
            SPINNER[app.spinner % SPINNER.len()]
        )
    } else {
        format!(
            "{} working… {secs}s   Esc cancels",
            SPINNER[app.spinner % SPINNER.len()]
        )
    };
    let mut lines = vec![Line::from(Span::styled(head, bold())), Line::default()];
    let room = (inner.height as usize).saturating_sub(2);
    let skip = b.lines.len().saturating_sub(room);
    for l in b.lines.iter().skip(skip) {
        lines.push(Line::from(truncate_chars(l, inner.width as usize)));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn draw_result(frame: &mut Frame, r: &crate::tui::app::ResultState, area: Rect) {
    let hint = if r.report.is_some() {
        "O opens the report · Enter closes"
    } else {
        "Enter closes"
    };
    let inner = full(frame, area, &format!("{} — {hint}", r.title));
    let style = if r.ok {
        Style::default().fg(Color::Green)
    } else {
        Style::default().fg(Color::Red)
    };
    let mut lines = vec![
        Line::from(Span::styled(
            if r.ok {
                "✓ done"
            } else {
                "✗ did not complete"
            },
            style,
        )),
        Line::default(),
    ];
    let room = (inner.height as usize).saturating_sub(2);
    let scroll = r.scroll.min(r.lines.len().saturating_sub(room));
    for l in r.lines.iter().skip(scroll).take(room) {
        lines.push(Line::from(truncate_chars(l, inner.width as usize)));
    }
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Left), inner);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::registry::{Repository, Roots};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn app() -> App {
        let mut a = App::new(Roots::defaults());
        a.repos = vec![Repository {
            id: 1,
            name: "fantasy-api".into(),
            path: "/work/fantasy-api".into(),
            remote_url: None,
            default_branch: None,
            last_branch: None,
            registered_at: "t".into(),
            last_opened_at: None,
            last_setup_status: None,
            last_setup_at: None,
            deps_fingerprint: None,
            project_type: None,
            branch_prefix: Some("fdz".into()),
        }];
        a.current = Some(0);
        a.view.branch = Some("main".into());
        a.view.changes = vec![(" M".into(), "src/lib.rs".into())];
        a
    }

    fn draw(a: &App, w: u16, h: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| render(f, a)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_main_screen_shows_repository_branch_status_and_the_legend() {
        let screen = draw(&app(), 120, 30);
        for needle in [
            "fantasy-api",
            "main",
            "1 changed",
            "Git status",
            "Claude tasks",
            "src/lib.rs",
            "ship",
            "claude",
            "rebase",
            "quit",
            "history",
            "help",
        ] {
            assert!(screen.contains(needle), "missing {needle:?} in:\n{screen}");
        }
    }

    #[test]
    fn resizing_never_panics_and_a_tiny_terminal_gets_a_hint() {
        let a = app();
        for (w, h) in [(120, 40), (80, 24), (40, 10), (30, 8), (20, 5), (1, 1)] {
            let s = draw(&a, w, h);
            if w < 30 || h < 8 {
                assert!(s.contains("too small") || w < 12 || h < 2, "{w}x{h}\n{s}");
            }
        }
    }

    #[test]
    fn the_workspace_view_shows_current_and_old_with_counts() {
        use crate::services::workspace_store::{Status, Workspace};
        let mut a = app();
        a.mode = Mode::Workspaces;
        let w = |id, name: &str, status| Workspace {
            id,
            name: name.into(),
            path: format!("/w/{name}"),
            status,
            created_at: "t".into(),
            last_opened_at: None,
            repos: vec![],
        };
        a.workspaces = vec![
            w(1, "fdz-71", Status::Current),
            w(2, "nrq-82", Status::Current),
            w(3, "fdz-60", Status::Old),
        ];
        let screen = draw(&a, 120, 30);
        for needle in [
            "CURRENT",
            "OLD",
            "fdz-71",
            "fdz-60",
            "0 project",
            "move current/old",
            "remove",
        ] {
            assert!(screen.contains(needle), "missing {needle:?} in:\n{screen}");
        }
    }

    #[test]
    fn the_overlays_render() {
        use crate::tui::app::{
            ConfirmAction, ConfirmState, InputKind, InputState, JobSpec, PathsForm, SelectItem,
            SelectState,
        };
        let mut a = app();
        a.screen = Screen::Input(InputState {
            kind: InputKind::TaskName,
            title: "CREATE NEW TASK".into(),
            hint: "Task name".into(),
            text: "fdz-71".into(),
            multiline: false,
            error: None,
        });
        assert!(draw(&a, 100, 30).contains("fdz-71"));
        a.screen = Screen::Select(SelectState {
            task: "fdz-71".into(),
            number: "71".into(),
            items: vec![
                SelectItem {
                    repo_id: 1,
                    name: "Fantasy API".into(),
                    prefix: Some("fdz".into()),
                    checked: true,
                },
                SelectItem {
                    repo_id: 2,
                    name: "Narqa App".into(),
                    prefix: Some("nrq".into()),
                    checked: false,
                },
            ],
            cursor: 0,
            error: None,
        });
        let s = draw(&a, 100, 30);
        assert!(
            s.contains("[✓] Fantasy API")
                && s.contains("→ fdz-71")
                && s.contains("→ nrq-71")
                && s.contains("Selected: 1 project"),
            "{s}"
        );
        a.screen = Screen::Confirm(ConfirmState {
            title: "Claude Project Setup".into(),
            lines: vec!["Claude will prepare".into()],
            action: ConfirmAction::Job(JobSpec::Setup),
        });
        assert!(draw(&a, 100, 30).contains("Continue"));
        a.screen = Screen::Paths(PathsForm {
            main_dir: "/a".into(),
            working_dir: "/b".into(),
            auto_update: true,
            offline: false,
            field: 0,
            first_run: true,
            error: None,
        });
        assert!(draw(&a, 100, 30).contains("choose your directories"));
        a.screen = Screen::Help;
        assert!(draw(&a, 100, 40).contains("SHORTCUTS"));
        a.screen = Screen::Picker { cursor: 0 };
        assert!(draw(&a, 100, 30).contains("Switch repository"));
    }

    #[test]
    fn busy_result_viewer_and_history_render() {
        use crate::tui::app::{HistoryState, ResultState, ViewerState};
        let mut a = app();
        a.start_busy("Claude task");
        a.push_busy_line("Task #1".into());
        let s = draw(&a, 100, 20);
        assert!(
            s.contains("working") && s.contains("Esc cancels") && s.contains("Task #1"),
            "{s}"
        );
        a.screen = Screen::Result(ResultState {
            title: "Done".into(),
            ok: false,
            lines: vec!["boom".into()],
            scroll: 0,
            report: None,
        });
        assert!(draw(&a, 100, 20).contains("did not complete"));
        a.screen = Screen::Viewer(ViewerState {
            title: "report".into(),
            lines: vec!["x".repeat(300)],
            scroll: 0,
            max_scroll: std::cell::Cell::new(0),
            from_history: false,
        });
        assert!(draw(&a, 80, 20).contains("xxxx"));
        a.screen = Screen::History(HistoryState {
            tasks: vec![],
            cursor: 0,
            only_current: false,
        });
        assert!(draw(&a, 100, 20).contains("No Claude tasks recorded yet"));
    }

    #[test]
    fn wrapping_is_by_characters() {
        assert_eq!(wrap_line("abcdef", 4), ["abcd", "ef"]);
        assert_eq!(wrap_line("", 4), [""]);
        assert_eq!(wrap_line("é日本語", 2), ["é日", "本語"]);
    }
}
