//! The shared Claude runner against the `fake_claude` example: outcomes from structured facts,
//! persistent reports, the bilingual summary, database records, interruption and error handling.

mod common;

use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{config, env, git, repo_named};
use git_gud::commands::agent;
use git_gud::config::Config;
use git_gud::errors::WorkError;
use git_gud::services::claude_events::RunState;
use git_gud::services::claude_runner::{RepoRef, RunReport};
use git_gud::services::db::Db;
use git_gud::services::{history, registry};

/// Run an agent task whose first line selects the fake's scenario.
fn run_task(scenario: &str, extra: &str) -> (common::Repo, Db, Result<RunReport, WorkError>) {
    env();
    let repo = repo_named("demo");
    let db = Db::open_memory().unwrap();
    let r = RepoRef {
        id: None,
        name: "demo".into(),
        path: repo.path.clone(),
    };
    let task = format!("scenario: {scenario}\n{extra}");
    let out = agent::execute(
        task,
        r,
        &config(),
        &db,
        Arc::new(AtomicBool::new(false)),
        &mut |_| {},
    );
    (repo, db, out)
}

fn report_text(report: &RunReport) -> String {
    fs::read_to_string(&report.report_path).unwrap()
}

#[test]
fn a_successful_run_is_completed_recorded_and_reported_in_both_languages() {
    let (repo, db, out) = run_task("success", "do the thing");
    let report = out.unwrap();
    assert_eq!(report.state, RunState::Completed);
    assert_eq!(report.exit_code, 0);
    assert_eq!(report.model, "claude-fake-1");
    let md = report_text(&report);
    for needle in [
        "**Task type:** agent",
        "**Model:** claude-fake-1 (requested: sonnet)",
        "**Status:** completed",
        "## Result",
        "**EN**\n- Did the requested work.",
        "**AR**\n- تم تنفيذ العمل المطلوب.",
        "## Prompt",
        "do the thing",
        "## Output",
        "All done.",
        "Bash: git status",
        "## Errors\n\nNone.",
    ] {
        assert!(md.contains(needle), "missing {needle:?} in:\n{md}");
    }
    assert!(
        !md.contains("<work-summary>"),
        "the machine block is not repeated in the output"
    );
    assert!(report
        .report_path
        .starts_with(history::history_dir(&repo.path)));
    let row = registry::get_task(db.conn(), report.task_id)
        .unwrap()
        .unwrap();
    assert_eq!(row.status, "completed");
    assert_eq!(row.model.as_deref(), Some("claude-fake-1"));
    assert_eq!(
        row.report_path.as_deref(),
        Some(report.report_path.to_string_lossy().as_ref())
    );
    assert!(row.summary_en.unwrap().contains("Did the requested work"));
    assert!(row.summary_ar.unwrap().contains("تم"));
    assert!(row.finished_at.is_some());
}

#[test]
fn the_work_folder_never_shows_up_in_git_status() {
    let (repo, _db, out) = run_task("success", "x");
    out.unwrap();
    assert_eq!(git(&repo.path, &["status", "--porcelain"]), "");
    let exclude = fs::read_to_string(repo.path.join(".git/info/exclude")).unwrap();
    assert!(exclude.contains("/.work/"));
    assert!(
        !repo.path.join(".gitignore").exists(),
        "the user's .gitignore is not touched"
    );
}

#[test]
fn reports_are_unique_and_never_overwritten() {
    env();
    let repo = repo_named("demo");
    let db = Db::open_memory().unwrap();
    let mut paths = Vec::new();
    for _ in 0..3 {
        let r = RepoRef {
            id: None,
            name: "demo".into(),
            path: repo.path.clone(),
        };
        let rep = agent::execute(
            "scenario: success\nx".into(),
            r,
            &config(),
            &db,
            Arc::new(AtomicBool::new(false)),
            &mut |_| {},
        )
        .unwrap();
        paths.push(rep.report_path);
    }
    let names: Vec<_> = paths
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
        .collect();
    assert!(
        names[0].ends_with("-001.md")
            && names[1].ends_with("-002.md")
            && names[2].ends_with("-003.md"),
        "{names:?}"
    );
    let first = fs::read_to_string(&paths[0]).unwrap();
    assert!(
        first.contains("**Task ID:** 1"),
        "the first report still describes the first task"
    );
}

#[test]
fn the_task_text_reaches_claude_byte_for_byte_and_never_on_argv() {
    let (_repo, _db, out) = run_task("echo", "  keep   spacing\n\ttabs and `ticks` \"quotes\"  ");
    let md = report_text(&out.unwrap());
    assert!(
        md.contains("  keep   spacing\n\ttabs and `ticks` \"quotes\""),
        "{md}"
    );
    let (_repo, _db, argv) = run_task("argv", "SECRET-TASK-TEXT");
    let md = report_text(&argv.unwrap());
    assert!(!md
        .split("## Output")
        .nth(1)
        .unwrap()
        .split("## Errors")
        .next()
        .unwrap()
        .contains("SECRET-TASK-TEXT"));
}

#[test]
fn the_command_line_uses_the_configured_model_and_never_a_fallback() {
    let (_repo, _db, out) = run_task("argv", "x");
    let md = report_text(&out.unwrap());
    let argv = md.split("## Output").nth(1).unwrap();
    for needle in [
        "-p",
        "--model\nsonnet",
        "--effort\nlow",
        "--output-format\nstream-json",
        "--permission-mode\nacceptEdits",
        "--allowedTools",
        "--disallowedTools",
    ] {
        assert!(argv.contains(needle), "missing {needle:?}");
    }
    assert!(!argv.contains("fallback"));
    assert!(!argv.contains("dangerously"));
}

#[test]
fn a_missing_summary_block_triggers_a_second_call_over_the_saved_output_only() {
    let (_repo, _db, out) = run_task("nosummary", "x");
    let report = out.unwrap();
    assert_eq!(report.state, RunState::Completed);
    assert!(report.summary.is_valid());
    assert_eq!(report.summary.en[0], "Did the requested work.");
    assert!(report_text(&report).contains("second short Claude call"));
}

#[test]
fn when_no_summary_can_be_made_a_fixed_honest_one_is_used() {
    let (_repo, _db, out) = run_task("nosummary", "SUMMARY_BAD");
    let report = out.unwrap();
    assert_eq!(report.state, RunState::Completed);
    assert!(
        report.summary.en[0].contains("no usable summary"),
        "{:?}",
        report.summary
    );
    assert!(report.summary.is_valid());
    assert!(report
        .summary
        .ar
        .iter()
        .all(|b| b.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c))));
}

#[test]
fn refused_actions_make_the_run_incomplete_not_completed() {
    let (_repo, _db, out) = run_task("denial", "x");
    let report = out.unwrap();
    assert_eq!(report.state, RunState::Incomplete);
    assert_eq!(report.exit_code, 4);
    assert!(report.summary.en[0].starts_with("Open:"));
    assert!(report_text(&report).contains("## Refused actions\n\n- Bash: git push --force"));
}

#[test]
fn an_error_result_is_failed_and_its_summary_never_claims_success() {
    let (_repo, db, out) = run_task("error", "x");
    let report = out.unwrap();
    assert_eq!(report.state, RunState::Failed);
    assert_eq!(report.exit_code, 1);
    assert!(report.summary.en[0].starts_with("The task failed"));
    let md = report_text(&report);
    assert!(md.contains("**Status:** failed"));
    assert!(md.contains("boom: something broke"));
    assert_eq!(
        registry::get_task(db.conn(), report.task_id)
            .unwrap()
            .unwrap()
            .status,
        "failed"
    );
}

#[test]
fn exit_zero_without_a_result_is_a_failure() {
    let (_repo, _db, out) = run_task("noresult", "x");
    let report = out.unwrap();
    assert_eq!(report.state, RunState::Failed);
    assert!(report.reason.contains("without reporting a result"));
}

#[test]
fn a_cli_that_rejects_its_arguments_fails_visibly_with_its_stderr() {
    let (_repo, _db, out) = run_task("exit2", "x");
    let report = out.unwrap();
    assert_eq!(report.state, RunState::Failed);
    let md = report_text(&report);
    assert!(
        md.contains("code 2") && md.contains("unknown option"),
        "{md}"
    );
}

#[test]
fn interrupting_kills_claude_and_keeps_the_record() {
    env();
    let repo = repo_named("demo");
    let db = Db::open_memory().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1500));
        flag.store(true, Ordering::SeqCst);
    });
    let started = Instant::now();
    let r = RepoRef {
        id: None,
        name: "demo".into(),
        path: repo.path.clone(),
    };
    let report = agent::execute(
        "scenario: slow\nx".into(),
        r,
        &config(),
        &db,
        cancel,
        &mut |_| {},
    )
    .unwrap();
    canceller.join().unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "the 60 s sleep was cut short"
    );
    assert_eq!(report.state, RunState::Interrupted);
    assert_eq!(report.exit_code, 130);
    let md = report_text(&report);
    assert!(md.contains("**Status:** interrupted"));
    assert!(
        md.contains("Starting a long job."),
        "output before the interruption is kept"
    );
    assert_eq!(
        registry::get_task(db.conn(), report.task_id)
            .unwrap()
            .unwrap()
            .status,
        "interrupted"
    );
}

#[test]
fn secrets_never_reach_the_report_or_the_database() {
    let (_repo, db, out) = run_task(
        "success",
        "use DB_PASSWORD=hunter2hunter2 and ghp_abcdefghijklmnopqrstuvwxyz0123456789",
    );
    let report = out.unwrap();
    let md = report_text(&report);
    assert!(
        !md.contains("hunter2hunter2") && !md.contains("ghp_abcdefghijklmnopqrstuvwxyz0123456789")
    );
    let row = registry::get_task(db.conn(), report.task_id)
        .unwrap()
        .unwrap();
    assert!(!row.prompt.contains("hunter2hunter2"));
    assert!(row.prompt.contains("[REDACTED]"));
}

#[test]
fn a_missing_claude_fails_before_anything_is_created() {
    env();
    let repo = repo_named("demo");
    let db = Db::open_memory().unwrap();
    let mut cfg = Config::default();
    cfg.claude.executable = Some(
        env()
            .home
            .path()
            .join("nowhere")
            .join(format!("claude{}", std::env::consts::EXE_SUFFIX))
            .to_string_lossy()
            .to_string(),
    );
    let r = RepoRef {
        id: None,
        name: "demo".into(),
        path: repo.path.clone(),
    };
    let err = agent::execute(
        "x".into(),
        r,
        &cfg,
        &db,
        Arc::new(AtomicBool::new(false)),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(matches!(err, WorkError::MissingTool(_)), "{err}");
    assert!(!repo.path.join(".work").exists());
    assert_eq!(registry::list_tasks(db.conn(), None, 10).unwrap().len(), 0);
}

#[test]
fn a_missing_repository_folder_is_refused_cleanly() {
    env();
    let db = Db::open_memory().unwrap();
    let r = RepoRef {
        id: None,
        name: "gone".into(),
        path: env().home.path().join("does-not-exist"),
    };
    let err = agent::execute(
        "x".into(),
        r,
        &config(),
        &db,
        Arc::new(AtomicBool::new(false)),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(matches!(err, WorkError::Precondition(_)));
}

#[test]
fn tasks_of_a_registered_repository_survive_removing_its_registration() {
    env();
    let repo = repo_named("demo");
    let db = Db::open_memory().unwrap();
    let registered = git_gud::repo::register(&db, &repo.path, None, None, None).unwrap();
    let r = RepoRef {
        id: Some(registered.id),
        name: registered.name.clone(),
        path: repo.path.clone(),
    };
    let report = agent::execute(
        "scenario: success\nx".into(),
        r,
        &config(),
        &db,
        Arc::new(AtomicBool::new(false)),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(registry::count_tasks(db.conn(), registered.id).unwrap(), 1);
    registry::remove_repository(db.conn(), registered.id).unwrap();
    assert!(
        repo.path.join(".work").is_dir(),
        "the repository's .work folder stays"
    );
    assert!(report.report_path.is_file());
    let kept = registry::get_task(db.conn(), report.task_id)
        .unwrap()
        .unwrap();
    assert_eq!(kept.repository_id, None);
}
