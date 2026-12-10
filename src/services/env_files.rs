//! Local environment files for new task worktrees.
//!
//! Responsibility: a Git worktree only contains tracked files, so the ignored local environment
//! files of a main repository (`.env`, `.env.local`, ...) are missing from every new task workspace.
//! [`propagate`] copies exactly those files from the main repository into the matching worktree.
//!
//! Which files: untracked **and** Git-ignored files whose name is `.env` or `.env.<suffix>`, at most
//! [`MAX_DEPTH`] folders deep (so `apps/web/.env.local` works), found with `git ls-files` so ignored
//! folders such as `node_modules` are never walked. Templates (`.env.example`, `.env.sample`, ...) are
//! tracked, so they are already in the worktree and never matched. Nothing else is copied.
//!
//! Safety: an existing file is never overwritten (`create_new`); a copy that Git would not ignore in
//! the worktree is removed again so a secret can never be committed by accident; file contents are
//! never read into memory, logged or put in a report — only relative file names are reported. A
//! problem with one file never fails the workspace: it is reported next to the project.
//!
//! Callers: `services::task_workspaces::create`. Tests: unit tests here, `tests/task_workspaces.rs`.

use std::fs::{self, OpenOptions};
use std::io;
use std::path::Path;

use crate::errors::Result;
use crate::services::git;

/// How many folders below the repository root are searched (`apps/web/.env` is depth 3).
pub const MAX_DEPTH: usize = 3;

/// What happened to the environment files of one project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvReport {
    /// Relative paths copied into the worktree.
    pub copied: Vec<String>,
    /// Relative paths that already existed in the worktree and were left alone.
    pub kept: Vec<String>,
    /// Anything that could not be done, with the reason (never contains file contents).
    pub problems: Vec<String>,
    /// The main repository has no local environment file at all.
    pub none_found: bool,
}

impl EnvReport {
    /// One short line for result screens.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if !self.copied.is_empty() {
            parts.push(format!("env copied: {}", self.copied.join(", ")));
        }
        if !self.kept.is_empty() {
            parts.push(format!("env kept: {}", self.kept.join(", ")));
        }
        if self.none_found {
            parts.push("no local env file in the main repository".to_string());
        }
        for p in &self.problems {
            parts.push(format!("env problem: {p}"));
        }
        if parts.is_empty() {
            "env: nothing to do".to_string()
        } else {
            parts.join("; ")
        }
    }
}

/// Whether a file name is a local environment file: `.env` or `.env.<suffix>`, but not a template.
pub fn is_env_file_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix(".env") else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let Some(suffix) = rest.strip_prefix('.') else {
        return false;
    };
    if suffix.is_empty()
        || !suffix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return false;
    }
    const TEMPLATES: [&str; 6] = ["example", "sample", "template", "dist", "defaults", "tpl"];
    !suffix.split('.').any(|part| TEMPLATES.contains(&part))
}

/// Pick the environment files out of `git ls-files -z` output (relative, `/`-separated paths;
/// collapsed ignored folders end in `/` and are skipped).
pub fn select_env_paths(listing: &str) -> Vec<String> {
    let mut found: Vec<String> = listing
        .split('\0')
        .filter(|p| !p.is_empty() && !p.ends_with('/'))
        .filter(|p| p.split('/').count() <= MAX_DEPTH)
        .filter(|p| p.rsplit('/').next().is_some_and(is_env_file_name))
        .map(str::to_string)
        .collect();
    found.sort();
    found.dedup();
    found
}

/// The ignored, untracked environment files of `root` (read-only).
pub fn discover(root: &Path) -> Result<Vec<String>> {
    let out = git::run_git_ok(
        root,
        &[
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
        ],
        None,
    )?;
    Ok(select_env_paths(&String::from_utf8_lossy(&out.stdout)))
}

/// Copy the environment files of the main repository `root` into `worktree`. Never fails: every
/// problem lands in the report.
pub fn propagate(root: &Path, worktree: &Path) -> EnvReport {
    let mut report = EnvReport::default();
    let files = match discover(root) {
        Ok(f) => f,
        Err(e) => {
            report
                .problems
                .push(format!("could not list env files: {e}"));
            return report;
        }
    };
    if files.is_empty() {
        report.none_found = true;
        return report;
    }
    for rel in files {
        match copy_one(root, worktree, &rel) {
            Ok(Copy::Copied) => report.copied.push(rel),
            Ok(Copy::Kept) => report.kept.push(rel),
            Err(why) => report.problems.push(format!("{rel}: {why}")),
        }
    }
    report
}

enum Copy {
    Copied,
    Kept,
}

fn copy_one(root: &Path, worktree: &Path, rel: &str) -> std::result::Result<Copy, String> {
    let from = root.join(rel);
    let to = worktree.join(rel);
    // regular files only: a symlink could point anywhere
    let meta = fs::symlink_metadata(&from).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a regular file; skipped".to_string());
    }
    if fs::symlink_metadata(&to).is_ok() {
        return Ok(Copy::Kept);
    }
    if !to.parent().is_some_and(Path::is_dir) {
        return Err("its folder does not exist in the worktree; skipped".to_string());
    }
    let mut src = fs::File::open(&from).map_err(|e| e.to_string())?;
    let mut dst = match OpenOptions::new().write(true).create_new(true).open(&to) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(Copy::Kept),
        Err(e) => return Err(e.to_string()),
    };
    let copied = io::copy(&mut src, &mut dst).map_err(|e| {
        let _ = fs::remove_file(&to);
        e.to_string()
    });
    drop(dst);
    copied?;
    // keep the permissions (read-only, executable bits) where the platform has them
    let _ = fs::set_permissions(&to, meta.permissions());
    // a secret must never become committable: if Git would not ignore the copy, take it back
    let ignored = git::run_git(worktree, &["check-ignore", "-q", "--", rel], None, &[])
        .map(|o| o.success())
        .unwrap_or(false);
    if !ignored {
        let _ = fs::remove_file(&to);
        return Err("Git would not ignore it in the worktree, so it was not copied".to_string());
    }
    Ok(Copy::Copied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_names() {
        for yes in [
            ".env",
            ".env.local",
            ".env.production",
            ".ENV",
            ".env.dev.local",
        ] {
            assert!(is_env_file_name(yes), "{yes}");
        }
        for no in [
            ".env.example",
            ".env.sample",
            ".env.local.example",
            ".env.template",
            ".env.dist",
            ".env.",
            ".envrc",
            "env",
            "x.env",
            ".env.a b",
            "",
        ] {
            assert!(!is_env_file_name(no), "{no}");
        }
    }

    #[test]
    fn selection_filters_depth_directories_and_names() {
        let listing = ".env\0node_modules/\0apps/web/.env.local\0a/b/c/.env\0src/main.rs\0.env.example\0dist/\0";
        assert_eq!(select_env_paths(listing), [".env", "apps/web/.env.local"]);
    }

    #[test]
    fn summary_never_needs_values() {
        let r = EnvReport {
            copied: vec![".env".into()],
            ..Default::default()
        };
        assert_eq!(r.summary(), "env copied: .env");
        assert!(EnvReport {
            none_found: true,
            ..Default::default()
        }
        .summary()
        .contains("no local env file"));
    }
}
