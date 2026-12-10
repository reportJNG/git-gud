//! Claude Project Setup (`commands::project_setup`) against the `fake_claude` example: cloning
//! missing repositories, never touching existing ones, independent per-repository results, the
//! post-run guards (no commits, `.env` untouched, `environment.md` written) and the SQLite records.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use common::{config, env, git, repo_named};
use git_gud::commands::project_setup::{self, SetupEvent};
use git_gud::services::db::Db;
use git_gud::services::registry::{self, NewRepository, Repository};
use git_gud::services::repo_scan;

fn register(db: &Db, name: &str, path: &Path, remote: Option<&str>) -> Repository {
    registry::add_repository(
        db.conn(),
        &NewRepository {
            name: name.to_string(),
            path: path.to_string_lossy().to_string(),
            remote_url: remote.map(str::to_string),
            default_branch: Some("main".into()),
            last_branch: Some("main".into()),
            project_type: None,
            branch_prefix: None,
        },
    )
    .unwrap()
}

/// A repository directory called `name` (the name selects the fake's scenario) with a manifest.
fn named_repo(name: &str) -> common::Repo {
    let repo = repo_named(name);
    fs::write(repo.path.join("package.json"), "{\"name\":\"x\"}").unwrap();
    git(&repo.path, &["add", "."]);
    git(&repo.path, &["commit", "-q", "-m", "manifest"]);
    repo
}

fn run_all(db: &Db, ids: Option<&[i64]>) -> (Vec<project_setup::RepoOutcome>, Vec<SetupEvent>) {
    env();
    let mut events = Vec::new();
    let outcomes = project_setup::run_all(
        &config(),
        db,
        ids,
        Arc::new(AtomicBool::new(false)),
        &mut |e| events.push(e),
    )
    .unwrap();
    (outcomes, events)
}

#[test]
fn a_good_repository_is_prepared_recorded_and_fingerprinted() {
    let repo = named_repo("setup");
    let db = Db::open_memory().unwrap();
    let r = register(&db, "setup", &repo.path, None);
    let (outcomes, events) = run_all(&db, None);
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].status, "completed", "{:?}", outcomes[0]);
    assert!(repo.path.join(".work/environment.md").is_file());
    let row = registry::get_repository(db.conn(), r.id).unwrap().unwrap();
    assert_eq!(row.last_setup_status.as_deref(), Some("completed"));
    assert_eq!(row.deps_fingerprint, repo_scan::fingerprint(&repo.path));
    assert!(row.last_setup_at.is_some());
    let tasks = registry::list_tasks(db.conn(), Some(r.id), 10).unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].task_type, "setup");
    assert!(events.iter().any(|e| matches!(
        e,
        SetupEvent::Repo {
            index: 1,
            total: 1,
            ..
        }
    )));
    // nothing was committed and Git sees nothing new
    assert_eq!(git(&repo.path, &["log", "--oneline"]).lines().count(), 2);
    assert_eq!(git(&repo.path, &["status", "--porcelain"]), "");
    let reports = fs::read_dir(repo.path.join(".work/history"))
        .unwrap()
        .count();
    assert_eq!(reports, 1);
}

#[test]
fn a_commit_made_by_claude_fails_the_setup_whatever_it_claims() {
    let repo = named_repo("setup-commit");
    let db = Db::open_memory().unwrap();
    let r = register(&db, "setup-commit", &repo.path, None);
    let (outcomes, _) = run_all(&db, None);
    assert_eq!(outcomes[0].status, "failed");
    assert!(
        outcomes[0].note.contains("HEAD moved"),
        "{}",
        outcomes[0].note
    );
    let row = registry::get_repository(db.conn(), r.id).unwrap().unwrap();
    assert_eq!(row.last_setup_status.as_deref(), Some("failed"));
    assert_eq!(
        row.deps_fingerprint, None,
        "a failed run never marks the dependencies as prepared"
    );
}

#[test]
fn an_overwritten_env_file_fails_the_setup() {
    let repo = named_repo("setup-env");
    fs::write(repo.path.join(".env"), "KEEP=me").unwrap();
    let db = Db::open_memory().unwrap();
    register(&db, "setup-env", &repo.path, None);
    let (outcomes, _) = run_all(&db, None);
    assert_eq!(outcomes[0].status, "failed");
    assert!(outcomes[0].note.contains(".env"), "{}", outcomes[0].note);
}

#[test]
fn a_missing_environment_file_fails_the_setup() {
    let repo = named_repo("setup-noenv");
    let db = Db::open_memory().unwrap();
    register(&db, "setup-noenv", &repo.path, None);
    let (outcomes, _) = run_all(&db, None);
    assert_eq!(outcomes[0].status, "failed");
    assert!(outcomes[0].note.contains("environment.md"));
}

#[test]
fn one_failing_repository_does_not_stop_the_others() {
    let bad = named_repo("setup-error");
    let good = named_repo("setup");
    let db = Db::open_memory().unwrap();
    register(&db, "setup-error", &bad.path, None);
    register(&db, "setup", &good.path, None);
    let (outcomes, _) = run_all(&db, None);
    let statuses: Vec<_> = outcomes.iter().map(|o| o.status.as_str()).collect();
    assert_eq!(statuses, ["failed", "completed"]);
    assert_eq!(project_setup::exit_code(&outcomes), 4);
}

#[test]
fn a_missing_repository_is_cloned_from_its_registered_remote() {
    env();
    let tmp = tempfile::tempdir().unwrap();
    let remote = tmp.path().join("remote.git");
    let seed = tmp.path().join("seed");
    fs::create_dir_all(&remote).unwrap();
    fs::create_dir_all(&seed).unwrap();
    git(&remote, &["init", "--bare", "-b", "main"]);
    git(&seed, &["init", "-b", "main"]);
    fs::write(seed.join("README.md"), "hi\n").unwrap();
    git(&seed, &["add", "."]);
    git(
        &seed,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-m",
            "init",
        ],
    );
    git(
        &seed,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git(&seed, &["push", "origin", "main"]);

    let destination: PathBuf = tmp.path().join("projects").join("setup");
    let db = Db::open_memory().unwrap();
    let r = register(&db, "setup", &destination, Some(remote.to_str().unwrap()));
    let (outcomes, events) = run_all(&db, None);
    assert!(outcomes[0].cloned, "{:?}", outcomes[0]);
    assert_eq!(outcomes[0].status, "completed", "{:?}", outcomes[0]);
    assert!(destination.join(".git").is_dir() && destination.join("README.md").is_file());
    assert!(events
        .iter()
        .any(|e| matches!(e, SetupEvent::Cloning { .. })));
    assert_eq!(
        registry::get_repository(db.conn(), r.id)
            .unwrap()
            .unwrap()
            .last_setup_status
            .as_deref(),
        Some("completed")
    );
}

#[test]
fn a_missing_repository_without_a_remote_is_reported_not_invented() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Db::open_memory().unwrap();
    register(&db, "setup", &tmp.path().join("nowhere"), None);
    let (outcomes, _) = run_all(&db, None);
    assert_eq!(outcomes[0].status, "failed");
    assert!(outcomes[0].note.contains("no remote URL"));
    assert!(!tmp.path().join("nowhere").exists());
}

#[test]
fn an_existing_folder_that_is_not_a_repository_is_left_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("setup");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("mine.txt"), "important").unwrap();
    let db = Db::open_memory().unwrap();
    register(&db, "setup", &folder, Some("https://example.invalid/x.git"));
    let (outcomes, _) = run_all(&db, None);
    assert_eq!(outcomes[0].status, "skipped");
    assert!(outcomes[0].note.contains("not a Git repository"));
    assert_eq!(
        fs::read_to_string(folder.join("mine.txt")).unwrap(),
        "important"
    );
    assert!(!folder.join(".git").exists() && !folder.join(".work").exists());
}

#[test]
fn an_existing_repository_is_never_recloned() {
    let repo = named_repo("setup");
    fs::write(repo.path.join("local-only.txt"), "uncommitted work").unwrap();
    let db = Db::open_memory().unwrap();
    register(
        &db,
        "setup",
        &repo.path,
        Some("https://example.invalid/never-used.git"),
    );
    let (outcomes, events) = run_all(&db, None);
    assert!(!outcomes[0].cloned);
    assert_eq!(outcomes[0].status, "completed");
    assert!(!events
        .iter()
        .any(|e| matches!(e, SetupEvent::Cloning { .. })));
    assert_eq!(
        fs::read_to_string(repo.path.join("local-only.txt")).unwrap(),
        "uncommitted work"
    );
}

#[test]
fn cancelling_before_a_repository_skips_the_rest() {
    let a = named_repo("setup");
    let db = Db::open_memory().unwrap();
    register(&db, "setup", &a.path, None);
    env();
    let cancelled = Arc::new(AtomicBool::new(true));
    let outcomes = project_setup::run_all(&config(), &db, None, cancelled, &mut |_| {}).unwrap();
    assert_eq!(outcomes[0].status, "skipped");
    assert!(!a.path.join(".work").exists());
}

#[test]
fn nothing_registered_is_a_clear_error() {
    env();
    let db = Db::open_memory().unwrap();
    let err = project_setup::run_all(
        &config(),
        &db,
        None,
        Arc::new(AtomicBool::new(false)),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(err.to_string().contains("no repositories are registered"));
}

#[test]
fn a_manifest_change_is_detected_and_an_explicit_sync_clears_it() {
    let repo = named_repo("setup");
    let db = Db::open_memory().unwrap();
    let r = register(&db, "setup", &repo.path, None);
    run_all(&db, None);
    let stored = |db: &Db| {
        registry::get_repository(db.conn(), r.id)
            .unwrap()
            .unwrap()
            .deps_fingerprint
    };
    let status = |db: &Db| {
        repo_scan::sync_status(
            stored(db).as_deref(),
            repo_scan::fingerprint(&repo.path).as_deref(),
        )
    };
    assert_eq!(status(&db), repo_scan::SyncStatus::UpToDate);

    fs::write(
        repo.path.join("package-lock.json"),
        "{\"lockfileVersion\":3}",
    )
    .unwrap();
    assert_eq!(status(&db), repo_scan::SyncStatus::NeedsSync);

    let row = registry::get_repository(db.conn(), r.id).unwrap().unwrap();
    let report = project_setup::sync_one(
        &config(),
        &db,
        &row,
        Arc::new(AtomicBool::new(false)),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(report.state.as_str(), "completed", "{}", report.reason);
    assert_eq!(status(&db), repo_scan::SyncStatus::UpToDate);
    let tasks = registry::list_tasks(db.conn(), Some(r.id), 10).unwrap();
    assert_eq!(tasks[0].task_type, "sync");
}
