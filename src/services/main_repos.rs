//! The permanent main copies of all projects: first-time initialisation and safe startup updates.
//!
//! Responsibility: keep the *Main Repositories* directory (default `~/Work/repo`) in good order.
//! Every registered project has one main repository (the registry's `path`); task workspaces are
//! worktrees of these repositories, so they must exist and stay current — without ever hurting
//! anything a person did there.
//!
//! * [`initialize`] — create the two root folders, **register** repositories already sitting in the
//!   main directory, **validate** registered ones that exist (never cloned over, never altered) and
//!   **clone** the missing ones from their registered remote. A folder that exists but is not a Git
//!   repository is reported and left untouched. Offline mode never clones.
//! * [`update_main`] / [`update_all`] — fetch and fast-forward the default branch, **only** when that
//!   is safe: fast-forward only, never a merge commit, never a reset, never touching uncommitted
//!   changes or local commits. A repository that cannot be updated is skipped with the reason; one
//!   failing repository never stops the others. Every network command has a timeout.
//!
//! Safety rules enforced here: the working tree of a main repository is only moved by
//! `git merge --ff-only` while its default branch is checked out and it has no tracked changes;
//! otherwise only the *default branch ref* is fast-forwarded (`git fetch origin main:main`, which Git
//! refuses unless it is a fast-forward); a repository with a rebase or merge in progress is skipped.
//!
//! Callers: the TUI (startup and `U`), `services::task_workspaces` (to offer initialisation of a
//! missing main repository). Tests: `tests/main_repos.rs`.

use std::fs;
use std::path::{Path, PathBuf};

use crate::errors::{io_err, Result, WorkError};
use crate::paths;
use crate::services::db::Db;
use crate::services::git;
use crate::services::registry::{self, NewRepository, Repository, Roots};
use crate::services::repo_scan;
use crate::services::sanitize;

// ───────────────────────────── initialisation ─────────────────────────────

/// What happened to one project during [`initialize`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InitStatus {
    /// The folder exists and is a Git repository: validated, not touched.
    Present,
    /// A repository found in the main directory was registered.
    Discovered,
    /// A missing repository was cloned.
    Cloned,
    /// Nothing was done, and why (offline, no remote, ...).
    Skipped(String),
    /// Something went wrong, and what.
    Failed(String),
}

impl InitStatus {
    /// One word for lists.
    pub fn label(&self) -> &'static str {
        match self {
            InitStatus::Present => "present",
            InitStatus::Discovered => "registered",
            InitStatus::Cloned => "cloned",
            InitStatus::Skipped(_) => "skipped",
            InitStatus::Failed(_) => "failed",
        }
    }

    /// The reason, for `Skipped` and `Failed`.
    pub fn note(&self) -> &str {
        match self {
            InitStatus::Skipped(n) | InitStatus::Failed(n) => n,
            _ => "",
        }
    }
}

/// One line of the initialisation report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitOutcome {
    pub repo_id: i64,
    pub name: String,
    pub path: PathBuf,
    pub status: InitStatus,
}

/// Create the main and working directories if they do not exist. Existing folders are left alone.
pub fn prepare_directories(roots: &Roots) -> Result<()> {
    for dir in [&roots.main_dir, &roots.working_dir] {
        fs::create_dir_all(dir).map_err(io_err(format!("creating {}", dir.display())))?;
    }
    Ok(())
}

/// Register the Git repositories that sit directly inside the main directory and are not yet
/// registered. Returns the newly registered ones.
pub fn discover(db: &Db, roots: &Roots) -> Result<Vec<Repository>> {
    let mut found = Vec::new();
    if !roots.main_dir.is_dir() {
        return Ok(found);
    }
    for path in repo_scan::find_repositories(&roots.main_dir, 1) {
        let text = paths::canonical_clean(&path)
            .unwrap_or(path)
            .to_string_lossy()
            .to_string();
        if registry::find_repository_by_path(db.conn(), &text)?.is_some() {
            continue;
        }
        if let Ok(repo) = crate::repo::register(db, Path::new(&text), None, None, None) {
            found.push(repo);
        }
    }
    Ok(found)
}

/// Whether `input` looks like a clone URL rather than a folder path.
pub fn looks_like_url(input: &str) -> bool {
    let t = input.trim();
    t.contains("://")
        || (t.contains('@') && t.contains(':') && !t.contains('\\') && !t.starts_with('/'))
}

/// A folder name derived from a remote URL (`https://github.com/o/fantasy-api.git` → `fantasy-api`).
pub fn name_from_url(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    let last = trimmed.rsplit(['/', ':']).next().unwrap_or(trimmed);
    last.strip_suffix(".git").unwrap_or(last).to_string()
}

/// Register a project by remote URL (no local copy yet): its main repository will live at
/// `<main dir>/<folder name>` and be cloned by [`initialize`]. Credentials in the URL are dropped.
pub fn add_project(
    db: &Db,
    roots: &Roots,
    remote_url: &str,
    name: Option<&str>,
    prefix: Option<&str>,
    project_type: Option<&str>,
) -> Result<Repository> {
    let url = sanitize::strip_url_credentials(remote_url.trim());
    let folder = name_from_url(&url);
    crate::services::workspace_plan::validate_segment(&folder).map_err(WorkError::Invalid)?;
    let prefix = prefix.map(registry::validate_prefix).transpose()?;
    let path = roots.main_dir.join(&folder);
    registry::add_repository(
        db.conn(),
        &NewRepository {
            name: name
                .map(str::to_string)
                .filter(|n| !n.trim().is_empty())
                .unwrap_or(folder),
            path: path.to_string_lossy().to_string(),
            remote_url: Some(url),
            default_branch: None,
            last_branch: None,
            project_type: project_type.map(str::to_string),
            branch_prefix: prefix,
        },
    )
}

/// Initialise one registered project (see the module docs).
pub fn initialize_one(db: &Db, repo: &Repository, offline: bool) -> InitStatus {
    let path = PathBuf::from(&repo.path);
    if path.exists() {
        if git::repo_info(&path).is_ok() {
            if let Ok(Some(url)) = git::remote_url(&path) {
                let _ = registry::update_git_facts(
                    db.conn(),
                    repo.id,
                    Some(&url),
                    git::default_branch(&path).ok().flatten().as_deref(),
                );
            }
            return InitStatus::Present;
        }
        let empty = fs::read_dir(&path)
            .map(|mut d| d.next().is_none())
            .unwrap_or(false);
        if !empty {
            return InitStatus::Failed(format!(
                "{} exists but is not a Git repository; it was left untouched",
                path.display()
            ));
        }
    }
    let Some(url) = &repo.remote_url else {
        return InitStatus::Skipped(
            "the folder is missing and no remote URL is registered".to_string(),
        );
    };
    if offline {
        return InitStatus::Skipped("offline mode: not cloning".to_string());
    }
    match git::clone_captured(url, &path, None) {
        Ok(out) if out.success() => {
            let _ = registry::update_git_facts(
                db.conn(),
                repo.id,
                None,
                git::default_branch(&path).ok().flatten().as_deref(),
            );
            InitStatus::Cloned
        }
        Ok(out) => InitStatus::Failed(format!(
            "git clone of {url} failed: {}",
            out.stderr
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("unknown error")
        )),
        Err(e) => InitStatus::Failed(e.to_string()),
    }
}

/// First-time (and every-time) initialisation of the main repositories: directories, discovery,
/// validation and cloning. Never overwrites anything; one failure never stops the rest.
pub fn initialize(
    db: &Db,
    roots: &Roots,
    on: &mut dyn FnMut(&InitOutcome),
) -> Result<Vec<InitOutcome>> {
    prepare_directories(roots)?;
    let mut outcomes = Vec::new();
    for repo in discover(db, roots)? {
        let outcome = InitOutcome {
            repo_id: repo.id,
            name: repo.name.clone(),
            path: PathBuf::from(&repo.path),
            status: InitStatus::Discovered,
        };
        on(&outcome);
        outcomes.push(outcome);
    }
    let mut repos = registry::list_repositories(db.conn())?;
    repos.sort_by_key(|r| r.id);
    for repo in repos {
        if outcomes.iter().any(|o| o.repo_id == repo.id) {
            continue;
        }
        let outcome = InitOutcome {
            repo_id: repo.id,
            name: repo.name.clone(),
            path: PathBuf::from(&repo.path),
            status: initialize_one(db, &repo, roots.offline),
        };
        on(&outcome);
        outcomes.push(outcome);
    }
    Ok(outcomes)
}

// ───────────────────────────── safe updates ─────────────────────────────

/// What happened to one repository during [`update_all`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    /// The default branch moved forward by this many commits.
    Updated(u64),
    /// Already current (the note says if local commits exist).
    UpToDate(String),
    /// Not updated, and why. Nothing was changed.
    Skipped(String),
    /// A command failed (for example the network), and what it said. Nothing was changed.
    Failed(String),
}

impl UpdateStatus {
    /// One word for lists.
    pub fn label(&self) -> &'static str {
        match self {
            UpdateStatus::Updated(_) => "updated",
            UpdateStatus::UpToDate(_) => "up to date",
            UpdateStatus::Skipped(_) => "skipped",
            UpdateStatus::Failed(_) => "failed",
        }
    }

    /// A sentence for the report.
    pub fn note(&self) -> String {
        match self {
            UpdateStatus::Updated(n) => format!("fast-forwarded by {n} commit(s)"),
            UpdateStatus::UpToDate(n) => n.clone(),
            UpdateStatus::Skipped(n) | UpdateStatus::Failed(n) => n.clone(),
        }
    }
}

/// One line of the update report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateOutcome {
    pub repo_id: i64,
    pub name: String,
    pub status: UpdateStatus,
}

fn last_line(text: &str) -> String {
    text.lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("no details")
        .trim()
        .to_string()
}

/// Fetch and, only when safe, fast-forward the default branch of one main repository. Never
/// changes anything it cannot prove safe to change.
pub fn update_main(repo: &Repository) -> UpdateStatus {
    match update_inner(repo) {
        Ok(status) => status,
        Err(e) => UpdateStatus::Failed(e.to_string()),
    }
}

fn update_inner(repo: &Repository) -> Result<UpdateStatus> {
    let path = Path::new(&repo.path);
    let Ok(info) = git::repo_info(path) else {
        return Ok(UpdateStatus::Skipped(
            "the main repository is missing".to_string(),
        ));
    };
    let root = info.root;
    if let Some(op) = git::operation_in_progress(&info.git_dir) {
        return Ok(UpdateStatus::Skipped(format!("a {op} is in progress")));
    }
    let remotes = git::remotes(&root)?;
    let Some(remote) = remotes
        .iter()
        .find(|r| r.as_str() == "origin")
        .or_else(|| remotes.first())
        .cloned()
    else {
        return Ok(UpdateStatus::Skipped("no remote is configured".to_string()));
    };
    let fetch = git::fetch_captured(&root, &remote)?;
    if !fetch.success() {
        return Ok(UpdateStatus::Failed(format!(
            "fetch failed: {}",
            last_line(&fetch.stderr)
        )));
    }
    let default = match repo.default_branch.clone().or(git::default_branch(&root)?) {
        Some(d) => d,
        None => {
            return Ok(UpdateStatus::Skipped(
                "the default branch is unknown".to_string(),
            ))
        }
    };
    let remote_ref = format!("refs/remotes/{remote}/{default}");
    let local_ref = format!("refs/heads/{default}");
    if git::rev_parse_opt(&root, &remote_ref)?.is_none() {
        return Ok(UpdateStatus::Skipped(format!(
            "{remote} has no branch {default}"
        )));
    }
    if git::rev_parse_opt(&root, &local_ref)?.is_none() {
        return Ok(UpdateStatus::Skipped(format!(
            "there is no local branch {default} to update"
        )));
    }
    let (ahead, behind) = git::ahead_behind(&root, &local_ref, &remote_ref)?;
    if behind == 0 {
        let note = if ahead > 0 {
            format!("{ahead} local commit(s) are not on {remote}; nothing was changed")
        } else {
            "already current".to_string()
        };
        return Ok(UpdateStatus::UpToDate(note));
    }
    if ahead > 0 {
        return Ok(UpdateStatus::Skipped(format!(
            "{default} has diverged from {remote}/{default} ({ahead} local, {behind} remote commits); it is never reset"
        )));
    }
    let st = git::status(&root)?;
    if st.branch() == Some(default.as_str()) {
        if st.has_tracked_changes() {
            return Ok(UpdateStatus::Skipped(
                "it has uncommitted changes; they are never overwritten".to_string(),
            ));
        }
        let merged = git::merge_ff_only(&root, &remote_ref)?;
        return Ok(if merged.success() {
            UpdateStatus::Updated(behind)
        } else {
            UpdateStatus::Skipped(format!(
                "fast-forward refused: {}",
                last_line(&merged.stderr)
            ))
        });
    }
    // Another branch is checked out: move only the default branch ref (Git refuses anything but a
    // fast-forward, and refuses a branch that is checked out in some worktree).
    let moved = git::fetch_branch_ff(&root, &remote, &default)?;
    Ok(if moved.success() {
        UpdateStatus::Updated(behind)
    } else {
        UpdateStatus::Skipped(format!(
            "{default} could not be fast-forwarded: {}",
            last_line(&moved.stderr)
        ))
    })
}

/// Update every registered main repository, one after another. Honours offline mode. The caller
/// decides whether `auto_update` is on (the TUI's manual update ignores it).
pub fn update_all(
    db: &Db,
    roots: &Roots,
    on: &mut dyn FnMut(&UpdateOutcome),
) -> Result<Vec<UpdateOutcome>> {
    let mut repos = registry::list_repositories(db.conn())?;
    repos.sort_by_key(|r| r.id);
    let mut outcomes = Vec::new();
    for repo in repos {
        let status = if roots.offline {
            UpdateStatus::Skipped("offline mode".to_string())
        } else {
            update_main(&repo)
        };
        let outcome = UpdateOutcome {
            repo_id: repo.id,
            name: repo.name.clone(),
            status,
        };
        on(&outcome);
        outcomes.push(outcome);
    }
    Ok(outcomes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_and_paths_are_told_apart() {
        assert!(looks_like_url("https://github.com/o/r.git"));
        assert!(looks_like_url("git@github.com:o/r.git"));
        assert!(looks_like_url("ssh://git@host/o/r"));
        assert!(!looks_like_url("C:\\Work\\repo\\api"));
        assert!(!looks_like_url("/home/me/work/api"));
        assert!(!looks_like_url("~/work/api"));
    }

    #[test]
    fn folder_names_come_from_the_url() {
        assert_eq!(
            name_from_url("https://github.com/o/fantasy-api.git"),
            "fantasy-api"
        );
        assert_eq!(name_from_url("git@github.com:o/narqa-app.git"), "narqa-app");
        assert_eq!(name_from_url("https://github.com/o/al-hirak/"), "al-hirak");
    }

    #[test]
    fn statuses_have_labels_and_notes() {
        assert_eq!(InitStatus::Cloned.label(), "cloned");
        assert_eq!(InitStatus::Failed("x".into()).note(), "x");
        assert_eq!(
            UpdateStatus::Updated(3).note(),
            "fast-forwarded by 3 commit(s)"
        );
        assert_eq!(UpdateStatus::Skipped("dirty".into()).label(), "skipped");
    }
}
