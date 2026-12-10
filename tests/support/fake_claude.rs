//! Test-only stand-in for the Claude Code CLI (a Cargo *example*: built for tests, never installed
//! or released).
//!
//! It answers the probes WORK makes (`--version`, `--help`, `auth status`) and, for a task run
//! (`-p ... --output-format stream-json`), reads the prompt from stdin and behaves according to the
//! `scenario:` line inside the task text (the text between the `BEGIN-WORK-TASK` markers):
//!
//! | scenario | behaviour |
//! |---|---|
//! | `success` | init, text, a tool use, `result` success with a valid `<work-summary>` block |
//! | `nosummary` | like success but without the block; the follow-up summarising call (recognised by `=== OUTPUT ===` in its prompt) answers with a valid block unless the output contains `SUMMARY_BAD` |
//! | `denial` | success, but the result lists a refused action |
//! | `error` | `result` with `is_error`, exit 1 |
//! | `noresult` | init, then exit 0 without a result |
//! | `exit2` | "unknown flag" on stderr, exit 2 before any event |
//! | `slow` | init, one text event, then sleeps until killed |
//! | `echo` | the answer is the task text after the scenario line (byte-for-byte check) |
//! | `argv` | the answer is the argument list, one per line |
//! | `setup` | writes `.work/environment.md` in the working directory, then succeeds |
//! | `setup-commit` | like `setup`, but also makes a Git commit (a guard violation) |
//! | `setup-env` | like `setup`, but overwrites `.env` (a guard violation) |
//! | `setup-noenv` | succeeds without writing `environment.md` (a guard violation) |
//! | `rebase` | (task is the rebase template) runs the real `git rebase` and the pinned `--force-with-lease` push; a file `.fake-claude-skip` in the repository makes it do nothing while still reporting success |
//!
//! Exit code 66 = unknown scenario. Used by `tests/claude.rs`, `tests/rebase.rs`, `tests/setup.rs`.

use std::io::{Read, Write};
use std::process::Command;

use serde_json::{json, Value};

const BLOCK: &str = "<work-summary>\nEN:\n- Did the requested work.\n- Added regression tests.\nAR:\n- تم تنفيذ العمل المطلوب.\n- إضافة اختبارات لمنع تكرار المشكلة.\n</work-summary>";

fn emit(value: Value) {
    println!("{value}");
    let _ = std::io::stdout().flush();
}

fn init() {
    emit(
        json!({"type":"system","subtype":"init","session_id":"fake-session","model":"claude-fake-1","permissionMode":"acceptEdits","tools":["Bash"]}),
    );
}

fn assistant(text: &str) {
    emit(json!({"type":"assistant","message":{"content":[{"type":"text","text":text}]}}));
}

fn tool(name: &str, input: Value) {
    emit(
        json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":name,"input":input}]}}),
    );
}

fn result(text: &str, is_error: bool, denials: Value) {
    emit(json!({
        "type":"result",
        "subtype": if is_error { "error_during_execution" } else { "success" },
        "is_error": is_error,
        "result": text,
        "num_turns": 2,
        "total_cost_usd": 0.01,
        "permission_denials": denials,
        "terminal_reason": "completed"
    }));
}

fn git(args: &[&str]) -> bool {
    Command::new("git")
        .args(args)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// The value after `- <label>: ` in the rebase template.
fn fact(task: &str, label: &str) -> String {
    task.lines()
        .find_map(|l| {
            l.trim_start_matches("- ")
                .strip_prefix(&format!("{label}: "))
        })
        .unwrap_or("")
        .trim()
        .to_string()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version") {
        println!("9.9.9 (Claude Code, fake)");
        return;
    }
    if args.iter().any(|a| a == "--help") {
        println!("Usage: claude [options]\n  -p, --print\n  --model <model>\n  --effort <level>\n  --output-format <format>\n  --verbose\n  --strict-mcp-config\n  --disable-slash-commands\n  --no-session-persistence\n  --permission-mode <mode>\n  --permission-prompts <target>\n  --allowedTools, --allowed-tools <tools...>\n  --disallowedTools, --disallowed-tools <tools...>\n  --tools <tools...>");
        return;
    }
    if args.first().map(String::as_str) == Some("auth") {
        println!("{{\"loggedIn\": true, \"authMethod\": \"fake\"}}");
        return;
    }

    let mut prompt = String::new();
    let _ = std::io::stdin().read_to_string(&mut prompt);

    // the follow-up summarising call
    if prompt.contains("=== OUTPUT ===") {
        init();
        if prompt.contains("SUMMARY_BAD") {
            result("no block here", false, json!([]));
        } else {
            result(&format!("{BLOCK}\n"), false, json!([]));
        }
        return;
    }

    let begin = prompt
        .find("=====BEGIN-WORK-TASK-")
        .map(|i| &prompt[i..])
        .unwrap_or("");
    let task = begin.split_once('\n').map(|(_, rest)| rest).unwrap_or("");
    let task = task.split("\n=====END-WORK-TASK-").next().unwrap_or("");
    // Setup and sync tasks carry no `scenario:` line; the repository name ('setup-env', ...) selects.
    let repo_name = ["Prepare this repository (", "of this repository ("]
        .iter()
        .find_map(|p| task.split(p).nth(1))
        .map(|r| r.split(',').next().unwrap_or("").to_string());
    let scenario = if task.starts_with("You are updating an existing pull request branch") {
        "rebase".to_string()
    } else if let Some(name) = repo_name.filter(|n| n.starts_with("setup")) {
        name
    } else if task.contains("dependency manifests or lockfiles") {
        "success".to_string()
    } else {
        task.lines()
            .find_map(|l| {
                l.trim()
                    .strip_prefix("scenario:")
                    .map(|s| s.trim().to_string())
            })
            .unwrap_or_else(|| "success".to_string())
    };
    let cwd = std::env::current_dir().unwrap_or_default();

    match scenario.as_str() {
        "success" => {
            init();
            assistant("Looking at the repository.");
            tool("Bash", json!({"command": "git status"}));
            result(&format!("All done.\n\n{BLOCK}"), false, json!([]));
        }
        "nosummary" => {
            init();
            assistant("Working.");
            let extra = if task.contains("SUMMARY_BAD") {
                " SUMMARY_BAD"
            } else {
                ""
            };
            result(
                &format!("I finished the task and ran the tests.{extra}"),
                false,
                json!([]),
            );
        }
        "denial" => {
            init();
            result(
                &format!("Mostly done.\n\n{BLOCK}"),
                false,
                json!([{"tool_name":"Bash","tool_use_id":"x","tool_input":{"command":"git push --force"}}]),
            );
        }
        "error" => {
            init();
            result("boom: something broke\nmore detail", true, json!([]));
            std::process::exit(1);
        }
        "noresult" => init(),
        "setup-error" => {
            init();
            result("setup blew up", true, json!([]));
            std::process::exit(1);
        }
        "exit2" => {
            eprintln!("error: unknown option '--bogus'");
            std::process::exit(2);
        }
        "slow" => {
            init();
            assistant("Starting a long job.");
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
        "echo" => {
            init();
            let body = task.split_once('\n').map(|(_, r)| r).unwrap_or("");
            result(&format!("{body}\n\n{BLOCK}"), false, json!([]));
        }
        "argv" => {
            init();
            result(&format!("{}\n\n{BLOCK}", args.join("\n")), false, json!([]));
        }
        s if s.starts_with("setup") && s != "setup-error" => {
            init();
            if s != "setup-noenv" {
                let dir = cwd.join(".work");
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(
                    dir.join("environment.md"),
                    "# Environment\n\nRequired runtime: test\n",
                );
            }
            if s == "setup-commit" {
                let _ = std::fs::write(cwd.join("generated.txt"), "x");
                git(&["add", "generated.txt"]);
                git(&[
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "commit",
                    "-q",
                    "-m",
                    "oops",
                ]);
            }
            if s == "setup-env" {
                let _ = std::fs::write(cwd.join(".env"), "CHANGED=1");
            }
            result(
                &format!("Environment prepared.\n\n{BLOCK}"),
                false,
                json!([]),
            );
        }
        "rebase" => {
            init();
            if cwd.join(".fake-claude-skip").exists() {
                result(
                    &format!("Rebased and pushed (claimed).\n\n{BLOCK}"),
                    false,
                    json!([]),
                );
                return;
            }
            let branch = fact(task, "Feature branch");
            let branch = branch.split_whitespace().next().unwrap_or("").to_string();
            let push = fact(task, "Push target");
            let (push_remote, upstream) = push
                .split_whitespace()
                .next()
                .and_then(|t| t.split_once('/'))
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .unwrap_or_default();
            let upstream_sha = fact(task, "Push target")
                .split("pointed at ")
                .nth(1)
                .and_then(|r| r.split_whitespace().next())
                .unwrap_or("")
                .to_string();
            let base = fact(task, "Base branch");
            let base_ref = base.split_whitespace().next().unwrap_or("").to_string();
            let mut ok = git(&["fetch", &push_remote]);
            ok = ok && git(&["rebase", &base_ref]);
            let lease = format!("--force-with-lease=refs/heads/{upstream}:{upstream_sha}");
            ok = ok
                && git(&[
                    "push",
                    &lease,
                    &push_remote,
                    &format!("{branch}:{upstream}"),
                ]);
            if ok {
                result(
                    &format!("Rebased onto {base_ref} and pushed.\n\n{BLOCK}"),
                    false,
                    json!([]),
                );
            } else {
                result("The rebase failed.", true, json!([]));
                std::process::exit(1);
            }
        }
        _ => {
            eprintln!("unknown scenario");
            std::process::exit(66);
        }
    }
}
