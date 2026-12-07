//! `work rebase` tests: the real preflight, runner, worker and post-run verification, against real
//! temporary Git repositories (a bare "remote" plus a working copy) and the `fake_agy` example.
//!
//! The fake performs the rebase and the pinned `--force-with-lease` push itself, so these tests show
//! the filled template really drives a correct rebase and that WORK believes the result only when
//! the repository agrees. Needs the example built: run plain `cargo test` (builds examples).
//!
//! Setup shared by the tests: `env()` points `WORK_HOME` at a temporary folder and installs a copy
//! of the `fake_agy` example there under the name `agy`; `config()` makes WORK use it; `repo()`
//! builds the "main moved on after feature-x branched" situation; the pull-request lookup is
//! replaced by `no_pr`, so `gh` is never needed. Tests run with `--terminal current`, so the whole
//! run (runner, worker, post-check) finishes inside the test process.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use git_gud::cli::RebaseArgs;
use git_gud::commands::rebase;
use git_gud::config::{Config, TerminalMode};
use git_gud::errors::WorkError;
use git_gud::services::github::PrLookup;
use git_gud::ui::ScriptedPrompter;

/// Run `git` in `dir` with a fixed identity; panic on failure, return trimmed stdout.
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

/// Process-wide test environment: the temporary `WORK_HOME` and the fake Agy installed in it.
struct Env {
    _home: tempfile::TempDir,
    /// Path of the copy of the `fake_agy` example, named `agy` because WORK accepts only that name.
    agy: PathBuf,
}

/// Create the shared [`Env`] once (tests run in one process, so `WORK_HOME` is set only once).
/// Fails with a hint if the `fake_agy` example has not been built.
fn env() -> &'static Env {
    static ENV: OnceLock<Env> = OnceLock::new();
    ENV.get_or_init(|| {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("WORK_HOME", home.path());
        let test_exe = std::env::current_exe().unwrap();
        let target_dir = test_exe.parent().unwrap().parent().unwrap();
        let example = target_dir
            .join("examples")
            .join(format!("fake_agy{}", std::env::consts::EXE_SUFFIX));
        assert!(
            example.is_file(),
            "{} was not found: run `cargo test` (builds examples) or `cargo build --example fake_agy` first",
            example.display()
        );
        let bin = home.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let agy = bin.join(format!("agy{}", std::env::consts::EXE_SUFFIX));
        fs::copy(&example, &agy).unwrap();
        Env { _home: home, agy }
    })
}

/// A config that uses the fake Agy, never touches the clipboard and keeps every session folder.
fn config() -> Config {
    let mut cfg = Config::default();
    cfg.agy.executable = Some(env().agy.to_string_lossy().to_string());
    cfg.agy.copy_output = false;
    // many tests share one sessions folder; never let retention prune a session another test still reads
    cfg.sessions.retain = 100;
    cfg
}

/// A temporary bare remote and a working repository (removed on drop).
struct Repo {
    _tmp: tempfile::TempDir,
    /// The bare repository acting as `origin`.
    remote: PathBuf,
    /// The working repository `rebase` runs in.
    work: PathBuf,
}

/// `origin/main` is one commit ahead of where `feature-x` branched; `feature-x` is pushed and checked out.
fn repo() -> Repo {
    let tmp = tempfile::tempdir().unwrap();
    let remote = tmp.path().join("remote.git");
    let work = tmp.path().join("work");
    fs::create_dir_all(&remote).unwrap();
    fs::create_dir_all(&work).unwrap();
    git(&remote, &["init", "--bare", "-b", "main"]);
    git(&work, &["init", "-b", "main"]);
    git(&work, &["config", "user.name", "Test"]);
    git(&work, &["config", "user.email", "test@example.com"]);
    git(
        &work,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    fs::write(work.join("README.md"), "hello\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-m", "init"]);
    git(&work, &["push", "-u", "origin", "main"]);

    git(&work, &["switch", "-c", "feature-x"]);
    fs::write(work.join("feature.txt"), "feature\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-m", "feature work"]);
    git(&work, &["push", "-u", "origin", "feature-x"]);

    git(&work, &["switch", "main"]);
    fs::write(work.join("main-change.txt"), "main moved on\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-m", "advance main"]);
    git(&work, &["push", "origin", "main"]);
    git(&work, &["switch", "feature-x"]);
    Repo {
        _tmp: tmp,
        remote,
        work,
    }
}

/// `RebaseArgs` for `--terminal current --no-copy`, with optional `--base` and `--yes`.
fn args(base: Option<&str>, yes: bool) -> RebaseArgs {
    RebaseArgs {
        base: base.map(str::to_string),
        base_remote: None,
        terminal: Some(TerminalMode::Current),
        no_copy: true,
        yes,
    }
}

/// Pull-request lookup stand-in: behaves as if `gh` were missing, so the base is unconfirmed
/// unless `--base` is given.
fn no_pr(_: &Path) -> PrLookup {
    PrLookup::NotAvailable("tests have no GitHub".to_string())
}

/// Run `rebase::run` in the repository with no scripted answers: any unexpected question fails.
fn run(repo: &Repo, args: &RebaseArgs) -> Result<u8, WorkError> {
    let mut prompter = ScriptedPrompter::new(Vec::<String>::new());
    rebase::run(args, &config(), &repo.work, &mut prompter, &no_pr)
}

// ───────────────────────────── the whole flow ─────────────────────────────

#[test]
fn a_real_rebase_and_pinned_push_is_verified_and_reported_completed() {
    let repo = repo();
    let before = git(&repo.work, &["rev-parse", "HEAD"]);
    let code = run(&repo, &args(Some("main"), true)).unwrap();
    assert_eq!(code, 0);

    let after = git(&repo.work, &["rev-parse", "HEAD"]);
    assert_ne!(before, after, "the branch was rebased (new commit ids)");
    git(
        &repo.work,
        &["merge-base", "--is-ancestor", "origin/main", "HEAD"],
    );
    assert_eq!(
        git(&repo.remote, &["rev-parse", "feature-x"]),
        after,
        "the pull request branch was updated"
    );
    assert!(
        repo.work.join("main-change.txt").is_file(),
        "the base's change is part of the branch now"
    );
    assert!(repo.work.join("feature.txt").is_file());
}

#[test]
fn a_success_that_the_repository_contradicts_is_reported_as_failed() {
    let repo = repo();
    // makes the fake report success without rebasing or pushing anything
    fs::write(repo.work.join(".fake-agy-skip"), "").unwrap();
    let before = git(&repo.work, &["rev-parse", "HEAD"]);

    let code = run(&repo, &args(Some("main"), true)).unwrap();
    assert_eq!(
        code, 1,
        "Agy said SUCCESS but nothing was rebased: not a success"
    );
    assert_eq!(git(&repo.work, &["rev-parse", "HEAD"]), before);
}

#[test]
fn a_branch_that_already_contains_the_base_needs_no_agy_at_all() {
    let repo = repo();
    git(&repo.work, &["switch", "-c", "up-to-date", "origin/main"]);
    git(&repo.work, &["push", "-u", "origin", "up-to-date"]);
    let before = git(&repo.work, &["rev-parse", "HEAD"]);
    assert_eq!(run(&repo, &args(Some("main"), true)).unwrap(), 0);
    assert_eq!(git(&repo.work, &["rev-parse", "HEAD"]), before);
}

#[test]
fn a_branch_behind_its_upstream_is_refused_so_a_collaborators_commits_survive() {
    let repo = repo();
    // a collaborator pushes a new commit to feature-x from another clone
    let parent = repo.work.parent().unwrap().to_path_buf();
    git(
        &parent,
        &["clone", repo.remote.to_str().unwrap(), "collaborator"],
    );
    let other = parent.join("collaborator");
    git(&other, &["config", "user.name", "Collaborator"]);
    git(&other, &["config", "user.email", "collab@example.com"]);
    git(&other, &["switch", "feature-x"]);
    fs::write(other.join("theirs.txt"), "their work\n").unwrap();
    git(&other, &["add", "."]);
    git(&other, &["commit", "-m", "collaborator commit"]);
    git(&other, &["push", "origin", "feature-x"]);
    let their_tip = git(&other, &["rev-parse", "HEAD"]);
    let my_head = git(&repo.work, &["rev-parse", "HEAD"]);

    let err = run(&repo, &args(Some("main"), true)).unwrap_err();
    assert!(matches!(err, WorkError::Precondition(_)), "{err}");
    assert!(err.to_string().contains("overwrite"), "{err}");
    // nothing was rebased or pushed: their commit is still the tip of the pull request branch
    assert_eq!(git(&repo.remote, &["rev-parse", "feature-x"]), their_tip);
    assert_eq!(git(&repo.work, &["rev-parse", "HEAD"]), my_head);
}

#[test]
fn a_base_branch_is_refused() {
    let repo = repo();
    git(&repo.work, &["switch", "main"]);
    let err = run(&repo, &args(Some("main"), true)).unwrap_err();
    assert!(matches!(err, WorkError::Precondition(_)), "{err}");
}

// ───────────────────────────── preflight ─────────────────────────────

#[test]
fn a_clean_branch_with_an_upstream_passes_the_preflight() {
    let repo = repo();
    let pre = rebase::inspect(&repo.work).unwrap();
    assert_eq!(pre.branch, "feature-x");
    assert_eq!(pre.push_remote, "origin");
    assert_eq!(pre.upstream_branch, "feature-x");
    assert!(pre.untracked.is_empty());
}

#[test]
fn uncommitted_changes_stop_everything_and_are_never_stashed() {
    let repo = repo();
    fs::write(repo.work.join("feature.txt"), "edited\n").unwrap();
    let err = rebase::inspect(&repo.work).unwrap_err();
    assert!(matches!(err, WorkError::Precondition(_)), "{err}");
    assert!(err.to_string().contains("never stashes"));
    // and the full command stops the same way before Agy is involved
    assert!(matches!(
        run(&repo, &args(Some("main"), true)),
        Err(WorkError::Precondition(_))
    ));
    assert_eq!(
        fs::read_to_string(repo.work.join("feature.txt")).unwrap(),
        "edited\n"
    );
    assert!(git(&repo.work, &["stash", "list"]).is_empty());
}

#[test]
fn staged_changes_also_stop_the_run() {
    let repo = repo();
    fs::write(repo.work.join("new.txt"), "x").unwrap();
    git(&repo.work, &["add", "new.txt"]);
    assert!(matches!(
        rebase::inspect(&repo.work),
        Err(WorkError::Precondition(_))
    ));
}

#[test]
fn untracked_files_only_warn() {
    let repo = repo();
    fs::write(repo.work.join("scratch.txt"), "x").unwrap();
    let pre = rebase::inspect(&repo.work).unwrap();
    assert_eq!(pre.untracked, vec!["scratch.txt".to_string()]);
}

#[test]
fn detached_head_no_upstream_unborn_and_operations_in_progress_are_refused() {
    let repo = repo();

    git(&repo.work, &["switch", "-c", "local-only"]);
    let err = rebase::inspect(&repo.work).unwrap_err();
    assert!(err.to_string().contains("no upstream"), "{err}");

    git(&repo.work, &["checkout", "--detach"]);
    assert!(matches!(
        rebase::inspect(&repo.work),
        Err(WorkError::DetachedHead)
    ));

    git(&repo.work, &["switch", "feature-x"]);
    fs::create_dir(repo.work.join(".git").join("rebase-merge")).unwrap();
    let err = rebase::inspect(&repo.work).unwrap_err();
    assert!(
        err.to_string().contains("rebase is already in progress"),
        "{err}"
    );
    fs::remove_dir(repo.work.join(".git").join("rebase-merge")).unwrap();

    let empty = tempfile::tempdir().unwrap();
    git(empty.path(), &["init", "-b", "main"]);
    assert!(matches!(
        rebase::inspect(empty.path()),
        Err(WorkError::Precondition(_))
    ));

    let outside = tempfile::tempdir().unwrap();
    assert!(matches!(
        rebase::inspect(outside.path()),
        Err(WorkError::NotARepo)
    ));
}
