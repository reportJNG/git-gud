//! Shared helpers for the integration tests that run the Claude runner against the `fake_claude`
//! example and real temporary Git repositories. Included with `mod common;`.
//!
//! `env()` points `WORK_HOME` at a temporary folder once per test binary and installs a copy of the
//! `fake_claude` example there under the name `claude` (WORK accepts only that name). Needs the
//! example built: plain `cargo test` builds examples.

#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use git_gud::config::Config;

/// Run `git` in `dir` with a fixed identity; panic on failure, return trimmed stdout.
pub fn git(dir: &Path, args: &[&str]) -> String {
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

/// Process-wide test environment.
pub struct Env {
    pub home: tempfile::TempDir,
    /// The copy of the `fake_claude` example named `claude`.
    pub claude: PathBuf,
}

/// Create the shared [`Env`] once (tests run in one process, so `WORK_HOME` is set only once).
pub fn env() -> &'static Env {
    static ENV: OnceLock<Env> = OnceLock::new();
    ENV.get_or_init(|| {
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("WORK_HOME", home.path());
        let example = find_example();
        let bin = home.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let claude = bin.join(format!("claude{}", std::env::consts::EXE_SUFFIX));
        fs::copy(&example, &claude).unwrap();
        Env { home, claude }
    })
}

/// A config that uses the fake Claude.
pub fn config() -> Config {
    let mut cfg = Config::default();
    cfg.claude.executable = Some(env().claude.to_string_lossy().to_string());
    cfg
}

/// A fresh Git repository with one commit, in a temporary folder.
pub struct Repo {
    pub tmp: tempfile::TempDir,
    pub path: PathBuf,
}

/// Create `<tmp>/<name>` as a repository on branch `main` with a README commit.
pub fn repo_named(name: &str) -> Repo {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join(name);
    fs::create_dir_all(&path).unwrap();
    git(&path, &["init", "-q", "-b", "main"]);
    git(&path, &["config", "user.name", "Test"]);
    git(&path, &["config", "user.email", "test@example.com"]);
    fs::write(path.join("README.md"), "hello\n").unwrap();
    git(&path, &["add", "."]);
    git(&path, &["commit", "-q", "-m", "init"]);
    Repo { tmp, path }
}

/// Locate the built `fake_claude` example. Cargo may keep intermediate files in a separate build
/// directory, so the usual places for the final artifact are tried in turn.
fn find_example() -> PathBuf {
    let file = format!("fake_claude{}", std::env::consts::EXE_SUFFIX);
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let mut candidates = Vec::new();
    if let Some(dir) = std::env::var_os("CARGO_TARGET_DIR") {
        candidates.push(
            PathBuf::from(dir)
                .join(profile)
                .join("examples")
                .join(&file),
        );
    }
    candidates.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(profile)
            .join("examples")
            .join(&file),
    );
    if let Some(deps) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        // target/<profile>/deps/<test>.exe  →  target/<profile>/examples
        if let Some(profile_dir) = deps.parent() {
            candidates.push(profile_dir.join("examples").join(&file));
        }
    }
    candidates
        .iter()
        .find(|c| c.is_file())
        .cloned()
        .unwrap_or_else(|| panic!("fake_claude was not found (looked in {candidates:?}): run `cargo test` or `cargo build --example fake_claude` first"))
}

use git_gud::services::db::Db;
use git_gud::services::registry::{Repository, Roots};

/// Main/working roots, remotes and a database in one temporary folder.
pub struct Fixture {
    pub tmp: tempfile::TempDir,
    pub roots: Roots,
    pub db: Db,
}

impl Fixture {
    pub fn new() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let roots = Roots {
            main_dir: tmp.path().join("repo"),
            working_dir: tmp.path().join("working"),
            auto_update: true,
            offline: false,
        };
        fs::create_dir_all(&roots.main_dir).unwrap();
        fs::create_dir_all(&roots.working_dir).unwrap();
        Fixture {
            tmp,
            roots,
            db: Db::open_memory().unwrap(),
        }
    }

    /// The bare remote of project `name`.
    pub fn remote(&self, name: &str) -> PathBuf {
        self.tmp.path().join("remotes").join(format!("{name}.git"))
    }

    /// Create a project with a bare remote and a main repository in the main directory, push
    /// `main`, and register it with `prefix`.
    pub fn project(&self, name: &str, prefix: Option<&str>) -> Repository {
        let remote = self.remote(name);
        fs::create_dir_all(&remote).unwrap();
        git(&remote, &["init", "--bare", "-b", "main"]);
        let path = self.roots.main_dir.join(name);
        fs::create_dir_all(&path).unwrap();
        git(&path, &["init", "-q", "-b", "main"]);
        git(&path, &["config", "user.name", "Test"]);
        git(&path, &["config", "user.email", "test@example.com"]);
        git(
            &path,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        fs::write(path.join("README.md"), format!("{name}\n")).unwrap();
        git(&path, &["add", "."]);
        git(&path, &["commit", "-q", "-m", "init"]);
        git(&path, &["push", "-q", "-u", "origin", "main"]);
        git(&path, &["remote", "set-head", "origin", "main"]);
        git_gud::repo::register(&self.db, &path, None, prefix, None).unwrap()
    }

    /// Push a new commit to the remote of `name` from a throwaway clone.
    pub fn advance_remote(&self, name: &str, file: &str) {
        let clone = self.tmp.path().join(format!("pusher-{name}-{file}"));
        git(
            self.tmp.path(),
            &[
                "clone",
                "-q",
                self.remote(name).to_str().unwrap(),
                clone.to_str().unwrap(),
            ],
        );
        git(&clone, &["config", "user.name", "Other"]);
        git(&clone, &["config", "user.email", "other@example.com"]);
        fs::write(clone.join(file), "remote change\n").unwrap();
        git(&clone, &["add", "."]);
        git(&clone, &["commit", "-q", "-m", &format!("remote {file}")]);
        git(&clone, &["push", "-q", "origin", "main"]);
    }
}
