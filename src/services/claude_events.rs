//! Pure parsing of Claude Code's `--output-format stream-json` lines and evaluation of a finished
//! run. No I/O, no processes: everything here is unit-tested with recorded-shape fixtures.
//!
//! The lines this module understands (one JSON object per line; unknown types and fields are
//! ignored, so a newer CLI never breaks it):
//!
//! ```text
//! {"type":"system","subtype":"init","model":"claude-sonnet-5-5","session_id":"...","permissionMode":"..."}
//! {"type":"assistant","message":{"content":[{"type":"text","text":"..."},
//!                                           {"type":"tool_use","name":"Bash","input":{"command":"git status"}}]}}
//! {"type":"result","subtype":"success","is_error":false,"result":"final answer","num_turns":3,
//!  "total_cost_usd":0.1,"permission_denials":[{"tool_name":"Bash","tool_input":{"command":"..."}}],
//!  "terminal_reason":"completed"}
//! ```
//!
//! **Outcome rule (never from wording):** [`evaluate`] looks only at structured facts — the exit
//! code, whether a `result` event arrived and its `is_error`/`subtype`, refused actions, and whether
//! the user interrupted. Exit code 0 alone is never success.
//!
//! Callers: `services::claude_runner`. Design: `docs/plan/05-claude-runner.md`.

use serde_json::Value;

/// Longest tool-input summary kept for the activity list.
const SUMMARY_CHARS: usize = 120;

/// One understood line of the stream.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The first event: the model the CLI really uses and its session.
    Init {
        model: Option<String>,
        session_id: Option<String>,
        permission_mode: Option<String>,
    },
    /// A block of assistant text.
    Text(String),
    /// The assistant asked to use a tool. `summary` is a short single line of its input.
    ToolUse { name: String, summary: String },
    /// The final event of a run.
    Result(ClaudeResult),
    /// Any other well-formed event (tool results, rate-limit notices, hooks, ...).
    Other,
}

/// The final `result` event.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClaudeResult {
    /// `success`, `error_max_turns`, `error_during_execution`, ...
    pub subtype: String,
    /// The CLI's own error flag.
    pub is_error: bool,
    /// The final answer text.
    pub text: Option<String>,
    /// One line per refused action, e.g. `Bash: git push --force`.
    pub denials: Vec<String>,
    pub cost_usd: Option<f64>,
    pub turns: Option<u64>,
    pub terminal_reason: Option<String>,
}

/// Parse one stdout line. `None` means the line is not a JSON object (the runner keeps it as raw
/// text). Never panics on malformed input.
pub fn parse_line(line: &str) -> Option<Event> {
    let value: Value = serde_json::from_str(line.trim()).ok()?;
    let object = value.as_object()?;
    let kind = object.get("type").and_then(Value::as_str).unwrap_or("");
    Some(match kind {
        "system" if object.get("subtype").and_then(Value::as_str) == Some("init") => Event::Init {
            model: str_field(&value, "model"),
            session_id: str_field(&value, "session_id"),
            permission_mode: str_field(&value, "permissionMode"),
        },
        "assistant" => assistant_event(&value),
        "result" => Event::Result(parse_result(&value)),
        _ => Event::Other,
    })
}

fn str_field(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

/// The first useful block of an assistant message. A message with several blocks is split by the
/// caller through [`parse_assistant_blocks`]; `parse_line` returns the first one for simplicity.
fn assistant_event(value: &Value) -> Event {
    parse_assistant_blocks(value)
        .into_iter()
        .next()
        .unwrap_or(Event::Other)
}

/// Every text and tool-use block of an `assistant` event, in order.
pub fn parse_assistant_blocks(value: &Value) -> Vec<Event> {
    let Some(blocks) = value["message"]["content"].as_array() else {
        return Vec::new();
    };
    blocks
        .iter()
        .filter_map(|block| match block["type"].as_str()? {
            "text" => {
                let text = block["text"].as_str()?;
                (!text.is_empty()).then(|| Event::Text(text.to_string()))
            }
            "tool_use" => Some(Event::ToolUse {
                name: block["name"].as_str().unwrap_or("tool").to_string(),
                summary: summarize_tool_input(&block["input"]),
            }),
            _ => None,
        })
        .collect()
}

/// Parse a line into all of its events (an assistant line can carry several blocks).
pub fn parse_line_events(line: &str) -> Option<Vec<Event>> {
    let value: Value = serde_json::from_str(line.trim()).ok()?;
    if !value.is_object() {
        return None;
    }
    if value["type"].as_str() == Some("assistant") {
        let blocks = parse_assistant_blocks(&value);
        return Some(if blocks.is_empty() {
            vec![Event::Other]
        } else {
            blocks
        });
    }
    parse_line(line).map(|e| vec![e])
}

fn parse_result(value: &Value) -> ClaudeResult {
    let denials = value["permission_denials"]
        .as_array()
        .map(|list| {
            list.iter()
                .map(|d| {
                    let tool = d["tool_name"].as_str().unwrap_or("tool");
                    let input = summarize_tool_input(&d["tool_input"]);
                    if input.is_empty() {
                        tool.to_string()
                    } else {
                        format!("{tool}: {input}")
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    ClaudeResult {
        subtype: str_field(value, "subtype").unwrap_or_default(),
        is_error: value["is_error"].as_bool().unwrap_or(false),
        text: str_field(value, "result"),
        denials,
        cost_usd: value["total_cost_usd"].as_f64(),
        turns: value["num_turns"].as_u64(),
        terminal_reason: str_field(value, "terminal_reason"),
    }
}

/// A one-line description of a tool's input: the command, path or pattern, cut to
/// [`SUMMARY_CHARS`] characters. Unknown shapes give an empty string (never the whole payload).
pub fn summarize_tool_input(input: &Value) -> String {
    let pick = [
        "command",
        "file_path",
        "path",
        "pattern",
        "url",
        "description",
    ]
    .iter()
    .find_map(|key| input.get(*key).and_then(Value::as_str));
    let Some(text) = pick else {
        return String::new();
    };
    let one_line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= SUMMARY_CHARS {
        one_line
    } else {
        let mut cut: String = one_line.chars().take(SUMMARY_CHARS - 1).collect();
        cut.push('…');
        cut
    }
}

/// The final state of a run. Mirrors the task `status` values stored in the database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunState {
    /// Claude finished normally and nothing was refused.
    Completed,
    /// Claude finished, but some actions were refused, so the work may be partial.
    Incomplete,
    /// The run failed (exit code, error result, no result, verification failed, could not start).
    Failed,
    /// The user (or a signal) interrupted it.
    Interrupted,
}

impl RunState {
    /// The word stored in the database and printed in reports.
    pub fn as_str(self) -> &'static str {
        match self {
            RunState::Completed => "completed",
            RunState::Incomplete => "incomplete",
            RunState::Failed => "failed",
            RunState::Interrupted => "interrupted",
        }
    }

    /// Process exit code: completed 0, incomplete 4, failed 1, interrupted 130.
    pub fn exit_code(self) -> u8 {
        match self {
            RunState::Completed => 0,
            RunState::Incomplete => 4,
            RunState::Failed => 1,
            RunState::Interrupted => 130,
        }
    }
}

/// A state plus the sentence that explains it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub state: RunState,
    pub reason: String,
}

/// What `evaluate` looks at.
#[derive(Debug, Clone, Copy)]
pub struct RunFacts<'a> {
    /// Claude's exit code; `None` when it was killed by a signal or never exited.
    pub exit_code: Option<i32>,
    /// The user interrupted the run (Ctrl+C, Esc in the TUI).
    pub interrupted: bool,
    /// The final `result` event, if one arrived.
    pub result: Option<&'a ClaudeResult>,
    /// Captured standard error (for the failure message).
    pub stderr: &'a str,
}

fn first_line(text: &str) -> String {
    text.lines()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.trim().chars().take(200).collect())
        .unwrap_or_default()
}

/// Decide the outcome from structured facts only. Order: interruption, process failure, missing or
/// failing `result`, refused actions, otherwise completed.
pub fn evaluate(facts: &RunFacts) -> Outcome {
    let fail = |reason: String| Outcome {
        state: RunState::Failed,
        reason,
    };
    if facts.interrupted {
        return Outcome {
            state: RunState::Interrupted,
            reason: "interrupted before Claude finished; the output so far was saved".to_string(),
        };
    }
    match facts.exit_code {
        None => {
            return fail("Claude was terminated before it finished (no exit code)".to_string());
        }
        Some(code) if code != 0 => {
            let detail = first_line(facts.stderr);
            return fail(if detail.is_empty() {
                format!("Claude exited with code {code}")
            } else {
                format!("Claude exited with code {code}: {detail}")
            });
        }
        Some(_) => {}
    }
    let Some(result) = facts.result else {
        return fail("Claude exited without reporting a result".to_string());
    };
    if result.is_error || result.subtype != "success" {
        let detail = result
            .text
            .as_deref()
            .map(first_line)
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| result.subtype.clone());
        return fail(format!(
            "Claude reported an error ({}): {detail}",
            result.subtype
        ));
    }
    if !result.denials.is_empty() {
        return Outcome {
            state: RunState::Incomplete,
            reason: format!(
                "Claude finished, but {} action(s) were refused, so the work may be incomplete",
                result.denials.len()
            ),
        };
    }
    Outcome {
        state: RunState::Completed,
        reason: "Claude finished and nothing was refused".to_string(),
    }
}

/// The text to keep as "the answer": the final `result` text, else everything the assistant
/// streamed.
pub fn final_text(result: Option<&ClaudeResult>, streamed: &str) -> String {
    match result.and_then(|r| r.text.as_deref()) {
        Some(text) if !text.trim().is_empty() => text.to_string(),
        _ => streamed.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INIT: &str = r#"{"type":"system","subtype":"init","cwd":"/r","session_id":"s-1","tools":["Bash"],"model":"claude-sonnet-5-5","permissionMode":"acceptEdits"}"#;
    const TEXT: &str = r#"{"type":"assistant","message":{"model":"m","content":[{"type":"text","text":"Reading files"},{"type":"tool_use","id":"t","name":"Bash","input":{"command":"git   status\n--short"}}]}}"#;
    const OK: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"All done","num_turns":2,"total_cost_usd":0.12,"permission_denials":[],"terminal_reason":"completed"}"#;

    fn ok_result() -> ClaudeResult {
        match parse_line(OK) {
            Some(Event::Result(r)) => r,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn init_event_carries_the_real_model() {
        assert_eq!(
            parse_line(INIT),
            Some(Event::Init {
                model: Some("claude-sonnet-5-5".into()),
                session_id: Some("s-1".into()),
                permission_mode: Some("acceptEdits".into()),
            })
        );
    }

    #[test]
    fn assistant_lines_split_into_text_and_tool_blocks() {
        let events = parse_line_events(TEXT).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0], Event::Text("Reading files".into()));
        assert_eq!(
            events[1],
            Event::ToolUse {
                name: "Bash".into(),
                summary: "git status --short".into()
            }
        );
    }

    #[test]
    fn result_event_is_parsed_with_denials() {
        let line = r#"{"type":"result","subtype":"success","is_error":false,"result":"x","permission_denials":[{"tool_name":"Bash","tool_use_id":"1","tool_input":{"command":"git push --force"}},{"tool_name":"Write","tool_input":{}}]}"#;
        let Some(Event::Result(r)) = parse_line(line) else {
            panic!()
        };
        assert_eq!(
            r.denials,
            vec!["Bash: git push --force".to_string(), "Write".to_string()]
        );
        let r = ok_result();
        assert_eq!(r.text.as_deref(), Some("All done"));
        assert_eq!(r.turns, Some(2));
        assert_eq!(r.cost_usd, Some(0.12));
    }

    #[test]
    fn junk_and_unknown_lines_are_handled() {
        assert_eq!(parse_line("not json"), None);
        assert_eq!(parse_line(""), None);
        assert_eq!(parse_line("[1,2]"), None);
        assert_eq!(
            parse_line(r#"{"type":"rate_limit_event"}"#),
            Some(Event::Other)
        );
        assert_eq!(
            parse_line(r#"{"type":"user","message":{}}"#),
            Some(Event::Other)
        );
        assert_eq!(parse_line(r#"{"no_type":true}"#), Some(Event::Other));
    }

    #[test]
    fn long_tool_input_is_cut_to_one_short_line() {
        let long = serde_json::json!({ "command": "x".repeat(500) });
        let s = summarize_tool_input(&long);
        assert_eq!(s.chars().count(), SUMMARY_CHARS);
        assert!(s.ends_with('…'));
        assert_eq!(summarize_tool_input(&serde_json::json!({"weird": 1})), "");
    }

    fn facts<'a>(
        exit: Option<i32>,
        interrupted: bool,
        result: Option<&'a ClaudeResult>,
        stderr: &'a str,
    ) -> RunFacts<'a> {
        RunFacts {
            exit_code: exit,
            interrupted,
            result,
            stderr,
        }
    }

    #[test]
    fn a_clean_run_is_completed() {
        let r = ok_result();
        let o = evaluate(&facts(Some(0), false, Some(&r), ""));
        assert_eq!(o.state, RunState::Completed);
        assert_eq!(o.state.exit_code(), 0);
    }

    #[test]
    fn exit_zero_alone_is_never_success() {
        let o = evaluate(&facts(Some(0), false, None, ""));
        assert_eq!(o.state, RunState::Failed);
        assert!(o.reason.contains("without reporting a result"));
    }

    #[test]
    fn a_failing_exit_code_wins_over_a_success_result() {
        let r = ok_result();
        let o = evaluate(&facts(
            Some(2),
            false,
            Some(&r),
            "\nAuthentication failed\nmore",
        ));
        assert_eq!(o.state, RunState::Failed);
        assert!(o.reason.contains("code 2") && o.reason.contains("Authentication failed"));
        assert_eq!(
            evaluate(&facts(None, false, Some(&r), "")).state,
            RunState::Failed
        );
    }

    #[test]
    fn an_error_result_is_failed_even_with_exit_zero() {
        let mut r = ok_result();
        r.is_error = true;
        r.subtype = "error_during_execution".into();
        r.text = Some("boom\ndetails".into());
        let o = evaluate(&facts(Some(0), false, Some(&r), ""));
        assert_eq!(o.state, RunState::Failed);
        assert!(o.reason.contains("error_during_execution") && o.reason.contains("boom"));
        let mut max_turns = ok_result();
        max_turns.subtype = "error_max_turns".into();
        assert_eq!(
            evaluate(&facts(Some(0), false, Some(&max_turns), "")).state,
            RunState::Failed
        );
    }

    #[test]
    fn refused_actions_make_the_run_incomplete() {
        let mut r = ok_result();
        r.denials = vec!["Bash: git push".into()];
        let o = evaluate(&facts(Some(0), false, Some(&r), ""));
        assert_eq!(o.state, RunState::Incomplete);
        assert_eq!(o.state.exit_code(), 4);
    }

    #[test]
    fn interruption_is_reported_as_such_whatever_else_happened() {
        let r = ok_result();
        let o = evaluate(&facts(None, true, Some(&r), ""));
        assert_eq!(o.state, RunState::Interrupted);
        assert_eq!(o.state.exit_code(), 130);
    }

    #[test]
    fn final_text_prefers_the_result_over_the_stream() {
        let r = ok_result();
        assert_eq!(final_text(Some(&r), "streamed"), "All done");
        assert_eq!(final_text(None, "streamed"), "streamed");
        let mut empty = ok_result();
        empty.text = Some("  ".into());
        assert_eq!(final_text(Some(&empty), "streamed"), "streamed");
    }
}
