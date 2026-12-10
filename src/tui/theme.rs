//! The TUI design system: palette, styles, panels and the pure layout helpers every screen shares.
//!
//! Responsibility: one place that says what the interface looks like. `view.rs` never writes a
//! `Color` or a bare `Modifier`; it asks this module. All colours are explicit RGB with an explicit
//! background, so the interface is opaque and readable whatever palette the terminal itself uses
//! (the DIM attribute is not used: terminals render it inconsistently). Layout decisions that depend
//! only on the terminal size ([`classify`], [`dialog_rect`], [`pack_hints`]) are pure and unit-tested.
//!
//! Callers: `tui::view`. See `docs/plan/18-claude-tui-upgrade.md` (TUI section).

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders};

use crate::ui::truncate_chars;

// ───────────────────────────── palette ─────────────────────────────

/// Application background (behind everything).
pub const BG: Color = Color::Rgb(13, 17, 23);
/// Panel background, one step lighter than [`BG`].
pub const PANEL: Color = Color::Rgb(22, 27, 34);
/// Dialog background, lighter again so overlays stand out from the screen they cover.
pub const ELEVATED: Color = Color::Rgb(33, 38, 45);
/// Unfocused border.
pub const BORDER: Color = Color::Rgb(68, 76, 86);
/// Primary text.
pub const FG: Color = Color::Rgb(230, 237, 243);
/// Secondary text (paths, hints, labels).
pub const MUTED: Color = Color::Rgb(139, 148, 158);
/// Accent: focus, keys, identity.
pub const ACCENT: Color = Color::Rgb(88, 166, 255);
/// Row selection background.
pub const SELECT_BG: Color = Color::Rgb(31, 58, 95);
pub const OK: Color = Color::Rgb(63, 185, 80);
pub const WARN: Color = Color::Rgb(227, 179, 65);
pub const ERR: Color = Color::Rgb(255, 123, 114);

/// Marks used in lists (all in the Windows console font as well as Linux terminals).
pub const OPEN: &str = "▾";
pub const CLOSED: &str = "▸";
pub const DOT: &str = "●";
pub const SEP: &str = " · ";
/// Spinner frames: plain ASCII, so it draws everywhere.
pub const SPINNER: [&str; 4] = ["|", "/", "-", "\\"];

// ───────────────────────────── styles ─────────────────────────────

/// Style of the whole screen; applied first so no cell is ever left to the terminal's own colours.
pub fn base() -> Style {
    Style::default().fg(FG).bg(BG)
}

/// Normal text on a panel.
pub fn text() -> Style {
    Style::default().fg(FG).bg(PANEL)
}

pub fn strong() -> Style {
    text().add_modifier(Modifier::BOLD)
}

pub fn muted() -> Style {
    Style::default().fg(MUTED).bg(PANEL)
}

pub fn accent() -> Style {
    Style::default()
        .fg(ACCENT)
        .bg(PANEL)
        .add_modifier(Modifier::BOLD)
}

pub fn ok() -> Style {
    Style::default().fg(OK).bg(PANEL)
}

pub fn warn() -> Style {
    Style::default().fg(WARN).bg(PANEL)
}

pub fn err() -> Style {
    Style::default()
        .fg(ERR)
        .bg(PANEL)
        .add_modifier(Modifier::BOLD)
}

/// The selected row of a list.
pub fn selected() -> Style {
    Style::default()
        .fg(FG)
        .bg(SELECT_BG)
        .add_modifier(Modifier::BOLD)
}

/// A shortcut key in a hint line.
pub fn key_chip() -> Style {
    Style::default()
        .fg(BG)
        .bg(ACCENT)
        .add_modifier(Modifier::BOLD)
}

/// The label after a key chip, on the application background.
pub fn hint_label() -> Style {
    Style::default().fg(MUTED).bg(BG)
}

/// The title bar at the top of every screen.
pub fn title_bar() -> Style {
    Style::default().fg(FG).bg(ELEVATED)
}

/// Same style, with the dialog background (for text inside overlays).
pub fn on_dialog(style: Style) -> Style {
    style.bg(ELEVATED)
}

/// Colour of a status word (`completed`, `failed`, ...).
pub fn status_style(status: &str) -> Style {
    match status {
        "completed" | "ok" | "updated" | "cloned" => ok(),
        "failed" => err(),
        "incomplete" | "interrupted" | "skipped" | "running" => warn(),
        _ => muted(),
    }
}

/// A bordered panel with a solid background. A focused panel gets the accent border.
pub fn panel(title: &str, focused: bool) -> Block<'static> {
    let border = if focused { ACCENT } else { BORDER };
    let title_style = if focused { accent() } else { strong() };
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border).bg(PANEL))
        .style(text());
    if !title.is_empty() {
        block = block.title(Span::styled(format!(" {title} "), title_style));
    }
    block
}

/// A dialog frame: accent border and the elevated background.
pub fn dialog(title: &str) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(ACCENT).bg(ELEVATED))
        .style(Style::default().fg(FG).bg(ELEVATED))
        .title(Span::styled(format!(" {title} "), accent().bg(ELEVATED)))
}

// ───────────────────────────── layout ─────────────────────────────

/// How much room the terminal gives us; every screen adapts to this instead of to raw numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeClass {
    /// Too small to draw anything useful: show a one-line hint.
    TooSmall,
    /// Narrow or short: one pane at a time, one footer line.
    Compact,
    /// Two panes side by side.
    Normal,
    /// Roomy: two panes, wider margins.
    Wide,
}

/// Smallest width and height that draw a usable screen.
pub const MIN_WIDTH: u16 = 30;
pub const MIN_HEIGHT: u16 = 8;

/// Classify a terminal size.
pub fn classify(width: u16, height: u16) -> SizeClass {
    if width < MIN_WIDTH || height < MIN_HEIGHT {
        SizeClass::TooSmall
    } else if width < 80 || height < 20 {
        SizeClass::Compact
    } else if width < 130 {
        SizeClass::Normal
    } else {
        SizeClass::Wide
    }
}

/// A rectangle of at most `width` x `height`, centred in `area` and always inside it. A dialog never
/// touches the outermost row/column when the area leaves room for a margin.
pub fn dialog_rect(area: Rect, width: u16, height: u16) -> Rect {
    let max_w = if area.width > 4 {
        area.width - 2
    } else {
        area.width
    };
    let max_h = if area.height > 4 {
        area.height - 2
    } else {
        area.height
    };
    let w = width.min(max_w);
    let h = height.min(max_h);
    Rect {
        x: area.x + (area.width - w) / 2,
        y: area.y + (area.height - h) / 2,
        width: w,
        height: h,
    }
}

/// Wrap `text` to `width` columns by characters (no word logic: reports contain code and paths).
pub fn wrap_line(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![String::new()];
    }
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return vec![String::new()];
    }
    chars.chunks(width).map(|c| c.iter().collect()).collect()
}

/// Split a legend entry like `"1 ship"` into its key (`"1"`) and label (`"ship"`).
pub fn split_hint(short: &str) -> (&str, &str) {
    short.split_once(' ').unwrap_or((short, ""))
}

/// Width of one rendered hint: ` key ` chip + space + label + two spaces of gap.
fn hint_width(key: &str, label: &str) -> usize {
    key.chars().count() + 2 + 1 + label.chars().count() + 2
}

/// Pack `(key, label)` hints into lines no wider than `width`, at most `max_lines` of them. `pinned`
/// hints (help, quit) are always kept: they go on the last line, which is started if they do not fit
/// after the ordinary hints. Ordinary hints that do not fit are dropped (the help screen lists all).
pub fn pack_hints<'a>(
    hints: &[(&'a str, &'a str)],
    pinned: &[(&'a str, &'a str)],
    width: usize,
    max_lines: usize,
) -> Vec<Vec<(&'a str, &'a str)>> {
    let max_lines = max_lines.max(1);
    let pinned_w: usize = pinned.iter().map(|(k, l)| hint_width(k, l)).sum();
    // Lines available to ordinary hints; the last line is shared with the pinned ones when they fit.
    let mut lines: Vec<Vec<(&str, &str)>> = vec![Vec::new()];
    let mut used = 0usize;
    for &(k, l) in hints {
        let w = hint_width(k, l);
        let last_line = lines.len() == max_lines;
        let limit = if last_line {
            width.saturating_sub(pinned_w)
        } else {
            width
        };
        if used + w > limit {
            if last_line {
                continue;
            }
            lines.push(Vec::new());
            used = 0;
            let limit = if lines.len() == max_lines {
                width.saturating_sub(pinned_w)
            } else {
                width
            };
            if w > limit {
                continue;
            }
        }
        used += w;
        lines.last_mut().expect("one line exists").push((k, l));
    }
    // The pinned hints share the last line when they fit; otherwise they start a new line, or, when
    // no line is left, push the last ordinary hints out.
    if used + pinned_w > width {
        if lines.len() < max_lines {
            lines.push(Vec::new());
        } else {
            let last = lines.last_mut().expect("one line exists");
            while used + pinned_w > width && !last.is_empty() {
                let (k, l) = last.pop().expect("not empty");
                used -= hint_width(k, l);
            }
        }
    }
    lines
        .last_mut()
        .expect("one line exists")
        .extend_from_slice(pinned);
    lines.retain(|l| !l.is_empty());
    lines
}

/// Render packed hints as styled lines: accent key chips and muted labels on the app background.
pub fn hint_lines(packed: Vec<Vec<(&str, &str)>>, width: usize) -> Vec<Line<'static>> {
    packed
        .into_iter()
        .map(|line| {
            let mut spans: Vec<Span<'static>> = Vec::new();
            for (k, l) in line {
                spans.push(Span::styled(format!(" {k} "), key_chip()));
                spans.push(Span::styled(
                    format!(" {}  ", truncate_chars(l, width.saturating_sub(6))),
                    hint_label(),
                ));
            }
            Line::from(spans).style(base())
        })
        .collect()
}

/// A footer of hints for a screen: packs, then renders.
pub fn footer(
    hints: &[(&str, &str)],
    pinned: &[(&str, &str)],
    width: usize,
    max_lines: usize,
) -> Vec<Line<'static>> {
    hint_lines(pack_hints(hints, pinned, width, max_lines), width)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_classes() {
        assert_eq!(classify(29, 30), SizeClass::TooSmall);
        assert_eq!(classify(100, 7), SizeClass::TooSmall);
        assert_eq!(classify(60, 30), SizeClass::Compact);
        assert_eq!(classify(100, 19), SizeClass::Compact);
        assert_eq!(classify(100, 30), SizeClass::Normal);
        assert_eq!(classify(160, 50), SizeClass::Wide);
    }

    #[test]
    fn a_dialog_always_fits_inside_the_area() {
        for (w, h) in [(120, 40), (80, 24), (40, 10), (30, 8), (5, 3), (1, 1)] {
            let area = Rect::new(0, 0, w, h);
            let r = dialog_rect(area, 100, 30);
            assert!(r.x + r.width <= w && r.y + r.height <= h, "{w}x{h}: {r:?}");
        }
        let r = dialog_rect(Rect::new(0, 0, 100, 30), 60, 10);
        assert_eq!((r.x, r.y, r.width, r.height), (20, 10, 60, 10));
    }

    #[test]
    fn hints_never_exceed_the_width_and_keep_the_pinned_ones() {
        let hints = [
            ("1", "ship"),
            ("2", "claude"),
            ("3", "rebase"),
            ("4", "workspace"),
            ("5", "setup"),
            ("6", "sync"),
            ("N", "new task"),
            ("H", "history"),
        ];
        let pinned = [("?", "help"), ("Q", "quit")];
        for width in [30usize, 40, 60, 80, 120, 200] {
            for max_lines in 1..=3 {
                let packed = pack_hints(&hints, &pinned, width, max_lines);
                assert!(packed.len() <= max_lines, "{width}/{max_lines}");
                for line in &packed {
                    let w: usize = line.iter().map(|(k, l)| hint_width(k, l)).sum();
                    // the trailing gap of the last hint may overhang by two spaces
                    assert!(w <= width + 2, "{width}/{max_lines}: {w}");
                }
                let flat: Vec<_> = packed.iter().flatten().collect();
                assert!(flat.contains(&&("?", "help")), "{width}/{max_lines}");
                assert!(flat.contains(&&("Q", "quit")), "{width}/{max_lines}");
            }
        }
        // plenty of room: nothing is dropped and everything is on one line
        let packed = pack_hints(&hints, &pinned, 200, 3);
        assert_eq!(packed.len(), 1);
        assert_eq!(packed[0].len(), hints.len() + pinned.len());
    }

    #[test]
    fn hints_split_into_key_and_label() {
        assert_eq!(split_hint("1 ship"), ("1", "ship"));
        assert_eq!(split_hint("↑↓ move"), ("↑↓", "move"));
        assert_eq!(split_hint("Q"), ("Q", ""));
    }

    #[test]
    fn wrapping_is_by_characters() {
        assert_eq!(wrap_line("abcdef", 4), ["abcd", "ef"]);
        assert_eq!(wrap_line("", 4), [""]);
        assert_eq!(wrap_line("é日本語", 2), ["é日", "本語"]);
    }
}
