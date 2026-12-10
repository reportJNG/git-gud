//! Drawing the TUI: `render(frame, &App)` and nothing else.
//!
//! Responsibility: turn the [`App`] state into ratatui widgets. It reads state and never changes
//! it (apart from the viewer's scroll bound, a `Cell` that only the drawing code can know). The main
//! screen is deliberately plain: a header line, the tree on the left, Git status or workspace details
//! on the right and a shortcut legend at the bottom — no cards, no statistics.
//!
//! Layout is computed from the frame size on every draw, so a terminal resize needs nothing but a
//! redraw. Everything is truncated or wrapped to fit; no widget assumes a minimum size (a very small
//! terminal shows a one-line hint instead).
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
use crate::ui::truncate_chars;

const SPINNER: [&str; 8] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"];

fn dim() -> Style {
    Style::default().add_modifier(Modifier::DIM)
}

fn bold() -> Style {
    Style::default().add_modifier(Modifier::BOLD)
}

fn selected() -> Style {
    Style::default().add_modifier(Modifier::REVERSED)
}

/// Colour of a status word (`completed`, `failed`, ...).
fn status_style(status: &str) -> Style {
    match status {
        "completed" | "ok" | "updated" | "cloned" => Style::default().fg(Color::Green),
        "failed" => Style::default().fg(Color::Red),
        "incomplete" | "interrupted" | "skipped" | "running" => Style::default().fg(Color::Yellow),
        _ => dim(),
    }
}

/// A rectangle of the given size centred in `area` (shrunk to fit).
fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let w = width.min(area.width);
    let h = height.min(area.height);
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    }
}

/// Wrap `text` to `width` columns by characters (no word logic: reports contain code and paths).
fn wrap_line(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![String::new()];
    }
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return vec![String::new()];
    }
    chars.chunks(width).map(|c| c.iter().collect()).collect()
}

/// Draw the whole UI.
pub fn render(frame: &mut Frame, app: &App) {
    let area = frame.area();
    if area.width < 30 || area.height < 8 {
        frame.render_widget(
            Paragraph::new("Terminal too small: enlarge the window (Q quits)."),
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

fn draw_main(frame: &mut Frame, app: &App, area: Rect) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(3),
        ])
        .split(area);
    frame.render_widget(Paragraph::new(header_line(app)), rows[0]);
    let notice = app
        .notice
        .clone()
        .or_else(|| app.startup_note.clone())
        .unwrap_or_default();
    frame.render_widget(
        Paragraph::new(Span::styled(
            truncate_chars(&notice, area.width as usize),
            dim(),
        )),
        rows[1],
    );

    let panes = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
        .split(rows[2]);
    match app.mode {
        Mode::Files => {
            draw_tree(frame, app, panes[0]);
            draw_status(frame, app, panes[1]);
        }
        Mode::Workspaces => {
            draw_workspaces(frame, app, panes[0]);
            draw_workspace_detail(frame, app, panes[1]);
        }
    }
    frame.render_widget(
        Paragraph::new(legend(app, area.width as usize)).style(dim()),
        rows[3],
    );
}

fn header_line(app: &App) -> Line<'static> {
    let mut spans = vec![Span::styled(
        " work ",
        Style::default().add_modifier(Modifier::REVERSED),
    )];
    match app.repo() {
        Some(repo) => {
            spans.push(Span::styled(format!(" {} ", repo.name), bold()));
            if let Some(branch) = &app.view.branch {
                spans.push(Span::raw(format!("· {branch} ")));
            }
            if app.view.ahead > 0 || app.view.behind > 0 {
                spans.push(Span::styled(
                    format!("↑{} ↓{} ", app.view.ahead, app.view.behind),
                    dim(),
                ));
            }
            let changes = app.view.changes.len();
            if changes > 0 {
                spans.push(Span::styled(
                    format!("· {changes} changed "),
                    Style::default().fg(Color::Yellow),
                ));
            } else if app.view.error.is_none() {
                spans.push(Span::styled("· clean ", Style::default().fg(Color::Green)));
            }
            match app.view.sync {
                Some(SyncStatus::NeedsSync) => spans.push(Span::styled(
                    "· dependencies changed: press 6 ",
                    Style::default().fg(Color::Yellow),
                )),
                Some(SyncStatus::NeverPrepared) => {
                    spans.push(Span::styled("· not prepared: press 5 ", dim()))
                }
                _ => {}
            }
        }
        None => spans.push(Span::styled(
            " no repository registered: press A ",
            Style::default().fg(Color::Yellow),
        )),
    }
    let (current, old) = app.ws_counts();
    spans.push(Span::styled(
        format!("· workspaces {current} current / {old} old"),
        dim(),
    ));
    Line::from(spans)
}

/// The shortcut legend: up to two lines of context-sensitive shortcuts, then a fixed last line
/// that always keeps help and quit visible, however narrow the terminal is.
fn legend(app: &App, width: usize) -> Vec<Line<'static>> {
    let mode_is_ws = app.mode == Mode::Workspaces;
    let items: Vec<&str> = SHORTCUTS
        .iter()
        .filter(|s| !s.workspaces_only || mode_is_ws)
        .filter(|s| !matches!(s.key, "?" | "Q" | "Esc"))
        .map(|s| s.short)
        .collect();
    let mut lines = vec![String::new()];
    for item in items {
        let current = lines.last_mut().expect("one line exists");
        if !current.is_empty()
            && current.chars().count() + item.chars().count() + 5 > width.saturating_sub(1)
        {
            lines.push(item.to_string());
        } else {
            if !current.is_empty() {
                current.push_str("  ·  ");
            }
            current.push_str(item);
        }
    }
    let mut out: Vec<Line<'static>> = lines
        .into_iter()
        .take(2)
        .map(|l| Line::from(truncate_chars(&l, width)))
        .collect();
    out.push(Line::from(Span::styled(
        truncate_chars("? help  ·  Esc back  ·  Q quit", width),
        bold(),
    )));
    out
}

fn draw_tree(frame: &mut Frame, app: &App, area: Rect) {
    let title = app
        .repo()
        .map(|r| format!(" {} ", r.name))
        .unwrap_or_else(|| " files ".to_string());
    let block = Block::default().borders(Borders::ALL).title(title);
    let changed: std::collections::HashMap<&str, &str> = app
        .view
        .changes
        .iter()
        .map(|(l, p)| (p.as_str(), l.as_str()))
        .collect();
    let root = app.tree.root.clone();
    let items: Vec<ListItem> = app
        .tree
        .nodes
        .iter()
        .map(|n| {
            let indent = "  ".repeat(n.depth);
            let marker = if n.filler {
                " "
            } else if n.is_dir {
                if n.expanded {
                    "▾"
                } else {
                    "▸"
                }
            } else {
                " "
            };
            let rel = n
                .path
                .strip_prefix(&root)
                .unwrap_or(&n.path)
                .to_string_lossy()
                .replace('\\', "/");
            let status = if n.is_dir {
                let prefix = format!("{rel}/");
                app.view
                    .changes
                    .iter()
                    .any(|(_, p)| p.starts_with(&prefix))
                    .then_some("•")
            } else {
                changed.get(rel.as_str()).copied()
            };
            let mut spans = vec![Span::raw(format!(
                "{indent}{marker} {}{}",
                n.name,
                if n.is_dir { "/" } else { "" }
            ))];
            if let Some(s) = status {
                spans.push(Span::styled(
                    format!("  {}", s.trim()),
                    Style::default().fg(Color::Yellow),
                ));
            }
            ListItem::new(Line::from(spans))
        })
        .collect();
    let mut state = ListState::default();
    state.select(if app.tree.nodes.is_empty() {
        None
    } else {
        Some(app.tree.selected)
    });
    frame.render_stateful_widget(
        List::new(items).block(block).highlight_style(selected()),
        area,
        &mut state,
    );
}

fn draw_status(frame: &mut Frame, app: &App, area: Rect) {
    let mut lines: Vec<Line> = Vec::new();
    if let Some(err) = &app.view.error {
        lines.push(Line::from(Span::styled(
            truncate_chars(err, area.width as usize),
            Style::default().fg(Color::Red),
        )));
    }
    lines.push(Line::from(Span::styled("GIT STATUS", bold())));
    match (&app.view.branch, app.view.changes.is_empty()) {
        (Some(b), true) => lines.push(Line::from(format!("{b}  — working tree clean"))),
        (Some(b), false) => lines.push(Line::from(format!(
            "{b}  — {} changed",
            app.view.changes.len()
        ))),
        (None, _) => lines.push(Line::from("detached HEAD or not a Git repository")),
    }
    if let Some(up) = &app.view.upstream {
        lines.push(Line::from(Span::styled(
            format!("tracks {up}  ↑{} ↓{}", app.view.ahead, app.view.behind),
            dim(),
        )));
    }
    let room = (area.height as usize).saturating_sub(10).max(3);
    for (label, path) in app.view.changes.iter().take(room) {
        lines.push(Line::from(vec![
            Span::styled(
                format!("{:<3}", label.trim()),
                Style::default().fg(Color::Yellow),
            ),
            Span::raw(truncate_chars(path, area.width as usize - 6)),
        ]));
    }
    if app.view.changes.len() > room {
        lines.push(Line::from(Span::styled(
            format!("… {} more", app.view.changes.len() - room),
            dim(),
        )));
    }
    lines.push(Line::default());
    lines.push(Line::from(Span::styled(
        "RECENT CLAUDE TASKS (H: all)",
        bold(),
    )));
    if app.tasks.is_empty() {
        lines.push(Line::from(Span::styled("none yet", dim())));
    }
    for t in app.tasks.iter().take(4) {
        lines.push(Line::from(vec![
            Span::styled(format!("{:<11}", t.status), status_style(&t.status)),
            Span::raw(format!("{:<8}", t.task_type)),
            Span::styled(
                truncate_chars(
                    t.summary_en
                        .as_deref()
                        .and_then(|s| s.lines().next())
                        .unwrap_or(&t.prompt),
                    (area.width as usize).saturating_sub(24),
                ),
                dim(),
            ),
        ]));
    }
    frame.render_widget(
        Paragraph::new(lines).block(Block::default().borders(Borders::ALL)),
        area,
    );
}

fn draw_workspaces(frame: &mut Frame, app: &App, area: Rect) {
    let (current, old) = app.ws_counts();
    let rows = app.ws_rows();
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
                    "▸"
                } else {
                    "▾"
                };
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{arrow} {name}"), bold()),
                    Span::styled(format!("  {count}"), dim()),
                ]))
            }
            WsRow::Workspace(i) => {
                let ws = &app.workspaces[*i];
                let arrow = if app.expanded_ws.contains(&ws.id) {
                    "▾"
                } else {
                    "▸"
                };
                let n = ws.repos.len();
                ListItem::new(Line::from(vec![
                    Span::raw(format!("  {arrow} {}", ws.name)),
                    Span::styled(
                        format!("   {n} project{}", if n == 1 { "" } else { "s" }),
                        dim(),
                    ),
                ]))
            }
            WsRow::Repo(w, r) => {
                let repo = &app.workspaces[*w].repos[*r];
                ListItem::new(Line::from(vec![
                    Span::raw(format!("      {}", repo.project_name)),
                    Span::styled(format!("  {}", repo.branch), dim()),
                ]))
            }
        })
        .collect();
    let mut state = ListState::default();
    state.select(if rows.is_empty() {
        None
    } else {
        Some(app.ws_cursor.min(rows.len() - 1))
    });
    let block = Block::default().borders(Borders::ALL).title(" workspaces ");
    frame.render_stateful_widget(
        List::new(items).block(block).highlight_style(selected()),
        area,
        &mut state,
    );
}

fn draw_workspace_detail(frame: &mut Frame, app: &App, area: Rect) {
    let mut lines: Vec<Line> = Vec::new();
    match app.selected_workspace() {
        None => {
            lines.push(Line::from(Span::styled("No workspace selected.", dim())));
            lines.push(Line::default());
            lines.push(Line::from(
                "N creates a task: one directory, several repositories,",
            ));
            lines.push(Line::from(
                "matching branches generated from each project's prefix.",
            ));
        }
        Some(ws) => {
            lines.push(Line::from(Span::styled(ws.name.clone(), bold())));
            lines.push(Line::from(Span::styled(
                truncate_chars(&ws.path, area.width as usize - 4),
                dim(),
            )));
            lines.push(Line::from(format!(
                "{}  ·  created {}",
                ws.status.as_str(),
                ws.created_at
            )));
            lines.push(Line::default());
            for r in &ws.repos {
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("{:<18}", truncate_chars(&r.project_name, 18)),
                        bold(),
                    ),
                    Span::raw(r.branch.clone()),
                ]));
                lines.push(Line::from(Span::styled(
                    format!("  {}", truncate_chars(&r.path, area.width as usize - 6)),
                    dim(),
                )));
            }
        }
    }
    frame.render_widget(
        Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" details ")),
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
            "GIT STATUS",
            "src/lib.rs",
            "1 ship",
            "2 claude",
            "3 rebase",
            "Q quit",
            "H history",
            "? help",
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
            "M move current/old",
            "D remove",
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
