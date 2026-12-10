//! `work repo …` and `work db` — the repository registry commands.
//!
//! Responsibility: register, list, inspect and unregister repositories in the local SQLite database
//! and show the database itself. This is a utility like `setup.rs`, deliberately **not** a feature
//! module. The one rule that matters: **removing a repository removes only its registration** — the
//! directory, its files and its `.work/` reports are never touched (task history rows stay too).
//!
//! `register` is the shared "add a repository" function: the CLI, the scan command and the TUI all
//! use it, so every path is validated and normalised the same way (an existing Git repository,
//! canonical path without the Windows `\\?\` prefix, remote URL stored *without* credentials).
//!
//! Commands: `add`, `list`, `remove`, `open` (marks the repository opened and shows it in the TUI),
//! `info`, `scan` (finds repositories below a folder and registers the new ones after one
//! confirmation), `setup` and `sync` (see `commands::project_setup`), and `db`.
//!
//! Tests: unit tests below and `tests/repo.rs`. Design: `docs/plan/19-registry.md`.

use std::path::Path;

use crate::cli::{RepoAddArgs, RepoCommand, RepoRemoveArgs, RepoScanArgs};
use crate::commands::project_setup;
use crate::config::Config;
use crate::errors::{io_err, Result, WorkError};
use crate::paths;
use crate::services::db::Db;
use crate::services::git;
use crate::services::registry::{self, NewRepository, Repository};
use crate::services::repo_scan::{self, SyncStatus};
use crate::ui::{self, Prompter, StdinPrompter};

/// How deep `work repo scan` looks below the chosen directory.
const SCAN_DEPTH: usize = 3;

/// Register the Git repository that contains `path`. Errors: not a repository (`NotARepo`), already
/// registered (`Invalid`, naming the id), invalid prefix (`Invalid`).
pub fn register(
    db: &Db,
    path: &Path,
    name: Option<&str>,
    prefix: Option<&str>,
    project_type: Option<&str>,
) -> Result<Repository> {
    let given =
        paths::canonical_clean(path).map_err(io_err(format!("reading {}", path.display())))?;
    let info = git::repo_info(&given)?;
    let root = paths::canonical_clean(&info.root)
        .map_err(io_err(format!("reading {}", info.root.display())))?;
    let prefix = prefix.map(registry::validate_prefix).transpose()?;
    let display_name = match name {
        Some(n) if !n.trim().is_empty() => n.trim().to_string(),
        _ => registry::name_from_path(&root),
    };
    let branch = git::status(&root)
        .ok()
        .and_then(|s| s.branch().map(str::to_string));
    registry::add_repository(
        db.conn(),
        &NewRepository {
            name: display_name,
            path: root.to_string_lossy().to_string(),
            remote_url: git::remote_url(&root).ok().flatten(),
            default_branch: git::default_branch(&root).ok().flatten(),
            last_branch: branch,
            project_type: project_type.map(str::to_string),
            branch_prefix: prefix,
        },
    )
}

/// Handler for `work repo <command>`.
pub fn main(command: RepoCommand, cfg: &Config) -> Result<u8> {
    let mut prompter = StdinPrompter;
    match command {
        RepoCommand::Setup(args) => return project_setup::main(args.id, args.yes, cfg),
        RepoCommand::Sync(args) => return project_setup::sync_main(args.id, cfg),
        _ => {}
    }
    let db = Db::open()?;
    match command {
        RepoCommand::Add(args) => add(&db, &args),
        RepoCommand::List => list(&db),
        RepoCommand::Remove(args) => remove(&db, &args, &mut prompter),
        RepoCommand::Open(args) => open(&db, args.id),
        RepoCommand::Info(args) => info(&db, args.id),
        RepoCommand::Scan(args) => scan(&db, &args, &mut prompter),
        RepoCommand::Setup(_) | RepoCommand::Sync(_) => unreachable!("handled above"),
    }
}

/// Look a repository up by id or fail with a message that says how to list them.
pub fn require(db: &Db, id: i64) -> Result<Repository> {
    registry::get_repository(db.conn(), id)?.ok_or_else(|| {
        WorkError::Invalid(format!("no repository with id {id} (see `work repo list`)"))
    })
}

fn add(db: &Db, args: &RepoAddArgs) -> Result<u8> {
    let repo = register(
        db,
        &args.path,
        args.name.as_deref(),
        args.prefix.as_deref(),
        args.project_type.as_deref(),
    )?;
    ui::ok(&format!(
        "Registered #{} {} → {}",
        repo.id, repo.name, repo.path
    ));
    if repo.remote_url.is_none() {
        ui::warn(
            "This repository has no remote, so it cannot be re-cloned by Claude Project Setup.",
        );
    }
    Ok(0)
}

/// One line per repository: id, name, branch, setup status, path.
pub fn format_row(r: &Repository) -> String {
    format!(
        "{:>3}  {:<22} {:<14} {:<12} {}",
        r.id,
        ui::truncate_chars(&r.name, 22),
        ui::truncate_chars(r.last_branch.as_deref().unwrap_or("-"), 14),
        r.last_setup_status.as_deref().unwrap_or("not set up"),
        r.path
    )
}

fn list(db: &Db) -> Result<u8> {
    let repos = registry::list_repositories(db.conn())?;
    if repos.is_empty() {
        ui::info("No repositories are registered. Use `work repo add <path>` or `work repo scan <directory>`.");
        return Ok(0);
    }
    ui::info(&format!(
        "{:>3}  {:<22} {:<14} {:<12} {}",
        "ID", "NAME", "BRANCH", "SETUP", "PATH"
    ));
    let mut sorted = repos;
    sorted.sort_by_key(|r| r.id);
    for r in &sorted {
        ui::info(&format_row(r));
    }
    Ok(0)
}

fn remove(db: &Db, args: &RepoRemoveArgs, prompter: &mut dyn Prompter) -> Result<u8> {
    let repo = require(db, args.id)?;
    ui::info(&format!(
        "This removes the registration of #{} {} only. The directory {} and everything in it stay untouched.",
        repo.id, repo.name, repo.path
    ));
    if !args.yes && !prompter.confirm("Remove the registration?", false)? {
        return Err(WorkError::Cancelled);
    }
    registry::remove_repository(db.conn(), repo.id)?;
    ui::ok(&format!(
        "Registration of {} removed; the directory was not touched.",
        repo.name
    ));
    Ok(0)
}

fn open(db: &Db, id: i64) -> Result<u8> {
    let repo = require(db, id)?;
    let path = Path::new(&repo.path);
    if !path.is_dir() {
        return Err(WorkError::Precondition(format!(
            "{} does not exist; run `work repo setup {id}` to clone it again",
            repo.path
        )));
    }
    let branch = git::status(path)
        .ok()
        .and_then(|s| s.branch().map(str::to_string));
    registry::touch_opened(db.conn(), id, branch.as_deref())?;
    if ui::stdin_is_tty() && std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        let cfg = crate::config::load()?;
        return crate::tui::run(&cfg, Some(id));
    }
    ui::info(&repo.path);
    Ok(0)
}

fn info(db: &Db, id: i64) -> Result<u8> {
    let repo = require(db, id)?;
    ui::heading("repository");
    ui::info(&format!("ID:              {}", repo.id));
    ui::info(&format!("Name:            {}", repo.name));
    ui::info(&format!(
        "Path:            {}{}",
        repo.path,
        if Path::new(&repo.path).is_dir() {
            ""
        } else {
            "   (missing)"
        }
    ));
    ui::info(&format!(
        "Remote:          {}",
        repo.remote_url.as_deref().unwrap_or("-")
    ));
    ui::info(&format!(
        "Default branch:  {}",
        repo.default_branch.as_deref().unwrap_or("-")
    ));
    ui::info(&format!(
        "Last branch:     {}",
        repo.last_branch.as_deref().unwrap_or("-")
    ));
    ui::info(&format!(
        "Project type:    {}",
        repo.project_type.as_deref().unwrap_or("-")
    ));
    ui::info(&format!(
        "Branch prefix:   {}",
        repo.branch_prefix.as_deref().unwrap_or("-")
    ));
    ui::info(&format!("Registered:      {}", repo.registered_at));
    ui::info(&format!(
        "Last opened:     {}",
        repo.last_opened_at.as_deref().unwrap_or("never")
    ));
    ui::info(&format!(
        "Last setup:      {}{}",
        repo.last_setup_status.as_deref().unwrap_or("never"),
        repo.last_setup_at
            .as_deref()
            .map(|t| format!("  ({t})"))
            .unwrap_or_default()
    ));
    let status = repo_scan::sync_status(
        repo.deps_fingerprint.as_deref(),
        repo_scan::fingerprint(Path::new(&repo.path)).as_deref(),
    );
    ui::info(&format!("Dependencies:    {}", describe_sync(status)));
    ui::info(&format!(
        "Claude tasks:    {}",
        registry::count_tasks(db.conn(), repo.id)?
    ));
    Ok(0)
}

/// Words for a sync status.
pub fn describe_sync(status: SyncStatus) -> &'static str {
    match status {
        SyncStatus::NoDependencies => "no manifests found",
        SyncStatus::NeverPrepared => "not prepared yet (run `work repo setup`)",
        SyncStatus::UpToDate => "up to date",
        SyncStatus::NeedsSync => {
            "manifests or lockfiles changed since setup (run `work repo sync`)"
        }
    }
}

fn scan(db: &Db, args: &RepoScanArgs, prompter: &mut dyn Prompter) -> Result<u8> {
    let root = paths::canonical_clean(&args.directory)
        .map_err(io_err(format!("reading {}", args.directory.display())))?;
    if !root.is_dir() {
        return Err(WorkError::Invalid(format!(
            "{} is not a directory",
            root.display()
        )));
    }
    let found = repo_scan::find_repositories(&root, SCAN_DEPTH);
    let mut fresh = Vec::new();
    for path in found {
        let text = paths::canonical_clean(&path)
            .unwrap_or(path)
            .to_string_lossy()
            .to_string();
        if registry::find_repository_by_path(db.conn(), &text)?.is_none() {
            fresh.push(text);
        }
    }
    if fresh.is_empty() {
        ui::info("No new repositories found.");
        return Ok(0);
    }
    ui::info(&format!(
        "Found {} new repositor{}:",
        fresh.len(),
        if fresh.len() == 1 { "y" } else { "ies" }
    ));
    for p in &fresh {
        ui::info(&format!("  {p}"));
    }
    if !args.yes && !prompter.confirm("Register them?", true)? {
        return Err(WorkError::Cancelled);
    }
    let mut failed = 0;
    for p in &fresh {
        match register(db, Path::new(p), None, None, None) {
            Ok(r) => ui::ok(&format!("Registered #{} {}", r.id, r.name)),
            Err(e) => {
                failed += 1;
                ui::warn(&format!("{p}: {e}"));
            }
        }
    }
    Ok(if failed == 0 { 0 } else { 4 })
}

/// Handler for `work db`.
pub fn db_main() -> Result<u8> {
    let db = Db::open()?;
    ui::heading("database");
    let path = db.path().map(|p| p.to_path_buf()).unwrap_or_default();
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let (repos, tasks) = registry::counts(db.conn())?;
    ui::info(&format!("File:            {}", path.display()));
    ui::info(&format!("Size:            {} KiB", size.div_ceil(1024)));
    ui::info(&format!(
        "Schema version:  {} (this WORK knows {})",
        db.schema_version()?,
        crate::services::db::MIGRATIONS.len()
    ));
    ui::info(&format!("Repositories:    {repos}"));
    ui::info(&format!("Claude tasks:    {tasks}"));
    let integrity = db.integrity_check()?;
    if integrity == "ok" {
        ui::ok("Integrity check: ok");
        Ok(0)
    } else {
        ui::fail(&format!("Integrity check: {integrity}"));
        Ok(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_repo(dir: &Path) {
        git::run_git_ok(dir, &["init", "-q", "-b", "main"], None).unwrap();
    }

    #[test]
    fn register_validates_normalises_and_rejects_duplicates() {
        let db = Db::open_memory().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let repo_dir = tmp.path().join("fantasy-api");
        std::fs::create_dir(&repo_dir).unwrap();
        git_repo(&repo_dir);
        let sub = repo_dir.join("src");
        std::fs::create_dir(&sub).unwrap();

        let r = register(&db, &sub, None, Some("FDZ"), Some("api")).unwrap();
        assert_eq!(
            r.name, "fantasy-api",
            "registered at the repository root, not the subfolder"
        );
        assert_eq!(r.branch_prefix.as_deref(), Some("fdz"));
        assert!(!r.path.starts_with("\\\\?\\"));
        let err = register(&db, &repo_dir, None, None, None).unwrap_err();
        assert!(err.to_string().contains("already registered"), "{err}");

        let plain = tmp.path().join("not-a-repo");
        std::fs::create_dir(&plain).unwrap();
        assert!(matches!(
            register(&db, &plain, None, None, None),
            Err(WorkError::NotARepo)
        ));
        assert!(register(&db, &repo_dir.join("missing"), None, None, None).is_err());
    }

    #[test]
    fn a_bad_prefix_is_rejected_before_anything_is_stored() {
        let db = Db::open_memory().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        git_repo(tmp.path());
        assert!(register(&db, tmp.path(), None, Some("bad prefix!"), None).is_err());
        assert!(registry::list_repositories(db.conn()).unwrap().is_empty());
    }

    #[test]
    fn credentials_in_the_remote_are_never_stored() {
        let db = Db::open_memory().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        git_repo(tmp.path());
        git::run_git_ok(
            tmp.path(),
            &[
                "remote",
                "add",
                "origin",
                "https://user:s3cret@github.com/o/r.git",
            ],
            None,
        )
        .unwrap();
        let r = register(&db, tmp.path(), None, None, None).unwrap();
        assert_eq!(r.remote_url.as_deref(), Some("https://github.com/o/r.git"));
        assert!(!r.remote_url.unwrap().contains("s3cret"));
    }

    #[test]
    fn removing_a_registration_leaves_the_directory_alone() {
        let db = Db::open_memory().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        git_repo(tmp.path());
        std::fs::write(tmp.path().join("precious.txt"), "keep").unwrap();
        let r = register(&db, tmp.path(), None, None, None).unwrap();
        let mut yes = ui::ScriptedPrompter::new(["y"]);
        remove(
            &db,
            &RepoRemoveArgs {
                id: r.id,
                yes: false,
            },
            &mut yes,
        )
        .unwrap();
        assert!(registry::get_repository(db.conn(), r.id).unwrap().is_none());
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("precious.txt")).unwrap(),
            "keep"
        );
        assert!(tmp.path().join(".git").is_dir());
        let mut no = ui::ScriptedPrompter::new(["n"]);
        let r2 = register(&db, tmp.path(), None, None, None).unwrap();
        assert!(matches!(
            remove(
                &db,
                &RepoRemoveArgs {
                    id: r2.id,
                    yes: false
                },
                &mut no
            ),
            Err(WorkError::Cancelled)
        ));
        assert!(registry::get_repository(db.conn(), r2.id)
            .unwrap()
            .is_some());
        assert!(require(&db, 999).is_err());
    }

    #[test]
    fn scan_registers_only_new_repositories() {
        let db = Db::open_memory().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        for name in ["one", "two"] {
            let d = tmp.path().join(name);
            std::fs::create_dir(&d).unwrap();
            git_repo(&d);
        }
        register(&db, &tmp.path().join("one"), None, None, None).unwrap();
        let mut p = ui::ScriptedPrompter::new(["y"]);
        let args = RepoScanArgs {
            directory: tmp.path().to_path_buf(),
            yes: false,
        };
        assert_eq!(scan(&db, &args, &mut p).unwrap(), 0);
        assert_eq!(registry::list_repositories(db.conn()).unwrap().len(), 2);
        // a second scan finds nothing and asks nothing
        let mut none = ui::ScriptedPrompter::new(Vec::<String>::new());
        assert_eq!(scan(&db, &args, &mut none).unwrap(), 0);
    }

    #[test]
    fn rows_have_a_stable_shape() {
        let db = Db::open_memory().unwrap();
        let r = registry::add_repository(
            db.conn(),
            &NewRepository {
                name: "api".into(),
                path: "/w/api".into(),
                remote_url: None,
                default_branch: None,
                last_branch: Some("main".into()),
                project_type: None,
                branch_prefix: None,
            },
        )
        .unwrap();
        let row = format_row(&r);
        assert!(
            row.contains("api")
                && row.contains("main")
                && row.contains("not set up")
                && row.contains("/w/api")
        );
    }
}
