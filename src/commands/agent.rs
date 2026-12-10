//! Name: Run Claude Prompt.
//!
//! Description: Run one custom task through Claude Code in a repository and keep a complete record.
//! Responsibility: Implement only the `work agent` workflow.
//!
//! This module only collects the task and calls the shared runner (`services::claude_runner`). It
//! never starts Claude, writes reports or touches the database itself. The task is passed on
//! byte-for-byte; the runner prepends the global preamble.
//!
//! Flow: resolve the repository (`--cwd`, else the Git root of the current directory, else the
//! current directory) → read the task → (interactive entry only) confirm → `claude_runner::run(` →
//! report. The complete output is saved in `<repo>/.work/history/` and the task in the database;
//! the command prints the bilingual result and the report path. Exit code: 0 completed, 4
//! incomplete (actions were refused), 1 failed, 130 interrupted (Ctrl+C kills Claude and keeps the
//! output so far).
//!
//! Task sources, first match wins: `--prompt`, `--prompt-file` (UTF-8 only), piped standard input
//! (when stdin is not a terminal), interactive multi-line entry. [`execute`] is the part the TUI
//! calls. Covered by the unit tests below and `tests/claude.rs`. Design: `docs/plan/06-agent.md`.

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::cli::AgentArgs;
use crate::config::Config;
use crate::errors::{io_err, Result, WorkError};
use crate::paths;
use crate::services::claude_runner::{self, Progress, RepoRef, RunReport, RunRequest, TaskKind};
use crate::services::db::Db;
use crate::services::git;
use crate::ui::{self, Prompter, StdinPrompter};

/// Where the task text came from. Only [`PromptSource::Interactive`] asks "Send this to Claude?";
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
/// Returns the exit code described in the module docs.
pub fn run(
    args: &AgentArgs,
    cfg: &Config,
    cwd: &Path,
    prompter: &mut dyn Prompter,
    stdin_tty: bool,
    stdin: &mut dyn Read,
) -> Result<u8> {
    ui::heading("agent");

    // Claude must exist before the user types anything. It is only located and probed.
    let claude = claude_runner::detect(cfg)?;
    ui::info(&format!(
        "Claude: {} ({})",
        claude.exe.display(),
        claude.version
    ));
    ui::info(&format!(
        "Model:  {} (effort {})",
        cfg.claude.model, cfg.claude.effort
    ));

    let work_dir = resolve_work_dir(args.cwd.as_deref(), cwd)?;
    ui::info(&format!("Working directory: {}", work_dir.display()));
    ui::blank();

    let (task, source) = read_task(args, prompter, stdin_tty, stdin)?;
    ui::blank();
    ui::info(&format!("Task: {}", preview(&task)));
    if source == PromptSource::Interactive && !prompter.confirm("Send this to Claude?", true)? {
        return Err(WorkError::Cancelled);
    }

    let db = Db::open()?;
    let repo = claude_runner::repo_ref(&db, &work_dir)?;
    claude_runner::reset_ctrl_c();
    ui::info("Running Claude. Press Ctrl+C to interrupt (the output so far is kept).");
    ui::blank();
    let report = execute(
        task,
        repo,
        cfg,
        &db,
        claude_runner::ctrl_c_flag(),
        &mut ui::print_progress,
    )?;
    ui::print_run(&report);
    Ok(report.exit_code)
}

/// Run `task` in `repo` through the shared runner. The TUI and `run` both call this.
pub fn execute(
    task: String,
    repo: RepoRef,
    cfg: &Config,
    db: &Db,
    cancel: Arc<AtomicBool>,
    on: &mut dyn FnMut(Progress),
) -> Result<RunReport> {
    claude_runner::run(
        RunRequest {
            repo,
            kind: TaskKind::Agent,
            task,
            verify: None,
            cancel,
        },
        cfg,
        db,
        on,
    )
}

/// Where Claude works: `--cwd` if given, else the repository root, else the current directory.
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
        (claude_runner::read_text_file(file)?, PromptSource::File)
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
        let text = prompter.multiline("Enter your task for Claude.")?;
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
        assert_eq!(resolve_work_dir(None, tmp.path()).unwrap(), tmp.path());
    }
}
