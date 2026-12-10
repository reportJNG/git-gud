//! The session worker: the process that actually runs Agy (`work __worker <session-id>`).
//!
//! Responsibility: read one prepared session, refuse to start unless the prompt begins with the
//! global pre-prompt, run Agy over stream-json (one `user` event on stdin, then EOF), render and
//! log the events, decide the outcome from structured facts (never from friendly wording), copy the
//! response, and keep the window open until Enter when it runs in its own window. It is an internal
//! process, not a fifth feature. `agy_runner::run` starts it in a new terminal, or calls
//! `run_session` directly for `--terminal current`.
//!
//! Flow of `run_session`: read `request.json` → `validate_request` → spawn Agy
//! (the runner's shared command builder) → one writer thread sends the `user` event, two reader threads feed a
//! channel → the main loop renders/logs events until the pipes close (handling Ctrl+C: a grace
//! period, then a kill) → `agy_events::evaluate` decides the state → for rebase only, the real Git
//! state is re-checked and can downgrade a "success" to `Failed` → the response is saved and
//! optionally copied → `status.json` is written.
//!
//! Files written into the session folder: `stdout.log` (raw events), `stderr.log`, `combined.log`
//! (what the window showed), `response.txt` and `status.json`. Everything shown comes from a model
//! that read untrusted content, so terminal escape sequences are stripped before display.
//!
//! The worker never prompts for anything except the final "press Enter" and never decides an outcome
//! from Agy's wording. Design: `docs/plan/05-agy-runner.md`. Tests: `tests/runner.rs`,
//! `tests/rebase.rs` (with `tests/support/fake_agy.rs`) and the unit tests below.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::cli::WorkerArgs;
use crate::config::is_agy_file_name;
use crate::errors::{Result, WorkError};
use crate::paths;
use crate::services::agy_events::{self, AgyResult, Event, RunFacts, RunState};
use crate::services::agy_runner::{self, GLOBAL_PRE_PROMPT};
use crate::services::clipboard::{self, CopyResult};
use crate::services::git;
use crate::services::sessions::{self, Request, Session, SessionState, Status};

/// Seconds Agy gets to stop after the first interrupt before it is killed.
const GRACE_SECONDS: u64 = 10;
/// Seconds to keep waiting for output pipes to close after Agy was killed.
const POST_KILL_SECONDS: u64 = 3;

/// Ctrl+C / terminal-close signals seen so far (set by the `ctrlc` handler).
static SIGNALS: AtomicUsize = AtomicUsize::new(0);

/// What `run_session` reports back to its caller once the session is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Finished {
    /// Final state recorded in `status.json`.
    pub state: SessionState,
    /// Process exit code for that state (see `exit_code_for`).
    pub exit_code: u8,
}

/// Handler for the hidden `work __worker <session-id>`.
///
/// Always runs in its own window. If the session cannot be opened there is nothing to run, so the
/// error is shown in the window, the window waits for Enter, and the error is returned (exit code
/// from `WorkError::exit_code`).
pub fn main(args: WorkerArgs) -> Result<u8> {
    let opened = paths::sessions_dir().and_then(|dir| sessions::open(&dir, &args.session_id));
    match opened {
        Ok(session) => Ok(run_session(&session, true)?.exit_code),
        Err(err) => {
            // Without a session there is nothing to run; keep the window readable.
            let mut tee = Tee::console_only(true);
            tee.fail(&err.to_string());
            tee.line("Press Enter to close this window.");
            wait_for_enter(true);
            Err(err)
        }
    }
}

/// Run one prepared session. `window` = this is its own console window (keep it open until Enter
/// when the request says so, set the title, use the console devices on Windows).
///
/// Failures before Agy starts (unreadable request, failed validation, spawn error) are recorded as
/// `Failed` through `fail_early` and returned as `Ok(Finished)`; an `Err` is not used for them. The
/// outcome of a started run comes only from `agy_events::evaluate` and, for rebase, the Git
/// post-check. The clipboard is touched only for `Completed` / `Incomplete` runs, and a failed copy
/// never changes the outcome. The first Ctrl+C asks Agy to stop (it gets `GRACE_SECONDS`); a second
/// one, or the timeout, kills it.
pub fn run_session(session: &Session, window: bool) -> Result<Finished> {
    SIGNALS.store(0, Ordering::SeqCst);
    // A second call in the same process (tests) simply keeps the first handler.
    let _ = ctrlc::set_handler(|| {
        SIGNALS.fetch_add(1, Ordering::SeqCst);
    });

    let mut tee = Tee::new(session, window);
    let request = match sessions::read_request(session) {
        Ok(r) => r,
        Err(e) => {
            return Ok(fail_early(
                session,
                &mut tee,
                window,
                window,
                &e.to_string(),
            ))
        }
    };
    tee.set_title(&request.title);
    let wait = request.wait_for_enter;

    let (agy_exe, cwd) = match validate_request(&request, session) {
        Ok(pair) => pair,
        Err(e) => return Ok(fail_early(session, &mut tee, window, wait, &e.to_string())),
    };

    let mut status = Status {
        state: SessionState::Running,
        worker_pid: Some(std::process::id()),
        started_at: Some(sessions::now_string()),
        ..Status::default()
    };
    save_status(session, &status, &mut tee);

    tee.line(&format!(
        "WORK / {}   session {}",
        match request.origin {
            sessions::Origin::Agent => "AGENT",
            sessions::Origin::Rebase => "REBASE",
        },
        session.id
    ));
    tee.line(&format!("Working directory: {}", cwd.display()));
    tee.line("Running Agy (stream-json). Press Ctrl+C to interrupt.");
    tee.line("");

    let mut child = match agy_runner::command(&agy_exe, &cwd).spawn() {
        Ok(c) => c,
        Err(e) => {
            let err = agy_runner::describe_spawn_error(e, &agy_exe);
            return Ok(fail_early(
                session,
                &mut tee,
                window,
                wait,
                &err.to_string(),
            ));
        }
    };
    status.agy_pid = Some(child.id());
    save_status(session, &status, &mut tee);

    let (Some(mut stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        let _ = child.kill();
        let _ = child.wait();
        return Ok(fail_early(
            session,
            &mut tee,
            window,
            wait,
            "could not connect to Agy's input and output",
        ));
    };

    // One user event, then EOF: closing stdin tells Agy the session is over after this turn.
    let payload = agy_runner::user_event(&request.prompt);
    let writer = thread::spawn(move || {
        let _ = stdin.write_all(payload.as_bytes());
        let _ = stdin.flush();
    });

    let (tx, rx) = mpsc::channel::<Msg>();
    let readers = [
        spawn_reader(stdout, tx.clone(), false),
        spawn_reader(stderr, tx, true),
    ];

    let mut logs = Logs::open(session);
    let mut data = RunData {
        expected_cwd: Some(cwd.clone()),
        ..RunData::default()
    };
    let mut interrupt_started: Option<Instant> = None;
    let mut killed_at: Option<Instant> = None;

    loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Msg::Out(line)) => handle_stdout(&line, &mut data, &mut tee, &mut logs),
            Ok(Msg::Err(line)) => handle_stderr(&line, &mut data, &mut tee, &mut logs),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        let signals = SIGNALS.load(Ordering::SeqCst);
        if signals > 0 && interrupt_started.is_none() {
            interrupt_started = Some(Instant::now());
            tee.warn("Interrupt received; waiting for Agy to stop (press Ctrl+C again to force).");
        }
        if let Some(started) = interrupt_started {
            if killed_at.is_none()
                && (signals >= 2 || started.elapsed() > Duration::from_secs(GRACE_SECONDS))
            {
                let _ = child.kill();
                killed_at = Some(Instant::now());
            }
        }
        if let Some(at) = killed_at {
            if at.elapsed() > Duration::from_secs(POST_KILL_SECONDS) {
                break;
            }
        }
    }

    let exit = child.wait().ok().and_then(|s| s.code());
    let _ = writer.join();
    for reader in readers {
        // a reader that is still blocked (a grandchild holds the pipe) is abandoned, not awaited
        if reader.is_finished() {
            let _ = reader.join();
        }
    }
    let interrupted = SIGNALS.load(Ordering::SeqCst) > 0;

    // ── decide the outcome from facts ──────────────────────────────────────
    let mut outcome = agy_events::evaluate(&RunFacts {
        exit_code: exit,
        interrupted,
        saw_init: data.saw_init,
        result: data.result.as_ref(),
        denials: data.denials.len(),
        stderr: &data.stderr_text,
    });

    // ── rebase only: check the real repository state; Agy's words are not enough ──
    if let Some(expect) = &request.post_check {
        tee.line("");
        tee.line("Repository check (read-only):");
        match git::rebase_report(&cwd, expect) {
            Ok(report) => {
                for line in git::report_lines(expect, &report) {
                    tee.line(&format!("  {line}"));
                    status.post_check.push(line);
                }
                let problems = git::evaluate_report(expect, &report);
                if outcome.state == RunState::Completed && !problems.is_empty() {
                    outcome = agy_events::Outcome {
                        state: RunState::Failed,
                        reason: format!(
                            "Agy reported success, but the repository state does not support it: {}",
                            problems.join("; ")
                        ),
                    };
                } else if !problems.is_empty() {
                    for problem in &problems {
                        tee.warn(problem);
                    }
                }
            }
            Err(e) => {
                tee.warn(&format!("could not inspect the repository: {e}"));
                if outcome.state == RunState::Completed {
                    outcome = agy_events::Outcome {
                        state: RunState::Failed,
                        reason: format!(
                            "Agy reported success, but the result could not be verified: {e}"
                        ),
                    };
                }
            }
        }
    }

    let mut text = agy_events::final_text(data.result.as_ref(), &data.streamed);
    let has_response = data
        .result
        .as_ref()
        .and_then(|r| r.response.as_deref())
        .is_some_and(|r| !r.trim().is_empty());
    if !has_response && data.streamed_truncated {
        text.push_str("\n[The response was longer than WORK keeps in memory; the end is missing. The full event log is stdout.log in the session folder.]");
    }
    if data.streamed.is_empty() && !text.trim().is_empty() {
        tee.line("Response:");
        tee.line(&text);
    }
    if !text.is_empty() {
        let _ = fs::write(session.response_path(), &text);
    }

    // ── clipboard (only a response worth keeping, never a failed/interrupted run) ──
    let mut copied: Option<bool> = None;
    let mut clipboard_note: Option<String> = None;
    let worth_copying = matches!(outcome.state, RunState::Completed | RunState::Incomplete);
    if request.copy_output && worth_copying && !text.trim().is_empty() {
        match clipboard::copy(&clipboard::clean_text(&text)) {
            CopyResult::Copied(how) => {
                copied = Some(true);
                clipboard_note = Some(format!("copied via {how}"));
            }
            CopyResult::Unavailable(why) => {
                copied = Some(false);
                clipboard_note = Some(why);
            }
        }
    }

    // ── report ─────────────────────────────────────────────────────────────
    tee.line("");
    match outcome.state {
        RunState::Completed => tee.ok(&outcome.reason),
        RunState::Incomplete => tee.warn(&outcome.reason),
        RunState::Failed => tee.fail(&outcome.reason),
        RunState::Interrupted => tee.warn(&outcome.reason),
    }
    if !data.denials.is_empty() {
        tee.line("Refused actions (as reported by Agy):");
        for denial in &data.denials {
            tee.line(&format!("  - {denial}"));
        }
    }
    if let Some(r) = &data.result {
        if !r.status.is_empty() {
            tee.line(&format!("Agy result status: {}", r.status));
        }
    }
    match (copied, &clipboard_note) {
        (Some(true), Some(note)) => tee.ok(&format!("Response {note}")),
        (Some(false), Some(why)) => tee.warn(&format!(
            "Not copied: {why}. The response is saved at {}",
            session.response_path().display()
        )),
        _ => {}
    }
    tee.line(&format!("Session folder: {}", session.dir.display()));

    status.state = outcome.state.into();
    status.message = Some(outcome.reason.clone());
    status.exit_code = exit;
    status.agy_status = data.result.as_ref().map(|r| r.status.clone());
    status.conversation_id = data.conversation_id.clone();
    status.permission_mode = data.permission_mode.clone();
    status.denials = data.denials.clone();
    status.copied = copied;
    status.clipboard_note = clipboard_note;
    status.ended_at = Some(sessions::now_string());
    save_status(session, &status, &mut tee);

    if wait {
        tee.line("");
        tee.line("Press Enter to close this window.");
        wait_for_enter(window);
    }
    Ok(Finished {
        state: status.state,
        exit_code: exit_code_for(outcome.state),
    })
}

/// Process exit code for a final run state: completed 0, incomplete 4 (partial result), failed 1,
/// interrupted 130. Matches the table in `docs/plan/02-architecture.md`.
pub fn exit_code_for(state: RunState) -> u8 {
    match state {
        RunState::Completed => 0,
        RunState::Incomplete => 4,
        RunState::Failed => 1,
        RunState::Interrupted => 130,
    }
}

// ───────────────────────────── validation ─────────────────────────────

/// Everything that must hold before Agy is started. Returns the Agy executable and the directory.
///
/// Checks, in order: the request belongs to this session; the prompt begins with
/// `GLOBAL_PRE_PROMPT` (the mandatory safety preamble: no switch skips this); the prompt is not too
/// large; the working directory still exists; the executable is named like Agy (`agy`, `agy.exe`,
/// `agy.cmd`, `agy.bat`) and is a file. Nothing here touches Agy's settings.
pub fn validate_request(request: &Request, session: &Session) -> Result<(PathBuf, PathBuf)> {
    if request.id != session.id {
        return Err(WorkError::Failed(format!(
            "request.json belongs to session {}, not {}",
            request.id, session.id
        )));
    }
    if !request.prompt.starts_with(GLOBAL_PRE_PROMPT) {
        return Err(WorkError::Failed(
            "refusing to start Agy: the prompt does not begin with the WORK global pre-prompt"
                .to_string(),
        ));
    }
    agy_runner::check_prompt_size(&request.prompt)?;
    let cwd = PathBuf::from(&request.cwd);
    if !cwd.is_dir() {
        return Err(WorkError::Failed(format!(
            "the working directory {} no longer exists",
            cwd.display()
        )));
    }
    let exe = PathBuf::from(&request.agy_exe);
    let name = exe
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    if !is_agy_file_name(&name) {
        return Err(WorkError::Failed(format!(
            "refusing to start {}: only the Agy executable is supported",
            exe.display()
        )));
    }
    if !exe.is_file() {
        return Err(WorkError::Failed(format!(
            "the Agy executable {} does not exist",
            exe.display()
        )));
    }
    Ok((exe, cwd))
}

/// Whether the directory Agy reported equals the one WORK asked for. Compares canonical paths when
/// both exist, otherwise the text without trailing separators.
fn same_dir(reported: &str, expected: &Path) -> bool {
    match (fs::canonicalize(reported), fs::canonicalize(expected)) {
        (Ok(a), Ok(b)) => a == b,
        _ => {
            reported.trim_end_matches(['/', '\\'])
                == expected.to_string_lossy().trim_end_matches(['/', '\\'])
        }
    }
}

// ───────────────────────────── event handling ─────────────────────────────

/// One line from Agy, sent from a reader thread to the main loop.
enum Msg {
    /// A line of Agy's standard output (normally one stream-json event).
    Out(String),
    /// A line of Agy's standard error (diagnostics).
    Err(String),
}

/// Longest single output line that is kept (the rest of a longer line is dropped). Agy's events are
/// one JSON object per line; a line this long is not a normal event, and an unbounded read could
/// exhaust memory.
const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
/// Streamed assistant text kept as a fallback when Agy sends no `result.response`.
const MAX_STREAMED_BYTES: usize = 4 * 1024 * 1024;
/// Agy diagnostics kept in memory for the outcome message (everything is still logged to disk).
const MAX_STDERR_BYTES: usize = 64 * 1024;
/// Distinct refusal messages kept.
const MAX_DENIALS: usize = 100;
/// Longest piece of unexpected output echoed to the window.
const MAX_ECHO_CHARS: usize = 500;

/// Read one line without its newline, keeping at most `limit` bytes. Returns `None` at end of
/// input; the flag says the line was longer than `limit` and the rest was discarded. A final line
/// without a newline is returned like any other.
fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    limit: usize,
) -> io::Result<Option<(Vec<u8>, bool)>> {
    let mut line: Vec<u8> = Vec::new();
    let mut truncated = false;
    let mut any = false;
    loop {
        let available = match reader.fill_buf() {
            Ok(buf) => buf,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if available.is_empty() {
            return Ok(if any { Some((line, truncated)) } else { None });
        }
        any = true;
        let newline = available.iter().position(|&b| b == b'\n');
        let chunk = match newline {
            Some(i) => &available[..i],
            None => available,
        };
        let consumed = chunk.len() + usize::from(newline.is_some());
        let room = limit.saturating_sub(line.len());
        if chunk.len() > room {
            truncated = true;
            line.extend_from_slice(&chunk[..room]);
        } else {
            line.extend_from_slice(chunk);
        }
        reader.consume(consumed);
        if newline.is_some() {
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            return Ok(Some((line, truncated)));
        }
    }
}

/// Read `reader` line by line on its own thread and forward each line (bounded by
/// `MAX_LINE_BYTES`, lossily decoded as UTF-8, with a marker when cut) as `Msg::Err` when
/// `is_stderr` is set, otherwise `Msg::Out`. Ends at end of input, a read error or when the
/// receiver is gone.
fn spawn_reader<R: Read + Send + 'static>(
    reader: R,
    tx: Sender<Msg>,
    is_stderr: bool,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        while let Ok(Some((bytes, truncated))) = read_bounded_line(&mut reader, MAX_LINE_BYTES) {
            let mut line = String::from_utf8_lossy(&bytes).to_string();
            if truncated {
                line.push_str(" […line too long, the rest was dropped by WORK]");
            }
            let msg = if is_stderr {
                Msg::Err(line)
            } else {
                Msg::Out(line)
            };
            if tx.send(msg).is_err() {
                break;
            }
        }
    })
}

/// Facts collected from Agy's output while it runs; the input to `agy_events::evaluate`.
#[derive(Default)]
struct RunData {
    /// An `init` event arrived, i.e. Agy really started a stream-json session.
    saw_init: bool,
    conversation_id: Option<String>,
    permission_mode: Option<String>,
    /// The final `result` event, if any.
    result: Option<AgyResult>,
    /// Distinct refused actions, from tool errors, `denied_actions` events and diagnostics.
    denials: Vec<String>,
    /// Assistant text seen as `text_delta`s; the fallback response when there is no `result.response`.
    streamed: String,
    /// The streamed text hit `MAX_STREAMED_BYTES`; later text was shown but not kept.
    streamed_truncated: bool,
    /// Bounded copy of Agy's diagnostics, used in the outcome message.
    stderr_text: String,
    /// Step indexes whose tool call was already announced, so each is shown once.
    seen_tool_steps: HashSet<i64>,
    /// Stdout lines that were not valid events (echoed to the window, still logged).
    non_json_lines: usize,
    /// The directory WORK asked Agy to work in (to spot a mismatch in the `init` event).
    expected_cwd: Option<PathBuf>,
}

impl RunData {
    /// Record a refusal unless it is a duplicate or `MAX_DENIALS` is reached.
    fn push_denial(&mut self, text: String) {
        if self.denials.len() < MAX_DENIALS && !self.denials.contains(&text) {
            self.denials.push(text);
        }
    }

    /// Keep streamed assistant text up to `MAX_STREAMED_BYTES`; beyond that set `streamed_truncated`.
    fn keep_streamed(&mut self, delta: &str) {
        if self.streamed.len() + delta.len() <= MAX_STREAMED_BYTES {
            self.streamed.push_str(delta);
        } else {
            self.streamed_truncated = true;
        }
    }

    /// Keep a diagnostic line while the total stays under `MAX_STDERR_BYTES`; later lines are only
    /// logged to disk.
    fn keep_stderr(&mut self, line: &str) {
        if self.stderr_text.len() + line.len() < MAX_STDERR_BYTES {
            self.stderr_text.push_str(line);
            self.stderr_text.push('\n');
        }
    }
}

/// The raw log files of a session. A file that cannot be opened is skipped silently: logging is
/// best effort and must never stop a run.
struct Logs {
    /// `stdout.log`: every raw line Agy wrote to stdout.
    stdout: Option<File>,
    /// `stderr.log`: every raw line Agy wrote to stderr.
    stderr: Option<File>,
}

impl Logs {
    /// Open (append mode) the stdout and stderr logs of `session`.
    fn open(session: &Session) -> Self {
        let open = |p: PathBuf| OpenOptions::new().create(true).append(true).open(p).ok();
        Logs {
            stdout: open(session.stdout_log()),
            stderr: open(session.stderr_log()),
        }
    }
}

/// Append `line` plus a newline to an optional log file; write errors are ignored.
fn append_line(file: &mut Option<File>, line: &str) {
    if let Some(f) = file.as_mut() {
        let _ = f.write_all(line.as_bytes());
        let _ = f.write_all(b"\n");
    }
}

/// Process one stdout line: log it raw, parse it with `agy_events::parse_line`, and update `data`
/// and the window. Assistant text is streamed, each tool call is announced once, tool errors that
/// look like permission refusals and `denied_actions` events are recorded as denials, and a line
/// that is not an event is echoed (truncated) as `[agy output]`.
fn handle_stdout(line: &str, data: &mut RunData, tee: &mut Tee, logs: &mut Logs) {
    append_line(&mut logs.stdout, line);
    match agy_events::parse_line(line) {
        Some(Event::Init {
            conversation_id,
            cwd,
            permission_mode,
        }) => {
            data.saw_init = true;
            data.conversation_id = conversation_id;
            data.permission_mode = permission_mode;
            if let (Some(reported), Some(expected)) = (cwd.as_deref(), data.expected_cwd.as_deref())
            {
                if !same_dir(reported, expected) {
                    tee.warn(&format!(
                        "Agy reports working directory {reported}, but WORK asked for {}",
                        expected.display()
                    ));
                }
            }
        }
        Some(Event::Step(step)) => {
            let is_tool = step.step_type.as_deref() == Some("tool");
            if let Some(delta) = &step.text_delta {
                if step.step_type.as_deref() == Some("agent_response") {
                    data.keep_streamed(delta);
                    tee.text(delta);
                }
            }
            if is_tool {
                let name = step.tool_name.clone().unwrap_or_else(|| "tool".to_string());
                let first = match step.index {
                    Some(i) => data.seen_tool_steps.insert(i),
                    None => true,
                };
                if first {
                    tee.line(&format!("  › {name}"));
                }
                if let Some(err) = &step.tool_error {
                    tee.line(&format!("  ✗ {name}: {err}"));
                    if agy_events::looks_like_denial(err) {
                        data.push_denial(format!("{name}: {err}"));
                    }
                }
            }
        }
        Some(Event::Result(result)) => data.result = Some(result),
        Some(Event::DeniedActions(list)) => {
            for item in list {
                tee.line(&format!("  ✗ refused: {item}"));
                data.push_denial(item);
            }
        }
        Some(Event::Other) => {}
        None => {
            if !line.trim().is_empty() {
                data.non_json_lines += 1;
                tee.line(&format!(
                    "[agy output] {}",
                    crate::ui::truncate_chars(line, MAX_ECHO_CHARS)
                ));
            }
        }
    }
}

/// Process one stderr line: log it raw, keep a bounded copy, echo it as `[agy stderr]`, and record
/// it as a denial when it looks like one. Blank lines are only logged.
fn handle_stderr(line: &str, data: &mut RunData, tee: &mut Tee, logs: &mut Logs) {
    append_line(&mut logs.stderr, line);
    if line.trim().is_empty() {
        return;
    }
    data.keep_stderr(line);
    tee.line(&format!(
        "[agy stderr] {}",
        crate::ui::truncate_chars(line, MAX_ECHO_CHARS)
    ));
    if agy_events::looks_like_denial(line) {
        data.push_denial(line.to_string());
    }
}

// ───────────────────────────── console output ─────────────────────────────

/// Writes to the console and to `combined.log` (what the window showed).
///
/// All text passes through `clipboard::strip_ansi`, so escape sequences from Agy never reach the
/// terminal or the log.
struct Tee {
    /// The console: the window's `CONOUT$` on Windows when `window`, otherwise stdout.
    out: Box<dyn Write>,
    /// `combined.log`, or `None` if it could not be opened or is not wanted.
    log: Option<File>,
    /// The last write did not end in a newline (streamed text), so `line` must start a new line.
    mid_line: bool,
    /// This is the worker's own window (enables the title and the Windows console devices).
    window: bool,
}

impl Tee {
    /// Output to the console and to the session's `combined.log`.
    fn new(session: &Session, window: bool) -> Self {
        let log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(session.combined_log())
            .ok();
        Tee {
            out: console_out(window),
            log,
            mid_line: false,
            window,
        }
    }

    /// Console output only: used when there is no session folder to log to.
    fn console_only(window: bool) -> Self {
        Tee {
            out: console_out(window),
            log: None,
            mid_line: false,
            window,
        }
    }

    /// Test helper: write to `out` instead of the console, with no log file.
    #[cfg(test)]
    fn with_writer(out: Box<dyn Write>) -> Self {
        Tee {
            out,
            log: None,
            mid_line: false,
            window: false,
        }
    }

    /// Set the terminal title (control characters removed) with an OSC 0 sequence. Only done in a
    /// Unix window; on Windows no title is set here.
    fn set_title(&mut self, title: &str) {
        // Terminal title via the standard OSC 0 sequence, on Linux windows only.
        if cfg!(unix) && self.window {
            let clean: String = title.chars().filter(|c| !c.is_control()).collect();
            let _ = write!(self.out, "\u{1b}]0;{clean}\u{7}");
            let _ = self.out.flush();
        }
    }

    /// Write raw text (escape sequences stripped) to the console and the log, with no newline added.
    fn text(&mut self, s: &str) {
        // Everything shown comes from Agy, a model that read files and web pages. Escape sequences
        // in it must never reach the terminal (they could retitle it, hide text, or worse).
        let clean = clipboard::strip_ansi(s);
        if clean.is_empty() {
            return;
        }
        let _ = self.out.write_all(clean.as_bytes());
        let _ = self.out.flush();
        if let Some(log) = self.log.as_mut() {
            let _ = log.write_all(clean.as_bytes());
        }
        self.mid_line = !clean.ends_with('\n');
    }

    /// Write one full line, first ending any half-written streamed line.
    fn line(&mut self, s: &str) {
        if self.mid_line {
            self.text("\n");
        }
        self.text(&format!("{s}\n"));
    }

    /// A success line, prefixed `✓`.
    fn ok(&mut self, s: &str) {
        self.line(&format!("✓ {s}"));
    }

    /// A warning line, prefixed `!`. Unlike `ui::warn` it goes to the window, not to stderr.
    fn warn(&mut self, s: &str) {
        self.line(&format!("! {s}"));
    }

    /// A failure line, prefixed `✗`.
    fn fail(&mut self, s: &str) {
        self.line(&format!("✗ {s}"));
    }
}

#[cfg(windows)]
mod win_console {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetConsoleOutputCP(code_page: u32) -> i32;
    }

    /// Make this console interpret the bytes WORK writes as UTF-8. Without it a console that still
    /// uses an OEM code page shows `✓` and accented letters as garbage, because the worker writes
    /// straight to the console device.
    pub fn use_utf8_output() {
        // SAFETY: a plain Win32 call with a constant argument. It changes only the code page of the
        // console attached to this process, which is the worker's own window.
        unsafe {
            SetConsoleOutputCP(65_001);
        }
    }
}

/// Where the worker writes: in its own window on Windows the console device `CONOUT$` (the window
/// is started with null standard handles), with UTF-8 output enabled; otherwise stdout.
#[cfg(windows)]
fn console_out(window: bool) -> Box<dyn Write> {
    // The window was started with null standard handles; talk to its console directly.
    if window {
        win_console::use_utf8_output();
        if let Ok(f) = OpenOptions::new().write(true).open("CONOUT$") {
            return Box::new(f);
        }
    }
    Box::new(io::stdout())
}

/// Where the worker writes: stdout (the terminal the worker runs in).
#[cfg(not(windows))]
fn console_out(_window: bool) -> Box<dyn Write> {
    Box::new(io::stdout())
}

/// Block until the user presses Enter (reads `CONIN$` in a Windows window, else stdin). Errors and
/// end of input simply return, so a closed stdin never hangs the worker.
fn wait_for_enter(window: bool) {
    let mut line = String::new();
    #[cfg(windows)]
    if window {
        if let Ok(f) = OpenOptions::new().read(true).write(true).open("CONIN$") {
            let _ = BufReader::new(f).read_line(&mut line);
            return;
        }
    }
    let _ = window;
    let _ = io::stdin().read_line(&mut line);
}

/// Write `status.json`; a failure is shown as a warning and does not stop the run.
fn save_status(session: &Session, status: &Status, tee: &mut Tee) {
    if let Err(e) = sessions::write_status(session, status) {
        tee.warn(&format!("could not save the session status: {e}"));
    }
}

/// A failure before Agy ran: say so, record it, and keep the window readable.
///
/// Writes a `Failed` status with `message`, waits for Enter when `wait` is set, and returns
/// `Finished` with exit code 1.
fn fail_early(
    session: &Session,
    tee: &mut Tee,
    window: bool,
    wait: bool,
    message: &str,
) -> Finished {
    tee.fail(message);
    let status = Status {
        state: SessionState::Failed,
        message: Some(message.to_string()),
        worker_pid: Some(std::process::id()),
        ended_at: Some(sessions::now_string()),
        ..Status::default()
    };
    save_status(session, &status, tee);
    if wait {
        tee.line("Press Enter to close this window.");
        wait_for_enter(window);
    }
    Finished {
        state: SessionState::Failed,
        exit_code: 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::sessions::Origin;
    use std::sync::{Arc, Mutex};

    /// A cloneable in-memory writer, so a test can read back what a `Tee` displayed.
    #[derive(Clone, Default)]
    struct SharedBuf(Arc<Mutex<Vec<u8>>>);

    impl Write for SharedBuf {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl SharedBuf {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    /// Build an agent-origin `Request` for `session` with the given prompt, directory and executable.
    fn request(session: &Session, prompt: String, cwd: &Path, exe: &Path) -> Request {
        Request {
            id: session.id.clone(),
            created_at: sessions::now_string(),
            origin: Origin::Agent,
            cwd: cwd.to_string_lossy().to_string(),
            title: "WORK agent".to_string(),
            copy_output: false,
            agy_exe: exe.to_string_lossy().to_string(),
            prompt,
            wait_for_enter: false,
            post_check: None,
        }
    }

    #[test]
    fn bounded_lines_split_on_newlines_and_strip_crlf() {
        let mut r = std::io::Cursor::new(b"one\r\ntwo\n\nlast without newline".to_vec());
        let mut lines = Vec::new();
        while let Some((bytes, truncated)) = read_bounded_line(&mut r, 100).unwrap() {
            assert!(!truncated);
            lines.push(String::from_utf8(bytes).unwrap());
        }
        assert_eq!(lines, ["one", "two", "", "last without newline"]);
    }

    #[test]
    fn an_overlong_line_is_cut_and_the_next_line_is_still_read() {
        let mut data = vec![b'x'; 50];
        data.push(b'\n');
        data.extend_from_slice(b"next\n");
        // a tiny buffer forces the long line to arrive in several chunks
        let mut r = BufReader::with_capacity(8, std::io::Cursor::new(data));
        let (first, truncated) = read_bounded_line(&mut r, 10).unwrap().unwrap();
        assert_eq!(first.len(), 10);
        assert!(truncated);
        let (second, truncated) = read_bounded_line(&mut r, 10).unwrap().unwrap();
        assert_eq!(second, b"next");
        assert!(!truncated);
        assert!(read_bounded_line(&mut r, 10).unwrap().is_none());
    }

    #[test]
    fn streamed_text_and_diagnostics_are_capped() {
        let mut data = RunData::default();
        data.keep_streamed(&"a".repeat(MAX_STREAMED_BYTES));
        assert!(!data.streamed_truncated);
        data.keep_streamed("one more");
        assert!(data.streamed_truncated);
        assert_eq!(data.streamed.len(), MAX_STREAMED_BYTES);

        for i in 0..100_000 {
            data.keep_stderr(&format!("diagnostic line {i}"));
        }
        assert!(data.stderr_text.len() <= MAX_STDERR_BYTES);

        for i in 0..(MAX_DENIALS + 50) {
            data.push_denial(format!("refusal {i}"));
        }
        assert_eq!(data.denials.len(), MAX_DENIALS);
    }

    #[test]
    fn escape_sequences_from_agy_never_reach_the_terminal_or_the_log() {
        let buf = SharedBuf::default();
        let mut tee = Tee::with_writer(Box::new(buf.clone()));
        tee.text("safe \u{1b}]0;hijacked title\u{7}text \u{1b}[31mred\u{1b}[0m\n");
        tee.line("tool \u{1b}[2Jerror");
        let shown = buf.text();
        assert!(!shown.contains('\u{1b}'), "{shown:?}");
        assert!(shown.contains("safe text red"));
        assert!(shown.contains("tool error"));
    }

    #[test]
    fn exit_codes_per_state() {
        assert_eq!(exit_code_for(RunState::Completed), 0);
        assert_eq!(exit_code_for(RunState::Incomplete), 4);
        assert_eq!(exit_code_for(RunState::Failed), 1);
        assert_eq!(exit_code_for(RunState::Interrupted), 130);
    }

    #[test]
    fn tee_starts_a_new_line_before_a_line_after_streamed_text() {
        let buf = SharedBuf::default();
        let mut tee = Tee::with_writer(Box::new(buf.clone()));
        tee.text("partial ");
        tee.text("answer");
        tee.line("  › RunCommand");
        tee.line("done");
        assert_eq!(buf.text(), "partial answer\n  › RunCommand\ndone\n");
    }

    #[test]
    fn same_dir_ignores_trailing_separators() {
        let tmp = tempfile::tempdir().unwrap();
        let with_slash = format!("{}/", tmp.path().display());
        assert!(same_dir(&with_slash, tmp.path()));
        assert!(!same_dir("/definitely/not/here", tmp.path()));
    }

    #[test]
    fn a_request_without_the_pre_prompt_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let session = sessions::create(tmp.path()).unwrap();
        let exe = tmp.path().join("agy");
        fs::write(&exe, "").unwrap();

        let good = request(
            &session,
            agy_runner::compose_prompt("task", "0123456789abcdef"),
            tmp.path(),
            &exe,
        );
        assert!(validate_request(&good, &session).is_ok());

        let bad = request(
            &session,
            "just the task, no rules".to_string(),
            tmp.path(),
            &exe,
        );
        let err = validate_request(&bad, &session).unwrap_err().to_string();
        assert!(err.contains("pre-prompt"), "{err}");
    }

    #[test]
    fn requests_for_other_sessions_other_executables_or_missing_files_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let session = sessions::create(tmp.path()).unwrap();
        let prompt = agy_runner::compose_prompt("task", "0123456789abcdef");

        let agy = tmp.path().join("agy");
        fs::write(&agy, "").unwrap();
        let other = tmp.path().join("codex");
        fs::write(&other, "").unwrap();

        let mut wrong_id = request(&session, prompt.clone(), tmp.path(), &agy);
        wrong_id.id = "20000101T000000Z-abcd".to_string();
        assert!(validate_request(&wrong_id, &session).is_err());

        let wrong_exe = request(&session, prompt.clone(), tmp.path(), &other);
        assert!(validate_request(&wrong_exe, &session)
            .unwrap_err()
            .to_string()
            .contains("only the Agy executable"));

        let missing_exe = request(
            &session,
            prompt.clone(),
            tmp.path(),
            &tmp.path().join("nope").join("agy"),
        );
        assert!(validate_request(&missing_exe, &session).is_err());

        let missing_cwd = request(&session, prompt, &tmp.path().join("gone"), &agy);
        assert!(validate_request(&missing_cwd, &session).is_err());
    }

    #[test]
    fn denials_are_collected_without_duplicates_from_every_channel() {
        let tmp = tempfile::tempdir().unwrap();
        let session = sessions::create(tmp.path()).unwrap();
        let buf = SharedBuf::default();
        let mut tee = Tee::with_writer(Box::new(buf.clone()));
        let mut logs = Logs::open(&session);
        let mut data = RunData::default();

        handle_stdout(
            r#"{"event":"step_update","step_update":{"step_index":1,"state":"DONE","step_type":"tool","tool_name":"RunCommand","tool_info":{"name":"RunCommand","error":{"type":"permission_denied","message":"denied"}}}}"#,
            &mut data,
            &mut tee,
            &mut logs,
        );
        handle_stdout(
            r#"{"denied_actions":[{"action":"command","display_name":"RunCommand"}]}"#,
            &mut data,
            &mut tee,
            &mut logs,
        );
        handle_stderr(
            "jetski: a tool was auto-denied",
            &mut data,
            &mut tee,
            &mut logs,
        );
        handle_stderr(
            "jetski: a tool was auto-denied",
            &mut data,
            &mut tee,
            &mut logs,
        );
        handle_stderr("progress: 50%", &mut data, &mut tee, &mut logs);

        assert_eq!(data.denials.len(), 3, "{:?}", data.denials);
        assert!(buf.text().contains("› RunCommand"));
        assert!(buf.text().contains("[agy stderr] progress: 50%"));
    }

    #[test]
    fn streamed_text_and_the_result_are_captured() {
        let tmp = tempfile::tempdir().unwrap();
        let session = sessions::create(tmp.path()).unwrap();
        let buf = SharedBuf::default();
        let mut tee = Tee::with_writer(Box::new(buf.clone()));
        let mut logs = Logs::open(&session);
        let mut data = RunData::default();

        handle_stdout(
            r#"{"event":"init","conversation_id":"c9","init":{"cwd":"/r","permission_mode":"request-review"}}"#,
            &mut data,
            &mut tee,
            &mut logs,
        );
        handle_stdout(
            r#"{"event":"step_update","step_update":{"step_index":0,"state":"ACTIVE","step_type":"agent_response","text_delta":"Hello "}}"#,
            &mut data,
            &mut tee,
            &mut logs,
        );
        handle_stdout(
            r#"{"event":"step_update","step_update":{"step_index":0,"state":"DONE","step_type":"agent_response","text_delta":"world"}}"#,
            &mut data,
            &mut tee,
            &mut logs,
        );
        handle_stdout(
            r#"{"event":"result","result":{"status":"SUCCESS","response":"Hello world"}}"#,
            &mut data,
            &mut tee,
            &mut logs,
        );
        handle_stdout("garbage line", &mut data, &mut tee, &mut logs);

        assert!(data.saw_init);
        assert_eq!(data.conversation_id.as_deref(), Some("c9"));
        assert_eq!(data.streamed, "Hello world");
        assert_eq!(data.result.as_ref().unwrap().status, "SUCCESS");
        assert_eq!(data.non_json_lines, 1);
        assert_eq!(
            fs::read_to_string(session.stdout_log())
                .unwrap()
                .lines()
                .count(),
            5
        );
    }
}
