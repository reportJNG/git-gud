//! Plain-text terminal output and the `Prompter` abstraction.
//!
//! Responsibility: print headings/status lines and ask the user questions with simple line reads.
//! No colour, no cursor movement, no raw mode, no alternate screen: output stays readable in any
//! terminal (and `NO_COLOR` is trivially respected). Commands take `&mut dyn Prompter` so tests can
//! script the answers.
//!
//! Output conventions: result and information lines go to stdout (`info`, `ok`, `heading`);
//! warnings and errors go to stderr (`warn`, `fail`, `error`). Status lines are prefixed `✓`, `!`
//! and `✗`. Prompts are `? label [default]: ` lines read from stdin; closed input is an error that
//! tells the user to pass a flag instead of hanging (see `StdinPrompter`).
//!
//! Only `commands/*`, `setup` and the worker talk to the user; services never prompt (the runner's
//! terminal-mode question goes through a `Prompter`). The worker has its own window output in
//! `worker.rs`. Design: `docs/plan/02-architecture.md` (section "Output style").

use std::collections::VecDeque;
use std::io::{self, BufRead, IsTerminal, Write};

use crate::errors::{io_err, Result, WorkError};
use crate::services::claude_events::RunState;
use crate::services::claude_runner::{Progress, RunReport};

/// Print the command heading, `WORK / <NAME>`, followed by a blank line.
pub fn heading(name: &str) {
    println!("WORK / {}\n", name.to_uppercase());
}

/// Print a plain line to stdout.
pub fn info(msg: &str) {
    println!("{msg}");
}

/// Print an empty line to stdout.
pub fn blank() {
    println!();
}

/// Print a success line (`✓ …`) to stdout. Use only for something that really happened.
pub fn ok(msg: &str) {
    println!("✓ {msg}");
}

/// Print a warning line (`! …`) to stderr.
pub fn warn(msg: &str) {
    eprintln!("! {msg}");
}

/// Print a failure line (`✗ …`) to stderr.
pub fn fail(msg: &str) {
    eprintln!("✗ {msg}");
}

/// Print a `WorkError` as a failure line; `main` calls this before exiting with `err.exit_code()`.
pub fn error(err: &WorkError) {
    fail(&err.to_string());
}

/// Whether standard input is an interactive terminal (as opposed to a pipe or file).
pub fn stdin_is_tty() -> bool {
    io::stdin().is_terminal()
}

/// Print one runner progress event as a plain line (the non-TUI commands pass this to the runner).
pub fn print_progress(event: Progress) {
    match &event {
        Progress::Started { task_id, report } => {
            info(&format!(
                "Task #{task_id}; the report is saved at {}",
                report.display()
            ));
        }
        Progress::Note(note) => warn(note),
        Progress::Model(model) => info(&format!("Model in use: {model}")),
        Progress::Text(text) => {
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                info(&format!("  {line}"));
            }
        }
        Progress::Tool(tool) => info(&format!("  · {tool}")),
    }
}

/// Print the end of a run: the honest status line, the bilingual result and where the report is.
pub fn print_run(report: &RunReport) {
    blank();
    match report.state {
        RunState::Completed => ok(&report.reason),
        RunState::Incomplete | RunState::Interrupted => warn(&report.reason),
        RunState::Failed => fail(&report.reason),
    }
    info("EN");
    for bullet in &report.summary.en {
        info(&format!("  - {bullet}"));
    }
    info("AR");
    for bullet in &report.summary.ar {
        info(&format!("  - {bullet}"));
    }
    info(&format!("Report: {}", report.report_path.display()));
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

/// How commands ask the user questions. Commands take `&mut dyn Prompter`, so production code uses
/// `StdinPrompter` and tests use `ScriptedPrompter` with canned answers.
pub trait Prompter {
    /// Ask for one line. An empty reply yields `default` (or an empty string).
    fn input(&mut self, label: &str, default: Option<&str>) -> Result<String>;
    /// Ask a yes/no question; an empty reply yields `default`, an unrecognised one asks again.
    fn confirm(&mut self, label: &str, default: bool) -> Result<bool>;
    /// Ask for several lines, ended by a line containing only ".".
    fn multiline(&mut self, label: &str) -> Result<String>;
}

/// The real prompter: reads from standard input.
pub struct StdinPrompter;

impl StdinPrompter {
    /// Read one line (newline removed). At end of input: `Cancelled` on a terminal (the user pressed
    /// Ctrl+D / Ctrl+Z), otherwise an `Invalid` error naming the fix (pass the value as a flag), so a
    /// script without input fails instead of waiting.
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

/// Test helper: answers come from a queue (one entry per prompt, in order). Asking more questions
/// than there are answers is an `Invalid` error, which makes unexpected extra prompts fail a test.
pub struct ScriptedPrompter {
    answers: VecDeque<String>,
}

impl ScriptedPrompter {
    /// Queue the answers, consumed one per `input` / `confirm` / `multiline` call. A multi-line
    /// answer is a single entry that may contain `\n`.
    pub fn new<I, S>(answers: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            answers: answers.into_iter().map(Into::into).collect(),
        }
    }

    /// Take the next queued answer, or fail when the queue is empty.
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
        assert_eq!(
            collect_multiline(&mut r).unwrap(),
            "first\nsecond\n\nfourth"
        );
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
