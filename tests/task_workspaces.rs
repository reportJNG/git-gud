//! Task workspaces against real repositories: worktree creation with generated branches, conflict
//! detection, transactional rollback, Current/Old moves, rename, safe removal and persistence.

mod common;

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use common::{git, Fixture};
use git_gud::errors::WorkError;
use git_gud::services::db::Db;
use git_gud::services::registry;
use git_gud::services::task_workspaces as tw;
use git_gud::services::workspace_store::{self as store, Status};

/// A fixture with the five example projects (three share the prefix `fdz`).
fn five() -> (Fixture, Vec<i64>) {
    let fx = Fixture::new();
    let ids = [
        ("fantasy-api", "fdz"),
        ("fantasy-web-app", "fdz"),
        ("fantasy-dash", "fdz"),
        ("narqa-app", "nrq"),
        ("al-hirak", "hrk"),
    ]
    .iter()
    .map(|(name, prefix)| fx.project(name, Some(prefix)).id)
    .collect();
    (fx, ids)
}

fn create(fx: &Fixture, name: &str, ids: &[i64]) -> tw::CreateReport {
    let plan = tw::plan_create(&fx.db, &fx.roots, name, ids).unwrap();
    tw::create(&fx.db, &plan, &AtomicBool::new(false), &mut |_| {}).unwrap()
}

fn branch_in(path: &Path) -> String {
    git(path, &["rev-parse", "--abbrev-ref", "HEAD"])
}

#[test]
fn one_project_gets_an_independent_worktree_on_the_generated_branch() {
    let (fx, ids) = five();
    let report = create(&fx, "fdz-71", &ids[..1]);
    let wt = fx.roots.working_dir.join("fdz-71").join("fantasy-api");
    assert_eq!(report.created.len(), 1);
    assert!(wt.join("README.md").is_file());
    assert_eq!(branch_in(&wt), "fdz-71");
    // a linked worktree: .git is a file pointing at the main repository, nothing was copied
    assert!(wt.join(".git").is_file());
    // the main repository is untouched
    let main = fx.roots.main_dir.join("fantasy-api");
    assert_eq!(branch_in(&main), "main");
    assert!(git(&main, &["worktree", "list"]).contains("fdz-71"));
    // recorded
    let ws = store::find_by_name(fx.db.conn(), "fdz-71")
        .unwrap()
        .unwrap();
    assert_eq!(ws.status, Status::Current);
    assert_eq!(ws.repos[0].branch, "fdz-71");
    assert!(ws.last_opened_at.is_some());
}

#[test]
fn several_projects_get_their_own_prefix_with_one_shared_number() {
    let (fx, ids) = five();
    create(&fx, "fdz-71", &[ids[0], ids[1], ids[2], ids[3], ids[4]]);
    let folder = fx.roots.working_dir.join("fdz-71");
    let expect = [
        ("fantasy-api", "fdz-71"),
        ("fantasy-web-app", "fdz-71"),
        ("fantasy-dash", "fdz-71"),
        ("narqa-app", "nrq-71"),
        ("al-hirak", "hrk-71"),
    ];
    for (dir, branch) in expect {
        assert_eq!(branch_in(&folder.join(dir)), branch, "{dir}");
    }
    for dir in ["fantasy-api", "narqa-app"] {
        assert_eq!(
            branch_in(&fx.roots.main_dir.join(dir)),
            "main",
            "main repositories keep their branch"
        );
    }
}

#[test]
fn new_branches_start_from_the_up_to_date_default_branch() {
    let (fx, ids) = five();
    fx.advance_remote("fantasy-api", "fresh.txt");
    git(
        &fx.roots.main_dir.join("fantasy-api"),
        &["fetch", "-q", "origin"],
    );
    create(&fx, "fdz-71", &ids[..1]);
    assert!(fx
        .roots
        .working_dir
        .join("fdz-71")
        .join("fantasy-api")
        .join("fresh.txt")
        .is_file());
}

#[test]
fn the_same_project_can_be_in_several_workspaces() {
    let (fx, ids) = five();
    create(&fx, "fdz-71", &ids[..2]);
    create(&fx, "fdz-72", &ids[..2]);
    let main = fx.roots.main_dir.join("fantasy-api");
    let list = git(&main, &["worktree", "list"]);
    assert!(list.contains("fdz-71") && list.contains("fdz-72"));
    assert_eq!(branch_in(&main), "main");
    assert_eq!(
        tw::inspect(
            &fx.db,
            &store::find_by_name(fx.db.conn(), "fdz-72")
                .unwrap()
                .unwrap()
        )
        .len(),
        2
    );
}

#[test]
fn branch_conflicts_are_all_reported_before_anything_is_created() {
    let (fx, ids) = five();
    // local branch in one project, remote-only branch in another
    git(
        &fx.roots.main_dir.join("fantasy-api"),
        &["branch", "fdz-71"],
    );
    let web = fx.roots.main_dir.join("fantasy-web-app");
    git(&web, &["branch", "fdz-71"]);
    git(&web, &["push", "-q", "origin", "fdz-71"]);
    git(&web, &["branch", "-q", "-D", "fdz-71"]);
    git(&web, &["fetch", "-q", "origin"]);
    let err = tw::plan_create(&fx.db, &fx.roots, "fdz-71", &ids[..3]).unwrap_err();
    let text = err.to_string();
    assert!(matches!(err, WorkError::Invalid(_)));
    assert!(
        text.contains("fantasy-api: branch fdz-71 already exists in the main repository"),
        "{text}"
    );
    assert!(
        text.contains("fantasy-web-app: branch fdz-71 already exists on origin"),
        "{text}"
    );
    assert!(!fx.roots.working_dir.join("fdz-71").exists());
    assert!(store::list_workspaces(fx.db.conn()).unwrap().is_empty());
}

#[test]
fn a_branch_used_by_another_workspace_is_a_conflict() {
    let (fx, ids) = five();
    create(&fx, "fdz-71", &ids[..1]);
    // a different folder name for the same task number would reuse branch fdz-71
    let err = tw::plan_create(&fx.db, &fx.roots, "fdz-71-again", &ids[..1]).unwrap_err();
    assert!(err.to_string().contains("fdz-71"), "{err}");
}

#[test]
fn an_existing_folder_is_never_overwritten() {
    let (fx, ids) = five();
    let folder = fx.roots.working_dir.join("fdz-71");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("mine.txt"), "keep").unwrap();
    let err = tw::plan_create(&fx.db, &fx.roots, "fdz-71", &ids[..1]).unwrap_err();
    assert!(err.to_string().contains("already exists"));
    assert_eq!(fs::read_to_string(folder.join("mine.txt")).unwrap(), "keep");
}

#[test]
fn a_missing_prefix_or_task_number_is_reported_with_what_to_do() {
    let fx = Fixture::new();
    let no_prefix = fx.project("plain", None);
    let err = tw::plan_create(&fx.db, &fx.roots, "fdz-71", &[no_prefix.id]).unwrap_err();
    assert!(
        err.to_string().contains("no branch prefix is configured"),
        "{err}"
    );
    assert!(tw::plan_create(&fx.db, &fx.roots, "fdz", &[no_prefix.id]).is_err());
    assert!(tw::plan_create(&fx.db, &fx.roots, "fdz-71", &[]).is_err());
}

#[test]
fn a_missing_main_repository_is_flagged_and_creation_refuses_until_it_is_initialised() {
    let (fx, ids) = five();
    let path = fx.roots.main_dir.join("narqa-app");
    fs::rename(&path, fx.tmp.path().join("moved-away")).unwrap();
    let plan = tw::plan_create(&fx.db, &fx.roots, "nrq-82", &[ids[3]]).unwrap();
    assert_eq!(plan.missing_main().len(), 1);
    let failure = tw::create(&fx.db, &plan, &AtomicBool::new(false), &mut |_| {}).unwrap_err();
    assert!(failure.reason.contains("missing"));
    assert!(
        !fx.roots.working_dir.join("nrq-82").exists(),
        "nothing was created"
    );

    // initialising clones it again from its remote; then it works
    let repo = registry::get_repository(fx.db.conn(), ids[3])
        .unwrap()
        .unwrap();
    assert_eq!(
        git_gud::services::main_repos::initialize_one(&fx.db, &repo, false),
        git_gud::services::main_repos::InitStatus::Cloned
    );
    let plan = tw::plan_create(&fx.db, &fx.roots, "nrq-82", &[ids[3]]).unwrap();
    assert!(plan.missing_main().is_empty());
    tw::create(&fx.db, &plan, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!(
        branch_in(&fx.roots.working_dir.join("nrq-82").join("narqa-app")),
        "nrq-82"
    );
}

// ───────────────────────────── transactional creation ─────────────────────────────

fn assert_nothing_left(fx: &Fixture, task: &str, projects: &[&str], branch: &str) {
    assert!(
        !fx.roots.working_dir.join(task).exists(),
        "workspace folder removed"
    );
    assert!(
        store::list_workspaces(fx.db.conn()).unwrap().is_empty(),
        "database rolled back"
    );
    for p in projects {
        let main = fx.roots.main_dir.join(p);
        assert!(
            !git(&main, &["branch", "--list", branch]).contains(branch),
            "{p}: branch deleted again"
        );
        assert!(
            !git(&main, &["worktree", "list"]).contains(branch),
            "{p}: worktree forgotten"
        );
        assert_eq!(branch_in(&main), "main");
    }
}

#[test]
fn an_interrupted_creation_removes_only_what_it_created() {
    let (fx, ids) = five();
    let plan = tw::plan_create(&fx.db, &fx.roots, "fdz-71", &ids[..3]).unwrap();
    let cancel = AtomicBool::new(false);
    let failure = tw::create(&fx.db, &plan, &cancel, &mut |msg| {
        // interrupt right after the first project has been announced (it is created next)
        if msg.contains("fantasy-web-app") {
            cancel.store(true, Ordering::SeqCst);
        }
    })
    .unwrap_err();
    // the flag is noticed before the third project: two worktrees existed and both were undone
    assert_eq!(failure.failed, "interrupted");
    assert_eq!(
        failure.created_before,
        vec!["fantasy-api".to_string(), "fantasy-web-app".to_string()]
    );
    let mut rolled = failure.rolled_back.clone();
    rolled.sort();
    assert_eq!(rolled, failure.created_before);
    assert!(failure.left_behind.is_empty(), "{failure}");
    assert_nothing_left(
        &fx,
        "fdz-71",
        &["fantasy-api", "fantasy-web-app", "fantasy-dash"],
        "fdz-71",
    );
}

#[test]
fn a_failure_in_one_project_rolls_back_the_others_and_leaves_preexisting_work_alone() {
    let (fx, ids) = five();
    // pre-existing work in the main repository of the project that will fail
    let victim = fx.roots.main_dir.join("fantasy-web-app");
    fs::write(victim.join("precious.txt"), "keep").unwrap();
    let plan = tw::plan_create(&fx.db, &fx.roots, "fdz-71", &ids[..3]).unwrap();
    // between planning and creating, the second main repository stops being usable
    fs::remove_dir_all(victim.join(".git")).unwrap();
    let failure = tw::create(&fx.db, &plan, &AtomicBool::new(false), &mut |_| {}).unwrap_err();
    assert_eq!(failure.failed, "fantasy-web-app");
    assert_eq!(failure.created_before, vec!["fantasy-api".to_string()]);
    assert_eq!(failure.rolled_back, vec!["fantasy-api".to_string()]);
    assert!(!fx.roots.working_dir.join("fdz-71").exists());
    assert!(store::list_workspaces(fx.db.conn()).unwrap().is_empty());
    assert_eq!(
        fs::read_to_string(victim.join("precious.txt")).unwrap(),
        "keep"
    );
    assert!(!git(
        &fx.roots.main_dir.join("fantasy-api"),
        &["branch", "--list", "fdz-71"]
    )
    .contains("fdz-71"));
    assert!(failure.to_string().contains("Rolled back: fantasy-api"));
}

// ───────────────────────────── Current and Old ─────────────────────────────

#[test]
fn moving_between_current_and_old_changes_only_the_status() {
    let (fx, ids) = five();
    let a = create(&fx, "fdz-71", &ids[..2]);
    create(&fx, "nrq-82", &ids[3..4]);
    create(&fx, "fdz-68", &ids[..1]);
    assert_eq!(store::counts(fx.db.conn()).unwrap(), (3, 0));
    let wt = fx.roots.working_dir.join("fdz-71").join("fantasy-api");
    fs::write(wt.join("work-in-progress.txt"), "x").unwrap();
    tw::move_to(&fx.db, a.workspace_id, Status::Old).unwrap();
    assert_eq!(store::counts(fx.db.conn()).unwrap(), (2, 1));
    assert!(
        wt.join("work-in-progress.txt").is_file(),
        "nothing was recreated or deleted"
    );
    assert_eq!(
        store::get_workspace(fx.db.conn(), a.workspace_id)
            .unwrap()
            .unwrap()
            .repos
            .len(),
        2
    );
    tw::move_to(&fx.db, a.workspace_id, Status::Current).unwrap();
    assert_eq!(store::counts(fx.db.conn()).unwrap(), (3, 0));
    assert!(tw::move_to(&fx.db, 999, Status::Old).is_err());
}

// ───────────────────────────── rename ─────────────────────────────

#[test]
fn renaming_moves_folders_renames_branches_and_keeps_the_relationships() {
    let (fx, ids) = five();
    let r = create(&fx, "fdz-71", &[ids[0], ids[3]]);
    let plan = tw::plan_rename(&fx.db, &fx.roots, r.workspace_id, "fdz-72").unwrap();
    let preview = plan.preview().join("\n");
    assert!(
        preview.contains("fdz-71 → fdz-72") && preview.contains("nrq-71 → nrq-72"),
        "{preview}"
    );
    // nothing has changed yet
    assert!(fx.roots.working_dir.join("fdz-71").exists());
    let notes = tw::rename(&fx.db, &plan).unwrap();
    assert!(notes
        .iter()
        .any(|n| n.contains("remote branches were not renamed")));
    assert!(!fx.roots.working_dir.join("fdz-71").exists());
    let folder = fx.roots.working_dir.join("fdz-72");
    assert_eq!(branch_in(&folder.join("fantasy-api")), "fdz-72");
    assert_eq!(branch_in(&folder.join("narqa-app")), "nrq-72");
    let ws = store::get_workspace(fx.db.conn(), r.workspace_id)
        .unwrap()
        .unwrap();
    assert_eq!(ws.name, "fdz-72");
    assert_eq!(
        ws.repos
            .iter()
            .map(|x| x.branch.as_str())
            .collect::<Vec<_>>(),
        ["fdz-72", "nrq-72"]
    );
    assert!(ws.repos[0].path.contains("fdz-72"));
    assert_eq!(
        ws.repos[0].repository_id,
        Some(ids[0]),
        "the project relationship is preserved"
    );
    assert_eq!(branch_in(&fx.roots.main_dir.join("fantasy-api")), "main");
}

#[test]
fn renaming_only_the_slug_keeps_the_branches() {
    let (fx, ids) = five();
    let r = create(&fx, "fdz-71", &ids[..1]);
    let plan = tw::plan_rename(&fx.db, &fx.roots, r.workspace_id, "fdz-71-login").unwrap();
    assert!(plan.preview().iter().any(|l| l.contains("stays")));
    tw::rename(&fx.db, &plan).unwrap();
    assert_eq!(
        branch_in(
            &fx.roots
                .working_dir
                .join("fdz-71-login")
                .join("fantasy-api")
        ),
        "fdz-71"
    );
}

#[test]
fn rename_conflicts_are_reported_and_nothing_changes() {
    let (fx, ids) = five();
    let r = create(&fx, "fdz-71", &ids[..1]);
    create(&fx, "fdz-72", &ids[1..2]);
    // folder exists
    let err = tw::plan_rename(&fx.db, &fx.roots, r.workspace_id, "fdz-72").unwrap_err();
    assert!(err.to_string().contains("already exists"), "{err}");
    // branch exists
    git(
        &fx.roots.main_dir.join("fantasy-api"),
        &["branch", "fdz-73"],
    );
    let err = tw::plan_rename(&fx.db, &fx.roots, r.workspace_id, "fdz-73").unwrap_err();
    assert!(
        err.to_string().contains("branch fdz-73 already exists"),
        "{err}"
    );
    assert!(
        tw::plan_rename(&fx.db, &fx.roots, r.workspace_id, "fdz-71").is_err(),
        "same name"
    );
    assert_eq!(
        branch_in(&fx.roots.working_dir.join("fdz-71").join("fantasy-api")),
        "fdz-71"
    );
}

// ───────────────────────────── removal ─────────────────────────────

#[test]
fn uncommitted_changes_block_removal_and_nothing_is_removed() {
    let (fx, ids) = five();
    let r = create(&fx, "fdz-71", &ids[..2]);
    let dirty = fx.roots.working_dir.join("fdz-71").join("fantasy-web-app");
    fs::write(dirty.join("unsaved.txt"), "precious").unwrap();
    let plan = tw::plan_remove(&fx.db, r.workspace_id).unwrap();
    assert_eq!(plan.blockers.len(), 1);
    assert!(plan.blockers[0].contains("fantasy-web-app"));
    let err = tw::remove(&fx.db, &plan).unwrap_err();
    assert!(matches!(err, WorkError::Precondition(_)));
    assert!(
        fx.roots
            .working_dir
            .join("fdz-71")
            .join("fantasy-api")
            .is_dir(),
        "the clean worktree stays too"
    );
    assert_eq!(
        fs::read_to_string(dirty.join("unsaved.txt")).unwrap(),
        "precious"
    );
    assert!(store::get_workspace(fx.db.conn(), r.workspace_id)
        .unwrap()
        .is_some());
}

#[test]
fn a_clean_merged_workspace_is_removed_completely() {
    let (fx, ids) = five();
    let r = create(&fx, "fdz-71", &ids[..2]);
    let plan = tw::plan_remove(&fx.db, r.workspace_id).unwrap();
    assert!(plan.blockers.is_empty() && plan.kept.is_empty(), "{plan:?}");
    let notes = tw::remove(&fx.db, &plan).unwrap();
    assert!(notes
        .iter()
        .any(|n| n.contains("deleted the merged branch fdz-71")));
    assert!(!fx.roots.working_dir.join("fdz-71").exists());
    assert!(store::list_workspaces(fx.db.conn()).unwrap().is_empty());
    let main = fx.roots.main_dir.join("fantasy-api");
    assert!(!git(&main, &["branch", "--list", "fdz-71"]).contains("fdz-71"));
    assert!(!git(&main, &["worktree", "list"]).contains("fdz-71"));
    assert_eq!(branch_in(&main), "main");
}

#[test]
fn an_unmerged_branch_is_kept_while_its_clean_worktree_is_removed() {
    let (fx, ids) = five();
    let r = create(&fx, "fdz-71", &ids[..1]);
    let wt = fx.roots.working_dir.join("fdz-71").join("fantasy-api");
    fs::write(wt.join("feature.txt"), "work").unwrap();
    git(&wt, &["add", "."]);
    git(&wt, &["commit", "-q", "-m", "feature"]);
    let tip = git(&wt, &["rev-parse", "HEAD"]);
    let plan = tw::plan_remove(&fx.db, r.workspace_id).unwrap();
    assert!(plan.blockers.is_empty());
    assert!(
        plan.kept
            .iter()
            .any(|k| k.contains("1 commit(s) not in the base")),
        "{:?}",
        plan.kept
    );
    let notes = tw::remove(&fx.db, &plan).unwrap();
    assert!(notes.iter().any(|n| n.contains("kept branch fdz-71")));
    assert!(!wt.exists());
    let main = fx.roots.main_dir.join("fantasy-api");
    assert_eq!(
        git(&main, &["rev-parse", "fdz-71"]),
        tip,
        "the commit is safe on its branch"
    );
}

#[test]
fn removal_survives_a_worktree_folder_that_was_deleted_by_hand() {
    let (fx, ids) = five();
    let r = create(&fx, "fdz-71", &ids[..1]);
    fs::remove_dir_all(fx.roots.working_dir.join("fdz-71").join("fantasy-api")).unwrap();
    let plan = tw::plan_remove(&fx.db, r.workspace_id).unwrap();
    assert!(plan.blockers.is_empty());
    tw::remove(&fx.db, &plan).unwrap();
    assert!(!git(
        &fx.roots.main_dir.join("fantasy-api"),
        &["worktree", "list"]
    )
    .contains("fdz-71"));
    assert!(store::list_workspaces(fx.db.conn()).unwrap().is_empty());
}

#[test]
fn other_files_in_the_task_folder_are_never_deleted() {
    let (fx, ids) = five();
    let r = create(&fx, "fdz-71", &ids[..1]);
    fs::write(
        fx.roots.working_dir.join("fdz-71").join("notes.md"),
        "my notes",
    )
    .unwrap();
    let plan = tw::plan_remove(&fx.db, r.workspace_id).unwrap();
    let notes = tw::remove(&fx.db, &plan).unwrap();
    assert!(notes.iter().any(|n| n.contains("still holds other files")));
    assert_eq!(
        fs::read_to_string(fx.roots.working_dir.join("fdz-71").join("notes.md")).unwrap(),
        "my notes"
    );
}

// ───────────────────────────── persistence and paths ─────────────────────────────

#[test]
fn workspaces_and_settings_survive_a_restart() {
    let (fx, ids) = five();
    drop(fx.db);
    // reopen the same on-disk database after "restarting"
    let path = fx.tmp.path().join("work.db");
    let db = Db::open_at(&path).unwrap();
    let fx2 = Fixture {
        tmp: fx.tmp,
        roots: fx.roots,
        db,
    };
    for (i, id) in ids.iter().enumerate() {
        let _ = (i, id);
    }
    // the in-memory fixture database did not persist, so register again and check a real round trip
    let repo = git_gud::repo::register(
        &fx2.db,
        &fx2.roots.main_dir.join("fantasy-api"),
        None,
        Some("fdz"),
        None,
    )
    .unwrap();
    registry::save_roots(fx2.db.conn(), &fx2.roots).unwrap();
    let plan = tw::plan_create(&fx2.db, &fx2.roots, "fdz-71", &[repo.id]).unwrap();
    tw::create(&fx2.db, &plan, &AtomicBool::new(false), &mut |_| {}).unwrap();
    drop(fx2.db);
    let reopened = Db::open_at(&path).unwrap();
    let ws = store::list_workspaces(reopened.conn()).unwrap();
    assert_eq!(ws.len(), 1);
    assert_eq!(ws[0].repos[0].branch, "fdz-71");
    assert_eq!(registry::load_roots(reopened.conn()).unwrap(), fx2.roots);
    assert!(registry::roots_configured(reopened.conn()).unwrap());
}

#[test]
fn paths_with_spaces_and_mixed_separators_work() {
    let fx = Fixture::new();
    let roots = git_gud::services::registry::Roots {
        main_dir: fx.tmp.path().join("My Work").join("repo"),
        working_dir: fx.tmp.path().join("My Work").join("working dir"),
        auto_update: true,
        offline: false,
    };
    fs::create_dir_all(&roots.main_dir).unwrap();
    let remote = fx.remote("spaced");
    fs::create_dir_all(&remote).unwrap();
    git(&remote, &["init", "--bare", "-b", "main"]);
    let main = roots.main_dir.join("spaced app");
    fs::create_dir_all(&main).unwrap();
    git(&main, &["init", "-q", "-b", "main"]);
    git(&main, &["config", "user.name", "T"]);
    git(&main, &["config", "user.email", "t@t"]);
    fs::write(main.join("a.txt"), "a").unwrap();
    git(&main, &["add", "."]);
    git(&main, &["commit", "-q", "-m", "init"]);
    let repo = git_gud::repo::register(&fx.db, &main, None, Some("sp"), None).unwrap();
    let plan = tw::plan_create(&fx.db, &roots, "sp-1", &[repo.id]).unwrap();
    tw::create(&fx.db, &plan, &AtomicBool::new(false), &mut |_| {}).unwrap();
    let wt = roots.working_dir.join("sp-1").join("spaced app");
    assert_eq!(branch_in(&wt), "sp-1");
    assert!(
        !repo.path.starts_with("\\\\?\\"),
        "no verbatim Windows prefix is stored"
    );
}

/// Commit and push a `.gitignore` for env files, then write secrets-like files that stay untracked.
fn with_env_files(fx: &Fixture, name: &str, ignore: bool) {
    let main = fx.roots.main_dir.join(name);
    if ignore {
        fs::write(main.join(".gitignore"), ".env\n.env.*\n!.env.example\n").unwrap();
        fs::write(main.join(".env.example"), "KEY=\n").unwrap();
        git(&main, &["add", "."]);
        git(&main, &["commit", "-q", "-m", "ignore env"]);
        git(&main, &["push", "-q", "origin", "main"]);
    }
    fs::write(main.join(".env"), "KEY=main-value\n").unwrap();
    fs::write(main.join(".env.local"), "LOCAL=1\n").unwrap();
    fs::create_dir_all(main.join("apps").join("web")).unwrap();
}

#[test]
fn ignored_env_files_are_copied_into_new_worktrees_and_stay_untracked() {
    let (fx, ids) = five();
    with_env_files(&fx, "fantasy-api", true);
    let report = create(&fx, "fdz-71", &ids[..1]);
    let env = &report.created[0].env;
    assert_eq!(env.copied, [".env", ".env.local"]);
    assert!(env.problems.is_empty() && !env.none_found);
    let wt = fx.roots.working_dir.join("fdz-71").join("fantasy-api");
    assert_eq!(
        fs::read_to_string(wt.join(".env")).unwrap(),
        "KEY=main-value\n"
    );
    assert!(
        wt.join(".env.example").is_file(),
        "the tracked template comes from Git"
    );
    // Git sees nothing to commit, the main repository still has its files
    assert_eq!(git(&wt, &["status", "--porcelain"]), "");
    let main = fx.roots.main_dir.join("fantasy-api");
    assert_eq!(
        fs::read_to_string(main.join(".env")).unwrap(),
        "KEY=main-value\n"
    );
}

#[test]
fn env_files_that_git_would_not_ignore_are_not_copied() {
    let (fx, ids) = five();
    with_env_files(&fx, "fantasy-api", false);
    // an uncommitted .gitignore hides them in the main repository only, not in the new worktree
    let main = fx.roots.main_dir.join("fantasy-api");
    fs::write(main.join(".gitignore"), ".env*\n").unwrap();
    let report = create(&fx, "fdz-71", &ids[..1]);
    let env = &report.created[0].env;
    assert!(env.copied.is_empty());
    assert_eq!(env.problems.len(), 2);
    let wt = fx.roots.working_dir.join("fdz-71").join("fantasy-api");
    assert!(!wt.join(".env").exists());
}

#[test]
fn a_project_without_env_files_is_reported_not_silent() {
    let (fx, ids) = five();
    let report = create(&fx, "nrq-71", &ids[3..4]);
    assert!(report.created[0].env.none_found);
    assert!(report.created[0]
        .env
        .summary()
        .contains("no local env file"));
}
