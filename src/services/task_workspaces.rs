//! Task workspaces: one task, one directory, several repositories with matching branches.
//!
//! Responsibility: plan and perform the operations on `<working dir>/<task>/<project>/` folders,
//! which are **Git worktrees** of the projects' main repositories (`services::main_repos`). Git
//! objects are shared with the main repository, nothing under `.git` is ever copied by hand, and the
//! branch checked out in a main repository is never changed by any of this.
//!
//! * **Create** — [`plan_create`] validates *everything* first (task name, prefixes, branch names,
//!   branch conflicts locally / on the remote / in the database, folder conflicts) and reports all
//!   problems at once; nothing is created until the plan is clean. [`create`] then makes the
//!   workspace folder and one worktree per project, each on a new branch `<prefix>-<number>` cut from
//!   the up-to-date default branch. It is transactional from the user's point of view: if one project
//!   fails (or the run is cancelled) the worktrees created *by this run* are removed again — a
//!   branch is deleted only while it still points at the commit it was created at — and the result
//!   says exactly what was created, rolled back and left behind. Pre-existing folders and branches
//!   are never touched.
//!   Each new worktree also receives the main repository's ignored local environment files
//!   (`services::env_files`); problems there are reported per project and never roll anything back.
//! * **Rename** — [`plan_rename`] previews every folder move and branch rename; [`rename`] performs
//!   them and undoes the completed steps if one fails. Remote branches are not renamed.
//! * **Move** between Current and Old is a status change in the database only
//!   (`workspace_store::set_status`); nothing on disk is recreated or deleted.
//! * **Remove** — [`plan_remove`] refuses (with the list of reasons) while any worktree has
//!   uncommitted changes or untracked files; [`remove`] removes clean worktrees with
//!   `git worktree remove` (never `--force`), deletes a branch only when it is fully merged into the
//!   base, **keeps** branches with unmerged commits, and removes the task folder only when empty.
//!
//! Branch names come from the project's registered prefix and the task *number*, so people never
//! type prefixes: task `fdz-71` on a project with prefix `nrq` becomes branch `nrq-71`.
//!
//! Callers: the TUI. Tests: `tests/task_workspaces.rs`. Design: `docs/plan/20-task-workspaces.md`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::errors::{io_err, Result, WorkError};
use crate::services::db::Db;
use crate::services::env_files::{self, EnvReport};
use crate::services::git;
use crate::services::registry::{self, Repository, Roots};
use crate::services::workspace_plan::validate_segment;
use crate::services::workspace_store::{
    self as store, NewWorkspaceRepo, Status, Workspace, WorkspaceRepo,
};

// ───────────────────────────── task names ─────────────────────────────

/// A parsed task name: the folder name and the shared task number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskName {
    /// The name as entered (trimmed, lower-cased): the workspace folder name.
    pub name: String,
    /// The task number, digits only (`71`).
    pub number: String,
}

/// Validate a task name and extract its number. Accepted: `fdz-71`, `fdz-71-login-fix` (the first
/// all-digit part is the number) and a bare `71`. The name becomes a folder name and must be safe
/// as one.
pub fn parse_task_name(input: &str) -> Result<TaskName> {
    let name = input.trim().to_lowercase();
    if name.is_empty() {
        return Err(WorkError::Invalid(
            "enter a task name such as fdz-71".to_string(),
        ));
    }
    validate_segment(&name).map_err(|e| WorkError::Invalid(format!("task name {name:?}: {e}")))?;
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    {
        return Err(WorkError::Invalid(format!(
            "task name {name:?} may only contain letters, digits, '-', '_' and '.'"
        )));
    }
    let number = name
        .split(['-', '_'])
        .find(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
        .ok_or_else(|| {
            WorkError::Invalid(format!(
                "task name {name:?} has no task number (for example fdz-71)"
            ))
        })?;
    if number.len() > 9 {
        return Err(WorkError::Invalid(format!(
            "the task number {number} is too long"
        )));
    }
    Ok(TaskName {
        number: number.to_string(),
        name,
    })
}

/// The generated branch name: `<prefix>-<number>`.
pub fn branch_for(prefix: &str, number: &str) -> String {
    format!("{prefix}-{number}")
}

// ───────────────────────────── shared helpers ─────────────────────────────

/// The default branch of a project: the registered one, else what Git knows, else the checked-out
/// branch of the main repository.
fn default_branch_of(repo: &Repository, root: &Path) -> Option<String> {
    repo.default_branch
        .clone()
        .or_else(|| git::default_branch(root).ok().flatten())
        .or_else(|| {
            git::status(root)
                .ok()
                .and_then(|s| s.branch().map(str::to_string))
        })
}

/// The remote used for a project (origin, else the first).
fn remote_of(root: &Path) -> Option<String> {
    let remotes = git::remotes(root).ok()?;
    remotes
        .iter()
        .find(|r| r.as_str() == "origin")
        .or_else(|| remotes.first())
        .cloned()
}

/// The commit a new task branch starts from: the remote default branch if known (so tasks start
/// from fresh code), else the local default branch, else `HEAD`.
fn start_point(repo: &Repository, root: &Path) -> Result<String> {
    if let (Some(remote), Some(default)) = (remote_of(root), default_branch_of(repo, root)) {
        if let Some(sha) = git::rev_parse_opt(root, &format!("refs/remotes/{remote}/{default}"))? {
            return Ok(sha);
        }
        if let Some(sha) = git::rev_parse_opt(root, &format!("refs/heads/{default}"))? {
            return Ok(sha);
        }
    }
    git::rev_parse_opt(root, "HEAD")?
        .ok_or_else(|| WorkError::Precondition(format!("{} has no commits yet", root.display())))
}

/// The folder name of a project inside a workspace: the last component of its main repository path.
pub fn dir_name_of(repo: &Repository) -> String {
    registry::name_from_path(Path::new(&repo.path))
}

/// Problems with using `branch` for `repo`: it exists locally, on the remote, or is already used by
/// another workspace. Empty = free.
fn branch_problems(
    db: &Db,
    repo: &Repository,
    branch: &str,
    ignore_workspace: Option<i64>,
) -> Result<Vec<String>> {
    let mut problems = Vec::new();
    git::precheck_branch_name(branch).map_err(WorkError::Invalid)?;
    let root = Path::new(&repo.path);
    if !root.is_dir() {
        return Ok(problems);
    }
    if git::ref_exists(root, &format!("refs/heads/{branch}"))? {
        problems.push(format!(
            "{}: branch {branch} already exists in the main repository",
            repo.name
        ));
    }
    if let Some(remote) = remote_of(root) {
        if git::ref_exists(root, &format!("refs/remotes/{remote}/{branch}"))? {
            problems.push(format!(
                "{}: branch {branch} already exists on {remote}",
                repo.name
            ));
        }
    }
    for ws in store::list_workspaces(db.conn())? {
        if Some(ws.id) == ignore_workspace {
            continue;
        }
        if ws
            .repos
            .iter()
            .any(|r| r.repository_id == Some(repo.id) && r.branch == branch)
        {
            problems.push(format!(
                "{}: branch {branch} is already used by workspace {}",
                repo.name, ws.name
            ));
        }
    }
    Ok(problems)
}

// ───────────────────────────── create ─────────────────────────────

/// One project of a create plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectPlan {
    pub repo: Repository,
    /// The generated branch.
    pub branch: String,
    /// Folder name inside the workspace folder.
    pub dir_name: String,
    /// Where the worktree will be.
    pub worktree: PathBuf,
    /// The main repository exists on disk.
    pub main_exists: bool,
}

/// What [`create`] will do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskPlan {
    pub task: TaskName,
    /// The workspace folder, `<working dir>/<task name>`.
    pub folder: PathBuf,
    pub projects: Vec<ProjectPlan>,
}

impl TaskPlan {
    /// Projects whose main repository has to be initialised before the workspace can be created.
    pub fn missing_main(&self) -> Vec<&ProjectPlan> {
        self.projects.iter().filter(|p| !p.main_exists).collect()
    }
}

/// Validate a new task and build its plan. Every problem is collected and returned together as one
/// `Invalid` error; a clean plan means nothing will conflict.
pub fn plan_create(db: &Db, roots: &Roots, input: &str, repo_ids: &[i64]) -> Result<TaskPlan> {
    let task = parse_task_name(input)?;
    if repo_ids.is_empty() {
        return Err(WorkError::Invalid(
            "select at least one project".to_string(),
        ));
    }
    let folder = roots.working_dir.join(&task.name);
    let mut problems = Vec::new();
    if folder.exists() {
        problems.push(format!(
            "{} already exists; nothing is overwritten",
            folder.display()
        ));
    }
    if store::find_by_name(db.conn(), &task.name)?.is_some() {
        problems.push(format!("a workspace named {} already exists", task.name));
    }
    let mut projects: Vec<ProjectPlan> = Vec::new();
    for id in repo_ids {
        let repo = registry::get_repository(db.conn(), *id)?
            .ok_or_else(|| WorkError::Invalid(format!("no project with id {id}")))?;
        let Some(prefix) = repo.branch_prefix.clone() else {
            problems.push(format!(
                "{}: no branch prefix is configured (set it once with `work repo add --prefix` or in the project list)",
                repo.name
            ));
            continue;
        };
        let branch = branch_for(&prefix, &task.number);
        let dir_name = dir_name_of(&repo);
        if let Err(e) = validate_segment(&dir_name) {
            problems.push(format!("{}: folder name {dir_name:?}: {e}", repo.name));
            continue;
        }
        if projects
            .iter()
            .any(|p| p.dir_name.eq_ignore_ascii_case(&dir_name))
        {
            problems.push(format!(
                "{}: another selected project also uses the folder name {dir_name}",
                repo.name
            ));
            continue;
        }
        match branch_problems(db, &repo, &branch, None) {
            Ok(found) => problems.extend(found),
            Err(e) => problems.push(format!("{}: {e}", repo.name)),
        }
        let main_exists =
            Path::new(&repo.path).is_dir() && git::repo_info(Path::new(&repo.path)).is_ok();
        projects.push(ProjectPlan {
            worktree: folder.join(&dir_name),
            main_exists,
            repo,
            branch,
            dir_name,
        });
    }
    if !problems.is_empty() {
        return Err(WorkError::Invalid(problems.join("\n")));
    }
    Ok(TaskPlan {
        task,
        folder,
        projects,
    })
}

/// One worktree made by [`create`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedRepo {
    pub project: String,
    pub branch: String,
    pub path: PathBuf,
    /// What happened to the main repository's local environment files.
    pub env: EnvReport,
}

/// Success of [`create`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateReport {
    pub workspace_id: i64,
    pub folder: PathBuf,
    pub created: Vec<CreatedRepo>,
}

/// Failure of [`create`], with exactly what happened to the work done so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateFailure {
    /// The project that failed (or `interrupted`).
    pub failed: String,
    pub reason: String,
    /// Worktrees this run had created before the failure.
    pub created_before: Vec<String>,
    /// Of those, the ones that were removed again.
    pub rolled_back: Vec<String>,
    /// Anything that could not be removed and is still on disk (paths), for the user to look at.
    pub left_behind: Vec<String>,
}

impl std::fmt::Display for CreateFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Creating the workspace failed at {}: {}.",
            self.failed, self.reason
        )?;
        if self.created_before.is_empty() {
            write!(f, " Nothing had been created.")?;
        } else {
            write!(
                f,
                " Created before the failure: {}.",
                self.created_before.join(", ")
            )?;
            write!(
                f,
                " Rolled back: {}.",
                if self.rolled_back.is_empty() {
                    "nothing".to_string()
                } else {
                    self.rolled_back.join(", ")
                }
            )?;
        }
        if !self.left_behind.is_empty() {
            write!(
                f,
                " Left in place (remove by hand after checking): {}.",
                self.left_behind.join(", ")
            )?;
        }
        Ok(())
    }
}

struct Made {
    project: String,
    repo_row: i64,
    root: PathBuf,
    path: PathBuf,
    branch: String,
    start_sha: String,
    env: EnvReport,
}

/// Undo what this run created, newest first. Returns (rolled back names, left-behind paths).
fn roll_back(db: &Db, made: &[Made]) -> (Vec<String>, Vec<String>) {
    let mut rolled = Vec::new();
    let mut left = Vec::new();
    for item in made.iter().rev() {
        let removed = match git::worktree_remove(&item.root, &item.path) {
            Ok(out) if out.success() => true,
            _ => {
                // already gone? then pruning makes Git forget it
                let gone = !item.path.exists();
                if gone {
                    let _ = git::worktree_prune(&item.root);
                }
                gone
            }
        };
        if removed {
            // the new branch is deleted only while it still points at its creation commit
            let _ = git::delete_branch_if_at(&item.root, &item.branch, &item.start_sha);
            let _ = store::delete_repo(db.conn(), item.repo_row);
            rolled.push(item.project.clone());
        } else {
            left.push(item.path.display().to_string());
        }
    }
    (rolled, left)
}

/// Create the workspace described by `plan`. `cancel` is checked before every project; `on` is
/// told about each step. See the module docs for the rollback guarantees.
pub fn create(
    db: &Db,
    plan: &TaskPlan,
    cancel: &AtomicBool,
    on: &mut dyn FnMut(&str),
) -> std::result::Result<CreateReport, CreateFailure> {
    let fail = |failed: &str, reason: String| CreateFailure {
        failed: failed.to_string(),
        reason,
        created_before: Vec::new(),
        rolled_back: Vec::new(),
        left_behind: Vec::new(),
    };
    if let Some(p) = plan.missing_main().first() {
        return Err(fail(
            &p.repo.name,
            "its main repository is missing; initialise it first".to_string(),
        ));
    }
    // the workspace folder must be new: never reuse or overwrite an existing one
    if plan.folder.exists() {
        return Err(fail(
            "the workspace folder",
            format!("{} already exists", plan.folder.display()),
        ));
    }
    if let Some(parent) = plan.folder.parent() {
        fs::create_dir_all(parent).map_err(|e| fail("the working directory", e.to_string()))?;
    }
    fs::create_dir(&plan.folder).map_err(|e| fail("the workspace folder", e.to_string()))?;
    let workspace_id =
        match store::insert_workspace(db.conn(), &plan.task.name, &plan.folder.to_string_lossy()) {
            Ok(id) => id,
            Err(e) => {
                let _ = fs::remove_dir(&plan.folder);
                return Err(fail("the database", e.to_string()));
            }
        };

    let mut made: Vec<Made> = Vec::new();
    let finish_failure = |made: &[Made], failed: &str, reason: String| -> CreateFailure {
        let (rolled_back, mut left_behind) = roll_back(db, made);
        let folder_empty = fs::remove_dir(&plan.folder).is_ok();
        if folder_empty {
            let _ = store::delete_workspace(db.conn(), workspace_id);
        } else {
            left_behind.push(plan.folder.display().to_string());
        }
        CreateFailure {
            failed: failed.to_string(),
            reason,
            created_before: made.iter().map(|m| m.project.clone()).collect(),
            rolled_back,
            left_behind,
        }
    };

    for project in &plan.projects {
        if cancel.load(Ordering::SeqCst) {
            return Err(finish_failure(
                &made,
                "interrupted",
                "the run was cancelled".to_string(),
            ));
        }
        on(&format!(
            "{}: creating worktree on branch {}",
            project.repo.name, project.branch
        ));
        let root = PathBuf::from(&project.repo.path);
        let start = match start_point(&project.repo, &root) {
            Ok(s) => s,
            Err(e) => return Err(finish_failure(&made, &project.repo.name, e.to_string())),
        };
        let out =
            match git::worktree_add_new_branch(&root, &project.worktree, &project.branch, &start) {
                Ok(o) => o,
                Err(e) => return Err(finish_failure(&made, &project.repo.name, e.to_string())),
            };
        if !out.success() {
            let why = out
                .stderr
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("git worktree add failed")
                .to_string();
            return Err(finish_failure(&made, &project.repo.name, why));
        }
        let row = store::add_repo(
            db.conn(),
            workspace_id,
            &NewWorkspaceRepo {
                repository_id: Some(project.repo.id),
                project_name: project.repo.name.clone(),
                dir_name: project.dir_name.clone(),
                path: project.worktree.to_string_lossy().to_string(),
                branch: project.branch.clone(),
            },
        );
        let row = match row {
            Ok(r) => r,
            Err(e) => {
                // the worktree exists but could not be recorded: undo it together with the rest
                made.push(Made {
                    project: project.repo.name.clone(),
                    repo_row: -1,
                    root,
                    path: project.worktree.clone(),
                    branch: project.branch.clone(),
                    start_sha: start,
                    env: EnvReport::default(),
                });
                return Err(finish_failure(&made, &project.repo.name, e.to_string()));
            }
        };
        // local environment files are best effort: problems are reported, never a rollback
        let env = env_files::propagate(&root, &project.worktree);
        on(&format!("{}: {}", project.repo.name, env.summary()));
        made.push(Made {
            project: project.repo.name.clone(),
            repo_row: row,
            root,
            path: project.worktree.clone(),
            branch: project.branch.clone(),
            start_sha: start,
            env,
        });
    }
    let _ = store::touch_opened(db.conn(), workspace_id);
    Ok(CreateReport {
        workspace_id,
        folder: plan.folder.clone(),
        created: made
            .into_iter()
            .map(|m| CreatedRepo {
                project: m.project,
                branch: m.branch,
                path: m.path,
                env: m.env,
            })
            .collect(),
    })
}

// ───────────────────────────── inspect ─────────────────────────────

/// The live state of one worktree of a workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoState {
    pub project: String,
    pub path: PathBuf,
    /// The branch recorded for it.
    pub branch: String,
    /// The folder exists.
    pub exists: bool,
    /// Changed or untracked paths, when the folder exists.
    pub changes: Option<usize>,
    /// Commits on the branch that are not in the base branch (`None` when it cannot be told).
    pub unmerged: Option<u64>,
}

/// Look at the real state of every worktree of `ws` (read-only).
pub fn inspect(db: &Db, ws: &Workspace) -> Vec<RepoState> {
    ws.repos
        .iter()
        .map(|r| {
            let path = PathBuf::from(&r.path);
            let exists = path.is_dir();
            let changes = exists
                .then(|| git::status(&path).map(|s| s.entries.len()).ok())
                .flatten();
            let unmerged = unmerged_commits(db, r);
            RepoState {
                project: r.project_name.clone(),
                path,
                branch: r.branch.clone(),
                exists,
                changes,
                unmerged,
            }
        })
        .collect()
}

/// Commits of the recorded branch that are not in the base (remote default branch, else local).
fn unmerged_commits(db: &Db, r: &WorkspaceRepo) -> Option<u64> {
    let repo = registry::get_repository(db.conn(), r.repository_id?).ok()??;
    let root = Path::new(&repo.path);
    if !root.is_dir() {
        return None;
    }
    let default = default_branch_of(&repo, root)?;
    let base = match remote_of(root) {
        Some(remote)
            if git::ref_exists(root, &format!("refs/remotes/{remote}/{default}"))
                .unwrap_or(false) =>
        {
            format!("refs/remotes/{remote}/{default}")
        }
        _ => format!("refs/heads/{default}"),
    };
    let branch_ref = format!("refs/heads/{}", r.branch);
    if !git::ref_exists(root, &branch_ref).ok()? {
        return None;
    }
    git::ahead_behind(root, &branch_ref, &base)
        .ok()
        .map(|(ahead, _)| ahead)
}

// ───────────────────────────── rename ─────────────────────────────

/// One folder move and branch rename of a rename plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameStep {
    pub repo_row: i64,
    pub project: String,
    pub main_root: PathBuf,
    pub old_path: PathBuf,
    pub new_path: PathBuf,
    pub old_branch: String,
    pub new_branch: String,
}

/// What [`rename`] will do; shown to the user for confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenamePlan {
    pub workspace_id: i64,
    pub old_name: String,
    pub new: TaskName,
    pub old_folder: PathBuf,
    pub new_folder: PathBuf,
    pub steps: Vec<RenameStep>,
}

impl RenamePlan {
    /// Human-readable preview, one line per change.
    pub fn preview(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "folder  {} → {}",
            self.old_folder.display(),
            self.new_folder.display()
        )];
        for s in &self.steps {
            lines.push(format!(
                "{}: worktree {} → {}",
                s.project,
                s.old_path.display(),
                s.new_path.display()
            ));
            if s.old_branch != s.new_branch {
                lines.push(format!(
                    "{}: branch {} → {} (remote branches are not renamed)",
                    s.project, s.old_branch, s.new_branch
                ));
            } else {
                lines.push(format!("{}: branch {} stays", s.project, s.old_branch));
            }
        }
        lines
    }
}

/// The prefix of a recorded branch (`fdz` of `fdz-71`), used when the project is no longer
/// registered with a prefix.
fn prefix_of_branch(branch: &str) -> String {
    match branch.rsplit_once('-') {
        Some((prefix, number))
            if number.chars().all(|c| c.is_ascii_digit()) && !prefix.is_empty() =>
        {
            prefix.to_string()
        }
        _ => branch.to_string(),
    }
}

/// Validate a rename and build its plan. Conflicts (existing folder, existing branch, workspace
/// name) are collected and returned together.
pub fn plan_rename(db: &Db, roots: &Roots, workspace_id: i64, input: &str) -> Result<RenamePlan> {
    let ws = store::get_workspace(db.conn(), workspace_id)?
        .ok_or_else(|| WorkError::Invalid("that workspace no longer exists".to_string()))?;
    let new = parse_task_name(input)?;
    if new.name == ws.name {
        return Err(WorkError::Invalid(
            "the new name is the same as the current one".to_string(),
        ));
    }
    let old_folder = PathBuf::from(&ws.path);
    let new_folder = roots.working_dir.join(&new.name);
    let mut problems = Vec::new();
    if new_folder.exists() {
        problems.push(format!(
            "{} already exists; nothing is overwritten",
            new_folder.display()
        ));
    }
    if store::find_by_name(db.conn(), &new.name)?.is_some() {
        problems.push(format!("a workspace named {} already exists", new.name));
    }
    let mut steps = Vec::new();
    for r in &ws.repos {
        let repo = match r
            .repository_id
            .map(|id| registry::get_repository(db.conn(), id))
            .transpose()?
        {
            Some(Some(repo)) => repo,
            _ => {
                problems.push(format!(
                    "{}: the project is no longer registered, so its branch cannot be checked",
                    r.project_name
                ));
                continue;
            }
        };
        let prefix = repo
            .branch_prefix
            .clone()
            .unwrap_or_else(|| prefix_of_branch(&r.branch));
        let new_branch = branch_for(&prefix, &new.number);
        if new_branch != r.branch {
            match branch_problems(db, &repo, &new_branch, Some(ws.id)) {
                Ok(found) => problems.extend(found),
                Err(e) => problems.push(format!("{}: {e}", r.project_name)),
            }
        }
        if !Path::new(&r.path).is_dir() {
            problems.push(format!(
                "{}: the worktree {} is missing",
                r.project_name, r.path
            ));
        }
        steps.push(RenameStep {
            repo_row: r.id,
            project: r.project_name.clone(),
            main_root: PathBuf::from(&repo.path),
            old_path: PathBuf::from(&r.path),
            new_path: new_folder.join(&r.dir_name),
            old_branch: r.branch.clone(),
            new_branch,
        });
    }
    if !problems.is_empty() {
        return Err(WorkError::Invalid(problems.join("\n")));
    }
    Ok(RenamePlan {
        workspace_id,
        old_name: ws.name,
        new,
        old_folder,
        new_folder,
        steps,
    })
}

/// Perform a confirmed rename. On failure the completed steps are undone (best effort) and the
/// error says what state things are in. Returns the notes to show on success.
pub fn rename(db: &Db, plan: &RenamePlan) -> Result<Vec<String>> {
    if plan.new_folder.exists() {
        return Err(WorkError::Precondition(format!(
            "{} already exists; nothing was changed",
            plan.new_folder.display()
        )));
    }
    fs::create_dir_all(&plan.new_folder)
        .map_err(io_err(format!("creating {}", plan.new_folder.display())))?;
    let mut done: Vec<&RenameStep> = Vec::new();
    let undo = |done: &[&RenameStep]| -> Vec<String> {
        let mut left = Vec::new();
        for s in done.iter().rev() {
            if !matches!(git::worktree_move(&s.main_root, &s.new_path, &s.old_path), Ok(o) if o.success())
            {
                left.push(format!(
                    "{} is still at {}",
                    s.project,
                    s.new_path.display()
                ));
            }
            if s.old_branch != s.new_branch
                && !matches!(git::branch_rename(&s.main_root, &s.new_branch, &s.old_branch), Ok(o) if o.success())
            {
                left.push(format!(
                    "{}: branch is still called {}",
                    s.project, s.new_branch
                ));
            }
        }
        if left.is_empty() {
            let _ = fs::remove_dir(&plan.new_folder);
        }
        left
    };
    for step in &plan.steps {
        let mut failure: Option<String> = None;
        let mut renamed_branch = false;
        if step.old_branch != step.new_branch {
            match git::branch_rename(&step.main_root, &step.old_branch, &step.new_branch) {
                Ok(o) if o.success() => renamed_branch = true,
                Ok(o) => failure = Some(o.stderr),
                Err(e) => failure = Some(e.to_string()),
            }
        }
        if failure.is_none() {
            match git::worktree_move(&step.main_root, &step.old_path, &step.new_path) {
                Ok(o) if o.success() => {}
                Ok(o) => {
                    failure = Some(o.stderr);
                    if renamed_branch {
                        let _ =
                            git::branch_rename(&step.main_root, &step.new_branch, &step.old_branch);
                    }
                }
                Err(e) => failure = Some(e.to_string()),
            }
        }
        if let Some(why) = failure {
            let left = undo(&done);
            let mut message = format!("renaming {} failed: {}", step.project, why.trim());
            if left.is_empty() {
                message.push_str("; everything done so far was undone");
            } else {
                message.push_str(&format!("; could not undo: {}", left.join("; ")));
            }
            return Err(WorkError::Failed(message));
        }
        done.push(step);
    }
    let mut notes = Vec::new();
    if fs::remove_dir(&plan.old_folder).is_err() && plan.old_folder.exists() {
        notes.push(format!(
            "{} still holds other files and was left in place",
            plan.old_folder.display()
        ));
    }
    store::rename_workspace(
        db.conn(),
        plan.workspace_id,
        &plan.new.name,
        &plan.new_folder.to_string_lossy(),
    )?;
    for s in &plan.steps {
        store::update_repo(
            db.conn(),
            s.repo_row,
            &s.new_path.to_string_lossy(),
            &s.new_branch,
        )?;
    }
    if plan.steps.iter().any(|s| s.old_branch != s.new_branch) {
        notes.push(
            "remote branches were not renamed; push the new branch names when you are ready"
                .to_string(),
        );
    }
    Ok(notes)
}

// ───────────────────────────── remove ─────────────────────────────

/// What [`remove`] will do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovePlan {
    pub workspace: Workspace,
    pub states: Vec<RepoState>,
    /// Reasons the workspace cannot be removed right now. Empty = removal may proceed.
    pub blockers: Vec<String>,
    /// Things that stay behind on purpose (unmerged branches).
    pub kept: Vec<String>,
}

/// Inspect a workspace and decide whether it can be removed. Uncommitted changes and untracked
/// files block the removal; unmerged branches do not (they are kept).
pub fn plan_remove(db: &Db, workspace_id: i64) -> Result<RemovePlan> {
    let workspace = store::get_workspace(db.conn(), workspace_id)?
        .ok_or_else(|| WorkError::Invalid("that workspace no longer exists".to_string()))?;
    let states = inspect(db, &workspace);
    let mut blockers = Vec::new();
    let mut kept = Vec::new();
    for s in &states {
        if s.exists {
            match s.changes {
                Some(0) => {}
                Some(n) => blockers.push(format!(
                    "{}: {n} changed or untracked path(s) in {}",
                    s.project,
                    s.path.display()
                )),
                None => blockers.push(format!(
                    "{}: the state of {} could not be read",
                    s.project,
                    s.path.display()
                )),
            }
        }
        if s.unmerged.unwrap_or(0) > 0 {
            kept.push(format!(
                "{}: branch {} has {} commit(s) not in the base and will be kept",
                s.project,
                s.branch,
                s.unmerged.unwrap_or(0)
            ));
        } else if s.unmerged.is_none() && s.exists {
            kept.push(format!(
                "{}: whether branch {} is merged could not be told; it will be kept",
                s.project, s.branch
            ));
        }
    }
    Ok(RemovePlan {
        workspace,
        states,
        blockers,
        kept,
    })
}

/// Remove a workspace that [`plan_remove`] cleared. Returns one line per thing done or kept.
pub fn remove(db: &Db, plan: &RemovePlan) -> Result<Vec<String>> {
    if !plan.blockers.is_empty() {
        return Err(WorkError::Precondition(format!(
            "the workspace cannot be removed yet:\n{}",
            plan.blockers.join("\n")
        )));
    }
    let mut notes = Vec::new();
    for (repo_row, state) in plan.workspace.repos.iter().zip(&plan.states) {
        let main_root = repo_row
            .repository_id
            .and_then(|id| registry::get_repository(db.conn(), id).ok().flatten())
            .map(|r| PathBuf::from(r.path));
        if state.exists {
            let Some(root) = &main_root else {
                return Err(WorkError::Precondition(format!(
                    "{}: the main repository is not registered any more, so its worktree cannot be removed safely",
                    state.project
                )));
            };
            let out = git::worktree_remove(root, &state.path)?;
            if !out.success() {
                return Err(WorkError::Failed(format!(
                    "{}: git refused to remove {}: {}",
                    state.project,
                    state.path.display(),
                    out.stderr.lines().next().unwrap_or("")
                )));
            }
            notes.push(format!("removed the worktree of {}", state.project));
        } else if let Some(root) = &main_root {
            let _ = git::worktree_prune(root);
        }
        if let Some(root) = &main_root {
            if state.unmerged == Some(0) {
                if let Ok(Some(tip)) =
                    git::rev_parse_opt(root, &format!("refs/heads/{}", repo_row.branch))
                {
                    if git::delete_branch_if_at(root, &repo_row.branch, &tip).unwrap_or(false) {
                        notes.push(format!(
                            "deleted the merged branch {} of {}",
                            repo_row.branch, state.project
                        ));
                    }
                }
            } else {
                notes.push(format!(
                    "kept branch {} of {} (not merged)",
                    repo_row.branch, state.project
                ));
            }
        }
        store::delete_repo(db.conn(), repo_row.id)?;
    }
    let folder = PathBuf::from(&plan.workspace.path);
    if folder.exists() {
        if fs::remove_dir(&folder).is_ok() {
            notes.push(format!("removed the folder {}", folder.display()));
        } else {
            notes.push(format!(
                "{} still holds other files and was left in place",
                folder.display()
            ));
        }
    }
    store::delete_workspace(db.conn(), plan.workspace.id)?;
    Ok(notes)
}

// ───────────────────────────── move between Current and Old ─────────────────────────────

/// Move a workspace to `status`. Database only: folders and worktrees are not touched.
pub fn move_to(db: &Db, workspace_id: i64, status: Status) -> Result<()> {
    store::get_workspace(db.conn(), workspace_id)?
        .ok_or_else(|| WorkError::Invalid("that workspace no longer exists".to_string()))?;
    store::set_status(db.conn(), workspace_id, status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_names_yield_a_folder_and_a_number() {
        let t = parse_task_name(" FDZ-71 ").unwrap();
        assert_eq!((t.name.as_str(), t.number.as_str()), ("fdz-71", "71"));
        assert_eq!(parse_task_name("71").unwrap().number, "71");
        assert_eq!(parse_task_name("fdz-71-login-fix").unwrap().number, "71");
        assert_eq!(parse_task_name("nrq_82").unwrap().number, "82");
    }

    #[test]
    fn unusable_task_names_are_rejected_with_a_reason() {
        for bad in [
            "",
            "   ",
            "fdz",
            "fdz-",
            "../etc-1",
            "a/b-1",
            "con-1x/",
            "fdz 71",
            "fdz-1234567890123",
        ] {
            assert!(parse_task_name(bad).is_err(), "{bad:?}");
        }
        assert!(parse_task_name("fdz")
            .unwrap_err()
            .to_string()
            .contains("task number"));
    }

    #[test]
    fn branches_are_prefix_dash_number() {
        assert_eq!(branch_for("fdz", "71"), "fdz-71");
        assert_eq!(branch_for("nrq", "71"), "nrq-71");
        assert_eq!(prefix_of_branch("fdz-71"), "fdz");
        assert_eq!(prefix_of_branch("feature-x"), "feature-x");
    }

    #[test]
    fn create_failure_messages_state_exactly_what_happened() {
        let f = CreateFailure {
            failed: "Al Hirak".into(),
            reason: "boom".into(),
            created_before: vec!["Fantasy API".into()],
            rolled_back: vec!["Fantasy API".into()],
            left_behind: vec![],
        };
        let text = f.to_string();
        assert!(text.contains("failed at Al Hirak: boom"));
        assert!(text.contains("Created before the failure: Fantasy API"));
        assert!(text.contains("Rolled back: Fantasy API"));
        let none = CreateFailure {
            created_before: vec![],
            rolled_back: vec![],
            ..f
        };
        assert!(none.to_string().contains("Nothing had been created"));
    }
}
