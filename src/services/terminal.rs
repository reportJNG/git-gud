//! Open exactly one new terminal window that runs `work __worker <session-id>`.
//!
//! Responsibility: start the worker in a separate window so the original terminal is never taken
//! over. Only WORK's own executable, `__worker` and the session id are ever put on a command line:
//! never the prompt, never a shell string. No keystroke injection, no window-title matching.
//!
//! * Windows: the worker is started with `CREATE_NEW_CONSOLE` (Windows Terminal hosts it when it is
//!   the default terminal application).
//! * Linux: needs a graphical session (`WAYLAND_DISPLAY` or `DISPLAY`); the first installed
//!   emulator from a fixed list is used, or the one chosen in `work setup`.
//!
//! Called only by `agy_runner::run`; the window then runs `worker.rs`. The parent does not wait for
//! the window to exit (it polls `status.json` instead), and every failure is returned as an
//! `Unavailable` with a user-readable `message()` so the runner can fall back or stop honestly.
//! Design: `docs/plan/05-agy-runner.md`.

use std::path::Path;
use std::process::{Command, Stdio};

/// Why no window could be opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unavailable {
    /// No graphical session (for example an SSH login).
    NoDisplay,
    /// None of the supported emulators is installed; carries the names that were tried.
    NoTerminal(Vec<&'static str>),
    /// The configured emulator is not one WORK knows how to start.
    UnsupportedOverride(String),
    /// Starting the window failed.
    Spawn(String),
}

impl Unavailable {
    /// One-line, user-readable explanation, suitable for embedding in a longer error message.
    pub fn message(&self) -> String {
        match self {
            Unavailable::NoDisplay => {
                "no graphical session was found (WAYLAND_DISPLAY and DISPLAY are not set)"
                    .to_string()
            }
            Unavailable::NoTerminal(tried) => format!(
                "no supported terminal emulator was found (tried: {})",
                tried.join(", ")
            ),
            Unavailable::UnsupportedOverride(name) => format!(
                "the terminal emulator {name:?} from `work setup` is not supported (supported: {})",
                KNOWN_EMULATORS
                    .iter()
                    .map(|(n, _)| *n)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Unavailable::Spawn(e) => format!("the terminal window could not be started: {e}"),
        }
    }
}

/// Linux emulators in priority order with the flags that make them run a command.
pub const KNOWN_EMULATORS: &[(&str, &[&str])] = &[
    ("gnome-terminal", &["--"]),
    ("konsole", &["-e"]),
    ("xfce4-terminal", &["-x"]),
    ("kitty", &[]),
    ("alacritty", &["-e"]),
    ("xterm", &["-e"]),
];

/// Flags for a known emulator, matched by file name (`/usr/bin/konsole`, `konsole`, `konsole.exe`).
pub fn emulator_flags(name_or_path: &str) -> Option<(&'static str, &'static [&'static str])> {
    let file = name_or_path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name_or_path)
        .to_lowercase();
    let stem = file.strip_suffix(".exe").unwrap_or(&file);
    KNOWN_EMULATORS
        .iter()
        .find(|(name, _)| *name == stem)
        .map(|(name, flags)| (*name, *flags))
}

/// The complete argument list for an emulator: its own flags, then WORK's executable, `__worker`
/// and the session id.
pub fn emulator_args(flags: &[&str], work_exe: &Path, session_id: &str) -> Vec<String> {
    let mut args: Vec<String> = flags.iter().map(|f| f.to_string()).collect();
    args.push(work_exe.to_string_lossy().to_string());
    args.push("__worker".to_string());
    args.push(session_id.to_string());
    args
}

/// Open the worker window. `terminal_override` is the emulator from `work setup` (Linux only).
/// Returns as soon as the window process has been spawned; it does not wait for it. All three
/// standard streams of the spawned process are null, so nothing leaks into the original terminal.
pub fn open_worker(
    work_exe: &Path,
    session_id: &str,
    terminal_override: Option<&str>,
) -> Result<(), Unavailable> {
    open_platform(work_exe, session_id, terminal_override)
}

/// Windows: run `work __worker <id>` directly in its own console (`CREATE_NEW_CONSOLE`).
#[cfg(windows)]
fn open_platform(
    work_exe: &Path,
    session_id: &str,
    _terminal_override: Option<&str>,
) -> Result<(), Unavailable> {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

    Command::new(work_exe)
        .arg("__worker")
        .arg(session_id)
        .creation_flags(CREATE_NEW_CONSOLE)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_child| ()) // not waited on: the original terminal returns immediately
        .map_err(|e| Unavailable::Spawn(e.to_string()))
}

/// Unix: require a graphical session, pick the configured or first installed known emulator, and
/// start it in its own process group.
#[cfg(unix)]
fn open_platform(
    work_exe: &Path,
    session_id: &str,
    terminal_override: Option<&str>,
) -> Result<(), Unavailable> {
    use std::os::unix::process::CommandExt;

    let has_display = ["WAYLAND_DISPLAY", "DISPLAY"]
        .iter()
        .any(|v| std::env::var_os(v).map(|s| !s.is_empty()).unwrap_or(false));
    if !has_display {
        return Err(Unavailable::NoDisplay);
    }

    let (program, flags) = match terminal_override {
        Some(chosen) => {
            let (_, flags) = emulator_flags(chosen)
                .ok_or_else(|| Unavailable::UnsupportedOverride(chosen.to_string()))?;
            let path = if chosen.contains('/') {
                std::path::PathBuf::from(chosen)
            } else {
                which::which(chosen).map_err(|_| {
                    Unavailable::NoTerminal(vec![KNOWN_EMULATORS
                        .iter()
                        .map(|(n, _)| *n)
                        .find(|n| chosen.ends_with(n))
                        .unwrap_or("the configured emulator")])
                })?
            };
            (path, flags)
        }
        None => {
            let found = KNOWN_EMULATORS
                .iter()
                .find_map(|(name, flags)| which::which(name).ok().map(|p| (p, *flags)));
            match found {
                Some(pair) => pair,
                None => {
                    return Err(Unavailable::NoTerminal(
                        KNOWN_EMULATORS.iter().map(|(n, _)| *n).collect(),
                    ))
                }
            }
        }
    };

    Command::new(program)
        .args(emulator_args(flags, work_exe, session_id))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // its own process group: closing the original terminal later must not hang up this window
        .process_group(0)
        .spawn()
        .map(|_child| ())
        .map_err(|e| Unavailable::Spawn(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn known_emulators_are_matched_by_file_name() {
        assert_eq!(emulator_flags("konsole").unwrap().0, "konsole");
        assert_eq!(emulator_flags("/usr/bin/xterm").unwrap().1, ["-e"]);
        assert_eq!(
            emulator_flags("C:\\tools\\Alacritty.EXE").unwrap().0,
            "alacritty"
        );
        assert!(emulator_flags("bash").is_none());
        assert!(emulator_flags("/opt/evil/konsole-wrapper").is_none());
    }

    #[test]
    fn arguments_hold_only_the_work_exe_the_marker_and_the_session_id() {
        let exe = PathBuf::from("/usr/local/bin/work");
        let (_, flags) = emulator_flags("gnome-terminal").unwrap();
        assert_eq!(
            emulator_args(flags, &exe, "20261203T203015Z-1f3a"),
            [
                "--",
                "/usr/local/bin/work",
                "__worker",
                "20261203T203015Z-1f3a"
            ]
        );
        let (_, kitty) = emulator_flags("kitty").unwrap();
        assert_eq!(emulator_args(kitty, &exe, "id")[0], "/usr/local/bin/work");
    }

    #[test]
    fn priority_order_is_fixed_and_documented() {
        let names: Vec<&str> = KNOWN_EMULATORS.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            names,
            [
                "gnome-terminal",
                "konsole",
                "xfce4-terminal",
                "kitty",
                "alacritty",
                "xterm"
            ]
        );
    }

    #[test]
    fn messages_say_what_is_wrong() {
        assert!(Unavailable::NoDisplay
            .message()
            .contains("graphical session"));
        assert!(Unavailable::NoTerminal(vec!["xterm"])
            .message()
            .contains("xterm"));
        assert!(Unavailable::UnsupportedOverride("bash".into())
            .message()
            .contains("not supported"));
    }
}
