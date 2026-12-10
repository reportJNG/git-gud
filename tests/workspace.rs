//! Workspace execution tests with a local bare repository as the "remote".
//!
//! They call `commands::workspace::execute` with hand-built plans, so the URL parser keeps its
//! strict allow-list (no local paths) and no test-only escape hatch exists in the product.
//!
//! Covered: reuse (each branch downloaded once, independent local copies), `--no-reuse`, existing
//! destinations skipped and never touched, a failing clone not affecting the others, cleanup of
//! empty directories created by the run, and the network retry after a failed first clone.
//! Prompt-driven behaviour is tested next to the code in `src/commands/workspace.rs`; URL parsing
//! and planning in `src/services/workspace_plan.rs`. Needs `git` on `PATH`.

use std::fs;
use std::path::Path;
use std::process::Command;

use git_gud::commands::workspace::{execute, JobResult, Method};
use git_gud::services::workspace_plan::{
    build_exec_plan, detect_conflicts, CloneSpec, Conflict, Plan,
};

/// Run `git` in `dir` with a fixed author/committer, assert success, return trimmed stdout.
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

/// A temporary directory holding the bare "remote" and the plans' parent directory.
struct Fixture {
    /// Deleted when the fixture is dropped; also the parent of `workspaces/` used by [`plan`].
    tmp: tempfile::TempDir,
    /// Filesystem path of the bare repository, used as the clone URL.
    url: String,
}

/// A bare remote with branches `main`, `feature/a` and `feature/b`, each with its own file.
fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let remote = tmp.path().join("remote.git");
    let seed = tmp.path().join("seed");
    fs::create_dir_all(&remote).unwrap();
    fs::create_dir_all(&seed).unwrap();
    git(&remote, &["init", "--bare", "-b", "main"]);
    git(&seed, &["init", "-b", "main"]);
    git(&seed, &["config", "user.name", "Test"]);
    git(&seed, &["config", "user.email", "test@example.com"]);
    fs::write(seed.join("README.md"), "main\n").unwrap();
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "-m", "init"]);
    for (branch, file) in [("feature/a", "a.txt"), ("feature/b", "b.txt")] {
        git(&seed, &["switch", "-c", branch, "main"]);
        fs::write(seed.join(file), format!("{branch}\n")).unwrap();
        git(&seed, &["add", "."]);
        git(&seed, &["commit", "-m", branch]);
    }
    git(
        &seed,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git(&seed, &["push", "origin", "main", "feature/a", "feature/b"]);
    let url = remote.to_str().unwrap().to_string();
    Fixture { tmp, url }
}

/// Build a `CloneSpec` by hand (the URL parser would reject a local path).
fn spec(url: &str, branch: &str, dest: &str) -> CloneSpec {
    CloneSpec {
        clone_url: url.to_string(),
        branch: branch.to_string(),
        dest_name: dest.to_string(),
    }
}

/// A plan whose parent is `<fixture>/workspaces` (not created until `execute` runs).
fn plan(fx: &Fixture, workspaces: &[&str], clones: Vec<CloneSpec>) -> Plan {
    Plan {
        parent: fx.tmp.path().join("workspaces"),
        workspaces: workspaces.iter().map(|s| s.to_string()).collect(),
        clones,
    }
}

/// Build the execution plan and run it, discarding the live progress callback.
fn run(plan: &Plan, reuse: bool) -> Vec<JobResult> {
    let exec = build_exec_plan(plan).unwrap();
    execute(&exec, &plan.clones, reuse, &mut |_r: &JobResult| {})
}

/// Normalise path separators and a trailing slash so Windows and Linux spellings compare equal.
fn norm(s: &str) -> String {
    s.replace('\\', "/").trim_end_matches('/').to_string()
}

/// Clones of the fixture's `feature/a` and `feature/b` branches (destinations `r--feature-a/b`).
fn two_branches(fx: &Fixture) -> Vec<CloneSpec> {
    vec![
        spec(&fx.url, "feature/a", "r--feature-a"),
        spec(&fx.url, "feature/b", "r--feature-b"),
    ]
}

#[test]
fn reuse_downloads_each_branch_once_and_makes_independent_local_copies() {
    let fx = fixture();
    let p = plan(&fx, &["one", "two"], two_branches(&fx));
    let results = run(&p, true);

    assert_eq!(results.len(), 4);
    assert!(results.iter().all(|r| r.error.is_none()), "{results:?}");
    assert_eq!(
        results
            .iter()
            .filter(|r| r.how == Some(Method::Network))
            .count(),
        2
    );
    assert_eq!(
        results
            .iter()
            .filter(|r| r.how == Some(Method::LocalCopy))
            .count(),
        2
    );

    for ws in ["one", "two"] {
        for (dest, branch, file) in [
            ("r--feature-a", "feature/a", "a.txt"),
            ("r--feature-b", "feature/b", "b.txt"),
        ] {
            let repo = p.parent.join(ws).join(dest);
            assert_eq!(
                git(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]),
                branch,
                "{ws}/{dest}"
            );
            assert_eq!(
                norm(&git(&repo, &["config", "--get", "remote.origin.url"])),
                norm(&fx.url)
            );
            assert!(repo.join(file).is_file());
            // upstream is origin/<branch>
            assert_eq!(
                git(&repo, &["rev-parse", "--abbrev-ref", "@{upstream}"]),
                format!("origin/{branch}")
            );
        }
    }

    // independence: no shared mutable files, no alternates pointing at the first copy
    let first = p.parent.join("one").join("r--feature-a");
    let second = p.parent.join("two").join("r--feature-a");
    fs::write(first.join("only-in-first.txt"), "x").unwrap();
    assert!(!second.join("only-in-first.txt").exists());
    assert!(!second
        .join(".git")
        .join("objects")
        .join("info")
        .join("alternates")
        .exists());
}

#[test]
fn no_reuse_clones_every_destination_from_the_network() {
    let fx = fixture();
    let p = plan(&fx, &["one", "two"], two_branches(&fx));
    let results = run(&p, false);
    assert_eq!(results.len(), 4);
    assert!(
        results
            .iter()
            .all(|r| r.error.is_none() && r.how == Some(Method::Network)),
        "{results:?}"
    );
}

#[test]
fn an_existing_destination_is_skipped_and_never_touched() {
    let fx = fixture();
    let keep = fx
        .tmp
        .path()
        .join("workspaces")
        .join("one")
        .join("r--feature-a");
    fs::create_dir_all(&keep).unwrap();
    fs::write(keep.join("keep.txt"), "mine").unwrap();

    let p = plan(&fx, &["one", "two"], two_branches(&fx));
    let conflicts = detect_conflicts(&p).unwrap();
    assert!(conflicts.contains(&Conflict::WorkspaceExists("one".to_string())));
    assert!(conflicts.contains(&Conflict::DestinationExists {
        workspace: "one".to_string(),
        dest: "r--feature-a".to_string()
    }));

    let results = run(&p, true);
    assert_eq!(results.len(), 3);
    assert!(results.iter().all(|r| r.error.is_none()), "{results:?}");
    assert_eq!(fs::read_to_string(keep.join("keep.txt")).unwrap(), "mine");
    assert!(
        !keep.join(".git").exists(),
        "the existing folder must not become a clone"
    );
    assert!(p
        .parent
        .join("one")
        .join("r--feature-b")
        .join(".git")
        .is_dir());
}

#[test]
fn a_missing_branch_fails_alone_and_successful_clones_are_kept() {
    let fx = fixture();
    let clones = vec![
        spec(&fx.url, "feature/a", "r--feature-a"),
        spec(&fx.url, "does-not-exist", "r--missing"),
    ];
    let p = plan(&fx, &["one"], clones);
    let results = run(&p, true);

    assert_eq!(results.len(), 2);
    let ok = results.iter().find(|r| r.branch == "feature/a").unwrap();
    let bad = results
        .iter()
        .find(|r| r.branch == "does-not-exist")
        .unwrap();
    assert!(ok.error.is_none());
    assert!(bad.error.is_some());
    assert!(p
        .parent
        .join("one")
        .join("r--feature-a")
        .join(".git")
        .is_dir());
    let leftover = p.parent.join("one").join("r--missing");
    assert!(!leftover.exists() || fs::read_dir(&leftover).unwrap().next().is_none());
}

#[test]
fn when_every_clone_fails_the_empty_directories_created_here_are_removed() {
    let fx = fixture();
    let nowhere = fx.tmp.path().join("no-such-remote.git");
    let p = plan(
        &fx,
        &["one", "two"],
        vec![spec(nowhere.to_str().unwrap(), "main", "r--main")],
    );
    let results = run(&p, true);
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|r| r.error.is_some()));
    assert!(!p.parent.join("one").exists());
    assert!(!p.parent.join("two").exists());
}

#[test]
fn a_failed_first_download_makes_the_next_workspace_try_the_network_again() {
    let fx = fixture();
    // first workspace is fine for the first clone, but the second clone's branch does not exist at all
    let clones = vec![spec(&fx.url, "nope", "r--nope")];
    let p = plan(&fx, &["one", "two"], clones);
    let results = run(&p, true);
    assert_eq!(results.len(), 2);
    // neither workspace could use a local copy because there never was a successful first clone
    assert!(
        results
            .iter()
            .all(|r| r.how == Some(Method::Network) && r.error.is_some()),
        "{results:?}"
    );
}
