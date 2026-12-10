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
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

use crate::services::repo_scan::SyncStatus;
use crate::services::workspace_store::Status as WsStatus;
use crate::tui::app::{App, Mode, Screen, WsRow, SHORTCUTS};
use crate::tui::theme::{self, SizeClass};
use crate::ui::truncate_chars;

// Short local names for the few theme items every screen uses.
const SPINNER: [&str; 4] = theme::SPINNER;
fn selected() -> Style {
    theme::selected()
}
use theme::status_style;
use theme::wrap_line;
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

// ───────────────────────────── dialogs ─────────────────────────────

/// Clear `rect`, draw the dialog frame and return the padded content area.
fn overlay(frame: &mut Frame, rect: Rect, title: &str) -> Rect {
    frame.render_widget(Clear, rect);
    let block = theme::dialog(title);
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    Rect {
        x: inner.x + 1.min(inner.width / 2),
        y: inner.y,
        width: inner.width.saturating_sub(2),
        height: inner.height,
    }
}

/// Split a dialog's content into the body and a one-row hint line at the bottom.
fn body_and_hints(inner: Rect) -> (Rect, Rect) {
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(1)])
        .split(inner);
    (parts[0], parts[1])
}

/// The key hints of a dialog, as chips on the dialog background. Hints that do not fit are dropped
/// whole (never cut in half); the last one (the way out) is kept.
fn dialog_hints(hints: &[(&str, &str)], width: u16) -> Line<'static> {
    let width = width as usize;
    let cell = |k: &str, l: &str| k.chars().count() + 2 + 1 + l.chars().count() + 2;
    let mut shown: Vec<(&str, &str)> = Vec::new();
    let mut used = 0;
    let (last, rest) = hints.split_last().expect("a dialog has at least one hint");
    let reserve = cell(last.0, last.1);
    for &(k, l) in rest {
        if used + cell(k, l) + reserve <= width {
            used += cell(k, l);
            shown.push((k, l));
        }
    }
    shown.push(*last);
    let mut spans = Vec::new();
    for (k, l) in shown {
        spans.push(Span::styled(format!(" {k} "), theme::key_chip()));
        spans.push(Span::styled(
            format!(" {l}  "),
            theme::on_dialog(theme::muted()),
        ));
    }
    Line::from(spans)
}

/// The last `max` characters of `s`, with a leading ellipsis when cut (the end of a path or a
/// prompt is the part being typed).
fn tail_chars(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_string();
    }
    let mut out = String::from("…");
    out.extend(s.chars().skip(n - max.saturating_sub(1)));
    out
}

fn dlg_text() -> Style {
    theme::on_dialog(theme::text())
}

fn dlg_muted() -> Style {
    theme::on_dialog(theme::muted())
}

fn dlg_strong() -> Style {
    theme::on_dialog(theme::strong())
}

/// The error line of a dialog: always its own prominent row, never mixed into other content.
fn error_line(message: &str, width: usize) -> Line<'static> {
    Line::from(Span::styled(
        format!("✗ {}", truncate_chars(message, width.saturating_sub(3))),
        theme::on_dialog(theme::err()),
    ))
}

fn draw_picker(frame: &mut Frame, app: &App, cursor: usize, area: Rect) {
    let rect = theme::dialog_rect(area, 72, app.repos.len() as u16 + 5);
    let inner = overlay(frame, rect, "Switch repository");
    let (body, hints) = body_and_hints(inner);
    let name_w = (body.width as usize / 3).clamp(10, 28);
    let path_w = (body.width as usize).saturating_sub(name_w + 5);
    let items: Vec<ListItem> = app
        .repos
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let mark = if app.current == Some(i) {
                theme::DOT
            } else {
                " "
            };
            ListItem::new(Line::from(vec![
                Span::styled(format!("{mark} "), theme::on_dialog(theme::ok())),
                Span::styled(
                    format!("{:<name_w$} ", truncate_chars(&r.name, name_w)),
                    dlg_strong(),
                ),
                Span::styled(tail_chars(&r.path, path_w), dlg_muted()),
            ]))
        })
        .collect();
    let mut state = ListState::default();
    state.select(Some(cursor.min(app.repos.len().saturating_sub(1))));
    frame.render_stateful_widget(
        List::new(items)
            .style(dlg_text())
            .highlight_style(selected()),
        body,
        &mut state,
    );
    frame.render_widget(
        Paragraph::new(dialog_hints(
            &[("↑↓", "move"), ("Enter", "switch"), ("Esc", "cancel")],
            hints.width,
        )),
        hints,
    );
}

fn draw_input(frame: &mut Frame, input: &crate::tui::app::InputState, area: Rect) {
    let height = if input.multiline { 16 } else { 9 };
    let rect = theme::dialog_rect(area, area.width.saturating_sub(8).clamp(30, 90), height);
    let inner = overlay(frame, rect, &input.title);
    let (body, hints) = body_and_hints(inner);
    let width = body.width as usize;
    let mut lines = vec![
        Line::from(Span::styled(input.hint.clone(), dlg_muted())),
        Line::default(),
    ];
    // The text being typed sits in a highlighted field; long input keeps its end (and the cursor)
    // in view.
    let field = Style::default().fg(theme::FG).bg(theme::SELECT_BG);
    let mut text = input.text.clone();
    text.push('▏');
    for l in text.split('\n') {
        for part in theme::wrap_line(l, width.saturating_sub(2)) {
            lines.push(Line::from(Span::styled(
                format!(" {part:<w$} ", w = width.saturating_sub(2)),
                field,
            )));
        }
    }
    let error_rows = usize::from(input.error.is_some()) * 2;
    let visible = (body.height as usize).saturating_sub(error_rows);
    let skip = lines.len().saturating_sub(visible);
    let mut shown: Vec<Line> = lines.split_off(skip);
    if let Some(e) = &input.error {
        shown.push(Line::default());
        shown.push(error_line(e, width));
    }
    frame.render_widget(Paragraph::new(shown).style(dlg_text()), body);
    let mut keys = vec![("Enter", "submit")];
    if input.multiline {
        keys.push(("Ctrl+O", "new line"));
    }
    keys.push(("Esc", "cancel"));
    frame.render_widget(Paragraph::new(dialog_hints(&keys, hints.width)), hints);
}

fn draw_select(frame: &mut Frame, s: &crate::tui::app::SelectState, area: Rect) {
    let rect = theme::dialog_rect(area, 76, s.items.len() as u16 + 11);
    let inner = overlay(frame, rect, "Create new task");
    let (body, hints) = body_and_hints(inner);
    let selected_count = s.items.iter().filter(|i| i.checked).count();
    let head = vec![
        Line::from(vec![
            Span::styled("Task name  ", dlg_muted()),
            Span::styled(s.task.clone(), theme::on_dialog(theme::accent())),
        ]),
        Line::default(),
        Line::from(Span::styled("SELECT PROJECTS", dlg_strong())),
    ];
    let error_rows = if s.error.is_some() { 2 } else { 0 };
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(head.len() as u16),
            Constraint::Min(1),
            Constraint::Length(1 + error_rows),
        ])
        .split(body);
    frame.render_widget(Paragraph::new(head).style(dlg_text()), parts[0]);
    let name_w = (parts[1].width as usize / 2).clamp(10, 28);
    let items: Vec<ListItem> = s
        .items
        .iter()
        .map(|item| {
            let mark = if item.checked { "[✓]" } else { "[ ]" };
            let branch = match &item.prefix {
                Some(p) => format!("→ {p}-{}", s.number),
                None => "→ (no prefix configured)".to_string(),
            };
            let mark_style = if item.checked {
                theme::on_dialog(theme::ok())
            } else {
                dlg_muted()
            };
            ListItem::new(Line::from(vec![
                Span::styled(format!("{mark} "), mark_style),
                Span::styled(
                    format!("{:<name_w$}", truncate_chars(&item.name, name_w)),
                    dlg_text(),
                ),
                Span::styled(format!(" {branch}"), dlg_muted()),
            ]))
        })
        .collect();
    let mut state = ListState::default();
    state.select(Some(s.cursor.min(s.items.len().saturating_sub(1))));
    frame.render_stateful_widget(
        List::new(items)
            .style(dlg_text())
            .highlight_style(selected()),
        parts[1],
        &mut state,
    );
    let mut foot = vec![Line::from(Span::styled(
        format!(
            "Selected: {selected_count} project{}",
            if selected_count == 1 { "" } else { "s" }
        ),
        dlg_muted(),
    ))];
    if let Some(e) = &s.error {
        foot.push(Line::default());
        foot.push(error_line(e, parts[2].width as usize));
    }
    frame.render_widget(Paragraph::new(foot).style(dlg_text()), parts[2]);
    frame.render_widget(
        Paragraph::new(dialog_hints(
            &[
                ("Space", "toggle"),
                ("A", "all"),
                ("Enter", "create"),
                ("Esc", "cancel"),
            ],
            hints.width,
        )),
        hints,
    );
}

fn draw_confirm(frame: &mut Frame, c: &crate::tui::app::ConfirmState, area: Rect) {
    let width = area.width.saturating_sub(8).clamp(36, 100);
    // wrapped height: each line may take more than one row
    let rows: usize = c
        .lines
        .iter()
        .map(|l| theme::wrap_line(l, width.saturating_sub(4) as usize).len())
        .sum();
    let rect = theme::dialog_rect(area, width, rows as u16 + 5);
    let inner = overlay(frame, rect, &c.title);
    let (body, hints) = body_and_hints(inner);
    let lines: Vec<Line> = c.lines.iter().map(|l| Line::from(l.clone())).collect();
    frame.render_widget(
        Paragraph::new(lines)
            .style(dlg_text())
            .wrap(Wrap { trim: false }),
        body,
    );
    frame.render_widget(
        Paragraph::new(dialog_hints(
            &[("Enter", "continue"), ("Y", "yes"), ("Esc", "cancel")],
            hints.width,
        )),
        hints,
    );
}

/// First launch and `P`: where the main repositories and the task folders live, and the update
/// settings. The focused field is the highlighted one.
fn draw_paths(frame: &mut Frame, f: &crate::tui::app::PathsForm, area: Rect) {
    let title = if f.first_run {
        "Welcome to WORK"
    } else {
        "Directories and settings"
    };
    let width = area.width.saturating_sub(6).clamp(40, 96);
    let rect = theme::dialog_rect(area, width, 22);
    let inner = overlay(frame, rect, title);
    let (body, hints) = body_and_hints(inner);
    let w = body.width as usize;
    // Descriptions only when the dialog is tall enough; the fields themselves always fit.
    let roomy = body.height >= 17;
    let field_style = |focused: bool| {
        if focused {
            Style::default()
                .fg(theme::FG)
                .bg(theme::SELECT_BG)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme::FG).bg(theme::PANEL)
        }
    };
    let mut lines: Vec<Line> = Vec::new();
    if f.first_run {
        lines.push(Line::from(Span::styled(
            "Two folders are needed. Press Enter to accept the defaults.",
            dlg_text(),
        )));
        lines.push(Line::default());
    }
    let text_field =
        |lines: &mut Vec<Line<'static>>, i: usize, label: &str, desc: &str, value: &str| {
            let focused = f.field == i;
            let shown = format!("{value}{}", if focused { "▏" } else { "" });
            let marker = if focused { "▌" } else { " " };
            lines.push(Line::from(vec![
                Span::styled(format!("{marker} "), theme::on_dialog(theme::accent())),
                Span::styled(
                    label.to_string(),
                    if focused {
                        theme::on_dialog(theme::accent())
                    } else {
                        dlg_strong()
                    },
                ),
            ]));
            lines.push(Line::from(Span::styled(
                format!(
                    "  {:<w$}",
                    tail_chars(&shown, w.saturating_sub(4)),
                    w = w.saturating_sub(2)
                ),
                field_style(focused),
            )));
            if roomy {
                lines.push(Line::from(Span::styled(format!("  {desc}"), dlg_muted())));
                lines.push(Line::default());
            }
        };
    text_field(
        &mut lines,
        0,
        "Main repositories",
        "The permanent copy of each project; kept up to date, never edited.",
        &f.main_dir,
    );
    text_field(
        &mut lines,
        1,
        "Working directories",
        "Task folders are created here, as Git worktrees of the main repositories.",
        &f.working_dir,
    );
    let toggle = |i: usize, label: &str, on: bool, on_text: &str| {
        let focused = f.field == i;
        let marker = if focused { "▌" } else { " " };
        let (mark, style) = if on {
            ("[✓]", theme::on_dialog(theme::ok()))
        } else {
            ("[ ]", dlg_muted())
        };
        Line::from(vec![
            Span::styled(format!("{marker} "), theme::on_dialog(theme::accent())),
            Span::styled(
                format!("{label:<20}"),
                if focused {
                    theme::on_dialog(theme::accent())
                } else {
                    dlg_strong()
                },
            ),
            Span::styled(
                format!("{mark} {}", if on { on_text } else { "off" }),
                style,
            ),
        ])
    };
    lines.push(toggle(2, "Update on startup", f.auto_update, "on"));
    lines.push(toggle(3, "Offline mode", f.offline, "on (no network)"));
    let error_rows = if f.error.is_some() { 2 } else { 0 };
    let visible = (body.height as usize).saturating_sub(error_rows);
    lines.truncate(visible);
    if let Some(e) = &f.error {
        while lines.len() + 2 > body.height as usize && !lines.is_empty() {
            lines.pop();
        }
        lines.push(Line::default());
        lines.push(error_line(e, w));
    }
    frame.render_widget(Paragraph::new(lines).style(dlg_text()), body);
    frame.render_widget(
        Paragraph::new(dialog_hints(
            &[
                ("↑↓", "field"),
                ("Type", "edit"),
                ("Space", "toggle"),
                ("Enter", "save"),
                ("Esc", "cancel"),
            ],
            hints.width,
        )),
        hints,
    );
}

// ───────────────────────────── full screens ─────────────────────────────

/// The frame shared by every full screen: a title bar (name of the screen and a context note), a
/// bordered body and a footer of hints. Returns the body's inner area.
fn screen_frame(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    context: &str,
    hints: &[(&str, &str)],
) -> Rect {
    let footer = theme::footer(
        hints,
        &[],
        area.width as usize,
        if area.width >= 80 { 1 } else { 2 },
    );
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(footer.len() as u16),
        ])
        .split(area);
    let bar = theme::title_bar();
    let used = title.chars().count() + 8;
    let context = truncate_chars(context, (area.width as usize).saturating_sub(used + 2));
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                " WORK ",
                Style::default()
                    .fg(theme::BG)
                    .bg(theme::ACCENT)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("  {title} "), bar.add_modifier(Modifier::BOLD)),
            Span::styled(format!(" {context}"), bar.fg(theme::MUTED)),
        ]))
        .style(bar),
        rows[0],
    );
    let block = theme::panel("", true);
    let inner = block.inner(rows[1]);
    frame.render_widget(block, rows[1]);
    frame.render_widget(Paragraph::new(footer).style(theme::base()), rows[2]);
    // one column of padding inside the border
    Rect {
        x: inner.x + 1.min(inner.width / 2),
        y: inner.y,
        width: inner.width.saturating_sub(2),
        height: inner.height,
    }
}

fn draw_help(frame: &mut Frame, area: Rect) {
    let inner = screen_frame(
        frame,
        area,
        "Help",
        "keyboard shortcuts",
        &[("Any key", "close")],
    );
    let mut lines = vec![
        Line::from(Span::styled("SHORTCUTS", theme::accent())),
        Line::default(),
    ];
    for s in SHORTCUTS {
        let scope = if s.workspaces_only {
            "  (workspace tree)"
        } else {
            ""
        };
        lines.push(Line::from(vec![
            Span::styled(format!(" {:<6}", s.key), theme::key_chip()),
            Span::styled(format!("  {}{scope}", s.what), theme::text()),
        ]));
    }
    lines.push(Line::default());
    lines.push(Line::from(Span::styled(
        "Every Claude task is saved in <repository>/.work/history/ and listed under H.",
        theme::muted(),
    )));
    lines.push(Line::from(Span::styled(
        "Ship, Rebase and Workspace ask their questions in the terminal, then return here.",
        theme::muted(),
    )));
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::text())
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn draw_history(frame: &mut Frame, _app: &App, h: &crate::tui::app::HistoryState, area: Rect) {
    let scope = if h.only_current {
        "this repository"
    } else {
        "all repositories"
    };
    let inner = screen_frame(
        frame,
        area,
        "History",
        &format!("Claude tasks · {scope}"),
        &[
            ("↑↓", "move"),
            ("Enter", "open report"),
            ("Tab", "filter"),
            ("Esc", "back"),
        ],
    );
    if h.tasks.is_empty() {
        frame.render_widget(
            Paragraph::new(
                "No Claude tasks recorded yet.\n\nPress 2 on the main screen to run one.",
            )
            .style(theme::muted()),
            inner,
        );
        return;
    }
    let wide = inner.width >= 80;
    let summary_w = (inner.width as usize).saturating_sub(if wide { 62 } else { 40 });
    let items: Vec<ListItem> = h
        .tasks
        .iter()
        .map(|t| {
            let summary = t
                .summary_en
                .as_deref()
                .and_then(|s| s.lines().next())
                .unwrap_or(&t.prompt);
            let mut spans = vec![Span::styled(format!("#{:<4}", t.id), theme::muted())];
            if wide {
                spans.push(Span::styled(
                    format!(
                        "{} ",
                        truncate_chars(&t.started_at.replace('T', " ").replace('Z', ""), 16)
                    ),
                    theme::muted(),
                ));
            }
            spans.push(Span::styled(
                format!("{:<11}", t.status),
                status_style(&t.status),
            ));
            spans.push(Span::styled(format!("{:<8}", t.task_type), theme::muted()));
            if wide {
                spans.push(Span::styled(
                    format!("{:<16}", truncate_chars(&t.repo_name, 15)),
                    theme::strong(),
                ));
            }
            spans.push(Span::styled(
                truncate_chars(summary, summary_w.max(8)),
                theme::text(),
            ));
            ListItem::new(Line::from(spans))
        })
        .collect();
    let mut state = ListState::default();
    state.select(Some(h.cursor.min(h.tasks.len() - 1)));
    frame.render_stateful_widget(
        List::new(items)
            .style(theme::text())
            .highlight_style(selected())
            .highlight_symbol("▌"),
        inner,
        &mut state,
    );
}

fn draw_viewer(frame: &mut Frame, v: &crate::tui::app::ViewerState, area: Rect) {
    let inner = screen_frame(
        frame,
        area,
        "Viewer",
        &v.title,
        &[
            ("↑↓", "scroll"),
            ("PgUp/PgDn", "page"),
            ("Home/End", "top/bottom"),
            ("Esc", "back"),
        ],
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
    frame.render_widget(Paragraph::new(visible).style(theme::text()), inner);
}

fn draw_busy(frame: &mut Frame, app: &App, b: &crate::tui::app::BusyState, area: Rect) {
    let hints: &[(&str, &str)] = if b.cancelling {
        &[("Wait", "stopping")]
    } else {
        &[("Esc", "cancel")]
    };
    let inner = screen_frame(frame, area, &b.title, "running", hints);
    let secs = b.started.elapsed().as_secs();
    let spin = SPINNER[app.spinner % SPINNER.len()];
    let head = if b.cancelling {
        Line::from(vec![
            Span::styled(format!("{spin} "), theme::warn()),
            Span::styled(
                format!("stopping… {secs}s (the output so far is kept)"),
                theme::warn(),
            ),
        ])
    } else {
        Line::from(vec![
            Span::styled(format!("{spin} "), theme::accent()),
            Span::styled(format!("working… {secs}s"), theme::strong()),
            Span::styled("   Esc cancels", theme::muted()),
        ])
    };
    let mut lines = vec![head, Line::default()];
    let room = (inner.height as usize).saturating_sub(2);
    let skip = b.lines.len().saturating_sub(room);
    for l in b.lines.iter().skip(skip) {
        lines.push(Line::from(Span::styled(
            truncate_chars(l, inner.width as usize),
            theme::text(),
        )));
    }
    frame.render_widget(Paragraph::new(lines).style(theme::text()), inner);
}

fn draw_result(frame: &mut Frame, r: &crate::tui::app::ResultState, area: Rect) {
    let mut hints = vec![("Enter", "close"), ("↑↓", "scroll")];
    if r.report.is_some() {
        hints.insert(0, ("O", "open report"));
    }
    let inner = screen_frame(frame, area, &r.title, "result", &hints);
    let (mark, style) = if r.ok {
        ("✓ done", theme::ok())
    } else {
        ("✗ did not complete", theme::err())
    };
    let mut lines = vec![
        Line::from(Span::styled(mark, style.add_modifier(Modifier::BOLD))),
        Line::default(),
    ];
    let room = (inner.height as usize).saturating_sub(2);
    let scroll = r.scroll.min(r.lines.len().saturating_sub(room));
    for l in r.lines.iter().skip(scroll).take(room) {
        lines.push(Line::from(Span::styled(
            truncate_chars(l, inner.width as usize),
            theme::text(),
        )));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::text())
            .alignment(Alignment::Left),
        inner,
    );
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
        assert!(draw(&a, 100, 30).contains("continue"));
        a.screen = Screen::Paths(PathsForm {
            main_dir: "/a".into(),
            working_dir: "/b".into(),
            auto_update: true,
            offline: false,
            field: 0,
            first_run: true,
            error: None,
        });
        assert!(draw(&a, 100, 30).contains("Welcome to WORK"));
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

    /// Every screen of the app, built from the same fixtures as the tests above.
    fn every_screen() -> Vec<(&'static str, App)> {
        use crate::tui::app::{
            ConfirmAction, ConfirmState, HistoryState, InputKind, InputState, JobSpec, PathsForm,
            ResultState, SelectItem, SelectState, ViewerState,
        };
        let mut out = Vec::new();
        let mut push = |name, f: &dyn Fn(&mut App)| {
            let mut a = app();
            f(&mut a);
            out.push((name, a));
        };
        push("main", &|_| {});
        push("workspaces", &|a| a.mode = Mode::Workspaces);
        push("picker", &|a| a.screen = Screen::Picker { cursor: 0 });
        push("input", &|a| {
            a.screen = Screen::Input(InputState {
                kind: InputKind::AgentPrompt,
                title: "Run Claude".into(),
                hint: "What should Claude do?".into(),
                text: "word ".repeat(80),
                multiline: true,
                error: Some("Type something first.".into()),
            })
        });
        push("select", &|a| {
            a.screen = Screen::Select(SelectState {
                task: "fdz-71".into(),
                number: "71".into(),
                items: (0..6)
                    .map(|i| SelectItem {
                        repo_id: i,
                        name: format!("project-{i}"),
                        prefix: Some("fdz".into()),
                        checked: i % 2 == 0,
                    })
                    .collect(),
                cursor: 1,
                error: Some("Select at least one project.".into()),
            })
        });
        push("confirm", &|a| {
            a.screen = Screen::Confirm(ConfirmState {
                title: "Claude Project Setup".into(),
                lines: vec!["Claude will prepare this repository. ".repeat(6); 3],
                action: ConfirmAction::Job(JobSpec::Setup),
            })
        });
        push("paths", &|a| {
            a.screen = Screen::Paths(PathsForm {
                main_dir: "C:/Users/someone/a/very/long/path/to/main/repositories".repeat(2),
                working_dir: "/b".into(),
                auto_update: true,
                offline: false,
                field: 0,
                first_run: true,
                error: Some("The working directory cannot be inside a main repository.".into()),
            })
        });
        push("help", &|a| a.screen = Screen::Help);
        push("history", &|a| {
            a.screen = Screen::History(HistoryState {
                tasks: vec![],
                cursor: 0,
                only_current: true,
            })
        });
        push("viewer", &|a| {
            a.screen = Screen::Viewer(ViewerState {
                title: "report.md".into(),
                lines: vec!["line of the report ".repeat(30); 50],
                scroll: 3,
                max_scroll: std::cell::Cell::new(0),
                from_history: true,
            })
        });
        push("busy", &|a| {
            a.start_busy("Claude task");
            a.push_busy_line("Task #1".into());
        });
        push("result", &|a| {
            a.screen = Screen::Result(ResultState {
                title: "Ship".into(),
                ok: true,
                lines: (0..40).map(|i| format!("line {i}")).collect(),
                scroll: 2,
                report: Some("r.md".into()),
            })
        });
        out
    }

    fn buffer(a: &App, w: u16, h: u16) -> ratatui::buffer::Buffer {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| render(f, a)).unwrap();
        terminal.backend().buffer().clone()
    }

    #[test]
    fn every_screen_is_opaque_and_survives_every_size() {
        for (name, a) in every_screen() {
            for (w, h) in [
                (200, 60),
                (120, 40),
                (100, 30),
                (80, 24),
                (60, 20),
                (50, 14),
                (40, 10),
                (30, 8),
                (29, 8),
                (20, 5),
                (1, 1),
            ] {
                let buf = buffer(&a, w, h);
                for y in 0..h {
                    for x in 0..w {
                        let bg = buf[(x, y)].bg;
                        assert!(
                            bg != ratatui::style::Color::Reset,
                            "{name} {w}x{h}: transparent cell at {x},{y}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_footer_never_cuts_a_shortcut_and_always_keeps_help_and_quit() {
        let a = app();
        for (w, h) in [
            (200, 40),
            (120, 30),
            (100, 30),
            (80, 24),
            (60, 20),
            (40, 12),
            (30, 8),
        ] {
            let s = draw(&a, w, h);
            let last_rows: Vec<&str> = s.lines().rev().take(3).collect();
            let footer = last_rows.join("\n");
            assert!(footer.contains("quit"), "{w}x{h}: no quit in\n{footer}");
            assert!(footer.contains("help"), "{w}x{h}: no help in\n{footer}");
            // a clipped hint would end the line in the middle of a word; the packer drops whole hints
            for row in last_rows {
                let trimmed = row.trim_end();
                assert!(
                    !trimmed.ends_with(" Es")
                        && !trimmed.ends_with(" qui")
                        && !trimmed.ends_with(" he"),
                    "{w}x{h}: clipped footer {trimmed:?}"
                );
            }
        }
    }

    #[test]
    fn dialogs_stay_inside_small_terminals_and_keep_their_hints() {
        for (name, a) in every_screen() {
            if !matches!(name, "picker" | "input" | "select" | "confirm" | "paths") {
                continue;
            }
            for (w, h) in [(80, 24), (50, 14), (40, 10), (30, 8)] {
                let s = draw(&a, w, h);
                assert!(s.contains("Esc"), "{name} {w}x{h}: lost the way out\n{s}");
            }
        }
    }

    #[test]
    fn the_first_launch_dialog_names_both_directories_and_shows_the_error() {
        let (_, a) = every_screen()
            .into_iter()
            .find(|(n, _)| *n == "paths")
            .unwrap();
        for (w, h) in [(100, 30), (80, 24)] {
            let s = draw(&a, w, h);
            for needle in [
                "Welcome to WORK",
                "Main repositories",
                "Working directories",
                "Update on startup",
                "cannot be inside",
                "save",
            ] {
                assert!(s.contains(needle), "{w}x{h}: missing {needle:?}\n{s}");
            }
        }
    }
}
