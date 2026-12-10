//! The TUI's background jobs end to end (without a terminal): the same service functions as the
//! command line, driven through `tui::jobs::spawn`, with the fake Claude and real Git repositories.
//! Jobs open the database at `WORK_HOME`, so these tests register their repositories there.

mod common;

use std::fs;
use std::time::Duration;

use common::{config, env, git, repo_named, Fixture};
use git_gud::services::db::Db;
use git_gud::services::registry::{self, Roots};
use git_gud::services::task_workspaces as tw;
use git_gud::services::workspace_store as store;
use git_gud::tui::app::JobSpec;
use git_gud::tui::jobs::{self, JobContext, JobMsg, Outcome};

/// Run a job to completion; returns the progress lines and the final outcome.
fn finish(spec: JobSpec, ctx: JobContext) -> (Vec<String>, Outcome) {
    let job = jobs::spawn(spec, ctx);
    let mut lines = Vec::new();
    loop {
        match job
            .rx
            .recv_timeout(Duration::from_secs(120))
            .expect("the job reports back")
        {
            JobMsg::Line(l) => lines.push(l),
            JobMsg::Done(o) => return (lines, o),
        }
    }
}

fn context(repo: Option<registry::Repository>, roots: Roots) -> JobContext {
    JobContext {
        cfg: config(),
        repo,
        roots,
    }
}

#[test]
fn an_agent_job_streams_progress_and_leaves_a_report_and_a_database_row() {
    let _serial = serial();
    env();
    let db = Db::open().unwrap();
    let repo = repo_named("tui-agent");
    let registered = git_gud::repo::register(&db, &repo.path, None, Some("tui"), None).unwrap();
    let (lines, outcome) = finish(
        JobSpec::Agent {
            prompt: "scenario: success\nwork".into(),
        },
        context(Some(registered.clone()), Roots::defaults()),
    );
    assert!(outcome.ok, "{outcome:?}");
    assert!(lines.iter().any(|l| l.contains("Task #")), "{lines:?}");
    assert!(lines
        .iter()
        .any(|l| l.contains("model in use: claude-fake-1")));
    assert!(lines.iter().any(|l| l.contains("Bash: git status")));
    let report = outcome.report.expect("a report path to open with O");
    assert!(report.is_file());
    assert!(report
        .to_string_lossy()
        .replace('\\', "/")
        .contains(".work/history/"));
    let tasks = registry::list_tasks(db.conn(), Some(registered.id), 10).unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].status, "completed");
}

#[test]
fn a_failed_agent_job_is_reported_as_not_ok() {
    let _serial = serial();
    env();
    let db = Db::open().unwrap();
    let repo = repo_named("tui-fail");
    let registered = git_gud::repo::register(&db, &repo.path, None, None, None).unwrap();
    let (_, outcome) = finish(
        JobSpec::Agent {
            prompt: "scenario: error\nx".into(),
        },
        context(Some(registered), Roots::defaults()),
    );
    assert!(!outcome.ok);
    assert!(
        outcome
            .lines
            .iter()
            .any(|l| l.contains("exited with code 1")),
        "{:?}",
        outcome.lines
    );
    assert!(outcome.report.is_some(), "even a failed task has a report");
}

#[test]
fn the_startup_job_clones_updates_and_summarises_without_demanding_attention() {
    let _serial = serial();
    env();
    let fx = Fixture::new();
    // the job uses the WORK_HOME database, so register there with the fixture's repository
    let db = Db::open().unwrap();
    let pre = fx.project("tui-startup", Some("tui"));
    let registered = git_gud::repo::register(
        &db,
        &fx.roots.main_dir.join("tui-startup"),
        None,
        Some("tui"),
        None,
    )
    .unwrap();
    let _ = pre;
    fx.advance_remote("tui-startup", "new.txt");
    let (_, outcome) = finish(JobSpec::Startup, context(None, fx.roots.clone()));
    // the shared test database may hold repositories of other tests; only this one is asserted
    assert!(
        outcome
            .lines
            .iter()
            .any(|l| l.contains("tui-startup: fast-forwarded by 1")),
        "{:?}",
        outcome.lines
    );
    assert!(
        outcome.note.as_deref().unwrap().contains("updated"),
        "{:?}",
        outcome.note
    );
    assert!(fx
        .roots
        .main_dir
        .join("tui-startup")
        .join("new.txt")
        .is_file());
    let _ = registered;
}

#[test]
fn the_create_job_makes_the_workspace_and_a_second_identical_one_is_refused() {
    let _serial = serial();
    env();
    let fx = Fixture::new();
    let db = Db::open().unwrap();
    fx.project("tui-ws-api", Some("twa"));
    let registered = git_gud::repo::register(
        &db,
        &fx.roots.main_dir.join("tui-ws-api"),
        None,
        Some("twa"),
        None,
    )
    .unwrap();
    let ids = vec![registered.id];
    let (lines, outcome) = finish(
        JobSpec::CreateWorkspace {
            name: "twa-9".into(),
            ids: ids.clone(),
            init_missing: false,
        },
        context(None, fx.roots.clone()),
    );
    assert!(outcome.ok, "{outcome:?}");
    assert!(lines.iter().any(|l| l.contains("creating worktree")));
    let wt = fx.roots.working_dir.join("twa-9").join("tui-ws-api");
    assert_eq!(git(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]), "twa-9");
    let (_, again) = finish(
        JobSpec::CreateWorkspace {
            name: "twa-9".into(),
            ids,
            init_missing: false,
        },
        context(None, fx.roots.clone()),
    );
    assert!(!again.ok);
    assert!(again.lines.join(" ").contains("already exists"));
    assert!(
        wt.join("README.md").is_file(),
        "the first workspace is untouched"
    );
}

#[test]
fn rename_and_remove_jobs_use_the_same_plans_as_the_command_line() {
    let _serial = serial();
    env();
    let fx = Fixture::new();
    let db = Db::open().unwrap();
    fx.project("tui-ws-two", Some("twb"));
    let registered = git_gud::repo::register(
        &db,
        &fx.roots.main_dir.join("tui-ws-two"),
        None,
        Some("twb"),
        None,
    )
    .unwrap();
    let plan = tw::plan_create(&db, &fx.roots, "twb-1", &[registered.id]).unwrap();
    let created = tw::create(
        &db,
        &plan,
        &std::sync::atomic::AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap();

    let rename = tw::plan_rename(&db, &fx.roots, created.workspace_id, "twb-2").unwrap();
    let (_, outcome) = finish(
        JobSpec::RenameWorkspace(rename),
        context(None, fx.roots.clone()),
    );
    assert!(outcome.ok, "{outcome:?}");
    assert!(fx
        .roots
        .working_dir
        .join("twb-2")
        .join("tui-ws-two")
        .is_dir());

    let remove = tw::plan_remove(&db, created.workspace_id).unwrap();
    let (_, outcome) = finish(
        JobSpec::RemoveWorkspace(remove),
        context(None, fx.roots.clone()),
    );
    assert!(outcome.ok, "{outcome:?}");
    assert!(!fx.roots.working_dir.join("twb-2").exists());
    assert!(store::get_workspace(db.conn(), created.workspace_id)
        .unwrap()
        .is_none());
    let _ = fs::metadata(&fx.roots.main_dir);
}

/// The jobs share one database (`WORK_HOME`) and the startup job walks every registered
/// repository, so these tests run one at a time.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}
