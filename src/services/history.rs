//! The per-repository `.work/` folder and the Markdown report of every Claude task.
//!
//! Responsibility: create `<repo>/.work/history/`, reserve a unique report file name, render the
//! report and write it. This is the only place WORK writes inside a user's repository, and it
//! writes only below `.work/`:
//!
//! ```text
//! <repo>/.work/
//!   environment.md                 written by Claude during `setup` / `sync` (see prompts)
//!   history/2026-12-10-001.md      one report per task, never overwritten, never deleted
//! ```
//!
//! * **Unique names.** `YYYY-MM-DD-NNN.md` (UTC date; `NNN` = highest existing number that day + 1).
//!   The file is created with `create_new`, so even two WORK processes can never take the same
//!   name; an existing report is never opened for writing.
//! * **Reserved first, completed later.** The report exists as a `running` stub from the moment a
//!   task starts, so an interrupted or crashed run still leaves a trace; the finished report
//!   replaces the stub atomically.
//! * **Git stays clean.** When the folder is created inside a Git repository, `/.work/` is added
//!   to that repository's `.git/info/exclude` (a local, untracked ignore file), so `git status`,
//!   `work ship` and `work rebase` never see WORK's own files. The user's `.gitignore` is not
//!   touched. Delete that line if you want to commit `environment.md`.
//! * **No secrets.** Everything rendered here has been through `sanitize::redact` by the caller;
//!   [`render`] applies it once more to the free-text sections as a last line of defence.
//!
//! Callers: `services::claude_runner`, `commands::project_setup`, the TUI history screen (reads).

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use crate::errors::{io_err, Result, WorkError};
use crate::paths;
use crate::services::git;
use crate::services::sanitize;
use crate::services::summary::Summary;

/// Name of the per-repository folder.
pub const DIR_NAME: &str = ".work";

/// `<repo>/.work`
pub fn work_dir(repo: &Path) -> PathBuf {
    repo.join(DIR_NAME)
}

/// `<repo>/.work/history`
pub fn history_dir(repo: &Path) -> PathBuf {
    work_dir(repo).join("history")
}

/// `<repo>/.work/environment.md`
pub fn environment_file(repo: &Path) -> PathBuf {
    work_dir(repo).join("environment.md")
}

/// What [`ensure_dirs`] did, for the one-line notice shown to the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prepared {
    /// `/.work/` was just added to `.git/info/exclude`.
    pub excluded_now: bool,
}

/// Create `.work/history` (and `.work`) and make Git ignore it locally. Safe to call repeatedly.
pub fn ensure_dirs(repo: &Path) -> Result<Prepared> {
    let history = history_dir(repo);
    fs::create_dir_all(&history).map_err(io_err(format!("creating {}", history.display())))?;
    let excluded_now = match exclude_work_dir(repo) {
        Ok(added) => added,
        // Not a Git repository, or Git is unavailable: nothing to exclude from.
        Err(_) => false,
    };
    Ok(Prepared { excluded_now })
}

/// Add `/.work/` to the repository's `info/exclude` unless a line for it is already there.
/// Returns whether the file was changed. Errors when `repo` is not inside a Git repository.
pub fn exclude_work_dir(repo: &Path) -> Result<bool> {
    let info = git::repo_info(repo)?;
    let exclude = git::git_path(&info.root, "info/exclude")?;
    let existing = fs::read_to_string(&exclude).unwrap_or_default();
    let wanted = ["/.work/", "/.work", ".work/", ".work"];
    if existing.lines().any(|l| wanted.contains(&l.trim())) {
        return Ok(false);
    }
    if let Some(parent) = exclude.parent() {
        fs::create_dir_all(parent).map_err(io_err(format!("creating {}", parent.display())))?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&exclude)
        .map_err(io_err(format!("opening {}", exclude.display())))?;
    let prefix = if existing.is_empty() || existing.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    file.write_all(
        format!("{prefix}# WORK CLI: task reports and environment notes\n/.work/\n").as_bytes(),
    )
    .map_err(io_err(format!("writing {}", exclude.display())))?;
    Ok(true)
}

/// A report file that has been created (empty) and belongs to one task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reserved {
    /// Absolute path of the file.
    pub path: PathBuf,
    /// The id in the file name, e.g. `2026-12-10-001`.
    pub file_id: String,
}

/// The number in `YYYY-MM-DD-NNN.md` when `name` is a report of `date`.
fn sequence_of(name: &str, date: &str) -> Option<u32> {
    let stem = name.strip_suffix(".md")?;
    let number = stem.strip_prefix(date)?.strip_prefix('-')?;
    if number.is_empty() || !number.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    number.parse().ok()
}

/// The next free report number for `date` given the existing file names.
pub fn next_sequence(existing: &[String], date: &str) -> u32 {
    existing
        .iter()
        .filter_map(|n| sequence_of(n, date))
        .max()
        .unwrap_or(0)
        + 1
}

/// Create the next `<date>-NNN.md` in `<repo>/.work/history/` and return it. Never overwrites: the
/// file is opened with `create_new`, and a name that appears in the meantime is skipped.
pub fn reserve_report(repo: &Path, date: &str) -> Result<Reserved> {
    ensure_dirs(repo)?;
    let dir = history_dir(repo);
    let names: Vec<String> = fs::read_dir(&dir)
        .map_err(io_err(format!("reading {}", dir.display())))?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    let mut number = next_sequence(&names, date);
    for _ in 0..200 {
        let file_id = format!("{date}-{number:03}");
        let path = dir.join(format!("{file_id}.md"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => return Ok(Reserved { path, file_id }),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => number += 1,
            Err(e) => return Err(io_err(format!("creating {}", path.display()))(e)),
        }
    }
    Err(WorkError::Failed(format!(
        "could not find a free report name in {}",
        dir.display()
    )))
}

/// Replace a reserved report with its final content, atomically.
pub fn write_report(path: &Path, content: &str) -> Result<()> {
    paths::atomic_write(path, content.as_bytes())
}

/// Everything a report shows. Text fields are expected to be redacted already.
#[derive(Debug, Clone)]
pub struct ReportData<'a> {
    pub task_id: i64,
    pub file_id: &'a str,
    pub task_type: &'a str,
    pub repo_name: &'a str,
    pub repo_path: &'a str,
    pub started_at: &'a str,
    pub finished_at: Option<&'a str>,
    /// `running`, `completed`, `incomplete`, `failed` or `interrupted`.
    pub status: &'a str,
    /// The sentence that explains the status.
    pub reason: &'a str,
    pub requested_model: &'a str,
    /// The model the CLI reported using, when it did.
    pub actual_model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub prompt: &'a str,
    pub output: &'a str,
    pub summary: Option<&'a Summary>,
    /// Facts checked by WORK after the run (read-only Git state, `.env` untouched, ...).
    pub verification: &'a [String],
    pub denials: &'a [String],
    /// Tool uses, one short line each.
    pub activity: &'a [String],
    pub errors: &'a [String],
    pub exit_code: Option<i32>,
    pub cost_usd: Option<f64>,
}

/// A fence of backticks longer than any run inside `content`, so the content cannot close it.
fn fence_for(content: &str) -> String {
    let mut longest = 0usize;
    let mut run = 0usize;
    for c in content.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat((longest + 1).max(3))
}

/// Content in a fenced block of its own.
fn fenced(content: &str) -> String {
    let fence = fence_for(content);
    format!("{fence}text\n{}\n{fence}\n", content.trim_end())
}

/// Render the Markdown report.
pub fn render(d: &ReportData) -> String {
    let mut out = String::new();
    out.push_str(&format!("# Task {} — {}\n\n", d.file_id, d.task_type));
    out.push_str(&format!("- **Task ID:** {} ({})\n", d.task_id, d.file_id));
    out.push_str(&format!("- **Date:** {}\n", d.started_at));
    if let Some(done) = d.finished_at {
        out.push_str(&format!("- **Finished:** {done}\n"));
    }
    out.push_str(&format!("- **Task type:** {}\n", d.task_type));
    let model = match d.actual_model {
        Some(actual) => format!("{actual} (requested: {})", d.requested_model),
        None => format!(
            "{} (requested; the CLI did not report the model it used)",
            d.requested_model
        ),
    };
    out.push_str(&format!("- **Model:** {model}\n"));
    if let Some(effort) = d.effort {
        out.push_str(&format!("- **Effort:** {effort}\n"));
    }
    out.push_str(&format!(
        "- **Repository:** {} (`{}`)\n",
        d.repo_name, d.repo_path
    ));
    out.push_str(&format!("- **Status:** {} — {}\n", d.status, d.reason));
    if let Some(code) = d.exit_code {
        out.push_str(&format!("- **Exit code:** {code}\n"));
    }
    if let Some(cost) = d.cost_usd {
        out.push_str(&format!("- **Reported cost:** ${cost:.4}\n"));
    }
    out.push('\n');

    if let Some(summary) = d.summary {
        out.push_str(&summary.to_markdown());
        out.push('\n');
    }

    out.push_str("## Prompt\n\n");
    out.push_str(&fenced(&sanitize::redact(d.prompt)));
    out.push('\n');

    out.push_str("## Output\n\n");
    if d.output.trim().is_empty() {
        out.push_str("_Claude produced no output._\n\n");
    } else {
        out.push_str(&sanitize::redact(d.output));
        if !d.output.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
    }

    if !d.verification.is_empty() {
        out.push_str("## Verification (checked by WORK, not by Claude)\n\n");
        for line in d.verification {
            out.push_str(&format!("- {line}\n"));
        }
        out.push('\n');
    }
    if !d.denials.is_empty() {
        out.push_str("## Refused actions\n\n");
        for line in d.denials {
            out.push_str(&format!("- {}\n", sanitize::redact(line)));
        }
        out.push('\n');
    }
    if !d.activity.is_empty() {
        out.push_str("## Activity\n\n");
        for line in d.activity {
            out.push_str(&format!("- {}\n", sanitize::redact(line)));
        }
        out.push('\n');
    }
    out.push_str("## Errors\n\n");
    if d.errors.is_empty() {
        out.push_str("None.\n");
    } else {
        for line in d.errors {
            out.push_str(&format!("- {}\n", sanitize::redact(line)));
        }
    }
    out
}

/// The placeholder written while a task runs, replaced by [`render`] output at the end.
pub fn render_stub(d: &ReportData) -> String {
    format!(
        "# Task {} — {}\n\n- **Task ID:** {} ({})\n- **Date:** {}\n- **Task type:** {}\n- **Repository:** {} (`{}`)\n- **Status:** running\n\nThis task has not finished. If WORK was closed or crashed, the run did not record a result.\n\n## Prompt\n\n{}",
        d.file_id,
        d.task_type,
        d.task_id,
        d.file_id,
        d.started_at,
        d.task_type,
        d.repo_name,
        d.repo_path,
        fenced(&sanitize::redact(d.prompt))
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::summary::Summary;

    fn sample<'a>(summary: &'a Summary, errors: &'a [String]) -> ReportData<'a> {
        ReportData {
            task_id: 42,
            file_id: "2026-12-10-001",
            task_type: "agent",
            repo_name: "demo",
            repo_path: "/work/demo",
            started_at: "2026-12-10T21:00:00Z",
            finished_at: Some("2026-12-10T21:01:00Z"),
            status: "completed",
            reason: "Claude finished and nothing was refused",
            requested_model: "sonnet",
            actual_model: Some("claude-sonnet-5-5"),
            effort: Some("low"),
            prompt: "Fix the sync bug",
            output: "I fixed it.\n\n## Details\nchanged x",
            summary: Some(summary),
            verification: &[],
            denials: &[],
            activity: &[],
            errors,
            exit_code: Some(0),
            cost_usd: Some(0.1),
        }
    }

    fn summary() -> Summary {
        Summary {
            en: vec!["Fixed it.".into()],
            ar: vec!["تم الإصلاح.".into()],
        }
    }

    #[test]
    fn sequence_numbers_continue_per_date() {
        let names: Vec<String> = [
            "2026-12-10-001.md",
            "2026-12-10-007.md",
            "2026-12-09-099.md",
            "notes.md",
            "2026-12-10-x.md",
            "2026-12-10-002.txt",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(next_sequence(&names, "2026-12-10"), 8);
        assert_eq!(next_sequence(&names, "2026-12-11"), 1);
        assert_eq!(next_sequence(&[], "2026-12-10"), 1);
    }

    #[test]
    fn reserving_never_reuses_or_overwrites_a_name() {
        let repo = tempfile::tempdir().unwrap();
        let a = reserve_report(repo.path(), "2026-12-10").unwrap();
        let b = reserve_report(repo.path(), "2026-12-10").unwrap();
        assert_eq!(a.file_id, "2026-12-10-001");
        assert_eq!(b.file_id, "2026-12-10-002");
        fs::write(&a.path, "precious").unwrap();
        let c = reserve_report(repo.path(), "2026-12-10").unwrap();
        assert_eq!(c.file_id, "2026-12-10-003");
        assert_eq!(fs::read_to_string(&a.path).unwrap(), "precious");
        assert!(history_dir(repo.path()).is_dir());
    }

    #[test]
    fn the_report_has_every_required_section() {
        let s = summary();
        let md = render(&sample(&s, &[]));
        for needle in [
            "# Task 2026-12-10-001 — agent",
            "**Task ID:** 42 (2026-12-10-001)",
            "**Date:** 2026-12-10T21:00:00Z",
            "**Task type:** agent",
            "**Model:** claude-sonnet-5-5 (requested: sonnet)",
            "**Status:** completed — Claude finished",
            "## Result\n\n**EN**\n- Fixed it.\n\n**AR**\n- تم الإصلاح.\n",
            "## Prompt",
            "Fix the sync bug",
            "## Output",
            "I fixed it.",
            "## Errors\n\nNone.",
        ] {
            assert!(md.contains(needle), "missing {needle:?} in:\n{md}");
        }
    }

    #[test]
    fn errors_and_refusals_are_listed() {
        let s = summary();
        let errors = vec!["spawn failed".to_string()];
        let mut data = sample(&s, &errors);
        let denials = vec!["Bash: git push --force".to_string()];
        data.denials = &denials;
        let md = render(&data);
        assert!(md.contains("## Refused actions\n\n- Bash: git push --force"));
        assert!(md.contains("## Errors\n\n- spawn failed"));
    }

    #[test]
    fn secrets_in_the_prompt_and_output_never_reach_the_file() {
        let s = summary();
        let mut data = sample(&s, &[]);
        data.prompt = "use DB_PASSWORD=hunter2hunter2 please";
        data.output = "token ghp_abcdefghijklmnopqrstuvwxyz0123456789 leaked";
        let md = render(&data);
        assert!(!md.contains("hunter2hunter2"));
        assert!(!md.contains("ghp_abcdefghijklmnopqrstuvwxyz0123456789"));
        assert!(md.contains("[REDACTED]"));
    }

    #[test]
    fn a_prompt_containing_backticks_cannot_break_out_of_its_fence() {
        let fenced = fenced("before\n```\ninside\n```\nafter");
        assert!(fenced.starts_with("````text\n"));
        assert!(fenced.trim_end().ends_with("````"));
    }

    #[test]
    fn a_missing_model_report_is_honest() {
        let s = summary();
        let mut data = sample(&s, &[]);
        data.actual_model = None;
        assert!(render(&data).contains("did not report the model it used"));
    }

    #[test]
    fn the_stub_says_running() {
        let s = summary();
        let stub = render_stub(&sample(&s, &[]));
        assert!(stub.contains("**Status:** running"));
        assert!(stub.contains("has not finished"));
    }
}
