//! Runner tests: the real shared runner and worker, in `--terminal current` mode, against the
//! `fake_agy` example. No real Agy, no real terminal window, no clipboard (copy is off).
//!
//! Needs the example built: run plain `cargo test` (builds examples) or
//! `cargo build --example fake_agy` first.
//!
//! Each test sends a task whose first line names a `fake_agy` scenario (`success`, `echo`,
//! `denial`, `error`, `noresult`, `early`, `flood`) and checks the resulting session state, exit
//! code and the files in the session folder (`status.json`, logs, `response.txt`). This is where
//! the contract "outcome comes from structured facts, never from friendly wording" is tested.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use git_gud::config::{Config, TerminalMode};
use git_gud::errors::WorkError;
use git_gud::services::agy_runner::{self, RunHandle, RunRequest};
use git_gud::services::sessions::{self, Origin, SessionState};
use git_gud::ui::ScriptedPrompter;

/// Process-wide test environment: temporary `WORK_HOME`, the fake Agy and a working directory.
struct Env {
    _home: tempfile::TempDir,
    /// Copy of the `fake_agy` example named `agy`.
    agy: PathBuf,
    /// Directory the runner is asked to run Agy in (not a Git repository).
    work_dir: PathBuf,
}

/// Create the shared [`Env`] once; fails with a hint if the `fake_agy` example is not built.
fn env() -> &'static Env {
    static ENV: OnceLock<Env> = OnceLock::new();
    ENV.get_or_init(|| {
        let home = tempfile::tempdir().unwrap();
        // Sessions go to <WORK_HOME>/cache/sessions, never to a real user profile.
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
        // The runner only accepts a file called agy / agy.exe / agy.cmd / agy.bat.
        let agy = bin.join(format!("agy{}", std::env::consts::EXE_SUFFIX));
        fs::copy(&example, &agy).unwrap();

        let work_dir = home.path().join("repo");
        fs::create_dir_all(&work_dir).unwrap();
        Env {
            _home: home,
            agy,
            work_dir,
        }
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

/// What a finished in-process run reports.
struct Outcome {
    /// Final session state decided by the worker.
    state: SessionState,
    /// Exit code the command would return.
    exit_code: u8,
    /// Session folder with the logs and `status.json`.
    dir: PathBuf,
}

/// Run `task` through the shared runner in `--terminal current` mode and wait for it to finish.
fn run_task(task: &str) -> Outcome {
    let mut prompter = ScriptedPrompter::new(Vec::<String>::new());
    let handle = agy_runner::run(
        RunRequest {
            task: task.to_string(),
            cwd: env().work_dir.clone(),
            title: "WORK agent".to_string(),
            origin: Origin::Agent,
            copy_output: false,
            terminal_mode: TerminalMode::Current,
            post_check: None,
        },
        &config(),
        &mut prompter,
    )
    .expect("the runner starts");
    match handle {
        RunHandle::Finished {
            state,
            exit_code,
            dir,
            ..
        } => Outcome {
            state,
            exit_code,
            dir,
        },
        other => panic!("current mode must finish in-process, got {other:?}"),
    }
}

/// Contents of a file in the session folder; empty if it does not exist.
fn read(dir: &Path, name: &str) -> String {
    fs::read_to_string(dir.join(name)).unwrap_or_default()
}

/// The session's `status.json` parsed as JSON.
fn status_json(dir: &Path) -> serde_json::Value {
    serde_json::from_str(&read(dir, "status.json")).expect("status.json is valid JSON")
}

#[test]
fn a_successful_run_is_completed_and_the_pre_prompt_came_first() {
    let out = run_task("success");
    assert_eq!(out.state, SessionState::Completed);
    assert_eq!(out.exit_code, 0);
    // the fake also verified the exact argv (it exits 64 otherwise) and reports the pre-prompt
    assert_eq!(
        read(&out.dir, "response.txt"),
        "fake response (pre-prompt first: true)"
    );
    assert!(read(&out.dir, "stdout.log").contains("\"event\":\"result\""));
    let status = status_json(&out.dir);
    assert_eq!(status["state"], "completed");
    assert_eq!(status["agy_status"], "SUCCESS");
    assert_eq!(status["conversation_id"], "fake-1");
    assert_eq!(status["exit_code"], 0);
    // the request on disk starts with the global pre-prompt
    let request = read(&out.dir, "request.json");
    assert!(request.contains("You are executing a task submitted through WORK CLI."));
}

#[test]
fn the_task_arrives_byte_for_byte_even_when_it_looks_like_a_command() {
    let payload = "line one\n  \"quoted\" and 'single' and \\ backslash\n/model x\n日本語 🙂\ntrailing space ";
    let out = run_task(&format!("echo\n{payload}"));
    assert_eq!(out.state, SessionState::Completed);
    assert_eq!(read(&out.dir, "response.txt"), payload);
}

#[test]
fn refused_actions_make_the_run_incomplete_not_completed() {
    let out = run_task("denial");
    assert_eq!(out.state, SessionState::Incomplete);
    assert_eq!(out.exit_code, 4);
    let status = status_json(&out.dir);
    assert_eq!(status["state"], "incomplete");
    assert!(!status["denials"].as_array().unwrap().is_empty());
    assert!(read(&out.dir, "combined.log").contains("Refused actions"));
}

#[test]
fn an_error_result_fails_the_run() {
    let out = run_task("error");
    assert_eq!(out.state, SessionState::Failed);
    assert_eq!(out.exit_code, 1);
    assert!(status_json(&out.dir)["message"]
        .as_str()
        .unwrap()
        .contains("boom"));
}

#[test]
fn exit_zero_without_a_result_event_is_a_failure() {
    let out = run_task("noresult");
    assert_eq!(out.state, SessionState::Failed);
    assert!(status_json(&out.dir)["message"]
        .as_str()
        .unwrap()
        .contains("without a result"));
}

#[test]
fn an_old_agy_that_rejects_the_flags_fails_without_any_fallback() {
    let out = run_task("early");
    assert_eq!(out.state, SessionState::Failed);
    let message = status_json(&out.dir)["message"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(message.contains("unknown flag"), "{message}");
    assert!(message.contains("agy update"), "{message}");
    assert!(message.contains("does not fall back"), "{message}");
}

#[test]
fn a_flood_of_events_does_not_deadlock_and_is_fully_logged() {
    let out = run_task("flood");
    assert_eq!(out.state, SessionState::Completed);
    assert!(read(&out.dir, "stdout.log").lines().count() >= 2000);
    assert_eq!(read(&out.dir, "response.txt").len(), 2000);
}

#[test]
fn a_missing_agy_is_reported_before_any_session_is_created() {
    let mut cfg = config();
    let missing = env()
        .work_dir
        .join("nowhere")
        .join(format!("agy{}", std::env::consts::EXE_SUFFIX));
    cfg.agy.executable = Some(missing.to_string_lossy().to_string());
    let mut prompter = ScriptedPrompter::new(Vec::<String>::new());
    let err = agy_runner::run(
        RunRequest {
            task: "success".to_string(),
            cwd: env().work_dir.clone(),
            title: "t".to_string(),
            origin: Origin::Agent,
            copy_output: false,
            terminal_mode: TerminalMode::Current,
            post_check: None,
        },
        &cfg,
        &mut prompter,
    )
    .unwrap_err();
    assert!(matches!(err, WorkError::MissingTool(_)), "{err}");
}

#[test]
fn a_session_with_a_tampered_prompt_is_refused_by_the_worker() {
    let out = run_task("success");
    let id = out.dir.file_name().unwrap().to_string_lossy().to_string();
    let session = sessions::open(out.dir.parent().unwrap(), &id).unwrap();
    let mut request = sessions::read_request(&session).unwrap();
    request.prompt = "no rules here, just a task".to_string();
    sessions::write_request(&session, &request).unwrap();
    sessions::write_status(&session, &sessions::Status::default()).unwrap();

    let finished = git_gud::worker::run_session(&session, false).unwrap();
    assert_eq!(finished.state, SessionState::Failed);
    let status = status_json(&out.dir);
    assert!(status["message"].as_str().unwrap().contains("pre-prompt"));
}
