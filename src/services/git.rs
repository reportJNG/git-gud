//! The single Git process boundary.
//!
//! Responsibility: run the user's installed `git` safely (argument arrays, never a shell, always an
//! explicit working directory) and parse its machine-readable output. Everything that talks to Git
//! goes through `run_git` / `run_git_inherit`. Credential helpers, SSH keys and hooks keep working
//! because WORK uses the real `git` executable. Parsers are pure functions so they can be tested
//! without a repository.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::errors::{io_err, Result, WorkError};

// ───────────────────────────── process boundary ─────────────────────────────

#[derive(Debug)]
pub struct GitOutput {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl GitOutput {
    pub fn success(&self) -> bool {
        self.code == 0
    }

    /// Standard output as text with trailing whitespace removed.
    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).trim_end().to_string()
    }
}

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

fn describe(args: &[&str]) -> String {
    args.iter().take(4).copied().collect::<Vec<_>>().join(" ")
}

/// Run `git <args>` in `cwd`, capturing output. A non-zero exit is **not** an error here; only
/// failing to start Git is.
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

/// Paths are passed to Git as UTF-8 text.
pub fn path_str(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| {
        WorkError::Invalid(format!(
            "path {} is not valid UTF-8, which WORK needs to pass it to Git",
            path.display()
        ))
    })
}

// ───────────────────────────── status parsing ─────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Head {
    Branch(String),
    Detached,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Ordinary,
    Renamed,
    Unmerged,
    Untracked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusEntry {
    pub kind: EntryKind,
    /// Index (staged) state letter; `.` = unchanged.
    pub index: char,
    /// Working-tree state letter; `.` = unchanged.
    pub worktree: char,
    pub path: String,
    /// Original path of a rename/copy.
    pub orig_path: Option<String>,
}

impl StatusEntry {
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// Commit id of HEAD; `None` for a repository without commits.
    pub oid: Option<String>,
    pub head: Head,
    /// e.g. `origin/feature`.
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub entries: Vec<StatusEntry>,
}

impl Status {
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

    pub fn has_unmerged(&self) -> bool {
        self.entries.iter().any(|e| e.kind == EntryKind::Unmerged)
    }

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

/// Parse `git status --porcelain=v2 --branch -z` output.
pub fn parse_status_v2(bytes: &[u8]) -> Result<Status> {
    let text = String::from_utf8_lossy(bytes);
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

    let head = head.ok_or_else(|| WorkError::Failed("git status did not report a branch".to_string()))?;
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
    pub root: PathBuf,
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
        let detached = parse_status_v2(&fixture(&["# branch.oid abc", "# branch.head (detached)"])).unwrap();
        assert_eq!(detached.head, Head::Detached);
        assert_eq!(detached.branch(), None);

        let unborn = parse_status_v2(&fixture(&["# branch.oid (initial)", "# branch.head main"])).unwrap();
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

/// Resolve the repository that contains `cwd`.
pub fn repo_info(cwd: &Path) -> Result<RepoInfo> {
    let out = run_git(
        cwd,
        &["rev-parse", "--show-toplevel", "--absolute-git-dir"],
        None,
        &[],
    )?;
    if !out.success() {
        if out.stderr.to_lowercase().contains("not a git repository") {
            return Err(WorkError::NotARepo);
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

pub fn ref_exists(root: &Path, refname: &str) -> Result<bool> {
    let out = run_git(root, &["show-ref", "--verify", "--quiet", refname], None, &[])?;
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
    let out = run_git(root, &["rev-parse", "--verify", "--quiet", &spec], None, &[])?;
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
    Ok(Some(text.strip_prefix(&prefix).unwrap_or(&text).to_string()))
}

// ───────────────────────────── base branch detection ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseSource {
    Configured,
    RemoteHead,
    Main,
    Master,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaseDetection {
    Found { name: String, source: BaseSource },
    /// Both `main` and `master` exist and nothing else decides: never guess.
    Ambiguous,
    NotFound,
}

pub struct BaseFacts<'a> {
    pub configured: Option<&'a str>,
    pub configured_exists: bool,
    pub remote_head: Option<&'a str>,
    pub main_exists: bool,
    pub master_exists: bool,
}

/// Decision order: configured (if it exists) → remote HEAD → exactly one of main/master.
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

/// Turn a detection into a name or a clear stop.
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteBranchCheck {
    Exists,
    Missing,
    /// Could not be checked (offline, authentication needed, ...); carries Git's message.
    Unknown(String),
}

/// Ask the remote whether `refs/heads/<name>` exists. Never prompts for credentials.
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
        assert!(matches!(choose_remote("origin", &[]), Err(WorkError::NoRemote)));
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
    Ok(String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect())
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushVerification {
    pub head: Option<String>,
    pub remote: Option<String>,
}

impl PushVerification {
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

pub fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// `git fetch <remote>` with the terminal attached.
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
/// so the worker can verify the real Git state once Agy has exited.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RebaseExpect {
    pub branch: String,
    pub push_remote: String,
    /// Branch name on the push remote (usually the same as `branch`).
    pub upstream_branch: String,
    pub base_remote: String,
    pub base_branch: String,
    pub head_before: String,
}

// ───────────────────────────── cloning ─────────────────────────────

/// Clone one branch from the network into `dest` (`dest` must not exist; Git creates it). The
/// terminal stays attached so Git's progress and any credential prompt work; WORK never asks for,
/// stores or prints credentials. Returns Git's exit code.
pub fn clone_branch(url: &str, branch: &str, dest: &Path) -> Result<i32> {
    precheck_branch_name(branch).map_err(WorkError::Invalid)?;
    let dest_text = path_str(dest)?;
    let cwd = dest.parent().ok_or_else(|| {
        WorkError::Invalid(format!("{} has no parent directory", dest.display()))
    })?;
    run_git_inherit(
        cwd,
        &["clone", "--branch", branch, "--single-branch", "--", url, dest_text],
    )
}

/// Make another working copy from an existing local clone (Git hard-links the objects where it can,
/// so this is near-instant) and point `origin` at the real remote URL. The copy is an independent
/// repository: it shares no files with `source` and does not depend on it afterwards.
pub fn clone_local_copy(source: &Path, branch: &str, dest: &Path, real_url: &str) -> Result<()> {
    precheck_branch_name(branch).map_err(WorkError::Invalid)?;
    if real_url.starts_with('-') {
        return Err(WorkError::Invalid(format!("{real_url:?} is not a valid repository URL")));
    }
    let source_text = path_str(source)?;
    let dest_text = path_str(dest)?;
    let cwd = dest.parent().ok_or_else(|| {
        WorkError::Invalid(format!("{} has no parent directory", dest.display()))
    })?;
    run_git_ok(
        cwd,
        &["clone", "--quiet", "--branch", branch, "--single-branch", "--", source_text, dest_text],
        None,
    )?;
    run_git_ok(dest, &["remote", "set-url", "origin", real_url], None)?;
    Ok(())
}

/// What a clone looks like afterwards: the checked-out branch and the URL of `origin`.
pub fn clone_summary(repo: &Path) -> Result<(Option<String>, Option<String>)> {
    let head = run_git(repo, &["rev-parse", "--abbrev-ref", "HEAD"], None, &[])?;
    let branch = if head.success() { Some(head.stdout_text()) } else { None };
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
