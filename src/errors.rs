//! Shared error type, exit codes and small helpers.
//!
//! Responsibility: give every module one typed, user-readable error and one mapping from errors to
//! process exit codes (documented in `docs/plan/02-architecture.md`). Messages say what failed,
//! where, and what the user can do next.
//!
//! Exit codes (`WorkError::exit_code`):
//!
//! | Code | Meaning | Variants |
//! |---|---|---|
//! | 0 | Success | (no error) |
//! | 1 | Operation failed | `Git`, `Io`, `Failed` |
//! | 2 | Invalid input or usage | `Invalid` |
//! | 3 | Precondition not met (not a repo, dirty tree, missing tool, bad config) | `NotARepo`, `DetachedHead`, `NoRemote`, `MissingTool`, `Precondition` |
//! | 4 | Partial result (commit not pushed, some clones failed, run incomplete) | `Partial` |
//! | 130 | Cancelled or interrupted | `Cancelled` |
//!
//! `main.rs` prints the error once and exits with this code. Commands that finish normally return
//! their own `Ok(code)` (for example the runner's exit code for an incomplete Agy run).

use std::io;

use thiserror::Error;

/// `Result` alias used across the crate; the error is always a [`WorkError`].
pub type Result<T> = std::result::Result<T, WorkError>;

/// Every expected failure in WORK. The `Display` text is what the user sees, so each message says
/// what failed and what to do next. The variant decides the exit code.
#[derive(Debug, Error)]
pub enum WorkError {
    /// The current directory is not inside a Git repository (exit 3).
    #[error("not inside a Git repository (run this from a repository you want to work on)")]
    NotARepo,
    /// `HEAD` is not on a branch (exit 3).
    #[error("HEAD is detached; check out or create a branch first")]
    DetachedHead,
    /// The repository has no remote to push to or fetch from (exit 3).
    #[error("no Git remote is configured; add one with `git remote add origin <url>`")]
    NoRemote,
    /// A required external program (git, agy, a terminal, ...) is missing.
    #[error("{0}")]
    MissingTool(String),
    /// The user declined a prompt, closed standard input at a prompt, or interrupted (exit 130).
    #[error("cancelled")]
    Cancelled,
    /// The user supplied something unusable (exit 2).
    #[error("{0}")]
    Invalid(String),
    /// The environment is not in a state in which the command may safely run (exit 3).
    #[error("{0}")]
    Precondition(String),
    /// A Git command that was expected to succeed did not (exit 1).
    #[error("git {cmd} failed (exit {code}): {stderr}")]
    Git {
        /// The Git command (subcommand and arguments), for the message.
        cmd: String,
        /// Git's exit status.
        code: i32,
        /// Git's standard error (for `commit`, the useful part of it).
        stderr: String,
    },
    /// Some of the work was done, some was not (exit 4).
    #[error("{0}")]
    Partial(String),
    /// A filesystem or process I/O error with a description of what was being attempted (exit 1).
    #[error("{context}: {source}")]
    Io {
        /// What WORK was doing, for example "reading config".
        context: String,
        /// The underlying error.
        source: io::Error,
    },
    /// Any other failure (exit 1).
    #[error("{0}")]
    Failed(String),
}

impl WorkError {
    /// The process exit code for this error; see the table in the module docs.
    pub fn exit_code(&self) -> u8 {
        match self {
            WorkError::Cancelled => 130,
            WorkError::Invalid(_) => 2,
            WorkError::NotARepo
            | WorkError::DetachedHead
            | WorkError::NoRemote
            | WorkError::MissingTool(_)
            | WorkError::Precondition(_) => 3,
            WorkError::Partial(_) => 4,
            WorkError::Git { .. } | WorkError::Io { .. } | WorkError::Failed(_) => 1,
        }
    }
}

/// Build an `io::Error` mapper that records what was being attempted:
/// `fs::read(p).map_err(io_err("reading config"))?`.
pub fn io_err<C: Into<String>>(context: C) -> impl FnOnce(io::Error) -> WorkError {
    let context = context.into();
    move |source| WorkError::Io { context, source }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_follow_the_documented_table() {
        assert_eq!(WorkError::Cancelled.exit_code(), 130);
        assert_eq!(WorkError::Invalid("x".into()).exit_code(), 2);
        assert_eq!(WorkError::NotARepo.exit_code(), 3);
        assert_eq!(WorkError::DetachedHead.exit_code(), 3);
        assert_eq!(WorkError::NoRemote.exit_code(), 3);
        assert_eq!(WorkError::MissingTool("x".into()).exit_code(), 3);
        assert_eq!(WorkError::Precondition("x".into()).exit_code(), 3);
        assert_eq!(WorkError::Partial("x".into()).exit_code(), 4);
        assert_eq!(WorkError::Failed("x".into()).exit_code(), 1);
        let git = WorkError::Git {
            cmd: "push".into(),
            code: 1,
            stderr: "boom".into(),
        };
        assert_eq!(git.exit_code(), 1);
    }

    #[test]
    fn io_err_keeps_the_context_in_the_message() {
        let err = io_err("reading config")(io::Error::new(io::ErrorKind::NotFound, "gone"));
        assert!(err.to_string().starts_with("reading config: "));
    }
}
