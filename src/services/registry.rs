//! Queries over the database: the repository registry and the Claude task history.
//!
//! Responsibility: typed read/write access to the two tables created by `services::db`. Nothing
//! here touches the filesystem or Git, except [`path_key`] which only reads path text. Removing a
//! repository deletes **only its row**; task rows survive (their `repository_id` becomes `NULL`)
//! because the Markdown reports they point at live in the repository and are never deleted.
//!
//! Stored text is already clean: callers pass redacted prompts and credential-free remote URLs
//! (`services::sanitize`), and long prompts are cut to [`MAX_PROMPT_CHARS`].
//!
//! Callers: `repo.rs`, `commands/*`, `services::claude_runner`, the TUI.

use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::errors::{Result, WorkError};
use crate::services::clock;
use crate::services::db::db_err;

/// Longest prompt kept in the database; the full text is in the history file.
pub const MAX_PROMPT_CHARS: usize = 4000;

/// Task rows still `running` after this many seconds are marked `interrupted` (the process that
/// owned them is gone).
pub const STALE_TASK_SECONDS: u64 = 12 * 3600;

/// One registered repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    /// Permanent id (never reused).
    pub id: i64,
    /// Display name (the directory name unless changed).
    pub name: String,
    /// Absolute, normalised local path.
    pub path: String,
    /// Git remote URL without credentials.
    pub remote_url: Option<String>,
    /// Default branch of the remote, when known.
    pub default_branch: Option<String>,
    /// Branch that was checked out when the repository was last opened.
    pub last_branch: Option<String>,
    /// UTC time of registration.
    pub registered_at: String,
    /// UTC time the repository was last opened in WORK.
    pub last_opened_at: Option<String>,
    /// `completed`, `incomplete`, `failed`, `interrupted`, `cloned` or `skipped`; `None` = never.
    pub last_setup_status: Option<String>,
    /// UTC time of the last setup or sync run.
    pub last_setup_at: Option<String>,
    /// Fingerprint of the dependency manifests and lockfiles when setup last succeeded.
    pub deps_fingerprint: Option<String>,
    /// Project type label (`api`, `web`, ...), for display.
    pub project_type: Option<String>,
    /// Branch prefix for task workspaces (`fdz`), configured once.
    pub branch_prefix: Option<String>,
}

/// What `add_repository` needs; everything else is filled in by the database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRepository {
    pub name: String,
    pub path: String,
    pub remote_url: Option<String>,
    pub default_branch: Option<String>,
    pub last_branch: Option<String>,
    pub project_type: Option<String>,
    pub branch_prefix: Option<String>,
}

/// One Claude task (a row of the history).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub id: i64,
    /// `None` once the repository registration was removed, or when the repository was never
    /// registered.
    pub repository_id: Option<i64>,
    /// Name of the repository at the time of the task.
    pub repo_name: String,
    /// Path of the repository at the time of the task.
    pub repo_path: String,
    /// `agent`, `rebase`, `setup`, `sync` or `summary`.
    pub task_type: String,
    /// The user's prompt (redacted, cut to [`MAX_PROMPT_CHARS`]).
    pub prompt: String,
    pub model: Option<String>,
    pub started_at: String,
    pub finished_at: Option<String>,
    /// `running`, `completed`, `incomplete`, `failed` or `interrupted`.
    pub status: String,
    /// Absolute path of the Markdown report.
    pub report_path: Option<String>,
    /// English summary bullets, one per line.
    pub summary_en: Option<String>,
    /// Arabic summary bullets, one per line.
    pub summary_ar: Option<String>,
}

/// What `insert_task` needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTask {
    pub repository_id: Option<i64>,
    pub repo_name: String,
    pub repo_path: String,
    pub task_type: String,
    pub prompt: String,
    pub model: Option<String>,
}

/// The final facts of a task, written by [`finish_task`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskResult {
    pub status: String,
    pub report_path: Option<String>,
    pub summary_en: Option<String>,
    pub summary_ar: Option<String>,
}

const REPO_COLUMNS: &str = "id, name, path, remote_url, default_branch, last_branch, registered_at, last_opened_at, last_setup_status, last_setup_at, deps_fingerprint, project_type, branch_prefix";
const TASK_COLUMNS: &str = "id, repository_id, repo_name, repo_path, task_type, prompt, model, started_at, finished_at, status, report_path, summary_en, summary_ar";

fn repo_from_row(row: &Row) -> rusqlite::Result<Repository> {
    Ok(Repository {
        id: row.get(0)?,
        name: row.get(1)?,
        path: row.get(2)?,
        remote_url: row.get(3)?,
        default_branch: row.get(4)?,
        last_branch: row.get(5)?,
        registered_at: row.get(6)?,
        last_opened_at: row.get(7)?,
        last_setup_status: row.get(8)?,
        last_setup_at: row.get(9)?,
        deps_fingerprint: row.get(10)?,
        project_type: row.get(11)?,
        branch_prefix: row.get(12)?,
    })
}

fn task_from_row(row: &Row) -> rusqlite::Result<Task> {
    Ok(Task {
        id: row.get(0)?,
        repository_id: row.get(1)?,
        repo_name: row.get(2)?,
        repo_path: row.get(3)?,
        task_type: row.get(4)?,
        prompt: row.get(5)?,
        model: row.get(6)?,
        started_at: row.get(7)?,
        finished_at: row.get(8)?,
        status: row.get(9)?,
        report_path: row.get(10)?,
        summary_en: row.get(11)?,
        summary_ar: row.get(12)?,
    })
}

/// Comparison key of a path: Windows paths are case-insensitive, so two spellings of one folder
/// must not register twice. Separators are unified.
pub fn path_key(path: &str) -> String {
    let unified = path.replace('\\', "/");
    let trimmed = unified.trim_end_matches('/');
    if cfg!(windows) {
        trimmed.to_lowercase()
    } else {
        trimmed.to_string()
    }
}

// ───────────────────────────── repositories ─────────────────────────────

/// All registered repositories, most recently opened first (never-opened ones by registration).
pub fn list_repositories(conn: &Connection) -> Result<Vec<Repository>> {
    let sql = format!(
        "SELECT {REPO_COLUMNS} FROM repositories ORDER BY COALESCE(last_opened_at, registered_at) DESC, id DESC"
    );
    let mut stmt = conn.prepare(&sql).map_err(db_err("listing repositories"))?;
    let rows = stmt
        .query_map([], repo_from_row)
        .map_err(db_err("listing repositories"))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db_err("reading repositories"))
}

/// One repository by id.
pub fn get_repository(conn: &Connection, id: i64) -> Result<Option<Repository>> {
    let sql = format!("SELECT {REPO_COLUMNS} FROM repositories WHERE id = ?1");
    conn.query_row(&sql, [id], repo_from_row)
        .optional()
        .map_err(db_err("reading a repository"))
}

/// The registered repository at `path` (compared with [`path_key`]), if any.
pub fn find_repository_by_path(conn: &Connection, path: &str) -> Result<Option<Repository>> {
    let wanted = path_key(path);
    Ok(list_repositories(conn)?
        .into_iter()
        .find(|r| path_key(&r.path) == wanted))
}

/// Register a repository. A path that is already registered is an `Invalid` error naming its id.
pub fn add_repository(conn: &Connection, new: &NewRepository) -> Result<Repository> {
    if let Some(existing) = find_repository_by_path(conn, &new.path)? {
        return Err(WorkError::Invalid(format!(
            "{} is already registered as repository #{} ({})",
            new.path, existing.id, existing.name
        )));
    }
    conn.execute(
        "INSERT INTO repositories (name, path, remote_url, default_branch, last_branch, registered_at, project_type, branch_prefix)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            new.name,
            new.path,
            new.remote_url,
            new.default_branch,
            new.last_branch,
            clock::now_string(),
            new.project_type,
            new.branch_prefix
        ],
    )
    .map_err(db_err("registering a repository"))?;
    let id = conn.last_insert_rowid();
    get_repository(conn, id)?
        .ok_or_else(|| WorkError::Failed("the new repository row disappeared".to_string()))
}

/// Remove the **registration** only. The repository directory is never touched. Returns whether a
/// row existed. Task history is kept (its `repository_id` becomes `NULL`).
pub fn remove_repository(conn: &Connection, id: i64) -> Result<bool> {
    let n = conn
        .execute("DELETE FROM repositories WHERE id = ?1", [id])
        .map_err(db_err("removing a repository registration"))?;
    Ok(n > 0)
}

/// Record that a repository was opened now, with the branch that was checked out.
pub fn touch_opened(conn: &Connection, id: i64, branch: Option<&str>) -> Result<()> {
    conn.execute(
        "UPDATE repositories SET last_opened_at = ?2, last_branch = COALESCE(?3, last_branch) WHERE id = ?1",
        params![id, clock::now_string(), branch],
    )
    .map_err(db_err("updating a repository"))?;
    Ok(())
}

/// Refresh the facts read from Git (remote, default branch) without touching anything else.
pub fn update_git_facts(
    conn: &Connection,
    id: i64,
    remote_url: Option<&str>,
    default_branch: Option<&str>,
) -> Result<()> {
    conn.execute(
        "UPDATE repositories SET remote_url = COALESCE(?2, remote_url), default_branch = COALESCE(?3, default_branch) WHERE id = ?1",
        params![id, remote_url, default_branch],
    )
    .map_err(db_err("updating a repository"))?;
    Ok(())
}

/// Record the outcome of a setup or sync run. `fingerprint` is stored only when given (a failed
/// run keeps the old one, so the repository still shows as needing a sync).
pub fn update_setup(
    conn: &Connection,
    id: i64,
    status: &str,
    fingerprint: Option<&str>,
) -> Result<()> {
    conn.execute(
        "UPDATE repositories SET last_setup_status = ?2, last_setup_at = ?3, deps_fingerprint = COALESCE(?4, deps_fingerprint) WHERE id = ?1",
        params![id, status, clock::now_string(), fingerprint],
    )
    .map_err(db_err("recording a setup result"))?;
    Ok(())
}

// ───────────────────────────── tasks ─────────────────────────────

/// Cut `prompt` to [`MAX_PROMPT_CHARS`] characters (not bytes), marking the cut.
pub fn clip_prompt(prompt: &str) -> String {
    if prompt.chars().count() <= MAX_PROMPT_CHARS {
        return prompt.to_string();
    }
    let mut out: String = prompt.chars().take(MAX_PROMPT_CHARS).collect();
    out.push_str("… [cut; the full prompt is in the history file]");
    out
}

/// Insert a task as `running` and return its id.
pub fn insert_task(conn: &Connection, new: &NewTask) -> Result<i64> {
    conn.execute(
        "INSERT INTO tasks (repository_id, repo_name, repo_path, task_type, prompt, model, started_at, status)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'running')",
        params![
            new.repository_id,
            new.repo_name,
            new.repo_path,
            new.task_type,
            clip_prompt(&new.prompt),
            new.model,
            clock::now_string()
        ],
    )
    .map_err(db_err("recording a task"))?;
    Ok(conn.last_insert_rowid())
}

/// Write the final state of a task.
pub fn finish_task(conn: &Connection, id: i64, result: &TaskResult) -> Result<()> {
    conn.execute(
        "UPDATE tasks SET finished_at = ?2, status = ?3, report_path = ?4, summary_en = ?5, summary_ar = ?6 WHERE id = ?1",
        params![
            id,
            clock::now_string(),
            result.status,
            result.report_path,
            result.summary_en,
            result.summary_ar
        ],
    )
    .map_err(db_err("finishing a task"))?;
    Ok(())
}

/// Set the model once it is known (the CLI reports the exact model in its first event).
pub fn set_task_model(conn: &Connection, id: i64, model: &str) -> Result<()> {
    conn.execute(
        "UPDATE tasks SET model = ?2 WHERE id = ?1",
        params![id, model],
    )
    .map_err(db_err("recording the model"))?;
    Ok(())
}

/// One task by id.
pub fn get_task(conn: &Connection, id: i64) -> Result<Option<Task>> {
    let sql = format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?1");
    conn.query_row(&sql, [id], task_from_row)
        .optional()
        .map_err(db_err("reading a task"))
}

/// Newest tasks first, for one repository or (with `None`) all of them, at most `limit`.
pub fn list_tasks(
    conn: &Connection,
    repository_id: Option<i64>,
    limit: usize,
) -> Result<Vec<Task>> {
    let sql = format!(
        "SELECT {TASK_COLUMNS} FROM tasks WHERE (?1 IS NULL OR repository_id = ?1) ORDER BY started_at DESC, id DESC LIMIT ?2"
    );
    let mut stmt = conn.prepare(&sql).map_err(db_err("listing tasks"))?;
    let rows = stmt
        .query_map(params![repository_id, limit as i64], task_from_row)
        .map_err(db_err("listing tasks"))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db_err("reading tasks"))
}

/// How many tasks a repository has.
pub fn count_tasks(conn: &Connection, repository_id: i64) -> Result<i64> {
    conn.query_row(
        "SELECT count(*) FROM tasks WHERE repository_id = ?1",
        [repository_id],
        |r| r.get(0),
    )
    .map_err(db_err("counting tasks"))
}

/// Mark tasks that have been `running` for longer than [`STALE_TASK_SECONDS`] as `interrupted`
/// (their process ended without recording a result). Returns how many were changed.
pub fn recover_stale_tasks(conn: &Connection) -> Result<usize> {
    let cutoff = clock::format_utc(clock::unix_now().saturating_sub(STALE_TASK_SECONDS));
    conn.execute(
        "UPDATE tasks SET status = 'interrupted', finished_at = ?1 WHERE status = 'running' AND started_at < ?1",
        [cutoff],
    )
    .map_err(db_err("recovering stale tasks"))
}

/// Counts for `work db`: (repositories, tasks).
pub fn counts(conn: &Connection) -> Result<(i64, i64)> {
    let repos = conn
        .query_row("SELECT count(*) FROM repositories", [], |r| r.get(0))
        .map_err(db_err("counting repositories"))?;
    let tasks = conn
        .query_row("SELECT count(*) FROM tasks", [], |r| r.get(0))
        .map_err(db_err("counting tasks"))?;
    Ok((repos, tasks))
}

/// A branch prefix is 1 to 10 ASCII letters or digits (it becomes part of branch names such as
/// `fdz-71`). Returned lower-case.
pub fn validate_prefix(prefix: &str) -> Result<String> {
    let p = prefix.trim().to_lowercase();
    if p.is_empty() || p.len() > 10 || !p.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(WorkError::Invalid(format!(
            "branch prefix {prefix:?} must be 1 to 10 letters or digits (for example fdz)"
        )));
    }
    Ok(p)
}

/// Set the project type and branch prefix of a repository (either may be cleared with `None`).
pub fn set_project_info(
    conn: &Connection,
    id: i64,
    project_type: Option<&str>,
    branch_prefix: Option<&str>,
) -> Result<()> {
    conn.execute(
        "UPDATE repositories SET project_type = ?2, branch_prefix = ?3 WHERE id = ?1",
        params![id, project_type, branch_prefix],
    )
    .map_err(db_err("updating a project"))?;
    Ok(())
}

/// A readable name for a repository folder: its last path component.
pub fn name_from_path(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::db::Db;

    fn new_repo(name: &str, path: &str) -> NewRepository {
        NewRepository {
            name: name.to_string(),
            path: path.to_string(),
            remote_url: Some("https://github.com/o/r.git".to_string()),
            default_branch: Some("main".to_string()),
            last_branch: Some("main".to_string()),
            project_type: None,
            branch_prefix: None,
        }
    }

    fn new_task(repo: &Repository, kind: &str) -> NewTask {
        NewTask {
            repository_id: Some(repo.id),
            repo_name: repo.name.clone(),
            repo_path: repo.path.clone(),
            task_type: kind.to_string(),
            prompt: "do it".to_string(),
            model: Some("sonnet".to_string()),
        }
    }

    #[test]
    fn repositories_round_trip_and_ids_are_never_reused() {
        let db = Db::open_memory().unwrap();
        let a = add_repository(db.conn(), &new_repo("a", "/work/a")).unwrap();
        let b = add_repository(db.conn(), &new_repo("b", "/work/b")).unwrap();
        assert_eq!((a.id, b.id), (1, 2));
        assert_eq!(a.remote_url.as_deref(), Some("https://github.com/o/r.git"));
        assert_eq!(a.last_setup_status, None);
        assert!(remove_repository(db.conn(), b.id).unwrap());
        assert!(!remove_repository(db.conn(), b.id).unwrap());
        let c = add_repository(db.conn(), &new_repo("c", "/work/c")).unwrap();
        assert_eq!(
            c.id, 3,
            "AUTOINCREMENT: the id of a removed repository is not reused"
        );
        let names: Vec<_> = list_repositories(db.conn())
            .unwrap()
            .into_iter()
            .map(|r| r.name)
            .collect();
        assert_eq!(names.len(), 2);
    }

    #[test]
    fn a_duplicate_path_is_rejected_with_the_existing_id() {
        let db = Db::open_memory().unwrap();
        let a = add_repository(db.conn(), &new_repo("a", "/work/a")).unwrap();
        let err = add_repository(db.conn(), &new_repo("again", "/work/a/")).unwrap_err();
        assert!(matches!(err, WorkError::Invalid(_)));
        assert!(err.to_string().contains(&format!("#{}", a.id)), "{err}");
        assert_eq!(list_repositories(db.conn()).unwrap().len(), 1);
    }

    #[test]
    fn windows_style_duplicates_are_detected_case_insensitively_there() {
        assert_eq!(
            path_key("C:\\Work\\A\\"),
            if cfg!(windows) {
                "c:/work/a"
            } else {
                "C:/Work/A"
            }
        );
    }

    #[test]
    fn removing_a_repository_keeps_its_tasks() {
        let db = Db::open_memory().unwrap();
        let repo = add_repository(db.conn(), &new_repo("a", "/work/a")).unwrap();
        let task = insert_task(db.conn(), &new_task(&repo, "agent")).unwrap();
        finish_task(
            db.conn(),
            task,
            &TaskResult {
                status: "completed".into(),
                report_path: Some("/work/a/.work/history/2026-12-10-001.md".into()),
                summary_en: Some("Did it.".into()),
                summary_ar: Some("تم.".into()),
            },
        )
        .unwrap();
        assert_eq!(count_tasks(db.conn(), repo.id).unwrap(), 1);
        remove_repository(db.conn(), repo.id).unwrap();
        let kept = get_task(db.conn(), task)
            .unwrap()
            .expect("the task survives");
        assert_eq!(kept.repository_id, None);
        assert_eq!(kept.repo_name, "a");
        assert_eq!(kept.status, "completed");
        assert_eq!(kept.summary_ar.as_deref(), Some("تم."));
    }

    #[test]
    fn tasks_list_newest_first_and_filter_by_repository() {
        let db = Db::open_memory().unwrap();
        let a = add_repository(db.conn(), &new_repo("a", "/work/a")).unwrap();
        let b = add_repository(db.conn(), &new_repo("b", "/work/b")).unwrap();
        let t1 = insert_task(db.conn(), &new_task(&a, "agent")).unwrap();
        let t2 = insert_task(db.conn(), &new_task(&b, "setup")).unwrap();
        let t3 = insert_task(db.conn(), &new_task(&a, "rebase")).unwrap();
        let all: Vec<_> = list_tasks(db.conn(), None, 10)
            .unwrap()
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(all, vec![t3, t2, t1]);
        let only_a: Vec<_> = list_tasks(db.conn(), Some(a.id), 10)
            .unwrap()
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(only_a, vec![t3, t1]);
        assert_eq!(list_tasks(db.conn(), None, 1).unwrap().len(), 1);
    }

    #[test]
    fn a_task_for_an_unregistered_repository_is_allowed() {
        let db = Db::open_memory().unwrap();
        let id = insert_task(
            db.conn(),
            &NewTask {
                repository_id: None,
                repo_name: "scratch".into(),
                repo_path: "/tmp/scratch".into(),
                task_type: "agent".into(),
                prompt: "x".into(),
                model: None,
            },
        )
        .unwrap();
        let t = get_task(db.conn(), id).unwrap().unwrap();
        assert_eq!(t.status, "running");
        assert_eq!(t.repository_id, None);
    }

    #[test]
    fn long_prompts_are_cut_by_characters() {
        let long = "é".repeat(MAX_PROMPT_CHARS + 50);
        let clipped = clip_prompt(&long);
        assert!(clipped.chars().count() < long.chars().count());
        assert!(clipped.starts_with(&"é".repeat(MAX_PROMPT_CHARS)));
        assert_eq!(clip_prompt("short"), "short");
    }

    #[test]
    fn stale_running_tasks_become_interrupted_but_fresh_ones_do_not() {
        let db = Db::open_memory().unwrap();
        let repo = add_repository(db.conn(), &new_repo("a", "/work/a")).unwrap();
        let fresh = insert_task(db.conn(), &new_task(&repo, "agent")).unwrap();
        let old = insert_task(db.conn(), &new_task(&repo, "agent")).unwrap();
        db.conn()
            .execute(
                "UPDATE tasks SET started_at = '2020-01-01T00:00:00Z' WHERE id = ?1",
                [old],
            )
            .unwrap();
        assert_eq!(recover_stale_tasks(db.conn()).unwrap(), 1);
        assert_eq!(
            get_task(db.conn(), old).unwrap().unwrap().status,
            "interrupted"
        );
        assert_eq!(
            get_task(db.conn(), fresh).unwrap().unwrap().status,
            "running"
        );
    }

    #[test]
    fn setup_updates_keep_the_old_fingerprint_when_none_is_given() {
        let db = Db::open_memory().unwrap();
        let repo = add_repository(db.conn(), &new_repo("a", "/work/a")).unwrap();
        update_setup(db.conn(), repo.id, "completed", Some("abc")).unwrap();
        update_setup(db.conn(), repo.id, "failed", None).unwrap();
        let r = get_repository(db.conn(), repo.id).unwrap().unwrap();
        assert_eq!(r.last_setup_status.as_deref(), Some("failed"));
        assert_eq!(r.deps_fingerprint.as_deref(), Some("abc"));
        assert!(r.last_setup_at.is_some());
    }

    #[test]
    fn the_name_comes_from_the_last_path_component() {
        assert_eq!(name_from_path(Path::new("/work/my-app")), "my-app");
        assert_eq!(name_from_path(Path::new("/")), "/");
    }
}

// ───────────────────────────── settings and directory roots ─────────────────────────────

/// A stored setting, if any.
pub fn get_setting(conn: &Connection, key: &str) -> Result<Option<String>> {
    conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
        r.get(0)
    })
    .optional()
    .map_err(db_err("reading a setting"))
}

/// Store a setting (replacing any previous value).
pub fn set_setting(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map_err(db_err("saving a setting"))?;
    Ok(())
}

const KEY_MAIN_DIR: &str = "main_repos_dir";
const KEY_WORKING_DIR: &str = "working_dir";
const KEY_AUTO_UPDATE: &str = "auto_update";
const KEY_OFFLINE: &str = "offline";
const KEY_ROOTS_CONFIGURED: &str = "roots_configured";

/// The two directory roots and the startup-update switches. Stored in the `settings` table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roots {
    /// Where the permanent main copies of all projects live (default `~/Work/repo`).
    pub main_dir: std::path::PathBuf,
    /// Where one folder per task is created (default `~/Work/working`).
    pub working_dir: std::path::PathBuf,
    /// Fetch and fast-forward the main repositories when WORK starts (default on).
    pub auto_update: bool,
    /// Never touch the network (default off).
    pub offline: bool,
}

impl Roots {
    /// The defaults under the user's home directory (or the current directory without one).
    pub fn defaults() -> Roots {
        let home = crate::paths::home_dir().unwrap_or_else(|| std::path::PathBuf::from("."));
        Roots {
            main_dir: home.join("Work").join("repo"),
            working_dir: home.join("Work").join("working"),
            auto_update: true,
            offline: false,
        }
    }
}

/// Whether the user has confirmed the two directories (first-launch question answered).
pub fn roots_configured(conn: &Connection) -> Result<bool> {
    Ok(get_setting(conn, KEY_ROOTS_CONFIGURED)?.is_some())
}

/// The stored roots, each falling back to its default.
pub fn load_roots(conn: &Connection) -> Result<Roots> {
    let defaults = Roots::defaults();
    let flag = |key: &str, default: bool| -> Result<bool> {
        Ok(get_setting(conn, key)?
            .map(|v| v == "true")
            .unwrap_or(default))
    };
    Ok(Roots {
        main_dir: get_setting(conn, KEY_MAIN_DIR)?
            .map(Into::into)
            .unwrap_or(defaults.main_dir),
        working_dir: get_setting(conn, KEY_WORKING_DIR)?
            .map(Into::into)
            .unwrap_or(defaults.working_dir),
        auto_update: flag(KEY_AUTO_UPDATE, defaults.auto_update)?,
        offline: flag(KEY_OFFLINE, defaults.offline)?,
    })
}

/// Why two roots cannot be used together, or `None`. Both must be absolute, different, and
/// neither may be inside the other (a worktree folder must never end up inside a main repository).
pub fn roots_problem(main_dir: &Path, working_dir: &Path) -> Option<String> {
    if !main_dir.is_absolute() || !working_dir.is_absolute() {
        return Some("both directories must be absolute paths".to_string());
    }
    let (a, b) = (
        path_key(&main_dir.to_string_lossy()),
        path_key(&working_dir.to_string_lossy()),
    );
    if a == b {
        return Some(
            "the main repositories and the working directories must be different folders"
                .to_string(),
        );
    }
    if b.starts_with(&format!("{a}/")) || a.starts_with(&format!("{b}/")) {
        return Some("neither directory may be inside the other".to_string());
    }
    None
}

/// Validate and store the roots, and mark the first-launch question as answered. Nothing is
/// created on disk here.
pub fn save_roots(conn: &Connection, roots: &Roots) -> Result<()> {
    if let Some(problem) = roots_problem(&roots.main_dir, &roots.working_dir) {
        return Err(WorkError::Invalid(problem));
    }
    set_setting(conn, KEY_MAIN_DIR, &roots.main_dir.to_string_lossy())?;
    set_setting(conn, KEY_WORKING_DIR, &roots.working_dir.to_string_lossy())?;
    set_setting(
        conn,
        KEY_AUTO_UPDATE,
        if roots.auto_update { "true" } else { "false" },
    )?;
    set_setting(
        conn,
        KEY_OFFLINE,
        if roots.offline { "true" } else { "false" },
    )?;
    set_setting(conn, KEY_ROOTS_CONFIGURED, "true")
}

#[cfg(test)]
mod settings_tests {
    use super::*;
    use crate::services::db::Db;

    #[test]
    fn roots_default_then_persist() {
        let db = Db::open_memory().unwrap();
        assert!(!roots_configured(db.conn()).unwrap());
        let defaults = load_roots(db.conn()).unwrap();
        assert!(
            defaults.main_dir.ends_with("Work/repo") || defaults.main_dir.ends_with("Work\\repo")
        );
        assert!(defaults.auto_update && !defaults.offline);
        let base = std::env::temp_dir();
        let custom = Roots {
            main_dir: base.join("a-main"),
            working_dir: base.join("a-working"),
            auto_update: false,
            offline: true,
        };
        save_roots(db.conn(), &custom).unwrap();
        assert!(roots_configured(db.conn()).unwrap());
        assert_eq!(load_roots(db.conn()).unwrap(), custom);
    }

    #[test]
    fn unusable_root_combinations_are_rejected() {
        let base = std::env::temp_dir();
        assert!(roots_problem(&base.join("x"), &base.join("x")).is_some());
        assert!(roots_problem(&base.join("x"), &base.join("x").join("y")).is_some());
        assert!(roots_problem(&base.join("x").join("y"), &base.join("x")).is_some());
        assert!(roots_problem(Path::new("relative"), &base).is_some());
        assert!(roots_problem(&base.join("repo"), &base.join("working")).is_none());
        let db = Db::open_memory().unwrap();
        let bad = Roots {
            main_dir: base.join("x"),
            working_dir: base.join("x"),
            auto_update: true,
            offline: false,
        };
        assert!(save_roots(db.conn(), &bad).is_err());
        assert!(!roots_configured(db.conn()).unwrap());
    }

    #[test]
    fn settings_replace_their_value() {
        let db = Db::open_memory().unwrap();
        set_setting(db.conn(), "k", "1").unwrap();
        set_setting(db.conn(), "k", "2").unwrap();
        assert_eq!(get_setting(db.conn(), "k").unwrap().as_deref(), Some("2"));
        assert_eq!(get_setting(db.conn(), "missing").unwrap(), None);
    }
}
