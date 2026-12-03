//! Shared error type, exit codes and small helpers.
//!
//! Responsibility: give every module one typed, user-readable error and one mapping from errors to
//! process exit codes (documented in `docs/plan/02-architecture.md`). Messages say what failed,
//! where, and what the user can do next.

use std::io;

use thiserror::Error;

pub type Result<T> = std::result::Result<T, WorkError>;

#[derive(Debug, Error)]
pub enum WorkError {
    #[error("not inside a Git repository (run this from a repository you want to work on)")]
    NotARepo,
    #[error("HEAD is detached; check out or create a branch first")]
    DetachedHead,
    #[error("no Git remote is configured; add one with `git remote add origin <url>`")]
    NoRemote,
    /// A required external program (git, agy, a terminal, ...) is missing.
    #[error("{0}")]
    MissingTool(String),
    #[error("cancelled")]
    Cancelled,
    /// The user supplied something unusable.
    #[error("{0}")]
    Invalid(String),
    /// The environment is not in a state in which the command may safely run.
    #[error("{0}")]
    Precondition(String),
    #[error("git {cmd} failed (exit {code}): {stderr}")]
    Git {
        cmd: String,
        code: i32,
        stderr: String,
    },
    /// Some of the work was done, some was not.
    #[error("{0}")]
    Partial(String),
    #[error("{context}: {source}")]
    Io { context: String, source: io::Error },
    #[error("{0}")]
    Failed(String),
}

impl WorkError {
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
