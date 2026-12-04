//! Agy session storage: one directory per run under WORK's cache directory.
//!
//! Responsibility: create unique session directories, read/write `request.json` and `status.json`
//! (atomically), keep only a few recent sessions, and format UTC timestamps without extra
//! dependencies. Prompts and output stay local; nothing is ever written into a user's repository.
//!
//! ```text
//! <cache>/sessions/<YYYYMMDDTHHMMSSZ-xxxx>/
//!   request.json  status.json  stdout.log  stderr.log  combined.log  response.txt
//! ```

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::errors::{io_err, Result, WorkError};
use crate::paths;
use crate::services::agy_events::RunState;
use crate::services::git::RebaseExpect;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    Agent,
    Rebase,
}

/// Everything the worker needs, written by the runner before the window opens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: String,
    pub created_at: String,
    pub origin: Origin,
    pub cwd: String,
    pub title: String,
    pub copy_output: bool,
    pub agy_exe: String,
    /// The composed prompt (global pre-prompt first).
    pub prompt: String,
    /// Keep the window open until Enter (a separate window); false when running in this terminal.
    pub wait_for_enter: bool,
    #[serde(default)]
    pub post_check: Option<RebaseExpect>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Pending,
    Running,
    Completed,
    Incomplete,
    Failed,
    Interrupted,
    LaunchFailed,
}

impl Default for SessionState {
    fn default() -> Self {
        SessionState::Pending
    }
}

impl SessionState {
    pub fn is_final(self) -> bool {
        !matches!(self, SessionState::Pending | SessionState::Running)
    }
}

impl From<RunState> for SessionState {
    fn from(state: RunState) -> Self {
        match state {
            RunState::Completed => SessionState::Completed,
            RunState::Incomplete => SessionState::Incomplete,
            RunState::Failed => SessionState::Failed,
            RunState::Interrupted => SessionState::Interrupted,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub state: SessionState,
    pub message: Option<String>,
    pub worker_pid: Option<u32>,
    pub agy_pid: Option<u32>,
    pub exit_code: Option<i32>,
    pub agy_status: Option<String>,
    pub conversation_id: Option<String>,
    pub permission_mode: Option<String>,
    pub denials: Vec<String>,
    pub copied: Option<bool>,
    pub clipboard_note: Option<String>,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    /// Lines of the rebase post-check report, when one ran.
    pub post_check: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Session {
    pub id: String,
    pub dir: PathBuf,
}

impl Session {
    pub fn request_path(&self) -> PathBuf {
        self.dir.join("request.json")
    }
    pub fn status_path(&self) -> PathBuf {
        self.dir.join("status.json")
    }
    pub fn stdout_log(&self) -> PathBuf {
        self.dir.join("stdout.log")
    }
    pub fn stderr_log(&self) -> PathBuf {
        self.dir.join("stderr.log")
    }
    pub fn combined_log(&self) -> PathBuf {
        self.dir.join("combined.log")
    }
    pub fn response_path(&self) -> PathBuf {
        self.dir.join("response.txt")
    }
}

// ───────────────────────────── time (UTC, no dependency) ─────────────────────────────

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Days since 1970-01-01 → (year, month, day). Howard Hinnant's civil-from-days algorithm.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn split_time(secs: u64) -> (i64, u32, u32, u64, u64, u64) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    (y, m, d, rem / 3_600, (rem % 3_600) / 60, rem % 60)
}

/// `2026-12-03T20:30:15Z`
pub fn format_utc(secs: u64) -> String {
    let (y, m, d, hh, mm, ss) = split_time(secs);
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

/// `20261203T203015Z` (sorts chronologically).
pub fn id_stamp(secs: u64) -> String {
    let (y, m, d, hh, mm, ss) = split_time(secs);
    format!("{y:04}{m:02}{d:02}T{hh:02}{mm:02}{ss:02}Z")
}

pub fn now_string() -> String {
    format_utc(unix_now())
}

// ───────────────────────────── ids and directories ─────────────────────────────

/// `YYYYMMDDTHHMMSSZ-<hex>` — checked before an id from a command line is used as a path.
pub fn is_valid_id(id: &str) -> bool {
    if !id.is_ascii() || id.len() < 18 {
        return false;
    }
    let b = id.as_bytes();
    b[..8].iter().all(u8::is_ascii_digit)
        && b[8] == b'T'
        && b[9..15].iter().all(u8::is_ascii_digit)
        && b[15] == b'Z'
        && b[16] == b'-'
        && b[17..].iter().all(u8::is_ascii_hexdigit)
}

/// Create a new, empty session directory. An existing directory is never reused.
pub fn create(sessions_dir: &Path) -> Result<Session> {
    let existed = sessions_dir.is_dir();
    fs::create_dir_all(sessions_dir)
        .map_err(io_err(format!("creating {}", sessions_dir.display())))?;
    if !existed {
        paths::make_private_dir(sessions_dir);
    }
    let stamp = id_stamp(unix_now());
    let mut seed: u64 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
        ^ ((std::process::id() as u64) << 20);
    for attempt in 0..64u64 {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407 + attempt);
        let id = format!("{stamp}-{:04x}", (seed >> 33) as u16);
        let dir = sessions_dir.join(&id);
        match fs::create_dir(&dir) {
            Ok(()) => {
                paths::make_private_dir(&dir);
                return Ok(Session { id, dir });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(io_err(format!("creating {}", dir.display()))(e)),
        }
    }
    Err(WorkError::Failed(
        "could not create a unique session directory".to_string(),
    ))
}

/// Open an existing session by id (the id is validated, so it cannot escape `sessions_dir`).
pub fn open(sessions_dir: &Path, id: &str) -> Result<Session> {
    if !is_valid_id(id) {
        return Err(WorkError::Invalid(format!("{id:?} is not a valid session id")));
    }
    let dir = sessions_dir.join(id);
    if !dir.is_dir() {
        return Err(WorkError::Failed(format!(
            "session {id} does not exist at {}",
            dir.display()
        )));
    }
    Ok(Session {
        id: id.to_string(),
        dir,
    })
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| WorkError::Failed(format!("cannot serialise {}: {e}", path.display())))?;
    bytes.push(b'\n');
    paths::atomic_write(path, &bytes)
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    let text = fs::read_to_string(path).map_err(io_err(format!("reading {}", path.display())))?;
    serde_json::from_str(&text)
        .map_err(|e| WorkError::Failed(format!("{} is not valid: {e}", path.display())))
}

pub fn write_request(session: &Session, request: &Request) -> Result<()> {
    write_json(&session.request_path(), request)
}

pub fn read_request(session: &Session) -> Result<Request> {
    read_json(&session.request_path())
}

pub fn write_status(session: &Session, status: &Status) -> Result<()> {
    write_json(&session.status_path(), status)
}

pub fn read_status(session: &Session) -> Result<Status> {
    read_json(&session.status_path())
}

// ───────────────────────────── retention ─────────────────────────────

fn older_than_a_day(dir: &Path) -> bool {
    fs::metadata(dir)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .map(|age| age > Duration::from_secs(24 * 3600))
        .unwrap_or(false)
}

fn is_prunable(dir: &Path) -> bool {
    match read_json::<Status>(&dir.join("status.json")) {
        Ok(status) if status.state.is_final() => true,
        // unreadable or still "running": only when it has been untouched for a day
        _ => older_than_a_day(dir),
    }
}

/// Make room for one new session: keep the newest `retain - 1` existing ones. Only direct child
/// directories of `sessions_dir` with a valid id, that are not symlinks, and that are finished (or
/// stale for a day) are ever deleted. Nothing outside WORK's cache is touched.
pub fn prune(sessions_dir: &Path, retain: u32) -> Result<()> {
    let Ok(entries) = fs::read_dir(sessions_dir) else {
        return Ok(());
    };
    let mut ids: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() && !kind.is_symlink() && is_valid_id(&name) {
            ids.push(name);
        }
    }
    ids.sort();
    let keep = retain.saturating_sub(1) as usize;
    if ids.len() <= keep {
        return Ok(());
    }
    let excess = ids.len() - keep;
    for id in ids.into_iter().take(excess) {
        let dir = sessions_dir.join(&id);
        if is_prunable(&dir) {
            let _ = fs::remove_dir_all(&dir);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_formatting_matches_known_instants() {
        assert_eq!(format_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(format_utc(1_000_000_000), "2001-09-09T01:46:40Z");
        assert_eq!(format_utc(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(id_stamp(1_700_000_000), "20231114T221320Z");
    }

    #[test]
    fn id_validation_blocks_path_tricks() {
        assert!(is_valid_id("20261203T203015Z-1f3a"));
        assert!(!is_valid_id("../20261203T203015Z-1f3a"));
        assert!(!is_valid_id("20261203T203015Z-"));
        assert!(!is_valid_id("20261203T203015Z-zz"));
        assert!(!is_valid_id("20261203T203015Z-1f3a/.."));
        assert!(!is_valid_id(""));
        assert!(!is_valid_id("ééééééééééééééééééé"));
    }

    #[test]
    fn create_never_reuses_a_directory_and_open_checks_the_id() {
        let tmp = tempfile::tempdir().unwrap();
        let a = create(tmp.path()).unwrap();
        let b = create(tmp.path()).unwrap();
        assert_ne!(a.id, b.id);
        assert!(is_valid_id(&a.id));
        assert!(a.dir.is_dir());
        assert_eq!(open(tmp.path(), &a.id).unwrap().dir, a.dir);
        assert!(open(tmp.path(), "..").is_err());
        assert!(open(tmp.path(), "20000101T000000Z-abcd").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn session_folders_and_files_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("sessions");
        let s = create(&root).unwrap();
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&root), 0o700);
        assert_eq!(mode(&s.dir), 0o700);
        write_status(&s, &Status::default()).unwrap();
        assert_eq!(mode(&s.status_path()), 0o600);
    }

    #[test]
    fn request_and_status_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let s = create(tmp.path()).unwrap();
        let request = Request {
            id: s.id.clone(),
            created_at: now_string(),
            origin: Origin::Rebase,
            cwd: "/repo".into(),
            title: "WORK rebase".into(),
            copy_output: true,
            agy_exe: "/usr/bin/agy".into(),
            prompt: "multi\nline \"prompt\"".into(),
            wait_for_enter: true,
            post_check: None,
        };
        write_request(&s, &request).unwrap();
        assert_eq!(read_request(&s).unwrap(), request);

        assert_eq!(read_status(&s).is_err(), true);
        let status = Status {
            state: SessionState::Incomplete,
            denials: vec!["command (RunCommand)".into()],
            ..Status::default()
        };
        write_status(&s, &status).unwrap();
        assert_eq!(read_status(&s).unwrap(), status);
        assert_eq!(SessionState::from(RunState::Interrupted), SessionState::Interrupted);
        assert!(SessionState::Failed.is_final());
        assert!(!SessionState::Running.is_final());
    }

    #[test]
    fn prune_keeps_the_newest_finished_sessions_and_never_a_running_one() {
        let tmp = tempfile::tempdir().unwrap();
        let ids = [
            "20260101T000000Z-0001",
            "20260102T000000Z-0002",
            "20260103T000000Z-0003",
            "20260104T000000Z-0004",
        ];
        for (i, id) in ids.iter().enumerate() {
            let dir = tmp.path().join(id);
            fs::create_dir(&dir).unwrap();
            let state = if i == 0 { SessionState::Running } else { SessionState::Completed };
            let session = Session { id: id.to_string(), dir };
            write_status(&session, &Status { state, ..Status::default() }).unwrap();
        }
        // something that is not a session must survive untouched
        fs::create_dir(tmp.path().join("not-a-session")).unwrap();

        prune(tmp.path(), 2).unwrap(); // keep newest 1 existing + the new one
        let remaining: Vec<String> = {
            let mut v: Vec<String> = fs::read_dir(tmp.path())
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
                .collect();
            v.sort();
            v
        };
        // oldest one is "running" and recent → kept; the two finished older ones are removed
        assert_eq!(
            remaining,
            ["20260101T000000Z-0001", "20260104T000000Z-0004", "not-a-session"]
        );
    }
}
