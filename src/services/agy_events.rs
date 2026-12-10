//! Pure parsing of Agy's stream-json output and evaluation of a finished run.
//!
//! Responsibility: turn one stdout line into an `Event`, recognise refusals, and decide the final
//! state of a run from facts (exit code, `result.status`, denials, interruption). No process or
//! file handling here, so it is fully unit-testable. The formats come from Agy's documentation
//! (docs/plan/13-agy-facts.md); unknown events and fields are ignored so new Agy versions keep
//! working. **Exit code 0 alone never means success.**
//!
//! Entry points: `parse_line` (one stdout line to an `Event`), `looks_like_denial` (diagnostic
//! lines), `evaluate` (`RunFacts` to an `Outcome`) and `final_text`. Used by `worker.rs`, which
//! gathers the facts; `RunState` is mirrored by `sessions::SessionState`. The outcome never depends
//! on Agy's friendly wording, only on the exit code, `result.status`, the refusal count and WORK's
//! own interrupt flag. Design: `docs/plan/05-agy-runner.md`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The parts of a `step_update` event WORK uses to show progress.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StepInfo {
    /// Agy's `step_index`.
    pub index: Option<i64>,
    /// `ACTIVE` or `DONE`.
    pub state: Option<String>,
    /// `agent_response`, `tool`, `user_input`, `checkpoint`, ...
    pub step_type: Option<String>,
    /// Tool name, from `tool_name` or else `tool_info.name`.
    pub tool_name: Option<String>,
    /// Newly streamed response text, if this update carries any.
    pub text_delta: Option<String>,
    /// Error reported by a tool call, flattened to one line.
    pub tool_error: Option<String>,
}

/// The payload of Agy's final `result` event.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AgyResult {
    /// `SUCCESS`, `ERROR`, `CANCELED`, `INTERRUPTED`, `INVALID`, `WAITING`, `RUNNING`.
    pub status: String,
    /// The final response text, when Agy provides one.
    pub response: Option<String>,
    /// Error text, flattened to one line.
    pub error: Option<String>,
}

/// One parsed line of Agy's stream-json stdout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Session start. Seeing it means Agy accepted stream-json mode (`RunFacts::saw_init`).
    Init {
        conversation_id: Option<String>,
        cwd: Option<String>,
        permission_mode: Option<String>,
    },
    /// Progress of one step (response text, tool call, ...).
    Step(StepInfo),
    /// The final result of the run.
    Result(AgyResult),
    /// Actions Agy refused because the user's own Agy permissions do not allow them, one
    /// description per action. Each one counts as a denial.
    DeniedActions(Vec<String>),
    /// Valid JSON object of an event type WORK does not use.
    Other,
}

/// The string at `key`, if `value` is an object with a string there.
fn text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

/// A string, or an object with a `message` (and optional `type`), flattened to one line.
fn flatten_error(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Object(map) => {
            let message = map.get("message").and_then(Value::as_str).unwrap_or("");
            let kind = map.get("type").and_then(Value::as_str).unwrap_or("");
            match (kind.is_empty(), message.is_empty()) {
                (true, true) => Some(value.to_string()),
                (true, false) => Some(message.to_string()),
                (false, true) => Some(kind.to_string()),
                (false, false) => Some(format!("{kind}: {message}")),
            }
        }
        other => Some(other.to_string()),
    }
}

/// Describe each refused action as `action (display_name)`, falling back to the raw JSON so
/// nothing refused is ever dropped. A non-array value becomes a single entry.
fn denied_list(value: &Value) -> Vec<String> {
    let Some(items) = value.as_array() else {
        return vec![value.to_string()];
    };
    items
        .iter()
        .map(|item| match item {
            Value::String(s) => s.clone(),
            Value::Object(_) => {
                let action = text(item, "action").unwrap_or_default();
                let name = text(item, "display_name").unwrap_or_default();
                match (action.is_empty(), name.is_empty()) {
                    (false, false) => format!("{action} ({name})"),
                    (false, true) => action,
                    (true, false) => name,
                    (true, true) => item.to_string(),
                }
            }
            other => other.to_string(),
        })
        .collect()
}

/// Parse one stdout line. `None` means "not a JSON object" (blank, garbage, partial output).
/// A line with a `denied_actions` key is always `DeniedActions`; an unrecognised `event` is
/// `Other`, and missing fields become `None`, so newer Agy versions keep working.
pub fn parse_line(line: &str) -> Option<Event> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let value: Value = serde_json::from_str(trimmed).ok()?;
    let obj = value.as_object()?;
    if let Some(denied) = obj.get("denied_actions") {
        return Some(Event::DeniedActions(denied_list(denied)));
    }
    let kind = obj.get("event").and_then(Value::as_str).unwrap_or("");
    let null = Value::Null;
    let payload = obj.get(kind).unwrap_or(&null);
    Some(match kind {
        "init" => Event::Init {
            conversation_id: text(&value, "conversation_id")
                .or_else(|| text(payload, "conversation_id")),
            cwd: text(payload, "cwd"),
            permission_mode: text(payload, "permission_mode"),
        },
        "step_update" => {
            let tool_info = payload.get("tool_info").unwrap_or(&null);
            Event::Step(StepInfo {
                index: payload.get("step_index").and_then(Value::as_i64),
                state: text(payload, "state"),
                step_type: text(payload, "step_type"),
                tool_name: text(payload, "tool_name").or_else(|| text(tool_info, "name")),
                text_delta: text(payload, "text_delta"),
                tool_error: tool_info.get("error").and_then(flatten_error),
            })
        }
        "result" => Event::Result(AgyResult {
            status: text(payload, "status").unwrap_or_default(),
            response: text(payload, "response"),
            error: payload.get("error").and_then(flatten_error),
        }),
        _ => Event::Other,
    })
}

/// Whether a diagnostic line (stderr, tool error) reports a refused action. The wording is not a
/// stable interface, so matching is generic and callers always show the original line.
pub fn looks_like_denial(line: &str) -> bool {
    let lower = line.to_lowercase();
    ["denied", "soft-deny", "soft deny", "not permitted"]
        .iter()
        .any(|needle| lower.contains(needle))
}

/// Final state of a run. The worker maps it to a process exit code (`worker::exit_code_for`):
/// completed 0, incomplete 4, failed 1, interrupted 130.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunState {
    /// Exit 0, `result.status == SUCCESS`, nothing refused.
    Completed,
    /// Agy finished, but reported refused actions: the work may be incomplete.
    Incomplete,
    /// Non-zero exit, a non-success `result.status`, no result event, or killed by a signal.
    Failed,
    /// Ctrl+C, a closed window, or Agy reporting `INTERRUPTED` / `CANCELED`.
    Interrupted,
}

impl RunState {
    /// The lowercase name used in messages (`completed`, `incomplete`, `failed`, `interrupted`).
    pub fn as_str(self) -> &'static str {
        match self {
            RunState::Completed => "completed",
            RunState::Incomplete => "incomplete",
            RunState::Failed => "failed",
            RunState::Interrupted => "interrupted",
        }
    }
}

/// The structured facts `evaluate` decides from; the worker collects them while Agy runs.
pub struct RunFacts<'a> {
    /// Agy's exit code; `None` when it was terminated by a signal.
    pub exit_code: Option<i32>,
    /// WORK's own interrupt flag (Ctrl+C, terminal closed).
    pub interrupted: bool,
    /// Whether an `init` event arrived; if not, failures mention that Agy may be too old for
    /// stream-json mode.
    pub saw_init: bool,
    /// The `result` event, if one arrived.
    pub result: Option<&'a AgyResult>,
    /// Number of distinct refused actions the worker recorded (from `denied_actions` events, tool
    /// errors and diagnostic lines; the worker caps the list).
    pub denials: usize,
    /// Agy's diagnostics; only its last lines are used, as error detail.
    pub stderr: &'a str,
}

/// A run's final state and a one-line, user-readable reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub state: RunState,
    pub reason: String,
}

/// The last `n` non-empty lines, joined by newlines.
pub fn tail_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let start = lines.len().saturating_sub(n);
    lines[start..].join("\n")
}

/// Decide the final state of a run from facts only.
///
/// Order of precedence: interruption; exit 0 with `SUCCESS` (`Completed`, or `Incomplete` when any
/// action was refused); exit 0 with another or missing status (`Failed`); a non-zero exit
/// (`Failed`); no exit code (`Failed`, killed by a signal). Exit code 0 alone is never success.
pub fn evaluate(f: &RunFacts) -> Outcome {
    let status = f.result.map(|r| r.status.to_uppercase());
    let outcome = |state, reason: String| Outcome { state, reason };

    if f.interrupted || matches!(status.as_deref(), Some("INTERRUPTED") | Some("CANCELED")) {
        return outcome(RunState::Interrupted, "Agy was interrupted".to_string());
    }

    let detail = || -> String {
        let err = f.result.and_then(|r| r.error.clone()).unwrap_or_default();
        if !err.is_empty() {
            return err;
        }
        tail_lines(f.stderr, 3)
    };
    let no_session_hint = if f.saw_init {
        ""
    } else {
        " Agy ended before starting a session: this Agy build may not support stream-json headless mode (run `agy update`). WORK does not fall back to `--print`."
    };

    match (f.exit_code, status.as_deref()) {
        (Some(0), Some("SUCCESS")) => {
            if f.denials == 0 {
                outcome(RunState::Completed, "Agy finished".to_string())
            } else {
                outcome(
                    RunState::Incomplete,
                    format!(
                        "Agy finished, but {} action(s) were refused; the work may be incomplete",
                        f.denials
                    ),
                )
            }
        }
        (Some(0), Some(other)) if !other.is_empty() => {
            let d = detail();
            outcome(
                RunState::Failed,
                format!(
                    "Agy reported status {other}{}",
                    if d.is_empty() {
                        String::new()
                    } else {
                        format!(": {d}")
                    }
                ),
            )
        }
        (Some(0), _) => outcome(
            RunState::Failed,
            format!("Agy exited without a result event.{no_session_hint}"),
        ),
        (Some(code), _) => {
            let d = detail();
            outcome(
                RunState::Failed,
                format!(
                    "Agy exited with code {code}{}.{no_session_hint}",
                    if d.is_empty() {
                        String::new()
                    } else {
                        format!(": {d}")
                    }
                ),
            )
        }
        (None, _) => outcome(
            RunState::Failed,
            "Agy was terminated by a signal".to_string(),
        ),
    }
}

/// The text to show and copy: the structured response, else what was streamed.
pub fn final_text(result: Option<&AgyResult>, streamed: &str) -> String {
    match result.and_then(|r| r.response.as_deref()) {
        Some(r) if !r.trim().is_empty() => r.to_string(),
        _ => streamed.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_init_step_and_result_events() {
        let init = parse_line(r#"{"event":"init","conversation_id":"c1","init":{"cwd":"/repo","tools":[],"permission_mode":"request-review"}}"#).unwrap();
        assert_eq!(
            init,
            Event::Init {
                conversation_id: Some("c1".into()),
                cwd: Some("/repo".into()),
                permission_mode: Some("request-review".into())
            }
        );

        let step = parse_line(r#"{"event":"step_update","step_update":{"step_index":3,"state":"ACTIVE","step_type":"agent_response","text_delta":"Hel"}}"#).unwrap();
        match step {
            Event::Step(s) => {
                assert_eq!(s.index, Some(3));
                assert_eq!(s.step_type.as_deref(), Some("agent_response"));
                assert_eq!(s.text_delta.as_deref(), Some("Hel"));
            }
            other => panic!("{other:?}"),
        }

        let result = parse_line(r#"{"event":"result","result":{"status":"SUCCESS","response":"done","duration_seconds":1.5}}"#).unwrap();
        assert_eq!(
            result,
            Event::Result(AgyResult {
                status: "SUCCESS".into(),
                response: Some("done".into()),
                error: None
            })
        );
    }

    #[test]
    fn tool_steps_expose_the_tool_name_and_error() {
        let line = r#"{"event":"step_update","step_update":{"step_index":1,"state":"DONE","step_type":"tool","tool_info":{"name":"RunCommand","error":{"type":"permission_denied","message":"command(git status) was denied"}}}}"#;
        match parse_line(line).unwrap() {
            Event::Step(s) => {
                assert_eq!(s.tool_name.as_deref(), Some("RunCommand"));
                let err = s.tool_error.unwrap();
                assert!(err.contains("permission_denied"));
                assert!(looks_like_denial(&err));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn error_in_result_can_be_a_string_or_an_object() {
        let a =
            parse_line(r#"{"event":"result","result":{"status":"ERROR","error":"boom"}}"#).unwrap();
        let b = parse_line(
            r#"{"event":"result","result":{"status":"ERROR","error":{"message":"bad"}}}"#,
        )
        .unwrap();
        assert!(matches!(a, Event::Result(r) if r.error.as_deref() == Some("boom")));
        assert!(matches!(b, Event::Result(r) if r.error.as_deref() == Some("bad")));
    }

    #[test]
    fn denied_actions_objects_are_recognised() {
        let line = r#"{"denied_actions":[{"action":"command","display_name":"RunCommand"},"read_file(.env)"]}"#;
        assert_eq!(
            parse_line(line).unwrap(),
            Event::DeniedActions(vec![
                "command (RunCommand)".into(),
                "read_file(.env)".into()
            ])
        );
    }

    #[test]
    fn unknown_events_and_garbage_are_not_fatal() {
        assert_eq!(
            parse_line(r#"{"event":"brand_new","x":1}"#),
            Some(Event::Other)
        );
        assert_eq!(parse_line("not json"), None);
        assert_eq!(parse_line("   "), None);
        assert_eq!(parse_line("[1,2,3]"), None);
        assert_eq!(parse_line(r#"{"no_event_field":true}"#), Some(Event::Other));
    }

    #[test]
    fn denial_wording_detection() {
        assert!(looks_like_denial(
            "jetski: ... so it was auto-denied. Add an allow-rule"
        ));
        assert!(looks_like_denial(
            r#"Print mode: soft-denying tool confirmation "Bash""#
        ));
        assert!(looks_like_denial(
            "Permission denied for command(git status)"
        ));
        assert!(!looks_like_denial("Reading file src/main.rs"));
    }

    fn facts<'a>(
        exit: Option<i32>,
        result: Option<&'a AgyResult>,
        denials: usize,
        interrupted: bool,
        saw_init: bool,
        stderr: &'a str,
    ) -> RunFacts<'a> {
        RunFacts {
            exit_code: exit,
            interrupted,
            saw_init,
            result,
            denials,
            stderr,
        }
    }

    fn ok_result() -> AgyResult {
        AgyResult {
            status: "SUCCESS".into(),
            response: Some("fine".into()),
            error: None,
        }
    }

    #[test]
    fn success_requires_exit_zero_success_status_and_no_denials() {
        let r = ok_result();
        assert_eq!(
            evaluate(&facts(Some(0), Some(&r), 0, false, true, "")).state,
            RunState::Completed
        );
        let incomplete = evaluate(&facts(Some(0), Some(&r), 2, false, true, ""));
        assert_eq!(incomplete.state, RunState::Incomplete);
        assert!(incomplete.reason.contains("2 action(s)"));
    }

    #[test]
    fn exit_zero_without_a_result_is_a_failure() {
        let out = evaluate(&facts(Some(0), None, 0, false, true, ""));
        assert_eq!(out.state, RunState::Failed);
        assert!(out.reason.contains("without a result"));
    }

    #[test]
    fn exit_zero_with_an_error_status_is_a_failure() {
        let r = AgyResult {
            status: "ERROR".into(),
            response: None,
            error: Some("model not found".into()),
        };
        let out = evaluate(&facts(Some(0), Some(&r), 0, false, true, ""));
        assert_eq!(out.state, RunState::Failed);
        assert!(out.reason.contains("model not found"));
    }

    #[test]
    fn nonzero_exit_before_init_hints_at_an_old_agy_without_falling_back() {
        let out = evaluate(&facts(
            Some(2),
            None,
            0,
            false,
            false,
            "unknown flag: --input-format\n",
        ));
        assert_eq!(out.state, RunState::Failed);
        assert!(out.reason.contains("unknown flag"));
        assert!(out.reason.contains("agy update"));
        assert!(out.reason.contains("does not fall back"));
    }

    #[test]
    fn interruption_wins_over_everything() {
        let r = ok_result();
        assert_eq!(
            evaluate(&facts(Some(0), Some(&r), 0, true, true, "")).state,
            RunState::Interrupted
        );
        let cancelled = AgyResult {
            status: "CANCELED".into(),
            ..AgyResult::default()
        };
        assert_eq!(
            evaluate(&facts(Some(1), Some(&cancelled), 0, false, true, "")).state,
            RunState::Interrupted
        );
    }

    #[test]
    fn killed_by_signal_is_a_failure() {
        assert_eq!(
            evaluate(&facts(None, None, 0, false, true, "")).state,
            RunState::Failed
        );
    }

    #[test]
    fn final_text_prefers_the_structured_response() {
        let r = ok_result();
        assert_eq!(final_text(Some(&r), "streamed"), "fine");
        assert_eq!(final_text(None, "streamed"), "streamed");
        let empty = AgyResult {
            status: "SUCCESS".into(),
            response: Some("  ".into()),
            error: None,
        };
        assert_eq!(final_text(Some(&empty), "streamed"), "streamed");
    }

    #[test]
    fn tail_keeps_the_last_non_empty_lines() {
        assert_eq!(tail_lines("a\n\nb\nc\nd\n", 2), "c\nd");
        assert_eq!(tail_lines("", 3), "");
    }
}
