//! Main repositories: first-time initialisation, cloning of missing ones, validation of existing
//! ones, and the safe startup update (fetch + fast-forward only, never touching local work).

mod common;

use std::fs;

use common::{git, Fixture};
use git_gud::services::main_repos::{self, InitStatus, UpdateStatus};
use git_gud::services::registry::{self, NewRepository};

fn register_url_only(fx: &Fixture, name: &str, remote: &std::path::Path) -> registry::Repository {
    registry::add_repository(
        fx.db.conn(),
        &NewRepository {
            name: name.to_string(),
            path: fx.roots.main_dir.join(name).to_string_lossy().to_string(),
            remote_url: Some(remote.to_string_lossy().to_string()),
            default_branch: Some("main".into()),
            last_branch: None,
            project_type: None,
            branch_prefix: Some("fdz".into()),
        },
    )
    .unwrap()
}

#[test]
fn first_run_creates_both_directories_without_touching_existing_ones() {
    let tmp = tempfile::tempdir().unwrap();
    let db = git_gud::services::db::Db::open_memory().unwrap();
    let roots = registry::Roots {
        main_dir: tmp.path().join("Work").join("repo"),
        working_dir: tmp.path().join("Work").join("working"),
        auto_update: true,
        offline: false,
    };
    fs::create_dir_all(&roots.working_dir).unwrap();
    fs::write(roots.working_dir.join("keep.txt"), "mine").unwrap();
    let outcomes = main_repos::initialize(&db, &roots, &mut |_| {}).unwrap();
    assert!(outcomes.is_empty());
    assert!(roots.main_dir.is_dir() && roots.working_dir.is_dir());
    assert_eq!(
        fs::read_to_string(roots.working_dir.join("keep.txt")).unwrap(),
        "mine"
    );
}

#[test]
fn repositories_already_in_the_main_directory_are_discovered_and_registered() {
    let fx = Fixture::new();
    // created on disk but not registered
    let path = fx.roots.main_dir.join("already-here");
    fs::create_dir_all(&path).unwrap();
    git(&path, &["init", "-q", "-b", "main"]);
    let outcomes = main_repos::initialize(&fx.db, &fx.roots, &mut |_| {}).unwrap();
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].status, InitStatus::Discovered);
    assert_eq!(registry::list_repositories(fx.db.conn()).unwrap().len(), 1);
    // a second run only validates
    let again = main_repos::initialize(&fx.db, &fx.roots, &mut |_| {}).unwrap();
    assert_eq!(again[0].status, InitStatus::Present);
    assert_eq!(registry::list_repositories(fx.db.conn()).unwrap().len(), 1);
}

#[test]
fn a_missing_main_repository_is_cloned_and_an_existing_one_is_never_touched() {
    let fx = Fixture::new();
    let existing = fx.project("existing", Some("fdz"));
    fs::write(
        fx.roots.main_dir.join("existing").join("local.txt"),
        "uncommitted",
    )
    .unwrap();
    let head = git(&fx.roots.main_dir.join("existing"), &["rev-parse", "HEAD"]);

    // a second project exists only as a remote
    let other = fx.project("other", Some("nrq"));
    let other_remote = fx.remote("other");
    registry::remove_repository(fx.db.conn(), other.id).unwrap();
    fs::remove_dir_all(fx.roots.main_dir.join("other")).unwrap();
    let missing = register_url_only(&fx, "other", &other_remote);

    let outcomes = main_repos::initialize(&fx.db, &fx.roots, &mut |_| {}).unwrap();
    let by_name = |n: &str| {
        outcomes
            .iter()
            .find(|o| o.name == n)
            .unwrap()
            .status
            .clone()
    };
    assert_eq!(by_name("existing"), InitStatus::Present);
    assert_eq!(by_name("other"), InitStatus::Cloned);
    assert!(fx.roots.main_dir.join("other").join(".git").is_dir());
    assert_eq!(
        fs::read_to_string(fx.roots.main_dir.join("existing").join("local.txt")).unwrap(),
        "uncommitted"
    );
    assert_eq!(
        git(&fx.roots.main_dir.join("existing"), &["rev-parse", "HEAD"]),
        head
    );
    let row = registry::get_repository(fx.db.conn(), missing.id)
        .unwrap()
        .unwrap();
    assert_eq!(row.default_branch.as_deref(), Some("main"));
    let _ = existing;
}

#[test]
fn a_folder_that_is_not_a_repository_is_reported_and_left_alone() {
    let fx = Fixture::new();
    let folder = fx.roots.main_dir.join("squatter");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("data.txt"), "important").unwrap();
    // registered, remote present, but the folder is occupied
    let remote = fx.tmp.path().join("remotes").join("x.git");
    fs::create_dir_all(&remote).unwrap();
    git(&remote, &["init", "--bare"]);
    register_url_only(&fx, "squatter", &remote);
    let outcomes = main_repos::initialize(&fx.db, &fx.roots, &mut |_| {}).unwrap();
    let status = &outcomes
        .iter()
        .find(|o| o.name == "squatter")
        .unwrap()
        .status;
    assert!(
        matches!(status, InitStatus::Failed(m) if m.contains("not a Git repository")),
        "{status:?}"
    );
    assert_eq!(
        fs::read_to_string(folder.join("data.txt")).unwrap(),
        "important"
    );
    assert!(!folder.join(".git").exists());
}

#[test]
fn offline_mode_never_clones() {
    let mut fx = Fixture::new();
    let remote = fx.tmp.path().join("remotes").join("x.git");
    fs::create_dir_all(&remote).unwrap();
    git(&remote, &["init", "--bare"]);
    register_url_only(&fx, "later", &remote);
    fx.roots.offline = true;
    let outcomes = main_repos::initialize(&fx.db, &fx.roots, &mut |_| {}).unwrap();
    assert!(matches!(&outcomes[0].status, InitStatus::Skipped(m) if m.contains("offline")));
    assert!(!fx.roots.main_dir.join("later").exists());
}

#[test]
fn projects_can_be_registered_by_url_with_a_prefix_and_no_credentials() {
    let fx = Fixture::new();
    let repo = main_repos::add_project(
        &fx.db,
        &fx.roots,
        "https://user:tok3n@github.com/o/fantasy-api.git",
        None,
        Some("FDZ"),
        Some("api"),
    )
    .unwrap();
    assert_eq!(repo.name, "fantasy-api");
    assert_eq!(repo.branch_prefix.as_deref(), Some("fdz"));
    assert_eq!(
        repo.remote_url.as_deref(),
        Some("https://github.com/o/fantasy-api.git")
    );
    assert!(repo.path.ends_with("fantasy-api"));
    assert!(
        main_repos::add_project(
            &fx.db,
            &fx.roots,
            "https://github.com/o/fantasy-api.git",
            None,
            None,
            None
        )
        .is_err(),
        "same path twice"
    );
}

// ───────────────────────────── updates ─────────────────────────────

fn update(fx: &Fixture, name: &str) -> UpdateStatus {
    let repo = registry::list_repositories(fx.db.conn())
        .unwrap()
        .into_iter()
        .find(|r| r.name == name)
        .unwrap();
    main_repos::update_main(&repo)
}

#[test]
fn a_clean_main_repository_is_fast_forwarded() {
    let fx = Fixture::new();
    fx.project("api", Some("fdz"));
    fx.advance_remote("api", "one.txt");
    fx.advance_remote("api", "two.txt");
    assert_eq!(update(&fx, "api"), UpdateStatus::Updated(2));
    assert!(fx.roots.main_dir.join("api").join("two.txt").is_file());
    assert!(matches!(update(&fx, "api"), UpdateStatus::UpToDate(_)));
}

#[test]
fn uncommitted_changes_are_never_overwritten() {
    let fx = Fixture::new();
    fx.project("api", Some("fdz"));
    let root = fx.roots.main_dir.join("api");
    fs::write(root.join("README.md"), "my edit\n").unwrap();
    fx.advance_remote("api", "new.txt");
    let status = update(&fx, "api");
    assert!(
        matches!(&status, UpdateStatus::Skipped(m) if m.contains("uncommitted")),
        "{status:?}"
    );
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "my edit\n"
    );
    assert!(!root.join("new.txt").exists());
}

#[test]
fn local_commits_are_never_discarded_and_a_diverged_branch_is_never_reset() {
    let fx = Fixture::new();
    fx.project("api", Some("fdz"));
    let root = fx.roots.main_dir.join("api");
    fs::write(root.join("mine.txt"), "local\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "local commit"]);
    let mine = git(&root, &["rev-parse", "HEAD"]);
    // ahead only: nothing to do, nothing lost
    let ahead = update(&fx, "api");
    assert!(
        matches!(&ahead, UpdateStatus::UpToDate(m) if m.contains("local commit")),
        "{ahead:?}"
    );
    // diverged
    fx.advance_remote("api", "theirs.txt");
    let diverged = update(&fx, "api");
    assert!(
        matches!(&diverged, UpdateStatus::Skipped(m) if m.contains("diverged")),
        "{diverged:?}"
    );
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), mine);
    assert!(root.join("mine.txt").is_file());
}

#[test]
fn another_checked_out_branch_stays_and_only_the_default_branch_moves() {
    let fx = Fixture::new();
    fx.project("api", Some("fdz"));
    let root = fx.roots.main_dir.join("api");
    git(&root, &["switch", "-q", "-c", "side"]);
    fs::write(root.join("wip.txt"), "wip\n").unwrap();
    fx.advance_remote("api", "new.txt");
    let status = update(&fx, "api");
    assert_eq!(status, UpdateStatus::Updated(1), "{status:?}");
    assert_eq!(
        git(&root, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "side",
        "the checkout did not change"
    );
    assert!(
        root.join("wip.txt").is_file(),
        "untracked work is untouched"
    );
    git(
        &root,
        &["merge-base", "--is-ancestor", "origin/main", "main"],
    );
}

#[test]
fn one_repository_failing_does_not_stop_the_others_and_offline_skips_all() {
    let mut fx = Fixture::new();
    fx.project("good", Some("fdz"));
    fx.project("broken", Some("nrq"));
    fx.project("also-good", Some("hrk"));
    // the remote of "broken" disappears
    git(
        &fx.roots.main_dir.join("broken"),
        &[
            "remote",
            "set-url",
            "origin",
            fx.tmp.path().join("gone.git").to_str().unwrap(),
        ],
    );
    fx.advance_remote("good", "a.txt");
    fx.advance_remote("also-good", "b.txt");
    let outcomes = main_repos::update_all(&fx.db, &fx.roots, &mut |_| {}).unwrap();
    let get = |n: &str| {
        outcomes
            .iter()
            .find(|o| o.name == n)
            .unwrap()
            .status
            .clone()
    };
    assert_eq!(get("good"), UpdateStatus::Updated(1));
    assert!(matches!(get("broken"), UpdateStatus::Failed(_)));
    assert_eq!(get("also-good"), UpdateStatus::Updated(1));

    fx.roots.offline = true;
    let offline = main_repos::update_all(&fx.db, &fx.roots, &mut |_| {}).unwrap();
    assert!(offline
        .iter()
        .all(|o| matches!(&o.status, UpdateStatus::Skipped(m) if m.contains("offline"))));
}

#[test]
fn a_repository_in_the_middle_of_a_rebase_is_skipped() {
    let fx = Fixture::new();
    fx.project("api", Some("fdz"));
    let root = fx.roots.main_dir.join("api");
    fs::create_dir(root.join(".git").join("rebase-merge")).unwrap();
    fx.advance_remote("api", "new.txt");
    assert!(matches!(update(&fx, "api"), UpdateStatus::Skipped(m) if m.contains("rebase")));
}
