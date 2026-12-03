//! Plain-text terminal output and the `Prompter` abstraction.
//!
//! Responsibility: print headings/status lines and ask the user questions with simple line reads.
//! No colour, no cursor movement, no raw mode, no alternate screen: output stays readable in any
//! terminal (and `NO_COLOR` is trivially respected). Commands take `&mut dyn Prompter` so tests can
//! script the answers.

use std::collections::VecDeque;
use std::io::{self, BufRead, IsTerminal, Write};

use crate::errors::{io_err, Result, WorkError};

pub fn heading(name: &str) {
    println!("WORK / {}\n", name.to_uppercase());
}

pub fn info(msg: &str) {
    println!("{msg}");
}

pub fn blank() {
    println!();
}

pub fn ok(msg: &str) {
    println!("✓ {msg}");
}

pub fn warn(msg: &str) {
    eprintln!("! {msg}");
}

pub fn fail(msg: &str) {
    eprintln!("✗ {msg}");
}

pub fn error(err: &WorkError) {
    fail(&err.to_string());
}

pub fn stdin_is_tty() -> bool {
    io::stdin().is_terminal()
}

/// Shorten to at most `max` characters (not bytes), adding an ellipsis when cut.
pub fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// `Some(answer)` for a recognisable reply, `None` when the user must be asked again.
pub fn parse_yes_no(reply: &str, default: bool) -> Option<bool> {
    match reply.trim().to_lowercase().as_str() {
        "" => Some(default),
        "y" | "yes" => Some(true),
        "n" | "no" => Some(false),
        _ => None,
    }
}

/// Read lines until a line that is exactly `.` or end of input. The terminating line is not part
/// of the result; inner newlines are kept; the final newline is not.
pub fn collect_multiline(reader: &mut dyn BufRead) -> io::Result<String> {
    let mut lines: Vec<String> = Vec::new();
    loop {
        let mut buf = String::new();
        if reader.read_line(&mut buf)? == 0 {
            break;
        }
        let line = buf.trim_end_matches(['\n', '\r']);
        if line == "." {
            break;
        }
        lines.push(line.to_string());
    }
    Ok(lines.join("\n"))
}

pub trait Prompter {
    /// Ask for one line. An empty reply yields `default` (or an empty string).
    fn input(&mut self, label: &str, default: Option<&str>) -> Result<String>;
    fn confirm(&mut self, label: &str, default: bool) -> Result<bool>;
    /// Ask for several lines, ended by a line containing only ".".
    fn multiline(&mut self, label: &str) -> Result<String>;
}

/// The real prompter: reads from standard input.
pub struct StdinPrompter;

impl StdinPrompter {
    fn read_required(&self) -> Result<String> {
        let mut buf = String::new();
        let n = io::stdin()
            .lock()
            .read_line(&mut buf)
            .map_err(io_err("reading from standard input"))?;
        if n == 0 {
            return if stdin_is_tty() {
                Err(WorkError::Cancelled)
            } else {
                Err(WorkError::Invalid(
                    "no input available (standard input is closed); pass the value with a command-line flag"
                        .to_string(),
                ))
            };
        }
        Ok(buf.trim_end_matches(['\n', '\r']).to_string())
    }
}

impl Prompter for StdinPrompter {
    fn input(&mut self, label: &str, default: Option<&str>) -> Result<String> {
        match default {
            Some(d) if !d.is_empty() => print!("? {label} [{d}]: "),
            _ => print!("? {label}: "),
        }
        let _ = io::stdout().flush();
        let line = self.read_required()?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            Ok(default.unwrap_or("").to_string())
        } else {
            Ok(trimmed.to_string())
        }
    }

    fn confirm(&mut self, label: &str, default: bool) -> Result<bool> {
        loop {
            print!("? {label} ({}): ", if default { "Y/n" } else { "y/N" });
            let _ = io::stdout().flush();
            let line = self.read_required()?;
            match parse_yes_no(&line, default) {
                Some(v) => return Ok(v),
                None => println!("Please answer y or n."),
            }
        }
    }

    fn multiline(&mut self, label: &str) -> Result<String> {
        let eof_hint = if cfg!(windows) {
            "Ctrl+Z then Enter"
        } else {
            "Ctrl+D"
        };
        println!("{label}");
        println!("Finish with a line containing only \".\" (or {eof_hint}).");
        let stdin = io::stdin();
        let mut lock = stdin.lock();
        collect_multiline(&mut lock).map_err(io_err("reading from standard input"))
    }
}

/// Test helper: answers come from a queue (one entry per prompt, in order).
pub struct ScriptedPrompter {
    answers: VecDeque<String>,
}

impl ScriptedPrompter {
    pub fn new<I, S>(answers: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            answers: answers.into_iter().map(Into::into).collect(),
        }
    }

    fn next(&mut self) -> Result<String> {
        self.answers
            .pop_front()
            .ok_or_else(|| WorkError::Invalid("scripted prompter ran out of answers".to_string()))
    }
}

impl Prompter for ScriptedPrompter {
    fn input(&mut self, _label: &str, default: Option<&str>) -> Result<String> {
        let a = self.next()?;
        let t = a.trim();
        Ok(if t.is_empty() {
            default.unwrap_or("").to_string()
        } else {
            t.to_string()
        })
    }

    fn confirm(&mut self, _label: &str, default: bool) -> Result<bool> {
        let a = self.next()?;
        parse_yes_no(&a, default)
            .ok_or_else(|| WorkError::Invalid(format!("scripted answer {a:?} is not yes/no")))
    }

    fn multiline(&mut self, _label: &str) -> Result<String> {
        self.next()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn yes_no_parsing() {
        assert_eq!(parse_yes_no("", true), Some(true));
        assert_eq!(parse_yes_no("", false), Some(false));
        assert_eq!(parse_yes_no(" Y ", false), Some(true));
        assert_eq!(parse_yes_no("No", true), Some(false));
        assert_eq!(parse_yes_no("maybe", true), None);
    }

    #[test]
    fn multiline_stops_at_dot_and_keeps_inner_newlines() {
        let mut r = Cursor::new("first\r\nsecond\n\nfourth\n.\nignored\n");
        assert_eq!(collect_multiline(&mut r).unwrap(), "first\nsecond\n\nfourth");
    }

    #[test]
    fn multiline_dot_must_be_alone_on_its_line() {
        let mut r = Cursor::new("a\n..\n .\nb");
        assert_eq!(collect_multiline(&mut r).unwrap(), "a\n..\n .\nb");
    }

    #[test]
    fn multiline_ends_at_eof() {
        let mut r = Cursor::new("only line");
        assert_eq!(collect_multiline(&mut r).unwrap(), "only line");
        let mut empty = Cursor::new("");
        assert_eq!(collect_multiline(&mut empty).unwrap(), "");
    }

    #[test]
    fn truncation_counts_characters_not_bytes() {
        assert_eq!(truncate_chars("héllo wörld", 20), "héllo wörld");
        assert_eq!(truncate_chars("héllo wörld", 5), "héll…");
    }

    #[test]
    fn scripted_prompter_uses_defaults_for_empty_answers() {
        let mut p = ScriptedPrompter::new(["", "yes", "a\nb"]);
        assert_eq!(p.input("x", Some("dflt")).unwrap(), "dflt");
        assert!(p.confirm("y", false).unwrap());
        assert_eq!(p.multiline("z").unwrap(), "a\nb");
        assert!(p.input("again", None).is_err());
    }
}
