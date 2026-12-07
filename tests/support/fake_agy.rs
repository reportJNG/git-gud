//! Test-only stand-in for Agy (a Cargo *example*: built for tests, never installed or released).
//!
//! It speaks just enough of Agy's stream-json protocol to exercise WORK's runner without the real
//! Agy: it checks it was started with exactly the documented arguments, reads the single `user`
//! event from stdin, and then behaves according to the first line of the task text:
//!
//!   success   init, streamed text, `result` SUCCESS (the response says whether the global
//!             pre-prompt came first)
//!   echo      like success, but the response is everything after the first line of the task
//!             (to check the task arrives byte-for-byte)
//!   denial    a tool step refused by "permissions", plus a stderr notice, then `result` SUCCESS
//!   error     `result` ERROR, exit 1
//!   noresult  init, then exit 0 without a result
//!   early     "unknown flag" on stderr and exit 2, before any event
//!   flood     2000 streamed text events
//!   rebase    (chosen when the task is the `work rebase` template) really runs `git rebase` and the
//!             pinned `--force-with-lease` push; a file `.fake-agy-skip` in the repository makes it
//!             do nothing while still reporting success
//!
//! Exit codes outside the scenarios: 64 = unexpected command-line arguments, 65 = stdin was not a
//! single valid `user` event, 66 = unknown scenario. The expected arguments mirror what
//! `services::agy_runner` passes to the real Agy; if the runner's flags change, update
//! `EXPECTED_ARGS` here. Used by `tests/runner.rs` and `tests/rebase.rs` through the
//! `fake_agy` example target declared in `Cargo.toml`.

use std::io::{Read, Write};
use std::process::Command;

use serde_json::{json, Value};

/// The first line of the rebase task template; selects the `rebase` scenario.
const REBASE_TASK_START: &str = "You are updating an existing pull request branch";

/// The arguments the runner must pass, in order, followed by exactly one more (the `--add-dir`
/// folder). Anything else is rejected with exit code 64.
const EXPECTED_ARGS: [&str; 6] = [
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--disable-slash-commands",
    "--add-dir",
];

/// First line of the global pre-prompt; the `success` scenario reports whether it came first.
const PRE_PROMPT_START: &str = "You are executing a task submitted through WORK CLI.";

/// Print one JSON event as a line on stdout and flush immediately (the runner reads line by line).
fn emit(value: Value) {
    println!("{value}");
    let _ = std::io::stdout().flush();
}

/// Emit the `init` event that opens every normal session.
fn init() {
    let cwd = std::env::current_dir()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    emit(json!({
        "event": "init",
        "conversation_id": "fake-1",
        "init": { "cwd": cwd, "tools": [], "permission_mode": "request-review" }
    }));
}

/// Emit a streamed `agent_response` text fragment for step `index`.
fn delta(index: i64, text: &str) {
    emit(json!({
        "event": "step_update",
        "step_update": {
            "step_index": index,
            "state": "ACTIVE",
            "step_type": "agent_response",
            "text_delta": text
        }
    }));
}

/// Emit the final `result` event with a status (`SUCCESS` / `ERROR`) and optional response or error.
fn result(status: &str, response: Option<&str>, error: Option<&str>) {
    let mut payload = json!({ "status": status, "duration_seconds": 0.1 });
    if let Some(r) = response {
        payload["response"] = json!(r);
    }
    if let Some(e) = error {
        payload["error"] = json!(e);
    }
    emit(json!({ "event": "result", "result": payload }));
}

/// The text between the `=====BEGIN-WORK-TASK-…` and `=====END-WORK-TASK-…` marker lines.
fn extract_task(content: &str) -> Option<String> {
    let lines: Vec<&str> = content.split('\n').collect();
    let begin = lines
        .iter()
        .position(|l| l.starts_with("=====BEGIN-WORK-TASK-"))?;
    let end = lines
        .iter()
        .rposition(|l| l.starts_with("=====END-WORK-TASK-"))?;
    if end <= begin {
        return None;
    }
    Some(lines[begin + 1..end].join("\n"))
}

/// Run `git` in the current directory; `Err` carries Git's stderr.
fn git_ok(args: &[&str]) -> Result<(), String> {
    let out = Command::new("git")
        .args(args)
        .output()
        .map_err(|e| format!("could not start git: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// First whitespace-separated word of `text` (empty if none).
fn first_token(text: &str) -> &str {
    text.split_whitespace().next().unwrap_or("")
}

/// Behaves like a careful Agy given the rebase task: reads the facts from the filled template, then
/// really runs `git rebase` and the pinned `--force-with-lease` push in the current directory. If a
/// file named `.fake-agy-skip` exists it does nothing (and still reports success), so tests can
/// check that WORK does not believe a success that the repository contradicts.
fn fake_rebase(task: &str) -> Result<String, String> {
    if std::path::Path::new(".fake-agy-skip").exists() {
        return Ok("fake agy: skipped the rebase on purpose".to_string());
    }
    let field = |prefix: &str| -> Result<String, String> {
        task.lines()
            .find_map(|l| l.strip_prefix(prefix))
            .map(str::to_string)
            .ok_or_else(|| format!("the task has no line starting with {prefix:?}"))
    };
    let base = field("- Base branch: ")?;
    let base = first_token(&base).to_string();
    let feature = field("- Feature branch: ")?;
    let feature = first_token(&feature).to_string();
    let push_line = field("- Push target: ")?;
    let target = first_token(&push_line).to_string();
    let sha = push_line
        .split("pointed at ")
        .nth(1)
        .map(first_token)
        .unwrap_or("")
        .to_string();
    let (remote, upstream_branch) = target
        .split_once('/')
        .ok_or_else(|| format!("unexpected push target {target:?}"))?;

    git_ok(&["rebase", &base])?;
    let lease = format!("--force-with-lease=refs/heads/{upstream_branch}:{sha}");
    let refspec = format!("{feature}:{upstream_branch}");
    git_ok(&["push", &lease, remote, &refspec])?;
    Ok("rebased and pushed (fake)".to_string())
}

/// Validate the arguments, read the one `user` event, pick the scenario from the task's first
/// line (or `rebase` for the rebase template) and play it.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args_ok = args.len() == EXPECTED_ARGS.len() + 1
        && args.iter().zip(EXPECTED_ARGS.iter()).all(|(a, b)| a == b);
    if !args_ok {
        eprintln!("fake agy: unexpected arguments: {args:?}");
        std::process::exit(64);
    }

    let mut input = String::new();
    if std::io::stdin().read_to_string(&mut input).is_err() {
        eprintln!("fake agy: could not read stdin");
        std::process::exit(65);
    }
    let first_line = input.lines().next().unwrap_or("");
    let event: Value = match serde_json::from_str(first_line) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("fake agy: stdin is not a JSON line: {e}");
            std::process::exit(65);
        }
    };
    if event["event"].as_str() != Some("user") {
        eprintln!("fake agy: expected a user event");
        std::process::exit(65);
    }
    let content = event["message"]["content"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let pre_prompt_first = content.starts_with(PRE_PROMPT_START);
    let task = extract_task(&content).unwrap_or_default();
    let scenario = if task.starts_with(REBASE_TASK_START) {
        "rebase".to_string()
    } else {
        task.lines().next().unwrap_or("").trim().to_string()
    };

    match scenario.as_str() {
        "rebase" => {
            init();
            match fake_rebase(&task) {
                Ok(summary) => {
                    delta(0, &summary);
                    result("SUCCESS", Some(&summary), None);
                }
                Err(why) => {
                    result("ERROR", None, Some(&why));
                    std::process::exit(1);
                }
            }
        }
        "success" => {
            init();
            delta(0, "working");
            delta(0, " on it");
            let response = format!("fake response (pre-prompt first: {pre_prompt_first})");
            result("SUCCESS", Some(&response), None);
        }
        "echo" => {
            init();
            let payload = task.split_once('\n').map(|(_, rest)| rest).unwrap_or("");
            delta(0, "echoing");
            result("SUCCESS", Some(payload), None);
        }
        "denial" => {
            init();
            emit(json!({
                "event": "step_update",
                "step_update": {
                    "step_index": 1,
                    "state": "DONE",
                    "step_type": "tool",
                    "tool_name": "RunCommand",
                    "tool_info": {
                        "name": "RunCommand",
                        "error": { "type": "permission_denied", "message": "command(git push) was denied by permissions" }
                    }
                }
            }));
            eprintln!("jetski: no output produced - a tool required the \"command\" permission that headless mode cannot prompt for, so it was auto-denied.");
            result("SUCCESS", Some("I could not run the command."), None);
        }
        "error" => {
            init();
            result("ERROR", None, Some("boom"));
            std::process::exit(1);
        }
        "noresult" => {
            init();
        }
        "early" => {
            eprintln!("unknown flag: --input-format");
            std::process::exit(2);
        }
        "flood" => {
            init();
            for _ in 0..2000 {
                delta(0, "x");
            }
            result("SUCCESS", Some(&"x".repeat(2000)), None);
        }
        other => {
            eprintln!("fake agy: unknown scenario {other:?}");
            std::process::exit(66);
        }
    }
}
