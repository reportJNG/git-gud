//! Clipboard copy with an honest result.
//!
//! Responsibility: copy the cleaned Agy response to the system clipboard and say truthfully
//! whether that worked. Windows uses the native clipboard (`arboard`). Linux uses the helper tools
//! people already have — `wl-copy` on Wayland, `xclip` / `xsel` on X11 — because on Linux the
//! clipboard belongs to a running process, and those helpers keep serving it after WORK exits.
//! Nothing is ever pasted anywhere, and a missing helper is reported, never hidden.
//!
//! Called only by `worker.rs`, after a run ends `completed` or `incomplete`; failed and interrupted
//! runs are never copied. A copy problem is reported but never turns a finished task into a failure,
//! and "Copied" is only ever claimed for a copy that actually succeeded. `strip_ansi` is also used by
//! the worker to sanitise everything it shows or logs. Design: `docs/plan/05-agy-runner.md`.

/// Outcome of a copy attempt. The caller reports it verbatim, so the text must be truthful.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyResult {
    /// Copied; carries the mechanism that was used.
    Copied(String),
    /// Not copied; carries the reason and what the user can do.
    Unavailable(String),
}

/// Remove terminal escape sequences and control characters (CR is dropped, so CRLF becomes LF),
/// keeping text, tabs and newlines.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                // CSI: ESC [ ... final byte in '@'..='~'
                Some('[') => {
                    for n in chars.by_ref() {
                        if ('@'..='~').contains(&n) {
                            break;
                        }
                    }
                }
                // OSC: ESC ] ... BEL  or  ESC \
                Some(']') => {
                    while let Some(n) = chars.next() {
                        if n == '\u{7}' {
                            break;
                        }
                        if n == '\u{1b}' {
                            chars.next();
                            break;
                        }
                    }
                }
                // nF escape sequence: ESC <intermediate 0x20..=0x2F>* <final 0x30..=0x7E> (e.g. ESC ( B)
                Some(' '..='/') => {
                    while matches!(chars.peek(), Some(' '..='/')) {
                        chars.next();
                    }
                    if matches!(chars.peek(), Some('0'..='~')) {
                        chars.next();
                    }
                }
                // any other two-character escape is dropped
                _ => {}
            },
            '\r' => {}
            c if c.is_control() && c != '\n' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

/// What gets copied: escape-free text without trailing whitespace.
pub fn clean_text(raw: &str) -> String {
    strip_ansi(raw).trim_end().to_string()
}

/// Helper programs and their arguments to try, in order (Wayland first when a Wayland session is
/// running). Each helper reads the text from stdin.
pub fn helper_candidates(wayland: bool) -> Vec<(&'static str, &'static [&'static str])> {
    let wl: (&str, &[&str]) = ("wl-copy", &[]);
    let xclip: (&str, &[&str]) = ("xclip", &["-selection", "clipboard", "-in"]);
    let xsel: (&str, &[&str]) = ("xsel", &["--clipboard", "--input"]);
    if wayland {
        vec![wl, xclip, xsel]
    } else {
        vec![xclip, xsel, wl]
    }
}

/// Copy `text` to the Windows clipboard through `arboard`. Never panics; failure is `Unavailable`.
#[cfg(windows)]
pub fn copy(text: &str) -> CopyResult {
    match arboard::Clipboard::new().and_then(|mut clipboard| clipboard.set_text(text.to_string())) {
        Ok(()) => CopyResult::Copied("the Windows clipboard".to_string()),
        Err(e) => CopyResult::Unavailable(format!(
            "the Windows clipboard could not be used ({e}); the response is saved in the session folder"
        )),
    }
}

/// Copy `text` with the first working helper from `helper_candidates`. Helpers that are not
/// installed are skipped silently; if none exists, or every installed one fails, the result is
/// `Unavailable` with an actionable reason.
#[cfg(unix)]
pub fn copy(text: &str) -> CopyResult {
    let wayland = std::env::var_os("WAYLAND_DISPLAY")
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    let mut failures: Vec<String> = Vec::new();
    for (name, args) in helper_candidates(wayland) {
        let Ok(path) = which::which(name) else {
            continue;
        };
        match run_helper(&path, args, text) {
            Ok(()) => return CopyResult::Copied(name.to_string()),
            Err(e) => failures.push(format!("{name}: {e}")),
        }
    }
    if failures.is_empty() {
        CopyResult::Unavailable(
            "no clipboard helper found; install wl-clipboard (Wayland) or xclip / xsel (X11)"
                .to_string(),
        )
    } else {
        CopyResult::Unavailable(format!(
            "the clipboard helpers failed ({}); is a graphical session available?",
            failures.join("; ")
        ))
    }
}

/// Pipe `text` into one helper's stdin and wait for it; `Err` carries a short reason.
#[cfg(unix)]
fn run_helper(
    path: &std::path::Path,
    args: &[&str],
    text: &str,
) -> std::result::Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    // stdout/stderr are null: xclip and wl-copy fork a background server that would otherwise keep
    // our pipes open and make us wait forever.
    let mut child = Command::new(path)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("exited with {status}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_codes_titles_and_carriage_returns_are_removed() {
        assert_eq!(strip_ansi("\u{1b}[31mred\u{1b}[0m text"), "red text");
        assert_eq!(strip_ansi("\u{1b}]0;window title\u{7}body"), "body");
        assert_eq!(strip_ansi("\u{1b}]0;title\u{1b}\\body"), "body");
        assert_eq!(strip_ansi("line1\r\nline2\r\n"), "line1\nline2\n");
        assert_eq!(strip_ansi("a\u{1b}(Bb"), "ab");
        assert_eq!(strip_ansi("tab\tkept"), "tab\tkept");
    }

    #[test]
    fn unicode_and_markdown_survive() {
        let text = "日本語 🙂 `code` **bold**\n- item";
        assert_eq!(strip_ansi(text), text);
    }

    #[test]
    fn clean_text_trims_trailing_whitespace_only() {
        assert_eq!(
            clean_text("  keep leading\nand inner\n\n  \n"),
            "  keep leading\nand inner"
        );
    }

    #[test]
    fn helper_order_depends_on_the_session_type() {
        let names =
            |w| -> Vec<&'static str> { helper_candidates(w).into_iter().map(|(n, _)| n).collect() };
        assert_eq!(names(true), ["wl-copy", "xclip", "xsel"]);
        assert_eq!(names(false), ["xclip", "xsel", "wl-copy"]);
        let xclip = helper_candidates(false)[0];
        assert_eq!(xclip.1, ["-selection", "clipboard", "-in"]);
    }
}
