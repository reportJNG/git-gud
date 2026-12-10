//! Name: Run Agy Prompt.
//!
//! Description: Run one custom task through Agy and capture/copy its response.
//! Responsibility: Implement only the `work agent` workflow.
//!
//! This module only collects the task and calls the shared runner (`services::agy_runner`). It never
//! starts Agy, opens a terminal, touches sessions or the clipboard itself. The task is passed on
//! byte-for-byte; the runner prepends the global pre-prompt.
//!
//! Flow: locate Agy (fails early, before the user types anything) → resolve the working directory
//! → read the task → (interactive entry only) confirm → `agy_runner::run(` with `Origin::Agent`
//! and no post-check → report. With the default terminal mode a separate window is launched and
//! this command returns immediately with exit code 0; with `--terminal current` it waits and
//! returns the runner's exit code (0 completed, 4 incomplete, 1 failed, 130 interrupted).
//!
//! Task sources, first match wins: `--prompt`, `--prompt-file` (UTF-8 only), piped standard input
//! (when stdin is not a terminal), interactive multi-line entry. Covered by the unit tests below and
//! `tests/runner.rs`. Design: `docs/plan/06-agent.md`.

use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::cli::AgentArgs;
use crate::config::Config;
use crate::errors::{io_err, Result, WorkError};
use crate::paths;
use crate::services::agy_runner::{self, RunHandle, RunRequest};
use crate::services::git;
use crate::services::sessions::{Origin, SessionState};
use crate::ui::{self, Prompter, StdinPrompter};

/// Where the task text came from. Only [`PromptSource::Interactive`] asks "Send this to Agy?";
/// the other sources were already an explicit choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptSource {
    /// `--prompt`.
    Flag,
    /// `--prompt-file`.
    File,
    /// Piped standard input.
    Pipe,
    /// Typed at the prompt (finished by a line containing only `.`).
    Interactive,
}

/// Handler for `work agent`: runs [`run`] in the current directory with the real stdin.
pub fn main(args: AgentArgs, cfg: &Config) -> Result<u8> {
    let cwd = std::env::current_dir().map_err(io_err("reading the current directory"))?;
    let mut prompter = StdinPrompter;
    let stdin = io::stdin();
    let mut lock = stdin.lock();
    run(
        &args,
        cfg,
        &cwd,
        &mut prompter,
        ui::stdin_is_tty(),
        &mut lock,
    )
}

/// The `agent` workflow with injectable prompter, "is stdin a terminal" flag and stdin reader.
/// Returns the exit code described in the module docs. The terminal mode defaults to
/// `cfg.agy.terminal_mode`; the response is copied only if both the config and `--no-copy` allow it.
pub fn run(
    args: &AgentArgs,
    cfg: &Config,
    cwd: &Path,
    prompter: &mut dyn Prompter,
    stdin_tty: bool,
    stdin: &mut dyn Read,
) -> Result<u8> {
    ui::heading("agent");

    // Agy must exist before the user types anything. It is only located, never executed.
    let agy = agy_runner::locate(cfg)?;
    ui::info(&format!("Agy: {}", agy.display()));

    let work_dir = resolve_work_dir(args.cwd.as_deref(), cwd)?;
    ui::info(&format!("Working directory: {}", work_dir.display()));
    ui::blank();

    let (task, source) = read_task(args, prompter, stdin_tty, stdin)?;
    ui::blank();
    ui::info(&format!("Task: {}", preview(&task)));
    if source == PromptSource::Interactive && !prompter.confirm("Send this to Agy?", true)? {
        return Err(WorkError::Cancelled);
    }

    let mode = args.terminal.unwrap_or(cfg.agy.terminal_mode);
    let copy = cfg.agy.copy_output && !args.no_copy;
    let handle = agy_runner::run(
        RunRequest {
            task,
            cwd: work_dir,
            title: "WORK agent".to_string(),
            origin: Origin::Agent,
            copy_output: copy,
            terminal_mode: mode,
            post_check: None,
        },
        cfg,
        prompter,
    )?;

    match handle {
        RunHandle::Launched { session_id, dir } => {
            ui::ok(&format!(
                "Agy started in a new window (session {session_id})"
            ));
            if copy {
                ui::info("When Agy finishes, WORK tries to copy the response to your clipboard and tells you in that window whether it worked.");
            }
            ui::info(&format!("Session folder: {}", dir.display()));
            Ok(0)
        }
        RunHandle::Finished {
            state,
            exit_code,
            dir,
            ..
        } => {
            if state != SessionState::Completed {
                ui::info(&format!("Session folder: {}", dir.display()));
            }
            Ok(exit_code)
        }
    }
}

/// Where Agy works: `--cwd` if given, else the repository root, else the current directory.
pub fn resolve_work_dir(flag: Option<&Path>, cwd: &Path) -> Result<PathBuf> {
    if let Some(dir) = flag {
        let absolute =
            paths::absolute_normalized(&paths::expand_tilde(&dir.to_string_lossy()), cwd);
        if !absolute.is_dir() {
            return Err(WorkError::Invalid(format!(
                "--cwd {} is not an existing directory",
                absolute.display()
            )));
        }
        return Ok(absolute);
    }
    Ok(match git::repo_info(cwd) {
        Ok(repo) => repo.root,
        Err(_) => cwd.to_path_buf(),
    })
}

/// First match wins: `--prompt`, `--prompt-file`, piped standard input, interactive entry. The text
/// is kept exactly (no trimming); only an empty or whitespace-only task is rejected.
pub fn read_task(
    args: &AgentArgs,
    prompter: &mut dyn Prompter,
    stdin_tty: bool,
    stdin: &mut dyn Read,
) -> Result<(String, PromptSource)> {
    let (task, source) = if let Some(text) = &args.prompt {
        (text.clone(), PromptSource::Flag)
    } else if let Some(file) = &args.prompt_file {
        let bytes = std::fs::read(file).map_err(io_err(format!("reading {}", file.display())))?;
        let text = String::from_utf8(bytes).map_err(|_| {
            WorkError::Invalid(format!(
                "{} is not valid UTF-8 text; WORK will not alter the task to make it fit",
                file.display()
            ))
        })?;
        (text, PromptSource::File)
    } else if !stdin_tty {
        let mut bytes = Vec::new();
        stdin
            .read_to_end(&mut bytes)
            .map_err(io_err("reading the task from standard input"))?;
        let text = String::from_utf8(bytes).map_err(|_| {
            WorkError::Invalid("the task on standard input is not valid UTF-8 text".to_string())
        })?;
        (text, PromptSource::Pipe)
    } else {
        let text = prompter.multiline("Enter your task for Agy.")?;
        (text, PromptSource::Interactive)
    };
    if task.trim().is_empty() {
        return Err(WorkError::Invalid("the task is empty".to_string()));
    }
    Ok((task, source))
}

/// A short description of the task: size and the start of the first line (never the whole text).
pub fn preview(task: &str) -> String {
    let lines = task.lines().count().max(1);
    let first = task
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    format!(
        "{lines} line(s), {} characters — \"{}\"",
        task.chars().count(),
        ui::truncate_chars(first, 60)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::ScriptedPrompter;
    use std::io::Cursor;

    fn args() -> AgentArgs {
        AgentArgs {
            prompt: None,
            prompt_file: None,
            terminal: None,
            no_copy: false,
            cwd: None,
        }
    }

    fn no_prompts() -> ScriptedPrompter {
        ScriptedPrompter::new(Vec::<String>::new())
    }

    #[test]
    fn flag_wins_and_is_kept_byte_for_byte() {
        let mut a = args();
        a.prompt = Some("  keep\n\tspacing  \n".to_string());
        let (task, source) =
            read_task(&a, &mut no_prompts(), true, &mut Cursor::new("ignored")).unwrap();
        assert_eq!(task, "  keep\n\tspacing  \n");
        assert_eq!(source, PromptSource::Flag);
    }

    #[test]
    fn prompt_file_is_read_as_utf8_and_rejected_otherwise() {
        let tmp = tempfile::tempdir().unwrap();
        let good = tmp.path().join("task.txt");
        std::fs::write(&good, "日本語 task\nline two\n").unwrap();
        let bad = tmp.path().join("bad.txt");
        std::fs::write(&bad, [0xff, 0xfe, 0x41]).unwrap();

        let mut a = args();
        a.prompt_file = Some(good);
        let (task, source) = read_task(&a, &mut no_prompts(), true, &mut Cursor::new("")).unwrap();
        assert_eq!(task, "日本語 task\nline two\n");
        assert_eq!(source, PromptSource::File);

        a.prompt_file = Some(bad);
        assert!(read_task(&a, &mut no_prompts(), true, &mut Cursor::new("")).is_err());
    }

    #[test]
    fn piped_stdin_is_used_when_there_is_no_flag_and_no_terminal() {
        let (task, source) = read_task(
            &args(),
            &mut no_prompts(),
            false,
            &mut Cursor::new("diff --git a b\n"),
        )
        .unwrap();
        assert_eq!(task, "diff --git a b\n");
        assert_eq!(source, PromptSource::Pipe);
    }

    #[test]
    fn interactive_entry_is_used_on_a_terminal() {
        let mut prompter = ScriptedPrompter::new(["first line\nsecond line"]);
        let (task, source) = read_task(&args(), &mut prompter, true, &mut Cursor::new("")).unwrap();
        assert_eq!(task, "first line\nsecond line");
        assert_eq!(source, PromptSource::Interactive);
    }

    #[test]
    fn an_empty_task_is_rejected() {
        let mut a = args();
        a.prompt = Some("  \n ".to_string());
        assert!(read_task(&a, &mut no_prompts(), true, &mut Cursor::new("")).is_err());
        assert!(read_task(&args(), &mut no_prompts(), false, &mut Cursor::new("\n\n")).is_err());
    }

    #[test]
    fn preview_describes_the_task_without_echoing_it_all() {
        let long = format!("{}\nsecond", "é".repeat(200));
        let text = preview(&long);
        assert!(text.starts_with("2 line(s), 207 characters"), "{text}");
        assert!(text.contains('…'));
        assert!(!text.contains("second"));
    }

    #[test]
    fn work_dir_prefers_the_flag_then_falls_back_to_the_current_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let sub = tmp.path().join("sub");
        std::fs::create_dir(&sub).unwrap();

        assert_eq!(
            resolve_work_dir(Some(Path::new("sub")), tmp.path()).unwrap(),
            sub
        );
        assert!(resolve_work_dir(Some(Path::new("missing")), tmp.path()).is_err());
        // not a repository → the current directory itself
        assert_eq!(resolve_work_dir(None, tmp.path()).unwrap(), tmp.path());
    }
}
