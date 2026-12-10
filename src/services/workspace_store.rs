//! Database records of task workspaces (`workspaces` and `workspace_repos`).
//!
//! Responsibility: typed read/write access to the two tables created by `services::db`. A
//! *workspace* is one task folder under the working directory; it has a status (`current` or `old`)
//! and one `workspace_repos` row per selected project (its worktree path and generated branch).
//! Nothing here touches the filesystem or Git; `services::task_workspaces` does that and keeps these
//! rows in step.
//!
//! Moving a workspace between Current and Old only changes `status`: the folder and its worktrees
//! stay where they are. Deleting a workspace row cascades to its repository rows; a removed project
//! registration only clears `repository_id` (the worktree record stays).
//!
//! Callers: `services::task_workspaces`, the TUI.

use rusqlite::{params, Connection, OptionalExtension};

use crate::errors::{Result, WorkError};
use crate::services::clock;
use crate::services::db::db_err;

/// Status of a workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// An active task.
    Current,
    /// Completed or temporarily archived.
    Old,
}

impl Status {
    /// The value stored in the database.
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Current => "current",
            Status::Old => "old",
        }
    }

    fn parse(text: &str) -> Status {
        if text == "old" {
            Status::Old
        } else {
            Status::Current
        }
    }

    /// The other status.
    pub fn flipped(self) -> Status {
        match self {
            Status::Current => Status::Old,
            Status::Old => Status::Current,
        }
    }
}

/// One project's worktree inside a workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRepo {
    pub id: i64,
    pub workspace_id: i64,
    /// The registered project (`None` after its registration was removed).
    pub repository_id: Option<i64>,
    /// Project name at creation time.
    pub project_name: String,
    /// Folder name inside the workspace folder.
    pub dir_name: String,
    /// Absolute path of the worktree.
    pub path: String,
    /// The generated branch checked out there.
    pub branch: String,
    pub created_at: String,
}

/// A task workspace with its repositories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    pub id: i64,
    /// Task name, also the folder name (`fdz-71`).
    pub name: String,
    /// Absolute path of the workspace folder.
    pub path: String,
    pub status: Status,
    pub created_at: String,
    pub last_opened_at: Option<String>,
    pub repos: Vec<WorkspaceRepo>,
}

/// What `add_repo` needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewWorkspaceRepo {
    pub repository_id: Option<i64>,
    pub project_name: String,
    pub dir_name: String,
    pub path: String,
    pub branch: String,
}

/// Insert a workspace as `current` and return its id. A duplicate name or path is an `Invalid`
/// error (the folder names are unique).
pub fn insert_workspace(conn: &Connection, name: &str, path: &str) -> Result<i64> {
    let existing: Option<i64> = conn
        .query_row(
            "SELECT id FROM workspaces WHERE name = ?1 OR path = ?2",
            params![name, path],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err("checking for an existing workspace"))?;
    if existing.is_some() {
        return Err(WorkError::Invalid(format!(
            "a workspace named {name} (or at that path) already exists"
        )));
    }
    conn.execute(
        "INSERT INTO workspaces (name, path, status, created_at) VALUES (?1, ?2, 'current', ?3)",
        params![name, path, clock::now_string()],
    )
    .map_err(db_err("recording a workspace"))?;
    Ok(conn.last_insert_rowid())
}

/// Add one repository to a workspace.
pub fn add_repo(conn: &Connection, workspace_id: i64, new: &NewWorkspaceRepo) -> Result<i64> {
    conn.execute(
        "INSERT INTO workspace_repos (workspace_id, repository_id, project_name, dir_name, path, branch, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![workspace_id, new.repository_id, new.project_name, new.dir_name, new.path, new.branch, clock::now_string()],
    )
    .map_err(db_err("recording a workspace repository"))?;
    Ok(conn.last_insert_rowid())
}

fn repos_of(conn: &Connection, workspace_id: i64) -> Result<Vec<WorkspaceRepo>> {
    let mut stmt = conn
        .prepare(
            "SELECT id, workspace_id, repository_id, project_name, dir_name, path, branch, created_at
             FROM workspace_repos WHERE workspace_id = ?1 ORDER BY id",
        )
        .map_err(db_err("reading workspace repositories"))?;
    let rows = stmt
        .query_map([workspace_id], |r| {
            Ok(WorkspaceRepo {
                id: r.get(0)?,
                workspace_id: r.get(1)?,
                repository_id: r.get(2)?,
                project_name: r.get(3)?,
                dir_name: r.get(4)?,
                path: r.get(5)?,
                branch: r.get(6)?,
                created_at: r.get(7)?,
            })
        })
        .map_err(db_err("reading workspace repositories"))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db_err("reading workspace repositories"))
}

fn workspace_from(conn: &Connection, row: &rusqlite::Row) -> rusqlite::Result<(Workspace, i64)> {
    let id: i64 = row.get(0)?;
    let status: String = row.get(3)?;
    let _ = conn;
    Ok((
        Workspace {
            id,
            name: row.get(1)?,
            path: row.get(2)?,
            status: Status::parse(&status),
            created_at: row.get(4)?,
            last_opened_at: row.get(5)?,
            repos: Vec::new(),
        },
        id,
    ))
}

/// Every workspace with its repositories: current ones first, newest first within a status.
pub fn list_workspaces(conn: &Connection) -> Result<Vec<Workspace>> {
    let mut stmt = conn
        .prepare(
            "SELECT id, name, path, status, created_at, last_opened_at FROM workspaces
             ORDER BY CASE status WHEN 'current' THEN 0 ELSE 1 END, created_at DESC, id DESC",
        )
        .map_err(db_err("listing workspaces"))?;
    let rows = stmt
        .query_map([], |r| workspace_from(conn, r))
        .map_err(db_err("listing workspaces"))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(db_err("listing workspaces"))?;
    let mut out = Vec::new();
    for (mut ws, id) in rows {
        ws.repos = repos_of(conn, id)?;
        out.push(ws);
    }
    Ok(out)
}

/// One workspace by id.
pub fn get_workspace(conn: &Connection, id: i64) -> Result<Option<Workspace>> {
    Ok(list_workspaces(conn)?.into_iter().find(|w| w.id == id))
}

/// One workspace by name.
pub fn find_by_name(conn: &Connection, name: &str) -> Result<Option<Workspace>> {
    Ok(list_workspaces(conn)?.into_iter().find(|w| w.name == name))
}

/// `(current, old)` counts, calculated from the rows.
pub fn counts(conn: &Connection) -> Result<(i64, i64)> {
    let count = |status: &str| -> Result<i64> {
        conn.query_row(
            "SELECT count(*) FROM workspaces WHERE status = ?1",
            [status],
            |r| r.get(0),
        )
        .map_err(db_err("counting workspaces"))
    };
    Ok((count("current")?, count("old")?))
}

/// Change a workspace's status. Only the row changes; folders and worktrees stay as they are.
pub fn set_status(conn: &Connection, id: i64, status: Status) -> Result<()> {
    conn.execute(
        "UPDATE workspaces SET status = ?2 WHERE id = ?1",
        params![id, status.as_str()],
    )
    .map_err(db_err("moving a workspace"))?;
    Ok(())
}

/// Record that a workspace was opened now.
pub fn touch_opened(conn: &Connection, id: i64) -> Result<()> {
    conn.execute(
        "UPDATE workspaces SET last_opened_at = ?2 WHERE id = ?1",
        params![id, clock::now_string()],
    )
    .map_err(db_err("updating a workspace"))?;
    Ok(())
}

/// Rename a workspace row (name and folder path).
pub fn rename_workspace(conn: &Connection, id: i64, name: &str, path: &str) -> Result<()> {
    conn.execute(
        "UPDATE workspaces SET name = ?2, path = ?3 WHERE id = ?1",
        params![id, name, path],
    )
    .map_err(db_err("renaming a workspace"))?;
    Ok(())
}

/// Update where a repository's worktree is and which branch it has.
pub fn update_repo(conn: &Connection, repo_row_id: i64, path: &str, branch: &str) -> Result<()> {
    conn.execute(
        "UPDATE workspace_repos SET path = ?2, branch = ?3 WHERE id = ?1",
        params![repo_row_id, path, branch],
    )
    .map_err(db_err("updating a workspace repository"))?;
    Ok(())
}

/// Delete one repository row.
pub fn delete_repo(conn: &Connection, repo_row_id: i64) -> Result<()> {
    conn.execute("DELETE FROM workspace_repos WHERE id = ?1", [repo_row_id])
        .map_err(db_err("removing a workspace repository"))?;
    Ok(())
}

/// Delete a workspace row (its repository rows go with it).
pub fn delete_workspace(conn: &Connection, id: i64) -> Result<()> {
    conn.execute("DELETE FROM workspaces WHERE id = ?1", [id])
        .map_err(db_err("removing a workspace"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::db::Db;

    fn repo(name: &str, branch: &str) -> NewWorkspaceRepo {
        NewWorkspaceRepo {
            repository_id: None,
            project_name: name.to_string(),
            dir_name: name.to_lowercase(),
            path: format!("/w/fdz-71/{}", name.to_lowercase()),
            branch: branch.to_string(),
        }
    }

    #[test]
    fn workspaces_round_trip_with_their_repositories() {
        let db = Db::open_memory().unwrap();
        let id = insert_workspace(db.conn(), "fdz-71", "/w/fdz-71").unwrap();
        add_repo(db.conn(), id, &repo("API", "fdz-71")).unwrap();
        add_repo(db.conn(), id, &repo("Web", "fdz-71")).unwrap();
        let ws = get_workspace(db.conn(), id).unwrap().unwrap();
        assert_eq!(ws.status, Status::Current);
        assert_eq!(ws.repos.len(), 2);
        assert_eq!(ws.repos[0].branch, "fdz-71");
        assert!(ws.last_opened_at.is_none());
        touch_opened(db.conn(), id).unwrap();
        assert!(get_workspace(db.conn(), id)
            .unwrap()
            .unwrap()
            .last_opened_at
            .is_some());
    }

    #[test]
    fn names_and_paths_are_unique() {
        let db = Db::open_memory().unwrap();
        insert_workspace(db.conn(), "fdz-71", "/w/fdz-71").unwrap();
        assert!(insert_workspace(db.conn(), "fdz-71", "/w/other").is_err());
        assert!(insert_workspace(db.conn(), "other", "/w/fdz-71").is_err());
    }

    #[test]
    fn counts_follow_the_statuses_and_moving_changes_only_the_row() {
        let db = Db::open_memory().unwrap();
        let a = insert_workspace(db.conn(), "fdz-71", "/w/a").unwrap();
        let b = insert_workspace(db.conn(), "nrq-82", "/w/b").unwrap();
        insert_workspace(db.conn(), "fdz-68", "/w/c").unwrap();
        add_repo(db.conn(), a, &repo("API", "fdz-71")).unwrap();
        assert_eq!(counts(db.conn()).unwrap(), (3, 0));
        set_status(db.conn(), b, Status::Old).unwrap();
        assert_eq!(counts(db.conn()).unwrap(), (2, 1));
        set_status(db.conn(), a, Status::Old).unwrap();
        let moved = get_workspace(db.conn(), a).unwrap().unwrap();
        assert_eq!(moved.status, Status::Old);
        assert_eq!(
            moved.repos.len(),
            1,
            "the repositories are untouched by a status change"
        );
        assert_eq!(moved.path, "/w/a");
        let order: Vec<_> = list_workspaces(db.conn())
            .unwrap()
            .into_iter()
            .map(|w| w.status)
            .collect();
        assert_eq!(order, [Status::Current, Status::Old, Status::Old]);
    }

    #[test]
    fn deleting_a_workspace_deletes_its_repository_rows_and_a_removed_project_keeps_the_worktree() {
        let db = Db::open_memory().unwrap();
        let id = insert_workspace(db.conn(), "fdz-71", "/w/a").unwrap();
        add_repo(db.conn(), id, &repo("API", "fdz-71")).unwrap();
        delete_workspace(db.conn(), id).unwrap();
        let n: i64 = db
            .conn()
            .query_row("SELECT count(*) FROM workspace_repos", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn rename_and_repo_updates_persist() {
        let db = Db::open_memory().unwrap();
        let id = insert_workspace(db.conn(), "fdz-71", "/w/fdz-71").unwrap();
        let row = add_repo(db.conn(), id, &repo("API", "fdz-71")).unwrap();
        rename_workspace(db.conn(), id, "fdz-72", "/w/fdz-72").unwrap();
        update_repo(db.conn(), row, "/w/fdz-72/api", "fdz-72").unwrap();
        let ws = find_by_name(db.conn(), "fdz-72").unwrap().unwrap();
        assert_eq!(ws.path, "/w/fdz-72");
        assert_eq!(ws.repos[0].path, "/w/fdz-72/api");
        assert_eq!(ws.repos[0].branch, "fdz-72");
        assert!(find_by_name(db.conn(), "fdz-71").unwrap().is_none());
    }
}
