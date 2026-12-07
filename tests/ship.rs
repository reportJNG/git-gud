//! Integration tests for `work ship` using temporary repositories and a local bare "remote".
//! They call the same handler as the binary (`commands::ship::run`) with scripted answers.
//!
//! Each test builds a throwaway `Fixture`: a bare repository standing in for `origin` and a
//! working clone on `main` with one pushed commit. Scripted answers are consumed in the order
//! `ship` asks: new branch name (only on the base branch), "view the full diff?", commit message,
//! "Continue?" — questions that a flag answers (`--message`, `--yes`) are skipped.
//! Needs `git` on `PATH`; nothing touches the real user profile or network.

use std::path::{Path, PathBuf};
use std::process::Command;

use git_gud::cli::ShipArgs;
use git_gud::commands::ship;
use git_gud::config::Config;
use git_gud::errors::WorkError;
use git_gud::ui::ScriptedPrompter;

/// Run `git` in `dir` with a fixed author/committer identity; panic on failure, return trimmed stdout.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .expect("git can be started");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A temporary "remote" plus a working clone; the temp directory is removed on drop.
struct Fixture {
    _tmp: tempfile::TempDir,
    /// The bare repository acting as `origin`.
    remote: PathBuf,
    /// The working repository the tests run `ship` in.
    work: PathBuf,
}

/// Bare remote + working repository on `main` with an initial commit already pushed.
fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let remote = tmp.path().join("remote.git");
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&remote).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    git(&remote, &["init", "--bare", "-b", "main"]);
    git(&work, &["init", "-b", "main"]);
    git(&work, &["config", "user.name", "Test"]);
    git(&work, &["config", "user.email", "test@example.com"]);
    git(
        &work,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    std::fs::write(work.join("README.md"), "hello\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-m", "init"]);
    git(&work, &["push", "-u", "origin", "main"]);
    Fixture {
        _tmp: tmp,
        remote,
        work,
    }
}

/// One modified tracked file and one new untracked file.
fn change_files(work: &Path) {
    std::fs::write(work.join("README.md"), "changed\n").unwrap();
    std::fs::write(work.join("new.txt"), "new\n").unwrap();
}

/// Build `ShipArgs` as if `--branch`, `--message` and `--yes` were given.
fn args(branch: Option<&str>, message: Option<&str>, yes: bool) -> ShipArgs {
    ShipArgs {
        branch: branch.map(str::to_string),
        message: message.map(str::to_string),
        yes,
    }
}

/// Name of the currently checked-out branch.
fn branch_of(work: &Path) -> String {
    git(work, &["rev-parse", "--abbrev-ref", "HEAD"])
}

#[test]
fn on_main_creates_a_feature_branch_commits_and_pushes() {
    let fx = fixture();
    change_files(&fx.work);
    // answers: new branch name, view diff?, commit message, continue?
    let mut p = ScriptedPrompter::new(["feature/x", "n", "#123 fix login", "y"]);
    let code = ship::run(
        &args(None, None, false),
        &Config::default(),
        &fx.work,
        &mut p,
    )
    .unwrap();
    assert_eq!(code, 0);

    assert_eq!(branch_of(&fx.work), "feature/x");
    assert_eq!(
        git(&fx.work, &["log", "-1", "--format=%s"]),
        "#123 fix login"
    );
    assert_eq!(
        git(
            &fx.work,
            &["rev-parse", "--abbrev-ref", "feature/x@{upstream}"]
        ),
        "origin/feature/x"
    );
    git(
        &fx.remote,
        &["rev-parse", "--verify", "refs/heads/feature/x"],
    );
    // main was not touched on the remote
    assert_eq!(
        git(&fx.remote, &["rev-parse", "main"]),
        git(&fx.work, &["rev-parse", "main"])
    );
}

#[test]
fn an_existing_branch_name_is_rejected_and_asked_again() {
    let fx = fixture();
    change_files(&fx.work);
    // "main" exists, so the second answer is used
    let mut p = ScriptedPrompter::new(["main", "feature/y", "n", "msg", "y"]);
    ship::run(
        &args(None, None, false),
        &Config::default(),
        &fx.work,
        &mut p,
    )
    .unwrap();
    assert_eq!(branch_of(&fx.work), "feature/y");
}

#[test]
fn feature_branch_with_upstream_is_pushed_without_creating_another_branch() {
    let fx = fixture();
    git(&fx.work, &["switch", "-c", "feat"]);
    git(&fx.work, &["push", "-u", "origin", "feat"]);
    let main_before = git(&fx.remote, &["rev-parse", "main"]);
    change_files(&fx.work);

    let mut p = ScriptedPrompter::new(Vec::<String>::new());
    let code = ship::run(
        &args(None, Some("update feat"), true),
        &Config::default(),
        &fx.work,
        &mut p,
    )
    .unwrap();
    assert_eq!(code, 0);
    assert_eq!(branch_of(&fx.work), "feat");
    assert_eq!(
        git(&fx.remote, &["rev-parse", "feat"]),
        git(&fx.work, &["rev-parse", "HEAD"])
    );
    assert_eq!(git(&fx.remote, &["rev-parse", "main"]), main_before);
}

#[test]
fn a_branch_tracking_another_remote_keeps_pushing_there() {
    let fx = fixture();
    let fork = fx.work.parent().unwrap().join("fork.git");
    std::fs::create_dir_all(&fork).unwrap();
    git(&fork, &["init", "--bare", "-b", "main"]);
    git(&fx.work, &["remote", "add", "fork", fork.to_str().unwrap()]);
    git(&fx.work, &["switch", "-c", "feat"]);
    git(&fx.work, &["push", "-u", "fork", "feat"]);
    change_files(&fx.work);

    // the configured default remote is `origin`, but the branch already tracks `fork/feat`
    let mut p = ScriptedPrompter::new(Vec::<String>::new());
    let code = ship::run(
        &args(None, Some("to the fork"), true),
        &Config::default(),
        &fx.work,
        &mut p,
    )
    .unwrap();
    assert_eq!(code, 0);
    assert_eq!(
        git(&fork, &["rev-parse", "feat"]),
        git(&fx.work, &["rev-parse", "HEAD"])
    );
    assert!(git(&fx.work, &["ls-remote", "--heads", "origin", "feat"]).is_empty());
}

#[test]
fn a_clean_tree_is_not_an_error_and_creates_nothing() {
    let fx = fixture();
    let before = git(&fx.work, &["rev-parse", "HEAD"]);
    let mut p = ScriptedPrompter::new(Vec::<String>::new());
    let code = ship::run(
        &args(None, None, false),
        &Config::default(),
        &fx.work,
        &mut p,
    )
    .unwrap();
    assert_eq!(code, 0);
    assert_eq!(git(&fx.work, &["rev-parse", "HEAD"]), before);
}

#[test]
fn detached_head_stops() {
    let fx = fixture();
    git(&fx.work, &["checkout", "--detach"]);
    change_files(&fx.work);
    let mut p = ScriptedPrompter::new(Vec::<String>::new());
    let err = ship::run(
        &args(None, None, false),
        &Config::default(),
        &fx.work,
        &mut p,
    )
    .unwrap_err();
    assert!(matches!(err, WorkError::DetachedHead));
}

#[test]
fn cancelling_leaves_files_staged_nothing_committed_and_no_new_branch() {
    let fx = fixture();
    change_files(&fx.work);
    let head_before = git(&fx.work, &["rev-parse", "HEAD"]);
    // branch name, view diff?, message, continue? → no
    let mut p = ScriptedPrompter::new(["feature/z", "n", "msg", "n"]);
    let err = ship::run(
        &args(None, None, false),
        &Config::default(),
        &fx.work,
        &mut p,
    )
    .unwrap_err();
    assert!(matches!(err, WorkError::Cancelled));
    assert_eq!(git(&fx.work, &["rev-parse", "HEAD"]), head_before);
    assert_eq!(branch_of(&fx.work), "main");
    assert!(!git(&fx.work, &["diff", "--cached", "--name-only"]).is_empty());
}

#[test]
fn an_ambiguous_base_branch_stops_instead_of_guessing() {
    let fx = fixture();
    // `main` and `master` both exist and the remote names no default branch
    git(&fx.work, &["branch", "master"]);
    git(&fx.work, &["switch", "-c", "feat"]);
    change_files(&fx.work);
    let mut p = ScriptedPrompter::new(Vec::<String>::new());
    let err = ship::run(
        &args(None, Some("msg"), true),
        &Config::default(),
        &fx.work,
        &mut p,
    )
    .unwrap_err();
    assert!(matches!(err, WorkError::Precondition(_)), "{err}");
    assert!(err.to_string().contains("main") && err.to_string().contains("master"));
    // nothing was committed
    assert_eq!(git(&fx.work, &["log", "-1", "--format=%s"]), "init");
}

#[test]
fn a_configured_base_branch_resolves_the_ambiguity() {
    let fx = fixture();
    git(&fx.work, &["branch", "master"]);
    git(&fx.work, &["switch", "-c", "feat"]);
    git(&fx.work, &["push", "-u", "origin", "feat"]);
    change_files(&fx.work);
    let mut cfg = Config::default();
    cfg.git.base_branch = Some("main".to_string());
    let mut p = ScriptedPrompter::new(Vec::<String>::new());
    let code = ship::run(&args(None, Some("update"), true), &cfg, &fx.work, &mut p).unwrap();
    assert_eq!(code, 0);
    assert_eq!(git(&fx.work, &["log", "-1", "--format=%s"]), "update");
}

#[test]
fn a_repository_without_commits_stops_with_an_explanation() {
    let tmp = tempfile::tempdir().unwrap();
    git(tmp.path(), &["init", "-b", "main"]);
    git(tmp.path(), &["config", "user.name", "Test"]);
    git(tmp.path(), &["config", "user.email", "test@example.com"]);
    std::fs::write(tmp.path().join("a.txt"), "a").unwrap();
    let mut p = ScriptedPrompter::new(Vec::<String>::new());
    let err = ship::run(
        &args(None, None, true),
        &Config::default(),
        tmp.path(),
        &mut p,
    )
    .unwrap_err();
    assert!(matches!(err, WorkError::Precondition(_)), "{err}");
}

#[test]
fn outside_a_repository_stops() {
    let tmp = tempfile::tempdir().unwrap();
    let mut p = ScriptedPrompter::new(Vec::<String>::new());
    let err = ship::run(
        &args(None, None, true),
        &Config::default(),
        tmp.path(),
        &mut p,
    )
    .unwrap_err();
    assert!(matches!(err, WorkError::NotARepo));
}

#[test]
fn a_failed_push_keeps_the_local_commit_and_reports_partial() {
    let fx = fixture();
    git(&fx.work, &["switch", "-c", "feat"]);
    git(&fx.work, &["push", "-u", "origin", "feat"]);
    let broken = fx.work.parent().unwrap().join("does-not-exist.git");
    git(
        &fx.work,
        &["remote", "set-url", "origin", broken.to_str().unwrap()],
    );
    change_files(&fx.work);

    let mut p = ScriptedPrompter::new(Vec::<String>::new());
    let err = ship::run(
        &args(None, Some("will not push"), true),
        &Config::default(),
        &fx.work,
        &mut p,
    )
    .unwrap_err();
    assert!(matches!(err, WorkError::Partial(_)), "{err}");
    assert_eq!(
        git(&fx.work, &["log", "-1", "--format=%s"]),
        "will not push"
    );
}
