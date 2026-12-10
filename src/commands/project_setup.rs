//! Name: Claude Project Setup.
//!
//! Description: Prepare every registered repository for reproducible local development with Claude.
//! Responsibility: Implement only the multi-repository setup workflow (and its safe dependency sync).
//!
//! Flow of [`run_all`], one repository at a time, each independent of the others (a failure in one
//! never stops the rest):
//!
//! 1. read the registered repositories from SQLite;
//! 2. **clone if missing**: a registered path that does not exist is cloned from its registered
//!    remote into that exact path; an existing repository is *never* cloned over, touched or
//!    "repaired", and an existing non-empty folder that is not a Git repository is skipped;
//! 3. snapshot what must not change (`HEAD`, every `.env*` file) and run Claude with the setup task
//!    (`prompts/setup.md`) through the shared runner: inspect README/docs/manifests/lockfiles,
//!    detect languages, runtimes, tools and services, install dependencies only when safe, run
//!    relevant checks, write `.work/environment.md`;
//! 4. **verify, do not trust**: afterwards WORK checks that no commit was made, no `.env*` file was
//!    changed or removed, and that `environment.md` exists and is not empty. Any violation turns the
//!    run into `failed`, whatever Claude said;
//! 5. record the outcome in SQLite (`last_setup_status`, and — only for a completed run — the
//!    dependency fingerprint that later reveals manifest changes) and write a combined report to
//!    `~/.work/reports/`.
//!
//! Nothing is ever committed or pushed, nothing is installed system-wide (the runner's tool policy
//! denies privileged and global installs and the prompt forbids them), and existing `.env` files and
//! databases are never overwritten.
//!
//! [`sync_one`] is the explicit, user-triggered "safe sync" after dependency manifests changed: it
//! runs only the project's own lockfile-respecting install step (`prompts/sync.md`) with the same
//! guards. WORK never runs setup or sync automatically after a `git pull`.
//!
//! Callers: `repo.rs` (`work repo setup` / `work repo sync`) and the TUI (keys `5` and `6`).
//! Tests: `tests/setup.rs` with the `fake_claude` example. Design: `docs/plan/18-project-setup.md`.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::config::Config;
use crate::errors::{io_err, Result, WorkError};
use crate::paths;
use crate::services::claude_events::RunState;
use crate::services::claude_runner::{
    self, fill_template, Progress, RepoRef, RunReport, RunRequest, TaskKind, Verification,
};
use crate::services::clock;
use crate::services::db::Db;
use crate::services::git;
use crate::services::history;
use crate::services::registry::{self, Repository};
use crate::services::repo_scan;
use crate::ui::{self, Prompter, StdinPrompter};

/// The setup task template; `{{REPO_NAME}}` and `{{REPO_PATH}}` are filled in.
pub const SETUP_TEMPLATE: &str = include_str!("../prompts/setup.md");
/// The dependency-sync task template.
pub const SYNC_TEMPLATE: &str = include_str!("../prompts/sync.md");

/// What happened to one repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoOutcome {
    pub id: i64,
    pub name: String,
    pub path: PathBuf,
    /// `completed`, `incomplete`, `failed`, `interrupted` or `skipped`.
    pub status: String,
    /// One sentence: why, or what was done.
    pub note: String,
    /// The task report, when Claude ran.
    pub report: Option<PathBuf>,
    /// The repository was cloned by this run.
    pub cloned: bool,
}

/// Progress of a multi-repository run, for the console and for the TUI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupEvent {
    /// Starting repository `index` of `total` (1-based).
    Repo {
        index: usize,
        total: usize,
        name: String,
    },
    /// A missing repository is being cloned.
    Cloning { name: String },
    /// Something from the Claude run of the current repository.
    Claude(Progress),
    /// A repository is done.
    Finished(RepoOutcome),
}

// ───────────────────────────── guards ─────────────────────────────

/// Hash of one file's bytes (a missing file is its own value).
fn hash_file(path: &Path) -> Option<u64> {
    let bytes = fs::read(path).ok()?;
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    Some(hasher.finish())
}

/// Every `.env*` file in the repository root and its direct subfolders, with a hash of its content.
/// Only hashes are kept; the content is never read into a report.
pub fn env_snapshot(repo: &Path) -> Vec<(PathBuf, u64)> {
    let mut dirs = vec![repo.to_path_buf()];
    if let Ok(entries) = fs::read_dir(repo) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if e.path().is_dir()
                && !name.starts_with('.')
                && name != "node_modules"
                && name != "target"
            {
                dirs.push(e.path());
            }
        }
    }
    let mut out = Vec::new();
    for dir in dirs {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with(".env") && e.path().is_file() {
                if let Some(h) = hash_file(&e.path()) {
                    out.push((e.path(), h));
                }
            }
        }
    }
    out.sort();
    out
}

/// What must hold after a setup or sync run: no new commit, `.env*` files untouched, and (for
/// setup) a non-empty `environment.md`. Pure apart from reading the files named in `before`.
pub fn check_guards(
    repo: &Path,
    head_before: Option<&str>,
    env_before: &[(PathBuf, u64)],
    require_environment_file: bool,
) -> Verification {
    let mut v = Verification::default();
    match (head_before, git::head_commit(repo).ok().flatten()) {
        (Some(before), Some(after)) if before == after => {
            v.lines.push(format!(
                "HEAD unchanged ({}): nothing was committed",
                git::short_sha(&after)
            ));
        }
        (Some(before), Some(after)) => v.problems.push(format!(
            "HEAD moved from {} to {}: a commit or checkout happened, which setup must never do",
            git::short_sha(before),
            git::short_sha(&after)
        )),
        (Some(_), None) => v.problems.push("HEAD can no longer be read".to_string()),
        (None, _) => v
            .lines
            .push("repository has no commits yet; HEAD not compared".to_string()),
    }
    let mut changed = Vec::new();
    for (path, hash) in env_before {
        match hash_file(path) {
            Some(now) if now == *hash => {}
            Some(_) => changed.push(format!("{} was modified", path.display())),
            None => changed.push(format!("{} was removed", path.display())),
        }
    }
    if changed.is_empty() {
        v.lines.push(format!(
            "{} existing .env file(s) untouched",
            env_before.len()
        ));
    } else {
        v.problems.extend(changed);
    }
    if require_environment_file {
        let file = history::environment_file(repo);
        match fs::metadata(&file) {
            Ok(m) if m.len() > 0 => v.lines.push(".work/environment.md written".to_string()),
            _ => v
                .problems
                .push(".work/environment.md was not written (or is empty)".to_string()),
        }
    }
    v
}

// ───────────────────────────── one repository ─────────────────────────────

/// Why a repository cannot be prepared right now, or `None` when it can. A missing folder is
/// handled by the caller (clone); this only judges an existing one.
pub fn existing_problem(path: &Path) -> Option<String> {
    if !path.is_dir() {
        return Some(format!("{} is not a directory", path.display()));
    }
    if git::repo_info(path).is_err() {
        return Some(format!(
            "{} exists but is not a Git repository; it was left untouched",
            path.display()
        ));
    }
    None
}

/// Clone a repository whose folder is missing (or an empty directory) into its registered path.
/// `Ok(Some(reason))` = it could not be cloned and why; `Ok(None)` = cloned.
fn clone_missing(repo: &Repository) -> Result<Option<String>> {
    let path = Path::new(&repo.path);
    if path.exists() {
        let empty = fs::read_dir(path)
            .map(|mut d| d.next().is_none())
            .unwrap_or(false);
        if !empty {
            return Ok(Some(
                existing_problem(path).unwrap_or_else(|| "the folder already exists".to_string()),
            ));
        }
    }
    let Some(url) = &repo.remote_url else {
        return Ok(Some(
            "the folder is missing and no remote URL is registered, so it cannot be cloned"
                .to_string(),
        ));
    };
    let out = git::clone_captured(url, path, None)?;
    if out.success() {
        Ok(None)
    } else {
        let why = out
            .stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("git clone failed");
        Ok(Some(format!("git clone of {url} failed: {why}")))
    }
}

/// Prepare one repository (clone if missing, run Claude, verify, record). Never returns `Err` for a
/// problem with this repository; those become a `RepoOutcome`.
fn prepare_one(
    repo: &Repository,
    cfg: &Config,
    db: &Db,
    cancel: &Arc<AtomicBool>,
    on: &mut dyn FnMut(SetupEvent),
) -> RepoOutcome {
    let path = PathBuf::from(&repo.path);
    let mut outcome = RepoOutcome {
        id: repo.id,
        name: repo.name.clone(),
        path: path.clone(),
        status: "skipped".to_string(),
        note: String::new(),
        report: None,
        cloned: false,
    };
    let record = |status: &str| {
        let _ = registry::update_setup(db.conn(), repo.id, status, None);
    };

    if !path.exists() || existing_problem(&path).is_some() {
        if !path.exists()
            || fs::read_dir(&path)
                .map(|mut d| d.next().is_none())
                .unwrap_or(false)
        {
            on(SetupEvent::Cloning {
                name: repo.name.clone(),
            });
            match clone_missing(repo) {
                Ok(None) => outcome.cloned = true,
                Ok(Some(why)) => {
                    outcome.status = "failed".to_string();
                    outcome.note = why;
                    record("failed");
                    return outcome;
                }
                Err(e) => {
                    outcome.status = "failed".to_string();
                    outcome.note = e.to_string();
                    record("failed");
                    return outcome;
                }
            }
        } else if let Some(why) = existing_problem(&path) {
            outcome.note = why;
            record("skipped");
            return outcome;
        }
    }

    let head_before = git::head_commit(&path).ok().flatten();
    let env_before = env_snapshot(&path);
    let task = match fill_template(
        SETUP_TEMPLATE,
        &[("REPO_NAME", &repo.name), ("REPO_PATH", &repo.path)],
    ) {
        Ok(t) => t,
        Err(e) => {
            outcome.status = "failed".to_string();
            outcome.note = e.to_string();
            record("failed");
            return outcome;
        }
    };
    let verify_path = path.clone();
    let result = claude_runner::run(
        RunRequest {
            repo: RepoRef {
                id: Some(repo.id),
                name: repo.name.clone(),
                path: path.clone(),
            },
            kind: TaskKind::Setup,
            task,
            verify: Some(Box::new(move |root: &Path| {
                check_guards(root, head_before.as_deref(), &env_before, true)
            })),
            cancel: cancel.clone(),
        },
        cfg,
        db,
        &mut |p| on(SetupEvent::Claude(p)),
    );
    finish_outcome(&mut outcome, result, db, repo.id, &verify_path);
    outcome
}

/// Fold a runner result into the outcome and the registry.
fn finish_outcome(
    outcome: &mut RepoOutcome,
    result: Result<RunReport>,
    db: &Db,
    id: i64,
    path: &Path,
) {
    match result {
        Ok(report) => {
            outcome.status = report.state.as_str().to_string();
            outcome.note = report.reason.clone();
            outcome.report = Some(report.report_path.clone());
            let fingerprint = (report.state == RunState::Completed)
                .then(|| repo_scan::fingerprint(path))
                .flatten();
            let _ = registry::update_setup(db.conn(), id, &outcome.status, fingerprint.as_deref());
            let _ = registry::update_git_facts(
                db.conn(),
                id,
                git::remote_url(path).ok().flatten().as_deref(),
                git::default_branch(path).ok().flatten().as_deref(),
            );
        }
        Err(e) => {
            outcome.status = "failed".to_string();
            outcome.note = e.to_string();
            let _ = registry::update_setup(db.conn(), id, "failed", None);
        }
    }
}

// ───────────────────────────── all repositories ─────────────────────────────

/// Prepare the repositories with the given ids (all registered ones when `ids` is `None`), one
/// after another. A cancelled run stops before the next repository and marks the rest skipped.
/// Fails early only when Claude itself is unusable (nothing is cloned in that case).
pub fn run_all(
    cfg: &Config,
    db: &Db,
    ids: Option<&[i64]>,
    cancel: Arc<AtomicBool>,
    on: &mut dyn FnMut(SetupEvent),
) -> Result<Vec<RepoOutcome>> {
    claude_runner::detect(cfg)?;
    let mut repos = registry::list_repositories(db.conn())?;
    repos.sort_by_key(|r| r.id);
    if let Some(ids) = ids {
        repos.retain(|r| ids.contains(&r.id));
    }
    if repos.is_empty() {
        return Err(WorkError::Precondition(
            "no repositories are registered (use `work repo add <path>` or `work repo scan <dir>`)"
                .to_string(),
        ));
    }
    let total = repos.len();
    let mut outcomes = Vec::new();
    for (i, repo) in repos.iter().enumerate() {
        on(SetupEvent::Repo {
            index: i + 1,
            total,
            name: repo.name.clone(),
        });
        let outcome = if cancel.load(Ordering::SeqCst) {
            RepoOutcome {
                id: repo.id,
                name: repo.name.clone(),
                path: PathBuf::from(&repo.path),
                status: "skipped".to_string(),
                note: "cancelled before this repository".to_string(),
                report: None,
                cloned: false,
            }
        } else {
            prepare_one(repo, cfg, db, &cancel, on)
        };
        on(SetupEvent::Finished(outcome.clone()));
        outcomes.push(outcome);
    }
    let _ = write_combined_report(&outcomes);
    Ok(outcomes)
}

/// The combined report text: one table row per repository.
pub fn combined_report(outcomes: &[RepoOutcome], when: &str) -> String {
    let mut out = format!("# Claude Project Setup — {when}\n\n| Repository | Status | Note | Report |\n|---|---|---|---|\n");
    for o in outcomes {
        let report = o
            .report
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "—".to_string());
        let note = o.note.replace('|', "/").replace('\n', " ");
        let clone = if o.cloned { " (cloned)" } else { "" };
        out.push_str(&format!(
            "| {}{clone} | {} | {note} | {report} |\n",
            o.name, o.status
        ));
    }
    let done = outcomes.iter().filter(|o| o.status == "completed").count();
    out.push_str(&format!(
        "\n{done} of {} repositories completed.\n",
        outcomes.len()
    ));
    out
}

/// Write the combined report to `~/.work/reports/setup-<UTC stamp>.md` (never overwriting).
fn write_combined_report(outcomes: &[RepoOutcome]) -> Result<PathBuf> {
    let dir = paths::reports_dir()?;
    fs::create_dir_all(&dir).map_err(io_err(format!("creating {}", dir.display())))?;
    let stamp = clock::now_string().replace([':', '-'], "");
    for n in 0..100 {
        let name = if n == 0 {
            format!("setup-{stamp}.md")
        } else {
            format!("setup-{stamp}-{n}.md")
        };
        let path = dir.join(name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => {
                paths::atomic_write(
                    &path,
                    combined_report(outcomes, &clock::now_string()).as_bytes(),
                )?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(io_err(format!("creating {}", path.display()))(e)),
        }
    }
    Err(WorkError::Failed(
        "could not find a free report name".to_string(),
    ))
}

// ───────────────────────────── explicit safe sync ─────────────────────────────

/// Synchronise one repository's dependencies (the explicit action offered when manifests or
/// lockfiles changed). Same guards as setup, minus the `environment.md` requirement.
pub fn sync_one(
    cfg: &Config,
    db: &Db,
    repo: &Repository,
    cancel: Arc<AtomicBool>,
    on: &mut dyn FnMut(Progress),
) -> Result<RunReport> {
    let path = PathBuf::from(&repo.path);
    if let Some(why) = existing_problem(&path) {
        return Err(WorkError::Precondition(why));
    }
    let head_before = git::head_commit(&path).ok().flatten();
    let env_before = env_snapshot(&path);
    let task = fill_template(
        SYNC_TEMPLATE,
        &[("REPO_NAME", &repo.name), ("REPO_PATH", &repo.path)],
    )?;
    let report = claude_runner::run(
        RunRequest {
            repo: RepoRef {
                id: Some(repo.id),
                name: repo.name.clone(),
                path: path.clone(),
            },
            kind: TaskKind::Sync,
            task,
            verify: Some(Box::new(move |root: &Path| {
                check_guards(root, head_before.as_deref(), &env_before, false)
            })),
            cancel,
        },
        cfg,
        db,
        on,
    )?;
    let fingerprint = (report.state == RunState::Completed)
        .then(|| repo_scan::fingerprint(&path))
        .flatten();
    registry::update_setup(
        db.conn(),
        repo.id,
        report.state.as_str(),
        fingerprint.as_deref(),
    )?;
    Ok(report)
}

// ───────────────────────────── command line ─────────────────────────────

/// Print a setup event for the plain terminal.
fn print_event(event: &SetupEvent) {
    match event {
        SetupEvent::Repo { index, total, name } => {
            ui::blank();
            ui::info(&format!("[{index}/{total}] {name}"));
        }
        SetupEvent::Cloning { name } => ui::info(&format!(
            "  {name} is missing locally; cloning from its registered remote"
        )),
        SetupEvent::Claude(p) => ui::print_progress(p.clone()),
        SetupEvent::Finished(o) => {
            let line = format!("{}: {} — {}", o.name, o.status, o.note);
            match o.status.as_str() {
                "completed" => ui::ok(&line),
                "failed" => ui::fail(&line),
                _ => ui::warn(&line),
            }
        }
    }
}

/// Handler for `work repo setup [id]`.
pub fn main(id: Option<i64>, yes: bool, cfg: &Config) -> Result<u8> {
    let mut prompter = StdinPrompter;
    run_cli(id, yes, cfg, &mut prompter)
}

/// `work repo setup` with an injectable prompter. Exit code: 0 all completed, 4 some did not, 1
/// none did, 130 interrupted.
pub fn run_cli(
    id: Option<i64>,
    yes: bool,
    cfg: &Config,
    prompter: &mut dyn Prompter,
) -> Result<u8> {
    ui::heading("project setup");
    let db = Db::open()?;
    let ids = id.map(|i| vec![i]);
    let count = match &ids {
        Some(v) => v.len(),
        None => registry::list_repositories(db.conn())?.len(),
    };
    ui::info(&format!(
        "Claude will inspect {count} repositor{} and prepare {} local development environment: it may install the",
        if count == 1 { "y" } else { "ies" },
        if count == 1 { "its" } else { "their" }
    ));
    ui::info("project's own dependencies and run checks, and it writes .work/environment.md. It never commits, pushes,");
    ui::info("installs system-wide, or overwrites .env files or databases. Missing repositories are cloned.");
    if !yes && !prompter.confirm("Continue?", false)? {
        return Err(WorkError::Cancelled);
    }
    claude_runner::reset_ctrl_c();
    let outcomes = run_all(
        cfg,
        &db,
        ids.as_deref(),
        claude_runner::ctrl_c_flag(),
        &mut |e| print_event(&e),
    )?;
    ui::blank();
    let done = outcomes.iter().filter(|o| o.status == "completed").count();
    ui::info(&format!(
        "{done} of {} repositories completed.",
        outcomes.len()
    ));
    Ok(exit_code(&outcomes))
}

/// Exit code for a set of outcomes.
pub fn exit_code(outcomes: &[RepoOutcome]) -> u8 {
    if outcomes.iter().any(|o| o.status == "interrupted") {
        130
    } else if outcomes.iter().all(|o| o.status == "completed") {
        0
    } else if outcomes.iter().any(|o| o.status == "completed") {
        4
    } else {
        1
    }
}

/// Handler for `work repo sync <id>`.
pub fn sync_main(id: i64, cfg: &Config) -> Result<u8> {
    ui::heading("dependency sync");
    let db = Db::open()?;
    let repo = registry::get_repository(db.conn(), id)?.ok_or_else(|| {
        WorkError::Invalid(format!("no repository with id {id} (see `work repo list`)"))
    })?;
    claude_runner::reset_ctrl_c();
    let report = sync_one(
        cfg,
        &db,
        &repo,
        claude_runner::ctrl_c_flag(),
        &mut ui::print_progress,
    )?;
    ui::print_run(&report);
    Ok(report.exit_code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(name: &str, status: &str) -> RepoOutcome {
        RepoOutcome {
            id: 1,
            name: name.to_string(),
            path: PathBuf::from("/r"),
            status: status.to_string(),
            note: "a | b".to_string(),
            report: None,
            cloned: false,
        }
    }

    #[test]
    fn exit_codes_follow_the_statuses() {
        assert_eq!(exit_code(&[outcome("a", "completed")]), 0);
        assert_eq!(
            exit_code(&[outcome("a", "completed"), outcome("b", "failed")]),
            4
        );
        assert_eq!(
            exit_code(&[outcome("a", "failed"), outcome("b", "skipped")]),
            1
        );
        assert_eq!(
            exit_code(&[outcome("a", "completed"), outcome("b", "interrupted")]),
            130
        );
    }

    #[test]
    fn the_combined_report_is_a_table_without_broken_cells() {
        let md = combined_report(
            &[outcome("api", "completed"), outcome("web", "failed")],
            "2026-12-10T00:00:00Z",
        );
        assert!(md.contains("| api | completed | a / b | — |"));
        assert!(md.contains("1 of 2 repositories completed."));
    }

    #[test]
    fn templates_have_only_known_placeholders() {
        for template in [SETUP_TEMPLATE, SYNC_TEMPLATE] {
            let filled =
                fill_template(template, &[("REPO_NAME", "demo"), ("REPO_PATH", "/x/demo")])
                    .unwrap();
            assert!(filled.contains("demo") && !filled.contains("{{"));
        }
    }

    #[test]
    fn the_setup_template_carries_the_safety_rules() {
        for needle in [
            "Do not install anything system-wide",
            "Never create or modify `.env` files that already exist",
            "Never invent values",
            "Do not commit, push",
            ".work/environment.md",
            "Missing configuration",
        ] {
            assert!(SETUP_TEMPLATE.contains(needle), "missing {needle}");
        }
    }

    #[test]
    fn guards_catch_env_changes_and_a_missing_environment_file() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        fs::write(repo.join(".env"), "A=1").unwrap();
        let before = env_snapshot(repo);
        assert_eq!(before.len(), 1);
        let ok = check_guards(repo, None, &before, false);
        assert!(ok.problems.is_empty(), "{:?}", ok.problems);
        fs::write(repo.join(".env"), "A=2").unwrap();
        let changed = check_guards(repo, None, &before, true);
        assert!(changed.problems.iter().any(|p| p.contains("was modified")));
        assert!(changed
            .problems
            .iter()
            .any(|p| p.contains("environment.md")));
        fs::remove_file(repo.join(".env")).unwrap();
        assert!(check_guards(repo, None, &before, false)
            .problems
            .iter()
            .any(|p| p.contains("was removed")));
        fs::create_dir_all(repo.join(".work")).unwrap();
        fs::write(repo.join(".work").join("environment.md"), "# env").unwrap();
        assert!(!check_guards(repo, None, &[], true)
            .problems
            .iter()
            .any(|p| p.contains("environment.md")));
    }
}
