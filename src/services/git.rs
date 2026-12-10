//! The single Git process boundary.
//!
//! Responsibility: run the user's installed `git` safely (argument arrays, never a shell, always an
//! explicit working directory) and parse its machine-readable output. Everything that talks to Git
//! goes through `run_git` / `run_git_inherit`. Credential helpers, SSH keys and hooks keep working
//! because WORK uses the real `git` executable. Parsers are pure functions so they can be tested
//! without a repository.
//!
//! Callers: `commands/ship.rs`, `commands/workspace.rs`, `commands/rebase.rs` and `worker.rs`.
//! Design: `docs/plan/02-architecture.md` (section 5, the Git boundary).
//!
//! Invariants:
//!
//! * Every captured call goes through `run_git`: no shell, an explicit `current_dir`, and
//!   `GIT_OPTIONAL_LOCKS=0` so read-only inspection never takes repository locks.
//! * Commands that show progress or may prompt for credentials (push, clone, fetch, the full
//!   staged diff) use `run_git_inherit` and return only the exit code.
//! * There is no force-push anywhere in this module; `push_args` has no force option.
//! * Paths and names are UTF-8 text. Non-UTF-8 names are refused, never converted lossily.
//!
//! Public API by purpose:
//!
//! * Process boundary: `run_git`, `run_git_ok`, `run_git_inherit`, `GitOutput`, `path_str`.
//! * Status parsing (pure): `parse_status_v2`, `parse_nul_names`, `Status`, `StatusEntry`,
//!   `Head`, `operation_in_progress`.
//! * Repository queries: `repo_info`, `status`, `remotes`, `choose_remote`, `upstream_remote`,
//!   `ref_exists`, `branch_exists_anywhere`, `rev_parse_opt`, `config_get`, `identity_available`,
//!   `remote_head_branch`, `remote_branch_exists`.
//! * Base branch: `choose_base` (pure), `detect_base`, `require_base`.
//! * Branch names: `precheck_branch_name` (pure), `check_ref_format_branch`.
//! * Mutations used by `ship`: `switch_create`, `stage_paths`, `commit`, `push_args` (pure),
//!   `push`, `verify_push`, plus the staged-state helpers `staged_names`, `unexpected_staged`,
//!   `staged_summary`, `show_staged_diff`.
//! * Cloning for `workspace`: `clone_branch`, `clone_local_copy`, `clone_summary`.
//! * Rebase checks: `fetch`, `is_ancestor`, `RebaseExpect`, `rebase_report`, `RebaseReport`,
//!   `evaluate_report` (pure), `report_lines` (pure).
//!
//! The only network-touching Git commands in WORK are `push` and `ls-remote` (`ship`), `clone`
//! (`workspace`) and `fetch` (`rebase` preflight and post-check).

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::errors::{io_err, Result, WorkError};

// ───────────────────────────── process boundary ─────────────────────────────

/// Captured result of one Git process.
#[derive(Debug)]
pub struct GitOutput {
    /// Exit code; `-1` when the process ended without one (for example killed by a signal).
    pub code: i32,
    /// Raw standard output (kept as bytes so `-z` output stays exact).
    pub stdout: Vec<u8>,
    /// Standard error, lossily decoded and trimmed.
    pub stderr: String,
}

impl GitOutput {
    /// `true` when Git exited with code 0.
    pub fn success(&self) -> bool {
        self.code == 0
    }

    /// Standard output as text with trailing whitespace removed.
    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).trim_end().to_string()
    }
}

/// Map a failure to start Git: a missing executable becomes `MissingTool` (exit code 3), anything
/// else an `Io` error.
fn spawn_error(e: io::Error) -> WorkError {
    if e.kind() == io::ErrorKind::NotFound {
        WorkError::MissingTool(
            "Git was not found on PATH. Install Git (https://git-scm.com/downloads) and open a new terminal."
                .to_string(),
        )
    } else {
        WorkError::Io {
            context: "starting git".to_string(),
            source: e,
        }
    }
}

/// Short label for error messages: the first four arguments, space-separated.
fn describe(args: &[&str]) -> String {
    args.iter().take(4).copied().collect::<Vec<_>>().join(" ")
}

/// Run `git <args>` in `cwd`, capturing output. A non-zero exit is **not** an error here; only
/// failing to start Git is.
///
/// This is the one place a captured `Command::new("git")` is built. `stdin` (if any) is fed to Git
/// on a helper thread; `envs` adds environment variables on top of `GIT_OPTIONAL_LOCKS=0`
/// (for example `GIT_TERMINAL_PROMPT=0` to forbid credential prompts).
pub fn run_git(
    cwd: &Path,
    args: &[&str],
    stdin: Option<&[u8]>,
    envs: &[(&str, &str)],
) -> Result<GitOutput> {
    let mut cmd = Command::new("git");
    cmd.args(args)
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    for (key, value) in envs {
        cmd.env(key, value);
    }
    let mut child = cmd.spawn().map_err(spawn_error)?;
    if let Some(data) = stdin {
        if let Some(mut pipe) = child.stdin.take() {
            let data = data.to_vec();
            // Written on a thread so a chatty git can never deadlock against a full pipe.
            std::thread::spawn(move || {
                let _ = pipe.write_all(&data);
            });
        }
    }
    let out = child
        .wait_with_output()
        .map_err(io_err("waiting for git"))?;
    Ok(GitOutput {
        code: out.status.code().unwrap_or(-1),
        stdout: out.stdout,
        stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
    })
}

/// Like `run_git` but a non-zero exit becomes `WorkError::Git`.
pub fn run_git_ok(cwd: &Path, args: &[&str], stdin: Option<&[u8]>) -> Result<GitOutput> {
    let out = run_git(cwd, args, stdin, &[])?;
    if out.success() {
        Ok(out)
    } else {
        Err(WorkError::Git {
            cmd: describe(args),
            code: out.code,
            stderr: out.stderr,
        })
    }
}

/// Run git with the terminal's own stdin/stdout/stderr, for commands that show progress or may ask
/// for credentials (push, clone, fetch). Returns the exit code.
pub fn run_git_inherit(cwd: &Path, args: &[&str]) -> Result<i32> {
    let status = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .status()
        .map_err(spawn_error)?;
    Ok(status.code().unwrap_or(-1))
}

/// Paths are passed to Git as UTF-8 text. A path that is not valid UTF-8 is an `Invalid` error
/// instead of being converted lossily.
pub fn path_str(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| {
        WorkError::Invalid(format!(
            "path {} is not valid UTF-8, which WORK needs to pass it to Git",
            path.display()
        ))
    })
}

// ───────────────────────────── status parsing ─────────────────────────────

/// What `HEAD` points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Head {
    /// On a branch (also true for a repository without commits yet).
    Branch(String),
    /// Detached `HEAD`; `ship` and `rebase` refuse to run.
    Detached,
}

/// The kind of record in `git status --porcelain=v2` output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// Record type `1`: a changed tracked path.
    Ordinary,
    /// Record type `2`: a rename or copy (carries the original path).
    Renamed,
    /// Record type `u`: a merge conflict.
    Unmerged,
    /// Record type `?`: a file Git does not track.
    Untracked,
}

/// One changed path from `git status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusEntry {
    /// Which porcelain record this came from.
    pub kind: EntryKind,
    /// Index (staged) state letter; `.` = unchanged.
    pub index: char,
    /// Working-tree state letter; `.` = unchanged.
    pub worktree: char,
    /// Path relative to the repository root, exactly as Git reported it.
    pub path: String,
    /// Original path of a rename/copy.
    pub orig_path: Option<String>,
}

impl StatusEntry {
    /// Whether the index holds a change for this entry (ordinary or renamed, index letter not `.`).
    pub fn is_staged(&self) -> bool {
        matches!(self.kind, EntryKind::Ordinary | EntryKind::Renamed) && self.index != '.'
    }

    /// Two-letter label like `git status --short` (`??` for untracked).
    pub fn label(&self) -> String {
        if self.kind == EntryKind::Untracked {
            return "??".to_string();
        }
        let show = |c: char| if c == '.' { ' ' } else { c };
        format!("{}{}", show(self.index), show(self.worktree))
    }
}

/// Parsed `git status --porcelain=v2 --branch`: where `HEAD` is, how it relates to its upstream,
/// and every changed path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// Commit id of HEAD; `None` for a repository without commits.
    pub oid: Option<String>,
    /// Current branch or detached state.
    pub head: Head,
    /// e.g. `origin/feature`.
    pub upstream: Option<String>,
    /// Commits on this branch that its upstream lacks (`0` when there is no upstream).
    pub ahead: u32,
    /// Commits on the upstream that this branch lacks (`0` when there is no upstream).
    pub behind: u32,
    /// Changed paths, including untracked files.
    pub entries: Vec<StatusEntry>,
}

impl Status {
    /// The branch name, or `None` when `HEAD` is detached.
    pub fn branch(&self) -> Option<&str> {
        match &self.head {
            Head::Branch(name) => Some(name),
            Head::Detached => None,
        }
    }

    /// Anything other than untracked files (staged, unstaged or unmerged changes).
    pub fn has_tracked_changes(&self) -> bool {
        self.entries.iter().any(|e| e.kind != EntryKind::Untracked)
    }

    /// Whether any path is in a merge-conflict state.
    pub fn has_unmerged(&self) -> bool {
        self.entries.iter().any(|e| e.kind == EntryKind::Unmerged)
    }

    /// The untracked entries only.
    pub fn untracked(&self) -> Vec<&StatusEntry> {
        self.entries
            .iter()
            .filter(|e| e.kind == EntryKind::Untracked)
            .collect()
    }

    /// Every path that `git add -A` must be given to stage all these changes (both sides of a rename).
    pub fn change_paths(&self) -> Vec<String> {
        let mut paths = Vec::new();
        for entry in &self.entries {
            paths.push(entry.path.clone());
            if let Some(orig) = &entry.orig_path {
                paths.push(orig.clone());
            }
        }
        paths
    }
}

/// The `Precondition` error (exit code 3) used wherever Git reports a non-UTF-8 file name.
fn non_utf8_path_error() -> WorkError {
    WorkError::Precondition(
        "Git reported a file name that is not valid UTF-8. WORK cannot pass such a name back to Git safely and will not guess; rename that file or use plain git for this repository."
            .to_string(),
    )
}

/// NUL-separated names from `-z` output, kept exact (never lossily converted).
pub fn parse_nul_names(bytes: &[u8]) -> Result<Vec<String>> {
    let text = std::str::from_utf8(bytes).map_err(|_| non_utf8_path_error())?;
    Ok(text
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect())
}

/// Parse `git status --porcelain=v2 --branch -z` output.
///
/// Pure. Fails with `Precondition` on a non-UTF-8 name, and with `Failed` on a malformed record or
/// when no `branch.head` header is present. Ignored (`!`) records are skipped.
pub fn parse_status_v2(bytes: &[u8]) -> Result<Status> {
    // Paths must stay exact: a lossy conversion would make WORK stage or compare a different name.
    let text = std::str::from_utf8(bytes).map_err(|_| non_utf8_path_error())?;
    let records: Vec<&str> = text.split('\0').filter(|r| !r.is_empty()).collect();
    let mut oid: Option<String> = None;
    let mut head: Option<Head> = None;
    let mut upstream: Option<String> = None;
    let mut ahead = 0u32;
    let mut behind = 0u32;
    let mut entries = Vec::new();

    let bad = |rec: &str| WorkError::Failed(format!("unexpected line from git status: {rec:?}"));

    let mut i = 0;
    while i < records.len() {
        let rec = records[i];
        i += 1;
        if let Some(rest) = rec.strip_prefix("# ") {
            let mut it = rest.splitn(2, ' ');
            let key = it.next().unwrap_or("");
            let value = it.next().unwrap_or("");
            match key {
                "branch.oid" => {
                    oid = if value == "(initial)" {
                        None
                    } else {
                        Some(value.to_string())
                    }
                }
                "branch.head" => {
                    head = Some(if value == "(detached)" {
                        Head::Detached
                    } else {
                        Head::Branch(value.to_string())
                    })
                }
                "branch.upstream" => upstream = Some(value.to_string()),
                "branch.ab" => {
                    for token in value.split_whitespace() {
                        if let Some(n) = token.strip_prefix('+') {
                            ahead = n.parse().unwrap_or(0);
                        } else if let Some(n) = token.strip_prefix('-') {
                            behind = n.parse().unwrap_or(0);
                        }
                    }
                }
                _ => {}
            }
            continue;
        }

        let kind_char = rec.chars().next().ok_or_else(|| bad(rec))?;
        match kind_char {
            '1' | '2' | 'u' => {
                let (fields, kind) = match kind_char {
                    '1' => (9usize, EntryKind::Ordinary),
                    '2' => (10, EntryKind::Renamed),
                    _ => (11, EntryKind::Unmerged),
                };
                let parts: Vec<&str> = rec.splitn(fields, ' ').collect();
                if parts.len() < fields {
                    return Err(bad(rec));
                }
                let mut xy = parts[1].chars();
                let index = xy.next().ok_or_else(|| bad(rec))?;
                let worktree = xy.next().ok_or_else(|| bad(rec))?;
                let path = parts[fields - 1].to_string();
                let orig_path = if kind == EntryKind::Renamed {
                    let orig = records.get(i).ok_or_else(|| bad(rec))?;
                    i += 1;
                    Some((*orig).to_string())
                } else {
                    None
                };
                entries.push(StatusEntry {
                    kind,
                    index,
                    worktree,
                    path,
                    orig_path,
                });
            }
            '?' => {
                let path = rec.get(2..).ok_or_else(|| bad(rec))?.to_string();
                entries.push(StatusEntry {
                    kind: EntryKind::Untracked,
                    index: '?',
                    worktree: '?',
                    path,
                    orig_path: None,
                });
            }
            '!' => {} // ignored files are never requested; skip defensively
            _ => return Err(bad(rec)),
        }
    }

    let head =
        head.ok_or_else(|| WorkError::Failed("git status did not report a branch".to_string()))?;
    Ok(Status {
        oid,
        head,
        upstream,
        ahead,
        behind,
        entries,
    })
}

/// Name of a merge/rebase/cherry-pick/revert that is still in progress, from the git directory.
/// Only looks for marker files (`rebase-merge`, `rebase-apply`, `MERGE_HEAD`, `CHERRY_PICK_HEAD`,
/// `REVERT_HEAD`); no Git process is started.
pub fn operation_in_progress(git_dir: &Path) -> Option<&'static str> {
    let checks: [(&str, &str); 5] = [
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("MERGE_HEAD", "merge"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
    ];
    checks
        .iter()
        .find(|(entry, _)| git_dir.join(entry).exists())
        .map(|(_, name)| *name)
}

/// Resolved repository location.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoInfo {
    /// Top level of the working tree (`git rev-parse --show-toplevel`).
    pub root: PathBuf,
    /// Absolute path of the git directory; where `operation_in_progress` looks.
    pub git_dir: PathBuf,
}

#[cfg(test)]
mod status_tests {
    use super::*;

    fn fixture(records: &[&str]) -> Vec<u8> {
        let mut s = records.join("\0");
        s.push('\0');
        s.into_bytes()
    }

    #[test]
    fn parses_branch_headers_and_every_entry_kind() {
        let bytes = fixture(&[
            "# branch.oid abc123",
            "# branch.head feat/x",
            "# branch.upstream origin/feat/x",
            "# branch.ab +2 -1",
            "1 .M N... 100644 100644 100644 aaa bbb src/a.rs",
            "1 A. N... 000000 100644 100644 000 bbb new file.txt",
            "2 R. N... 100644 100644 100644 aaa bbb R100 new/name.rs",
            "old/name.rs",
            "u UU N... 100644 100644 100644 100644 a b c conflict.txt",
            "? untracked.txt",
        ]);
        let st = parse_status_v2(&bytes).unwrap();
        assert_eq!(st.oid.as_deref(), Some("abc123"));
        assert_eq!(st.branch(), Some("feat/x"));
        assert_eq!(st.upstream.as_deref(), Some("origin/feat/x"));
        assert_eq!((st.ahead, st.behind), (2, 1));
        assert_eq!(st.entries.len(), 5);

        assert_eq!(st.entries[0].path, "src/a.rs");
        assert!(!st.entries[0].is_staged());
        assert_eq!(st.entries[0].label(), " M");

        assert_eq!(st.entries[1].path, "new file.txt");
        assert!(st.entries[1].is_staged());

        assert_eq!(st.entries[2].kind, EntryKind::Renamed);
        assert_eq!(st.entries[2].path, "new/name.rs");
        assert_eq!(st.entries[2].orig_path.as_deref(), Some("old/name.rs"));

        assert_eq!(st.entries[3].kind, EntryKind::Unmerged);
        assert_eq!(st.entries[3].path, "conflict.txt");

        assert_eq!(st.entries[4].kind, EntryKind::Untracked);
        assert_eq!(st.entries[4].label(), "??");

        assert!(st.has_tracked_changes());
        assert!(st.has_unmerged());
        assert_eq!(st.untracked().len(), 1);
        let paths = st.change_paths();
        assert!(paths.contains(&"old/name.rs".to_string()));
        assert!(paths.contains(&"new/name.rs".to_string()));
    }

    #[test]
    fn detached_head_and_initial_commit() {
        let detached =
            parse_status_v2(&fixture(&["# branch.oid abc", "# branch.head (detached)"])).unwrap();
        assert_eq!(detached.head, Head::Detached);
        assert_eq!(detached.branch(), None);

        let unborn =
            parse_status_v2(&fixture(&["# branch.oid (initial)", "# branch.head main"])).unwrap();
        assert_eq!(unborn.oid, None);
        assert_eq!(unborn.branch(), Some("main"));
        assert!(!unborn.has_tracked_changes());
    }

    #[test]
    fn clean_repository_has_no_entries() {
        let st = parse_status_v2(&fixture(&["# branch.oid abc", "# branch.head main"])).unwrap();
        assert!(st.entries.is_empty());
        assert!(!st.has_tracked_changes());
    }

    #[test]
    fn missing_branch_header_and_garbage_are_errors() {
        assert!(parse_status_v2(&fixture(&["? file"])).is_err());
        assert!(parse_status_v2(&fixture(&["# branch.head main", "Z what"])).is_err());
        assert!(parse_status_v2(&fixture(&["# branch.head main", "1 .M too short"])).is_err());
    }

    #[test]
    fn operation_detection_looks_at_the_git_dir() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(operation_in_progress(dir.path()), None);
        std::fs::create_dir(dir.path().join("rebase-merge")).unwrap();
        assert_eq!(operation_in_progress(dir.path()), Some("rebase"));
        std::fs::remove_dir(dir.path().join("rebase-merge")).unwrap();
        std::fs::write(dir.path().join("MERGE_HEAD"), "x").unwrap();
        assert_eq!(operation_in_progress(dir.path()), Some("merge"));
    }
}

// ───────────────────────────── repository inspection ─────────────────────────────

/// Resolve the repository that contains `cwd`. Errors: `NotARepo` outside a repository,
/// `Precondition` inside a bare repository or a `.git` folder.
pub fn repo_info(cwd: &Path) -> Result<RepoInfo> {
    let out = run_git(
        cwd,
        &["rev-parse", "--show-toplevel", "--absolute-git-dir"],
        None,
        &[],
    )?;
    if !out.success() {
        let lower = out.stderr.to_lowercase();
        if lower.contains("not a git repository") {
            return Err(WorkError::NotARepo);
        }
        if lower.contains("must be run in a work tree") {
            return Err(WorkError::Precondition(
                "this is a bare repository or the inside of a .git folder (there is no working tree); run WORK inside a normal checkout"
                    .to_string(),
            ));
        }
        return Err(WorkError::Git {
            cmd: "rev-parse --show-toplevel".to_string(),
            code: out.code,
            stderr: out.stderr,
        });
    }
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let mut lines = text.lines();
    match (lines.next(), lines.next()) {
        (Some(root), Some(git_dir)) => Ok(RepoInfo {
            root: PathBuf::from(root.trim()),
            git_dir: PathBuf::from(git_dir.trim()),
        }),
        _ => Err(WorkError::NotARepo),
    }
}

/// `git status` for the whole repository, including every untracked file.
pub fn status(root: &Path) -> Result<Status> {
    let out = run_git_ok(
        root,
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--untracked-files=all",
        ],
        None,
    )?;
    parse_status_v2(&out.stdout)
}

/// Names of the configured remotes (`git remote`).
pub fn remotes(root: &Path) -> Result<Vec<String>> {
    let out = run_git_ok(root, &["remote"], None)?;
    Ok(out
        .stdout_text()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect())
}

/// Pick the remote to use: the configured one if it exists, else the only one, else stop.
pub fn choose_remote(configured: &str, remotes: &[String]) -> Result<String> {
    if remotes.is_empty() {
        return Err(WorkError::NoRemote);
    }
    if remotes.iter().any(|r| r == configured) {
        return Ok(configured.to_string());
    }
    if remotes.len() == 1 {
        return Ok(remotes[0].clone());
    }
    Err(WorkError::Precondition(format!(
        "the configured remote {configured:?} does not exist and there are several remotes ({}); run `work setup` to choose one",
        remotes.join(", ")
    )))
}

/// The remote a branch already pushes to: its upstream is `<remote>/<same branch name>` on a remote
/// that exists. `ship` uses it so a branch tracking, say, a fork remote keeps going there instead of
/// silently switching to the configured default remote. (Remote names may contain `/`, so the
/// comparison is made against the whole upstream string.)
pub fn upstream_remote(upstream: Option<&str>, branch: &str, remotes: &[String]) -> Option<String> {
    let upstream = upstream?;
    remotes
        .iter()
        .find(|remote| upstream == format!("{remote}/{branch}"))
        .cloned()
}

/// Whether the fully qualified ref (for example `refs/heads/main`) exists locally.
pub fn ref_exists(root: &Path, refname: &str) -> Result<bool> {
    let out = run_git(
        root,
        &["show-ref", "--verify", "--quiet", refname],
        None,
        &[],
    )?;
    Ok(out.success())
}

/// A branch exists locally or as a remote-tracking branch of `remote`.
pub fn branch_exists_anywhere(root: &Path, remote: &str, name: &str) -> Result<bool> {
    Ok(ref_exists(root, &format!("refs/heads/{name}"))?
        || ref_exists(root, &format!("refs/remotes/{remote}/{name}"))?)
}

/// `Some(sha)` when `rev` resolves to a commit.
pub fn rev_parse_opt(root: &Path, rev: &str) -> Result<Option<String>> {
    let spec = format!("{rev}^{{commit}}");
    let out = run_git(
        root,
        &["rev-parse", "--verify", "--quiet", &spec],
        None,
        &[],
    )?;
    Ok(if out.success() {
        Some(out.stdout_text())
    } else {
        None
    })
}

/// `git config --get <key>`; `None` when unset.
pub fn config_get(root: &Path, key: &str) -> Result<Option<String>> {
    let out = run_git(root, &["config", "--get", key], None, &[])?;
    Ok(if out.success() && !out.stdout_text().is_empty() {
        Some(out.stdout_text())
    } else {
        None
    })
}

/// Whether Git can work out who the commit author is (user.name / user.email).
pub fn identity_available(root: &Path) -> Result<bool> {
    let out = run_git(root, &["var", "GIT_AUTHOR_IDENT"], None, &[])?;
    Ok(out.success())
}

/// `refs/remotes/<remote>/HEAD` → `Some("main")`.
pub fn remote_head_branch(root: &Path, remote: &str) -> Result<Option<String>> {
    let target = format!("refs/remotes/{remote}/HEAD");
    let out = run_git(
        root,
        &["symbolic-ref", "--quiet", "--short", &target],
        None,
        &[],
    )?;
    if !out.success() {
        return Ok(None);
    }
    let text = out.stdout_text();
    let prefix = format!("{remote}/");
    Ok(Some(
        text.strip_prefix(&prefix).unwrap_or(&text).to_string(),
    ))
}

// ───────────────────────────── base branch detection ─────────────────────────────

/// Which rule produced the detected base branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseSource {
    /// `git.base_branch` from WORK's config, and it exists in this repository.
    Configured,
    /// The remote's default branch (`refs/remotes/<remote>/HEAD`).
    RemoteHead,
    /// Only `main` exists.
    Main,
    /// Only `master` exists.
    Master,
}

/// Outcome of base-branch detection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaseDetection {
    /// A base branch was determined, and by which rule.
    Found { name: String, source: BaseSource },
    /// Both `main` and `master` exist and nothing else decides: never guess.
    Ambiguous,
    /// No configured branch, no remote default, and neither `main` nor `master`.
    NotFound,
}

/// The inputs to `choose_base`, gathered separately so the decision itself stays pure.
pub struct BaseFacts<'a> {
    /// `git.base_branch` from the config, if set.
    pub configured: Option<&'a str>,
    /// Whether that branch exists locally or on the remote.
    pub configured_exists: bool,
    /// The remote's default branch name, if Git knows it.
    pub remote_head: Option<&'a str>,
    /// Whether `main` exists locally or on the remote.
    pub main_exists: bool,
    /// Whether `master` exists locally or on the remote.
    pub master_exists: bool,
}

/// Decision order: configured (if it exists) → remote HEAD → exactly one of main/master.
/// Pure; both `main` and `master` existing yields `Ambiguous` rather than a guess.
pub fn choose_base(f: &BaseFacts) -> BaseDetection {
    if let Some(c) = f.configured {
        if f.configured_exists {
            return BaseDetection::Found {
                name: c.to_string(),
                source: BaseSource::Configured,
            };
        }
    }
    if let Some(h) = f.remote_head {
        return BaseDetection::Found {
            name: h.to_string(),
            source: BaseSource::RemoteHead,
        };
    }
    match (f.main_exists, f.master_exists) {
        (true, false) => BaseDetection::Found {
            name: "main".to_string(),
            source: BaseSource::Main,
        },
        (false, true) => BaseDetection::Found {
            name: "master".to_string(),
            source: BaseSource::Master,
        },
        (true, true) => BaseDetection::Ambiguous,
        (false, false) => BaseDetection::NotFound,
    }
}

/// Gather the facts from the repository and decide. The flag says a configured base branch was set
/// but does not exist in this repository (so the caller can warn that it was ignored).
pub fn detect_base(
    root: &Path,
    remote: &str,
    configured: Option<&str>,
) -> Result<(BaseDetection, bool)> {
    let configured_exists = match configured {
        Some(c) => branch_exists_anywhere(root, remote, c)?,
        None => false,
    };
    let remote_head = remote_head_branch(root, remote)?;
    let main_exists = branch_exists_anywhere(root, remote, "main")?;
    let master_exists = branch_exists_anywhere(root, remote, "master")?;
    let detection = choose_base(&BaseFacts {
        configured,
        configured_exists,
        remote_head: remote_head.as_deref(),
        main_exists,
        master_exists,
    });
    let configured_missing = configured.is_some() && !configured_exists;
    Ok((detection, configured_missing))
}

/// Turn a detection into a name or a clear stop: `Ambiguous` and `NotFound` become `Precondition`
/// errors (exit code 3) that point at `work setup`.
pub fn require_base(detection: BaseDetection) -> Result<String> {
    match detection {
        BaseDetection::Found { name, .. } => Ok(name),
        BaseDetection::Ambiguous => Err(WorkError::Precondition(
            "cannot tell the base branch: both `main` and `master` exist and the remote has no default branch set; set it with `work setup`".to_string(),
        )),
        BaseDetection::NotFound => Err(WorkError::Precondition(
            "cannot determine the base branch (no remote default, no `main`, no `master`); set it with `work setup`".to_string(),
        )),
    }
}

// ───────────────────────────── branch names ─────────────────────────────

/// Cheap checks that run before asking Git, so odd input never reaches a Git argument.
/// Pure; returns a user-readable reason on rejection. This is a safety pre-filter (empty, leading
/// `-`, whitespace or control characters, `@{`, `@`), not a full ref-name validator; see
/// `check_ref_format_branch` for Git's own rules.
pub fn precheck_branch_name(name: &str) -> std::result::Result<(), String> {
    if name.is_empty() {
        Err("the branch name is empty".to_string())
    } else if name.starts_with('-') {
        Err("a branch name must not start with '-'".to_string())
    } else if name.chars().any(|c| c.is_whitespace() || c.is_control()) {
        Err("a branch name must not contain spaces or control characters".to_string())
    } else if name.contains("@{") || name == "@" {
        Err("a branch name must not contain '@{' or be '@'".to_string())
    } else {
        Ok(())
    }
}

/// Git's own branch-name validation (`git check-ref-format --branch`). Works outside a repository.
pub fn check_ref_format_branch(cwd: &Path, name: &str) -> Result<bool> {
    if precheck_branch_name(name).is_err() {
        return Ok(false);
    }
    let out = run_git(cwd, &["check-ref-format", "--branch", name], None, &[])?;
    Ok(out.success())
}

/// Answer from `remote_branch_exists`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteBranchCheck {
    /// The remote has the branch.
    Exists,
    /// The remote answered and does not have the branch (`ls-remote` exit code 2).
    Missing,
    /// Could not be checked (offline, authentication needed, ...); carries Git's message.
    Unknown(String),
}

/// Ask the remote whether `refs/heads/<name>` exists. Never prompts for credentials.
/// Touches the network (`git ls-remote`); a failure is reported as `Unknown`, not as an error.
pub fn remote_branch_exists(root: &Path, remote: &str, name: &str) -> Result<RemoteBranchCheck> {
    let target = format!("refs/heads/{name}");
    let out = run_git(
        root,
        &["ls-remote", "--exit-code", "--heads", remote, &target],
        None,
        &[("GIT_TERMINAL_PROMPT", "0")],
    )?;
    Ok(match out.code {
        0 => RemoteBranchCheck::Exists,
        2 => RemoteBranchCheck::Missing,
        _ => RemoteBranchCheck::Unknown(if out.stderr.is_empty() {
            format!("git ls-remote exited with {}", out.code)
        } else {
            out.stderr
        }),
    })
}

#[cfg(test)]
mod inspect_tests {
    use super::*;

    fn facts<'a>(
        configured: Option<&'a str>,
        configured_exists: bool,
        remote_head: Option<&'a str>,
        main_exists: bool,
        master_exists: bool,
    ) -> BaseFacts<'a> {
        BaseFacts {
            configured,
            configured_exists,
            remote_head,
            main_exists,
            master_exists,
        }
    }

    fn found(name: &str, source: BaseSource) -> BaseDetection {
        BaseDetection::Found {
            name: name.to_string(),
            source,
        }
    }

    #[test]
    fn base_detection_order() {
        assert_eq!(
            choose_base(&facts(Some("develop"), true, Some("main"), true, true)),
            found("develop", BaseSource::Configured)
        );
        // configured but missing in this repo → falls through
        assert_eq!(
            choose_base(&facts(Some("develop"), false, Some("trunk"), false, false)),
            found("trunk", BaseSource::RemoteHead)
        );
        assert_eq!(
            choose_base(&facts(None, false, None, true, false)),
            found("main", BaseSource::Main)
        );
        assert_eq!(
            choose_base(&facts(None, false, None, false, true)),
            found("master", BaseSource::Master)
        );
    }

    #[test]
    fn base_detection_never_guesses() {
        assert_eq!(
            choose_base(&facts(None, false, None, true, true)),
            BaseDetection::Ambiguous
        );
        assert_eq!(
            choose_base(&facts(None, false, None, false, false)),
            BaseDetection::NotFound
        );
        assert!(require_base(BaseDetection::Ambiguous).is_err());
        assert!(require_base(BaseDetection::NotFound).is_err());
        assert_eq!(
            require_base(found("main", BaseSource::Main)).unwrap(),
            "main"
        );
    }

    #[test]
    fn remote_choice() {
        let one = vec!["upstream".to_string()];
        let two = vec!["origin".to_string(), "fork".to_string()];
        assert!(matches!(
            choose_remote("origin", &[]),
            Err(WorkError::NoRemote)
        ));
        assert_eq!(choose_remote("origin", &two).unwrap(), "origin");
        assert_eq!(choose_remote("origin", &one).unwrap(), "upstream");
        assert!(choose_remote("gone", &two).is_err());
    }

    #[test]
    fn branch_name_prechecks() {
        assert!(precheck_branch_name("feature/x-1").is_ok());
        assert!(precheck_branch_name("").is_err());
        assert!(precheck_branch_name("-rf").is_err());
        assert!(precheck_branch_name("has space").is_err());
        assert!(precheck_branch_name("a@{u}").is_err());
        assert!(precheck_branch_name("@").is_err());
        assert!(precheck_branch_name("tab\there").is_err());
    }
}

// ───────────────────────────── changes: branch, stage, commit, push ─────────────────────────────

impl Status {
    /// Paths that still need `git add -A`: untracked files and anything changed in the working tree.
    /// Fully staged entries are skipped (git rejects a pathspec that matches nothing).
    pub fn paths_to_stage(&self) -> Vec<String> {
        let mut paths = Vec::new();
        for entry in &self.entries {
            if entry.kind == EntryKind::Untracked || entry.worktree != '.' {
                paths.push(entry.path.clone());
                if entry.kind == EntryKind::Renamed {
                    if let Some(orig) = &entry.orig_path {
                        paths.push(orig.clone());
                    }
                }
            }
        }
        paths
    }
}

/// Create and switch to a new branch from the current `HEAD` (`git switch -c`). The name goes
/// through `precheck_branch_name` first.
pub fn switch_create(root: &Path, name: &str) -> Result<()> {
    precheck_branch_name(name).map_err(WorkError::Invalid)?;
    run_git_ok(root, &["switch", "-c", name], None)?;
    Ok(())
}

/// Stage exactly `paths` (additions, modifications and deletions). Pathspecs are literal, so a file
/// named `*.rs` or `:(glob)x` is treated as a file name, and `.gitignore` is still respected.
pub fn stage_paths(root: &Path, paths: &[String]) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut input: Vec<u8> = Vec::new();
    for path in paths {
        input.extend_from_slice(path.as_bytes());
        input.push(0);
    }
    run_git_ok(
        root,
        &[
            "--literal-pathspecs",
            "add",
            "-A",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ],
        Some(&input),
    )?;
    Ok(())
}

/// Everything currently staged, as raw path names (renames appear as delete + add).
pub fn staged_names(root: &Path) -> Result<Vec<String>> {
    let out = run_git_ok(
        root,
        &["diff", "--cached", "--name-only", "--no-renames", "-z"],
        None,
    )?;
    parse_nul_names(&out.stdout)
}

/// Staged paths that were not part of the previewed change set (sorted, de-duplicated).
pub fn unexpected_staged(expected: &[String], actual: &[String]) -> Vec<String> {
    let mut extra: Vec<String> = actual
        .iter()
        .filter(|p| !expected.contains(p))
        .cloned()
        .collect();
    extra.sort();
    extra.dedup();
    extra
}

/// `git diff --cached --name-status` and `--stat`, for the pre-commit summary.
pub fn staged_summary(root: &Path) -> Result<(String, String)> {
    let names = run_git_ok(root, &["diff", "--cached", "--name-status"], None)?;
    let stat = run_git_ok(root, &["diff", "--cached", "--stat"], None)?;
    Ok((names.stdout_text(), stat.stdout_text()))
}

/// Show the full staged diff using Git's normal pager behaviour.
pub fn show_staged_diff(root: &Path) -> Result<()> {
    run_git_inherit(root, &["diff", "--cached"])?;
    Ok(())
}

/// Commit what is staged. The message goes through stdin and `--cleanup=whitespace`, so a message
/// such as `#123 fix` keeps its first character (the default cleanup would drop `#` lines). Hooks
/// run normally; `--no-verify` is never used.
pub fn commit(root: &Path, message: &str) -> Result<GitOutput> {
    let out = run_git(
        root,
        &["commit", "--cleanup=whitespace", "-F", "-"],
        Some(message.as_bytes()),
        &[],
    )?;
    if out.success() {
        return Ok(out);
    }
    let stdout = out.stdout_text();
    let detail = [stdout.as_str(), out.stderr.as_str()]
        .iter()
        .filter(|s| !s.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    Err(WorkError::Git {
        cmd: "commit".to_string(),
        code: out.code,
        stderr: detail,
    })
}

/// The `git push` arguments for a feature branch. The destination is always named explicitly, so
/// `push.default` can never send a feature branch to the base branch. There is no force option.
pub fn push_args(remote: &str, branch: &str, upstream: Option<&str>) -> Vec<String> {
    let already_tracking = format!("{remote}/{branch}");
    if upstream == Some(already_tracking.as_str()) {
        vec!["push".to_string(), remote.to_string(), branch.to_string()]
    } else {
        vec![
            "push".to_string(),
            "--set-upstream".to_string(),
            remote.to_string(),
            branch.to_string(),
        ]
    }
}

/// Push with the terminal attached (progress and credential prompts work). Returns Git's exit code.
pub fn push(root: &Path, remote: &str, branch: &str, upstream: Option<&str>) -> Result<i32> {
    let args = push_args(remote, branch, upstream);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_git_inherit(root, &refs)
}

/// The two commits compared after a push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushVerification {
    /// Commit id of local `HEAD`.
    pub head: Option<String>,
    /// Commit id of the remote-tracking ref for the pushed branch.
    pub remote: Option<String>,
}

impl PushVerification {
    /// `true` only when both sides resolved and are the same commit.
    pub fn matches(&self) -> bool {
        self.head.is_some() && self.head == self.remote
    }
}

/// Compare `HEAD` with the remote-tracking ref that a successful push just updated.
pub fn verify_push(root: &Path, remote: &str, branch: &str) -> Result<PushVerification> {
    Ok(PushVerification {
        head: rev_parse_opt(root, "HEAD")?,
        remote: rev_parse_opt(root, &format!("refs/remotes/{remote}/{branch}"))?,
    })
}

/// First seven characters of a commit id (or the whole string if shorter), for display.
pub fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// `git fetch <remote>` with the terminal attached (touches the network; credential prompts work).
/// Returns Git's exit code.
pub fn fetch(root: &Path, remote: &str) -> Result<i32> {
    run_git_inherit(root, &["fetch", remote])
}

/// `git merge-base --is-ancestor`: exit 0 = yes, 1 = no, anything else is an error.
pub fn is_ancestor(root: &Path, ancestor: &str, descendant: &str) -> Result<bool> {
    let out = run_git(
        root,
        &["merge-base", "--is-ancestor", ancestor, descendant],
        None,
        &[],
    )?;
    match out.code {
        0 => Ok(true),
        1 => Ok(false),
        code => Err(WorkError::Git {
            cmd: "merge-base --is-ancestor".to_string(),
            code,
            stderr: out.stderr,
        }),
    }
}

#[cfg(test)]
mod change_tests {
    use super::*;

    #[test]
    fn push_uses_set_upstream_unless_already_tracking_the_same_branch() {
        assert_eq!(
            push_args("origin", "feat", None),
            ["push", "--set-upstream", "origin", "feat"]
        );
        assert_eq!(
            push_args("origin", "feat", Some("origin/feat")),
            ["push", "origin", "feat"]
        );
        // a branch created from main still tracks origin/main: must not push into main
        assert_eq!(
            push_args("origin", "feat", Some("origin/main")),
            ["push", "--set-upstream", "origin", "feat"]
        );
    }

    #[test]
    fn push_never_contains_a_force_option() {
        for upstream in [None, Some("origin/feat"), Some("origin/main")] {
            for arg in push_args("origin", "feat", upstream) {
                assert!(!arg.starts_with("--force"), "{arg}");
                assert_ne!(arg, "-f");
                assert!(!arg.starts_with('+'), "{arg}");
            }
        }
    }

    #[test]
    fn unexpected_staged_files_are_reported_sorted_and_unique() {
        let expected = vec!["a.rs".to_string(), "b.rs".to_string()];
        let actual = vec![
            "b.rs".to_string(),
            "z.env".to_string(),
            "c.rs".to_string(),
            "z.env".to_string(),
        ];
        assert_eq!(unexpected_staged(&expected, &actual), ["c.rs", "z.env"]);
        assert!(unexpected_staged(&expected, &expected).is_empty());
    }

    #[test]
    fn only_unstaged_or_untracked_paths_need_staging() {
        let mut bytes = String::new();
        for rec in [
            "# branch.oid abc",
            "# branch.head main",
            "1 M. N... 100644 100644 100644 a b already_staged.rs",
            "1 .M N... 100644 100644 100644 a b modified.rs",
            "1 .D N... 100644 000000 000000 a b deleted.rs",
            "2 R. N... 100644 100644 100644 a b R100 renamed_new.rs",
            "renamed_old.rs",
            "? brand_new.rs",
        ] {
            bytes.push_str(rec);
            bytes.push('\0');
        }
        let st = parse_status_v2(bytes.as_bytes()).unwrap();
        assert_eq!(
            st.paths_to_stage(),
            ["modified.rs", "deleted.rs", "brand_new.rs"]
        );
        // but the expected staged set still knows both sides of the rename
        assert!(st.change_paths().contains(&"renamed_old.rs".to_string()));
    }

    #[test]
    fn a_branch_keeps_pushing_to_the_remote_it_already_tracks() {
        let remotes = vec![
            "origin".to_string(),
            "fork".to_string(),
            "team/mirror".to_string(),
        ];
        assert_eq!(
            upstream_remote(Some("fork/feat"), "feat", &remotes).as_deref(),
            Some("fork")
        );
        assert_eq!(
            upstream_remote(Some("team/mirror/feat"), "feat", &remotes).as_deref(),
            Some("team/mirror")
        );
        // tracking a different branch name (for example the base) does not count
        assert_eq!(upstream_remote(Some("origin/main"), "feat", &remotes), None);
        assert_eq!(upstream_remote(Some("gone/feat"), "feat", &remotes), None);
        assert_eq!(upstream_remote(None, "feat", &remotes), None);
    }

    #[test]
    fn file_names_that_are_not_utf8_are_refused_not_mangled() {
        assert_eq!(
            parse_nul_names(b"a.txt\0b c.txt\0").unwrap(),
            ["a.txt", "b c.txt"]
        );
        assert!(matches!(
            parse_nul_names(b"ok.txt\0bad\xff.txt\0"),
            Err(WorkError::Precondition(_))
        ));

        let mut status = b"# branch.oid abc\0# branch.head main\0".to_vec();
        status.extend_from_slice(b"? bad\xff.txt\0");
        assert!(matches!(
            parse_status_v2(&status),
            Err(WorkError::Precondition(_))
        ));
    }

    #[test]
    fn short_sha_is_seven_characters_or_less() {
        assert_eq!(short_sha("0123456789abcdef"), "0123456");
        assert_eq!(short_sha("abc"), "abc");
    }

    #[test]
    fn push_verification_needs_both_sides_equal() {
        let same = PushVerification {
            head: Some("a".into()),
            remote: Some("a".into()),
        };
        assert!(same.matches());
        let behind = PushVerification {
            head: Some("a".into()),
            remote: Some("b".into()),
        };
        assert!(!behind.matches());
        let none = PushVerification {
            head: None,
            remote: None,
        };
        assert!(!none.matches());
    }
}

// ───────────────────────────── rebase expectations ─────────────────────────────

/// What `work rebase` expects the repository to look like afterwards. Stored in the session request
/// so the runner's verifier can check the real Git state once Claude has exited.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RebaseExpect {
    /// The local branch that must still be checked out afterwards.
    pub branch: String,
    /// Remote the branch is pushed to.
    pub push_remote: String,
    /// Branch name on the push remote (usually the same as `branch`).
    pub upstream_branch: String,
    /// Remote that holds the base branch (differs from `push_remote` for fork pull requests).
    pub base_remote: String,
    /// Branch the work was rebased onto.
    pub base_branch: String,
    /// Commit id of `HEAD` before Claude ran (the value the pinned lease is based on).
    pub head_before: String,
}

// ───────────────────────────── cloning ─────────────────────────────

/// Clone one branch from the network into `dest` (`dest` must not exist; Git creates it). The
/// terminal stays attached so Git's progress and any credential prompt work; WORK never asks for,
/// stores or prints credentials. Returns Git's exit code.
pub fn clone_branch(url: &str, branch: &str, dest: &Path) -> Result<i32> {
    precheck_branch_name(branch).map_err(WorkError::Invalid)?;
    let dest_text = path_str(dest)?;
    let cwd = dest
        .parent()
        .ok_or_else(|| WorkError::Invalid(format!("{} has no parent directory", dest.display())))?;
    run_git_inherit(
        cwd,
        &[
            "clone",
            "--branch",
            branch,
            "--single-branch",
            "--",
            url,
            dest_text,
        ],
    )
}

/// Make another working copy from an existing local clone (Git hard-links the objects where it can,
/// so this is near-instant) and point `origin` at the real remote URL. The copy is an independent
/// repository: it shares no files with `source` and does not depend on it afterwards.
pub fn clone_local_copy(source: &Path, branch: &str, dest: &Path, real_url: &str) -> Result<()> {
    precheck_branch_name(branch).map_err(WorkError::Invalid)?;
    if real_url.starts_with('-') {
        return Err(WorkError::Invalid(format!(
            "{real_url:?} is not a valid repository URL"
        )));
    }
    let source_text = path_str(source)?;
    let dest_text = path_str(dest)?;
    let cwd = dest
        .parent()
        .ok_or_else(|| WorkError::Invalid(format!("{} has no parent directory", dest.display())))?;
    run_git_ok(
        cwd,
        &[
            "clone",
            "--quiet",
            "--branch",
            branch,
            "--single-branch",
            "--",
            source_text,
            dest_text,
        ],
        None,
    )?;
    run_git_ok(dest, &["remote", "set-url", "origin", real_url], None)?;
    Ok(())
}

/// What a clone looks like afterwards: the checked-out branch and the URL of `origin`.
pub fn clone_summary(repo: &Path) -> Result<(Option<String>, Option<String>)> {
    let head = run_git(repo, &["rev-parse", "--abbrev-ref", "HEAD"], None, &[])?;
    let branch = if head.success() {
        Some(head.stdout_text())
    } else {
        None
    };
    Ok((branch, config_get(repo, "remote.origin.url")?))
}

#[cfg(test)]
mod clone_tests {
    use super::*;

    #[test]
    fn unsafe_branch_names_are_rejected_before_git_is_started() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("x");
        assert!(matches!(
            clone_branch("https://example.com/r.git", "-bad", &dest),
            Err(WorkError::Invalid(_))
        ));
        assert!(matches!(
            clone_local_copy(tmp.path(), "has space", &dest, "https://example.com/r.git"),
            Err(WorkError::Invalid(_))
        ));
        assert!(matches!(
            clone_local_copy(tmp.path(), "main", &dest, "-oProxyCommand=x"),
            Err(WorkError::Invalid(_))
        ));
    }
}

// ───────────────────────────── rebase post-run report ─────────────────────────────

/// Read-only facts about the repository after `work rebase` ran. WORK trusts these, not what Claude said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebaseReport {
    /// Current branch; `None` when `HEAD` is detached.
    pub branch: Option<String>,
    /// Commit id of `HEAD`.
    pub head: Option<String>,
    /// `rebase`, `merge`, ... when one is still in progress.
    pub operation: Option<String>,
    /// Staged, unstaged or unmerged changes exist (untracked files do not count).
    pub tracked_changes: bool,
    /// `None` = the base ref could not be found to compare against.
    pub on_top_of_base: Option<bool>,
    /// Commit of `<push_remote>/<upstream_branch>` after a best-effort fetch.
    pub remote_sha: Option<String>,
    /// Set when the fetch failed (the remote-tracking ref may then be stale).
    pub fetch_note: Option<String>,
}

/// Inspect the repository after Claude exited. Only read-only commands, plus one best-effort
/// `git fetch` (never prompting for credentials) so the remote-tracking ref is current.
pub fn rebase_report(root: &Path, expect: &RebaseExpect) -> Result<RebaseReport> {
    let repo = repo_info(root)?;
    let st = status(&repo.root)?;
    let operation = operation_in_progress(&repo.git_dir).map(str::to_string);

    let fetch = run_git(
        &repo.root,
        &["fetch", "--quiet", &expect.push_remote],
        None,
        &[("GIT_TERMINAL_PROMPT", "0")],
    )?;
    let fetch_note = if fetch.success() {
        None
    } else {
        Some(
            fetch
                .stderr
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("git fetch failed")
                .to_string(),
        )
    };

    let base_ref = format!("refs/remotes/{}/{}", expect.base_remote, expect.base_branch);
    let on_top_of_base = if rev_parse_opt(&repo.root, &base_ref)?.is_some() {
        Some(is_ancestor(&repo.root, &base_ref, "HEAD")?)
    } else {
        None
    };
    let remote_ref = format!(
        "refs/remotes/{}/{}",
        expect.push_remote, expect.upstream_branch
    );
    Ok(RebaseReport {
        branch: st.branch().map(str::to_string),
        head: rev_parse_opt(&repo.root, "HEAD")?,
        operation,
        tracked_changes: st.has_tracked_changes(),
        on_top_of_base,
        remote_sha: rev_parse_opt(&repo.root, &remote_ref)?,
        fetch_note,
    })
}

/// Everything that contradicts "the rebase was done and pushed". Empty = the state supports it.
/// Pure. The runner uses this to turn a Claude "success" into a failure when Git disagrees.
pub fn evaluate_report(expect: &RebaseExpect, r: &RebaseReport) -> Vec<String> {
    let mut problems = Vec::new();
    match &r.branch {
        Some(b) if *b == expect.branch => {}
        Some(b) => problems.push(format!(
            "the current branch is {b}, expected {}",
            expect.branch
        )),
        None => problems.push("HEAD is detached".to_string()),
    }
    if let Some(op) = &r.operation {
        problems.push(format!("a {op} is still in progress"));
    }
    if r.tracked_changes {
        problems.push("there are uncommitted or unmerged changes".to_string());
    }
    let base = format!("{}/{}", expect.base_remote, expect.base_branch);
    match r.on_top_of_base {
        Some(true) => {}
        Some(false) => problems.push(format!("the branch is not on top of {base}")),
        None => problems.push(format!(
            "{base} was not found, so the rebase cannot be checked"
        )),
    }
    let target = format!("{}/{}", expect.push_remote, expect.upstream_branch);
    match (&r.head, &r.remote_sha) {
        (Some(h), Some(remote)) if h == remote => {}
        (_, Some(_)) => problems.push(format!(
            "HEAD is not pushed: {target} points at a different commit"
        )),
        (_, None) => problems.push(format!(
            "{target} was not found, so the push cannot be checked"
        )),
    }
    problems
}

/// The report as lines for the window and `status.json`. Pure formatting.
pub fn report_lines(expect: &RebaseExpect, r: &RebaseReport) -> Vec<String> {
    let base = format!("{}/{}", expect.base_remote, expect.base_branch);
    let target = format!("{}/{}", expect.push_remote, expect.upstream_branch);
    let head = r.head.as_deref().map(short_sha).unwrap_or("?");
    let mut lines = vec![
        format!(
            "Branch:                {}   HEAD {head} (was {})",
            r.branch.as_deref().unwrap_or("(detached)"),
            short_sha(&expect.head_before)
        ),
        format!(
            "Rebase in progress:    {}",
            match &r.operation {
                Some(op) => format!("yes ({op})"),
                None => "no".to_string(),
            }
        ),
        format!(
            "Working tree:          {}",
            if r.tracked_changes {
                "has uncommitted or unmerged changes"
            } else {
                "clean"
            }
        ),
        format!(
            "On top of {base}: {}",
            match r.on_top_of_base {
                Some(true) => "yes",
                Some(false) => "no",
                None => "unknown",
            }
        ),
        format!(
            "Pushed to {target}: {}",
            match (&r.head, &r.remote_sha) {
                (Some(h), Some(remote)) if h == remote => "yes (same commit as HEAD)",
                (_, Some(_)) => "no (different commit)",
                (_, None) => "unknown",
            }
        ),
    ];
    if let Some(note) = &r.fetch_note {
        lines.push(format!(
            "Note: could not refresh {target} ({note}); the push check may be out of date"
        ));
    }
    lines
}

#[cfg(test)]
mod rebase_report_tests {
    use super::*;

    fn expect() -> RebaseExpect {
        RebaseExpect {
            branch: "feat".into(),
            push_remote: "origin".into(),
            upstream_branch: "feat".into(),
            base_remote: "origin".into(),
            base_branch: "main".into(),
            head_before: "9f8e7d6aaaaaaaa".into(),
        }
    }

    fn good() -> RebaseReport {
        RebaseReport {
            branch: Some("feat".into()),
            head: Some("1a2b3c4dddd".into()),
            operation: None,
            tracked_changes: false,
            on_top_of_base: Some(true),
            remote_sha: Some("1a2b3c4dddd".into()),
            fetch_note: None,
        }
    }

    #[test]
    fn a_finished_pushed_rebase_has_no_problems() {
        assert!(evaluate_report(&expect(), &good()).is_empty());
    }

    #[test]
    fn every_contradiction_is_reported() {
        let e = expect();
        let cases: Vec<(RebaseReport, &str)> = vec![
            (
                RebaseReport {
                    branch: Some("other".into()),
                    ..good()
                },
                "current branch is other",
            ),
            (
                RebaseReport {
                    branch: None,
                    ..good()
                },
                "detached",
            ),
            (
                RebaseReport {
                    operation: Some("rebase".into()),
                    ..good()
                },
                "rebase is still in progress",
            ),
            (
                RebaseReport {
                    tracked_changes: true,
                    ..good()
                },
                "uncommitted or unmerged",
            ),
            (
                RebaseReport {
                    on_top_of_base: Some(false),
                    ..good()
                },
                "not on top of origin/main",
            ),
            (
                RebaseReport {
                    on_top_of_base: None,
                    ..good()
                },
                "cannot be checked",
            ),
            (
                RebaseReport {
                    remote_sha: Some("different".into()),
                    ..good()
                },
                "not pushed",
            ),
            (
                RebaseReport {
                    remote_sha: None,
                    ..good()
                },
                "push cannot be checked",
            ),
        ];
        for (report, needle) in cases {
            let problems = evaluate_report(&e, &report).join(" | ");
            assert!(problems.contains(needle), "{needle} not in {problems}");
        }
    }

    #[test]
    fn several_problems_are_all_listed() {
        let report = RebaseReport {
            operation: Some("rebase".into()),
            tracked_changes: true,
            remote_sha: Some("x".into()),
            ..good()
        };
        assert_eq!(evaluate_report(&expect(), &report).len(), 3);
    }

    #[test]
    fn report_lines_are_readable_and_mention_a_stale_fetch() {
        let mut report = good();
        report.fetch_note = Some("could not resolve host".into());
        let lines = report_lines(&expect(), &report);
        assert!(
            lines[0].contains("feat")
                && lines[0].contains("1a2b3c4")
                && lines[0].contains("9f8e7d6")
        );
        assert!(lines
            .iter()
            .any(|l| l.contains("Pushed to origin/feat: yes")));
        assert!(lines.iter().any(|l| l.contains("could not resolve host")));
    }
}

// ───────────────────────────── registry and setup support ─────────────────────────────

/// Absolute path of a file inside the Git directory (`git rev-parse --git-path <name>`), so it is
/// right for worktrees and submodules too. The file need not exist.
pub fn git_path(root: &Path, name: &str) -> Result<PathBuf> {
    let out = run_git_ok(root, &["rev-parse", "--git-path", name], None)?;
    let text = out.stdout_text();
    let path = PathBuf::from(&text);
    Ok(if path.is_absolute() {
        path
    } else {
        root.join(path)
    })
}

/// The URL of `origin` (or of the first remote when there is no `origin`), with any embedded
/// credentials removed. `None` when the repository has no remote.
pub fn remote_url(root: &Path) -> Result<Option<String>> {
    let remotes = remotes(root)?;
    let Some(name) = remotes
        .iter()
        .find(|r| r.as_str() == "origin")
        .or_else(|| remotes.first())
    else {
        return Ok(None);
    };
    let out = run_git(root, &["remote", "get-url", "--", name], None, &[])?;
    if !out.success() || out.stdout_text().is_empty() {
        return Ok(None);
    }
    Ok(Some(crate::services::sanitize::strip_url_credentials(
        &out.stdout_text(),
    )))
}

/// The branch the repository's remote calls its default (`refs/remotes/<remote>/HEAD`), if known.
pub fn default_branch(root: &Path) -> Result<Option<String>> {
    let remotes = remotes(root)?;
    let Some(name) = remotes
        .iter()
        .find(|r| r.as_str() == "origin")
        .or_else(|| remotes.first())
    else {
        return Ok(None);
    };
    remote_head_branch(root, name)
}

/// Clone `url` into `dest` with Git's output captured and credential prompts disabled, so it is
/// safe to run behind the TUI. `dest` must not exist or must be an empty directory; its parent is
/// created. `branch` limits the clone to one branch. A non-zero exit is returned, not raised.
pub fn clone_captured(url: &str, dest: &Path, branch: Option<&str>) -> Result<GitOutput> {
    if url.trim().is_empty() || url.starts_with('-') {
        return Err(WorkError::Invalid(format!(
            "{url:?} is not a usable clone URL"
        )));
    }
    if let Some(b) = branch {
        precheck_branch_name(b).map_err(WorkError::Invalid)?;
    }
    let dest_text = path_str(dest)?;
    let parent = dest
        .parent()
        .ok_or_else(|| WorkError::Invalid(format!("{} has no parent directory", dest.display())))?;
    std::fs::create_dir_all(parent).map_err(io_err(format!("creating {}", parent.display())))?;
    let mut args: Vec<&str> = vec!["clone"];
    if let Some(b) = branch {
        args.extend(["--branch", b, "--single-branch"]);
    }
    args.extend(["--", url, dest_text]);
    run_git(parent, &args, None, &[("GIT_TERMINAL_PROMPT", "0")])
}

/// Full commit id of `HEAD`; `None` in a repository without commits.
pub fn head_commit(root: &Path) -> Result<Option<String>> {
    rev_parse_opt(root, "HEAD")
}

// ───────────────────────────── main repositories and task worktrees ─────────────────────────────

/// Like [`run_git`] but the process is killed after `seconds`; a timed-out command comes back as
/// exit code `-1` with `timed out after N s` as its standard error. Used for everything that talks
/// to a remote, so an unreachable server can never hang WORK. Credential prompts are disabled.
pub fn run_git_timeout(
    cwd: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
    seconds: u64,
) -> Result<GitOutput> {
    use std::io::Read;
    use std::time::{Duration, Instant};
    let mut cmd = Command::new("git");
    cmd.args(args)
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env(
            "GIT_SSH_COMMAND",
            "ssh -o BatchMode=yes -o ConnectTimeout=15",
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in envs {
        cmd.env(key, value);
    }
    let mut child = cmd.spawn().map_err(spawn_error)?;
    let mut out = child.stdout.take().expect("piped");
    let mut err = child.stderr.take().expect("piped");
    let out_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.read_to_end(&mut buf);
        buf
    });
    let err_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = err.read_to_end(&mut buf);
        buf
    });
    let started = Instant::now();
    let mut timed_out = false;
    let code = loop {
        if let Some(status) = child.try_wait().map_err(io_err("waiting for git"))? {
            break status.code().unwrap_or(-1);
        }
        if started.elapsed() > Duration::from_secs(seconds) {
            let _ = child.kill();
            let _ = child.wait();
            timed_out = true;
            break -1;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let stdout = out_thread.join().unwrap_or_default();
    let stderr_bytes = err_thread.join().unwrap_or_default();
    let stderr = if timed_out {
        format!("timed out after {seconds} s")
    } else {
        String::from_utf8_lossy(&stderr_bytes).trim().to_string()
    };
    Ok(GitOutput {
        code,
        stdout,
        stderr,
    })
}

/// How long network commands (`fetch`) may take before they are abandoned.
pub const NETWORK_TIMEOUT_SECONDS: u64 = 90;

/// `git fetch --prune <remote>` with captured output and a timeout.
pub fn fetch_captured(root: &Path, remote: &str) -> Result<GitOutput> {
    run_git_timeout(
        root,
        &["fetch", "--prune", "--quiet", remote],
        &[],
        NETWORK_TIMEOUT_SECONDS,
    )
}

/// `git merge --ff-only <rev>`: moves the checked-out branch forward or fails; never creates a
/// merge commit and never touches local changes that conflict (Git refuses instead).
pub fn merge_ff_only(root: &Path, rev: &str) -> Result<GitOutput> {
    run_git(root, &["merge", "--ff-only", "--quiet", rev], None, &[])
}

/// `git fetch <remote> <branch>:<branch>` — fast-forwards a local branch that is **not** checked
/// out anywhere. Git itself refuses a non-fast-forward update.
pub fn fetch_branch_ff(root: &Path, remote: &str, branch: &str) -> Result<GitOutput> {
    let spec = format!("{branch}:{branch}");
    run_git_timeout(
        root,
        &["fetch", "--quiet", remote, &spec],
        &[],
        NETWORK_TIMEOUT_SECONDS,
    )
}

/// Commits only in `left` and only in `right` for `left...right`, as `(left_only, right_only)`.
pub fn ahead_behind(root: &Path, left: &str, right: &str) -> Result<(u64, u64)> {
    let range = format!("{left}...{right}");
    let out = run_git_ok(root, &["rev-list", "--left-right", "--count", &range], None)?;
    let text = out.stdout_text();
    let mut parts = text.split_whitespace();
    let a = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
    let b = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
    Ok((a, b))
}

/// `true` when `git status` shows anything at all (tracked changes or untracked files).
pub fn is_dirty(root: &Path) -> Result<bool> {
    Ok(!status(root)?.entries.is_empty())
}

/// `git worktree add -b <branch> <path> <start>`: a new branch at `start`, checked out in a new
/// linked working directory at `path` (which must not exist). Objects are shared with the main
/// repository; nothing is copied by hand.
pub fn worktree_add_new_branch(
    root: &Path,
    path: &Path,
    branch: &str,
    start: &str,
) -> Result<GitOutput> {
    precheck_branch_name(branch).map_err(WorkError::Invalid)?;
    let path_text = path_str(path)?;
    run_git(
        root,
        &[
            "worktree",
            "add",
            "--no-track",
            "-b",
            branch,
            "--",
            path_text,
            start,
        ],
        None,
        &[],
    )
}

/// `git worktree remove <path>` **without** `--force`: Git refuses when the worktree has changes.
pub fn worktree_remove(root: &Path, path: &Path) -> Result<GitOutput> {
    let path_text = path_str(path)?;
    run_git(root, &["worktree", "remove", "--", path_text], None, &[])
}

/// `git worktree move <from> <to>`.
pub fn worktree_move(root: &Path, from: &Path, to: &Path) -> Result<GitOutput> {
    let (a, b) = (path_str(from)?, path_str(to)?);
    run_git(root, &["worktree", "move", "--", a, b], None, &[])
}

/// `git worktree prune`: forget worktrees whose directory is gone.
pub fn worktree_prune(root: &Path) -> Result<GitOutput> {
    run_git(root, &["worktree", "prune"], None, &[])
}

/// `git branch -m <old> <new>` (works for a branch checked out in a linked worktree).
pub fn branch_rename(root: &Path, old: &str, new: &str) -> Result<GitOutput> {
    precheck_branch_name(new).map_err(WorkError::Invalid)?;
    run_git(root, &["branch", "-m", "--", old, new], None, &[])
}

/// `git branch -d <name>`: deletes only a branch that is fully merged; Git refuses otherwise.
pub fn delete_branch_safe(root: &Path, name: &str) -> Result<GitOutput> {
    run_git(root, &["branch", "-d", "--", name], None, &[])
}

/// Delete `refs/heads/<branch>` only while it still points at `expected_sha`, so a branch that
/// gained commits in the meantime is never removed. Returns whether it was deleted.
pub fn delete_branch_if_at(root: &Path, branch: &str, expected_sha: &str) -> Result<bool> {
    let refname = format!("refs/heads/{branch}");
    let out = run_git(
        root,
        &["update-ref", "-d", &refname, expected_sha],
        None,
        &[],
    )?;
    Ok(out.success())
}

/// The worktrees of `root` (from `worktree list --porcelain`) as `(path, branch)` pairs; detached
/// worktrees have no branch.
pub fn worktree_branches(root: &Path) -> Result<Vec<(PathBuf, Option<String>)>> {
    let out = run_git_ok(root, &["worktree", "list", "--porcelain"], None)?;
    Ok(parse_worktree_list(&out.stdout_text()))
}

/// Pure parser of `git worktree list --porcelain`.
pub fn parse_worktree_list(text: &str) -> Vec<(PathBuf, Option<String>)> {
    let mut out = Vec::new();
    let mut path: Option<PathBuf> = None;
    let mut branch: Option<String> = None;
    for line in text.lines().chain(std::iter::once("")) {
        if let Some(p) = line.strip_prefix("worktree ") {
            path = Some(PathBuf::from(p));
            branch = None;
        } else if let Some(b) = line.strip_prefix("branch ") {
            branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
        } else if line.is_empty() {
            if let Some(p) = path.take() {
                out.push((p, branch.take()));
            }
        }
    }
    out
}

#[cfg(test)]
mod worktree_tests {
    use super::*;

    #[test]
    fn worktree_list_is_parsed() {
        let text = "worktree /r/main\nHEAD abc\nbranch refs/heads/main\n\nworktree /w/fdz-71/api\nHEAD def\nbranch refs/heads/fdz-71\n\nworktree /w/x\nHEAD 123\ndetached\n";
        let list = parse_worktree_list(text);
        assert_eq!(list.len(), 3);
        assert_eq!(
            list[0],
            (PathBuf::from("/r/main"), Some("main".to_string()))
        );
        assert_eq!(list[1].1.as_deref(), Some("fdz-71"));
        assert_eq!(list[2].1, None);
    }
}
