//! The one local SQLite database: opening, migrations and corruption recovery.
//!
//! Responsibility: give the rest of WORK a ready `rusqlite::Connection` to `~/.work/work.db`
//! (`paths::db_file`). The database is the source of truth for the repository registry and for task
//! metadata; full Claude outputs live in Markdown files, never in SQLite (see `services::history`).
//! Queries themselves are in `services::registry`.
//!
//! * **Created on first use.** The data directory and the file are created automatically.
//! * **Migrations.** `PRAGMA user_version` records how many entries of [`MIGRATIONS`] have been
//!   applied; each runs in its own transaction, so a failed migration changes nothing. A database
//!   written by a *newer* WORK is refused untouched.
//! * **Corruption.** If the file is not a database or fails `PRAGMA quick_check`, it is moved aside
//!   as `work.db.corrupt-<unix-ms>` (never deleted) and a fresh database is created; the caller
//!   learns the backup path from [`Db::recovered`]. Errors that say nothing about the file's
//!   content (locked, permission denied) are reported, not "recovered".
//! * **Safety.** Foreign keys are on and a busy timeout avoids spurious "locked" errors when the TUI
//!   and a background job use the file together. Each thread opens its own connection.
//!
//! The schema is documented in `docs/ARCHITECTURE.md`. Never store passwords, tokens, private keys
//! or `.env` contents in it.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, ErrorCode};

use crate::errors::{io_err, Result, WorkError};
use crate::paths;
use crate::ui;

/// The schema, as an ordered list of migrations. Append new ones; never edit an applied one.
pub const MIGRATIONS: &[&str] = &[
    // 1: repository (project) registry, task history, settings and task workspaces
    "
    CREATE TABLE repositories (
        id                INTEGER PRIMARY KEY AUTOINCREMENT,
        name              TEXT NOT NULL,
        path              TEXT NOT NULL UNIQUE,
        remote_url        TEXT,
        default_branch    TEXT,
        last_branch       TEXT,
        registered_at     TEXT NOT NULL,
        last_opened_at    TEXT,
        last_setup_status TEXT,
        last_setup_at     TEXT,
        deps_fingerprint  TEXT,
        project_type      TEXT,
        branch_prefix     TEXT
    );

    CREATE TABLE tasks (
        id            INTEGER PRIMARY KEY AUTOINCREMENT,
        repository_id INTEGER REFERENCES repositories(id) ON DELETE SET NULL,
        repo_name     TEXT NOT NULL,
        repo_path     TEXT NOT NULL,
        task_type     TEXT NOT NULL,
        prompt        TEXT NOT NULL,
        model         TEXT,
        started_at    TEXT NOT NULL,
        finished_at   TEXT,
        status        TEXT NOT NULL,
        report_path   TEXT,
        summary_en    TEXT,
        summary_ar    TEXT
    );

    CREATE INDEX idx_tasks_repository ON tasks(repository_id, started_at DESC);
    CREATE INDEX idx_tasks_started    ON tasks(started_at DESC);
    CREATE INDEX idx_tasks_status     ON tasks(status);
    CREATE INDEX idx_repositories_opened ON repositories(last_opened_at DESC);

    CREATE TABLE settings (
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );

    CREATE TABLE workspaces (
        id             INTEGER PRIMARY KEY AUTOINCREMENT,
        name           TEXT NOT NULL UNIQUE,
        path           TEXT NOT NULL UNIQUE,
        status         TEXT NOT NULL DEFAULT 'current' CHECK (status IN ('current', 'old')),
        created_at     TEXT NOT NULL,
        last_opened_at TEXT
    );

    CREATE TABLE workspace_repos (
        id            INTEGER PRIMARY KEY AUTOINCREMENT,
        workspace_id  INTEGER NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
        repository_id INTEGER REFERENCES repositories(id) ON DELETE SET NULL,
        project_name  TEXT NOT NULL,
        dir_name      TEXT NOT NULL,
        path          TEXT NOT NULL,
        branch        TEXT NOT NULL,
        created_at    TEXT NOT NULL,
        UNIQUE (workspace_id, dir_name)
    );

    CREATE INDEX idx_workspaces_status ON workspaces(status, created_at DESC);
    CREATE INDEX idx_workspace_repos_workspace ON workspace_repos(workspace_id);
    CREATE INDEX idx_workspace_repos_repository ON workspace_repos(repository_id);
    ",
];

/// Wrap a SQLite error with what WORK was doing, as a `WorkError::Failed` (exit code 1).
pub fn db_err(context: impl Into<String>) -> impl FnOnce(rusqlite::Error) -> WorkError {
    let context = context.into();
    move |e| WorkError::Failed(format!("database error while {context}: {e}"))
}

/// An open database connection plus where it came from.
pub struct Db {
    conn: Connection,
    path: Option<PathBuf>,
    /// Set when the previous file was damaged and was moved aside to this path.
    pub recovered: Option<PathBuf>,
}

impl Db {
    /// Open (creating if needed) the database at `paths::db_file()`, recovering from corruption
    /// and printing a warning when that happened.
    pub fn open() -> Result<Db> {
        let db = Db::open_at(&paths::db_file()?)?;
        if let Some(backup) = &db.recovered {
            ui::warn(&format!(
                "The WORK database was damaged. It was kept at {} and a new one was created; repositories must be registered again (`work repo scan <dir>`).",
                backup.display()
            ));
        }
        Ok(db)
    }

    /// [`Db::open`] for an explicit path (tests, `WORK_HOME`).
    pub fn open_at(path: &Path) -> Result<Db> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(io_err(format!("creating {}", parent.display())))?;
            paths::make_private_dir(parent);
        }
        match Db::try_open(path) {
            Ok(db) => Ok(db),
            Err(OpenFailure::Damaged(reason)) => {
                let backup = move_aside(path)?;
                let mut db = Db::try_open(path).map_err(|f| match f {
                    OpenFailure::Damaged(r) | OpenFailure::Other(r) => WorkError::Failed(format!(
                        "could not create a new database at {} after moving {reason} aside: {r}",
                        path.display()
                    )),
                    OpenFailure::Newer(e) => e,
                })?;
                db.recovered = Some(backup);
                Ok(db)
            }
            Err(OpenFailure::Other(msg)) => Err(WorkError::Failed(format!(
                "cannot open the WORK database {}: {msg}",
                path.display()
            ))),
            Err(OpenFailure::Newer(e)) => Err(e),
        }
    }

    /// A private in-memory database with the full schema (tests).
    pub fn open_memory() -> Result<Db> {
        let conn = Connection::open_in_memory().map_err(db_err("opening an in-memory database"))?;
        configure(&conn).map_err(db_err("configuring the database"))?;
        migrate(&conn)?;
        Ok(Db {
            conn,
            path: None,
            recovered: None,
        })
    }

    fn try_open(path: &Path) -> std::result::Result<Db, OpenFailure> {
        let conn = Connection::open(path).map_err(classify)?;
        configure(&conn).map_err(classify)?;
        let check: String = conn
            .query_row("PRAGMA quick_check", [], |row| row.get(0))
            .map_err(classify)?;
        if check != "ok" {
            return Err(OpenFailure::Damaged(format!(
                "integrity check said: {check}"
            )));
        }
        migrate(&conn).map_err(|e| match e {
            WorkError::Precondition(_) => OpenFailure::Newer(e),
            other => OpenFailure::Other(other.to_string()),
        })?;
        Ok(Db {
            conn,
            path: Some(path.to_path_buf()),
            recovered: None,
        })
    }

    /// The connection, for `services::registry`.
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// The database file, or `None` for an in-memory database.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Number of migrations applied (`PRAGMA user_version`).
    pub fn schema_version(&self) -> Result<i64> {
        self.conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(db_err("reading the schema version"))
    }

    /// Result of the full `PRAGMA integrity_check` (`ok` when healthy).
    pub fn integrity_check(&self) -> Result<String> {
        self.conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .map_err(db_err("checking database integrity"))
    }
}

/// Why opening failed: the file is damaged (recoverable by moving it aside), the schema is newer
/// than this WORK (never touched), or something else (reported as is).
enum OpenFailure {
    Damaged(String),
    Newer(WorkError),
    Other(String),
}

/// Sort a SQLite error into "the file is not usable content" or "anything else".
fn classify(e: rusqlite::Error) -> OpenFailure {
    match e.sqlite_error_code() {
        Some(ErrorCode::NotADatabase) | Some(ErrorCode::DatabaseCorrupt) => {
            OpenFailure::Damaged(e.to_string())
        }
        _ => OpenFailure::Other(e.to_string()),
    }
}

/// Per-connection settings: foreign keys on, wait for locks instead of failing at once.
fn configure(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.pragma_update(None, "foreign_keys", true)?;
    Ok(())
}

/// Apply every migration the file has not seen. A schema newer than [`MIGRATIONS`] is refused
/// with a `Precondition` error and left untouched.
fn migrate(conn: &Connection) -> Result<()> {
    let current: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(db_err("reading the schema version"))?;
    let known = MIGRATIONS.len() as i64;
    if current > known {
        return Err(WorkError::Precondition(format!(
            "the WORK database has schema version {current}, but this WORK only understands up to {known}. Update WORK; the database was not changed."
        )));
    }
    for (index, sql) in MIGRATIONS.iter().enumerate().skip(current as usize) {
        let version = index + 1;
        let tx = conn
            .unchecked_transaction()
            .map_err(db_err(format!("starting migration {version}")))?;
        tx.execute_batch(sql)
            .map_err(db_err(format!("applying migration {version}")))?;
        tx.pragma_update(None, "user_version", version as i64)
            .map_err(db_err(format!("recording migration {version}")))?;
        tx.commit()
            .map_err(db_err(format!("committing migration {version}")))?;
    }
    Ok(())
}

/// Rename a damaged database (and its `-wal` / `-shm` files) to `<name>.corrupt-<unix-ms>`.
fn move_aside(path: &Path) -> Result<PathBuf> {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "work.db".to_string());
    let backup = path.with_file_name(format!("{name}.corrupt-{ms}"));
    fs::rename(path, &backup).map_err(io_err(format!(
        "moving the damaged database {} aside",
        path.display()
    )))?;
    for suffix in ["-wal", "-shm"] {
        let side = path.with_file_name(format!("{name}{suffix}"));
        if side.exists() {
            let _ = fs::rename(
                &side,
                path.with_file_name(format!("{name}.corrupt-{ms}{suffix}")),
            );
        }
    }
    Ok(backup)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_database_is_created_with_the_full_schema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("work.db");
        let db = Db::open_at(&path).unwrap();
        assert!(path.is_file());
        assert_eq!(db.schema_version().unwrap(), MIGRATIONS.len() as i64);
        assert_eq!(db.integrity_check().unwrap(), "ok");
        let tables: i64 = db
            .conn()
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('repositories','tasks','settings','workspaces','workspace_repos')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tables, 5);
        let fk: i64 = db
            .conn()
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 1);
    }

    #[test]
    fn reopening_keeps_the_data_and_does_not_reapply_migrations() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("work.db");
        {
            let db = Db::open_at(&path).unwrap();
            db.conn()
                .execute(
                    "INSERT INTO repositories (name, path, registered_at) VALUES ('a', '/a', 'now')",
                    [],
                )
                .unwrap();
        }
        let db = Db::open_at(&path).unwrap();
        assert!(db.recovered.is_none());
        let n: i64 = db
            .conn()
            .query_row("SELECT count(*) FROM repositories", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn a_garbage_file_is_moved_aside_never_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("work.db");
        fs::write(
            &path,
            b"this is definitely not an sqlite database, just text padding",
        )
        .unwrap();
        let db = Db::open_at(&path).unwrap();
        let backup = db.recovered.clone().expect("recovery is reported");
        assert!(backup.to_string_lossy().contains("work.db.corrupt-"));
        assert_eq!(
            fs::read(&backup).unwrap(),
            b"this is definitely not an sqlite database, just text padding"
        );
        assert_eq!(db.schema_version().unwrap(), MIGRATIONS.len() as i64);
    }

    #[test]
    fn a_newer_schema_is_refused_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("work.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.pragma_update(None, "user_version", 99i64).unwrap();
            conn.execute_batch("CREATE TABLE keep_me (x)").unwrap();
        }
        let err = Db::open_at(&path).err().expect("must be refused");
        assert!(matches!(err, WorkError::Precondition(_)), "{err}");
        assert!(err.to_string().contains("Update WORK"));
        let conn = Connection::open(&path).unwrap();
        let v: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, 99);
        let n: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name='keep_me'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
        // and nothing was moved aside
        let corrupt = fs::read_dir(dir.path())
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains("corrupt")
            })
            .count();
        assert_eq!(corrupt, 0);
    }

    #[test]
    fn a_failed_migration_changes_nothing() {
        let conn = Connection::open_in_memory().unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        let broken = tx.execute_batch("CREATE TABLE ok_table (x); CREATE TABLE ok_table (x);");
        assert!(broken.is_err());
        drop(tx); // rolled back
        let n: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name='ok_table'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn in_memory_database_has_the_schema() {
        let db = Db::open_memory().unwrap();
        assert!(db.path().is_none());
        assert_eq!(db.schema_version().unwrap(), MIGRATIONS.len() as i64);
    }
}
