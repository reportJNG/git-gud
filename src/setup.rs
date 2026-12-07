//! `work setup` — configure WORK itself.
//!
//! Responsibility: ask a handful of questions and write WORK's own config file. This is a small
//! utility, deliberately **not** a feature module (so `commands/` contains exactly the four
//! workflows). It never reads or writes Agy's settings, never runs Agy, and stores no secrets.
//!
//! Modes: interactive (default), `--show` (print the file or the defaults, write nothing) and
//! `--reset` (back the file up, then write the defaults). Each question shows the current value as
//! its default, so pressing Enter changes nothing; an invalid answer is explained and asked again.
//! A malformed existing file is copied aside (never deleted) and setup starts from the defaults.
//! The Agy path is asked only when `agy` is not on `PATH` or an override already exists, and the
//! terminal-emulator override only on non-Windows systems.
//!
//! `main` is the thin handler (real config path, real prompter, a `PATH` lookup); `run` takes all of
//! those as parameters so tests can drive it. The schema and validation live in `config.rs`; the
//! design is in `docs/plan/03-cli-and-config.md`. Tests are at the bottom of this file.

use std::path::{Path, PathBuf};

use crate::cli::SetupArgs;
use crate::config::{self, Config, TerminalMode};
use crate::errors::{Result, WorkError};
use crate::paths;
use crate::ui::{self, Prompter, StdinPrompter};

/// Handler for `work setup`.
pub fn main(args: SetupArgs) -> Result<u8> {
    let path = paths::config_file()?;
    let mut prompter = StdinPrompter;
    let agy_on_path = which::which("agy").ok();
    run(&args, &path, &mut prompter, agy_on_path)
}

/// Testable core of `work setup`: `path` is the config file, `prompter` supplies answers and
/// `agy_on_path` is the result of looking up `agy` on `PATH`. Returns exit code 0 on success; the
/// config is validated by `config::save` before it is written atomically.
pub fn run(
    args: &SetupArgs,
    path: &Path,
    prompter: &mut dyn Prompter,
    agy_on_path: Option<PathBuf>,
) -> Result<u8> {
    ui::heading("setup");
    ui::info(&format!("Config file: {}", path.display()));

    if args.show {
        let cfg = config::load_from(path)?;
        if !path.exists() {
            ui::info("(no config file yet; these are the defaults)");
        }
        let text = serde_json::to_string_pretty(&cfg)
            .map_err(|e| WorkError::Failed(format!("cannot display config: {e}")))?;
        ui::info(&text);
        return Ok(0);
    }

    if args.reset {
        if path.exists() {
            let backup = config::backup_file(path)?;
            ui::info(&format!("Previous config kept at {}", backup.display()));
        }
        config::save(&Config::default(), path)?;
        ui::ok("Config reset to the defaults");
        return Ok(0);
    }

    let loaded = config::load_for_setup(path)?;
    if let Some((backup, problem)) = &loaded.malformed {
        ui::warn(&format!(
            "The existing config could not be read ({problem}). A copy was kept at {}; starting from the defaults.",
            backup.display()
        ));
    }
    let mut cfg = loaded.config;

    match &agy_on_path {
        Some(p) => ui::info(&format!("Agy: found on PATH → {}", p.display())),
        None => ui::warn("Agy was not found on PATH (needed for `work agent` and `work rebase`)."),
    }
    ui::blank();

    // Agy executable override: only when auto-detection fails or an override already exists.
    if agy_on_path.is_none() || cfg.agy.executable.is_some() {
        cfg.agy.executable = ask_optional(
            prompter,
            "Full path to the Agy executable",
            &cfg.agy.executable,
            &check_agy_path,
        )?;
    }

    cfg.agy.terminal_mode = ask_until(
        prompter,
        "Terminal for Agy runs (new / current / auto)",
        mode_name(cfg.agy.terminal_mode),
        parse_mode,
    )?;

    if !cfg!(windows) {
        cfg.agy.terminal_executable = ask_optional(
            prompter,
            "Terminal emulator override (empty = auto-detect)",
            &cfg.agy.terminal_executable,
            &|s| {
                if s.trim().is_empty() {
                    Err("enter a terminal emulator name or path".to_string())
                } else {
                    Ok(())
                }
            },
        )?;
    }

    cfg.agy.copy_output =
        prompter.confirm("Copy Agy's response to the clipboard?", cfg.agy.copy_output)?;

    cfg.git.default_remote = ask_until(
        prompter,
        "Default Git remote",
        &cfg.git.default_remote.clone(),
        |s| {
            config::validate_ref_like("git.default_remote", s)
                .map(|_| s.to_string())
                .map_err(|e| e.to_string())
        },
    )?;

    cfg.git.base_branch = ask_optional(
        prompter,
        "Default base branch (empty = auto-detect)",
        &cfg.git.base_branch,
        &|s| config::validate_ref_like("git.base_branch", s).map_err(|e| e.to_string()),
    )?;

    cfg.workspace.base_directory = ask_optional(
        prompter,
        "Workspace parent directory (empty = ~/workspaces)",
        &cfg.workspace.base_directory,
        &|s| {
            if s.trim().is_empty() {
                Err("enter a directory".to_string())
            } else {
                Ok(())
            }
        },
    )?;

    cfg.sessions.retain = ask_until(
        prompter,
        "How many recent Agy sessions to keep (1-100)",
        &cfg.sessions.retain.to_string(),
        |s| match s.parse::<u32>() {
            Ok(n) if (1..=100).contains(&n) => Ok(n),
            _ => Err("enter a number between 1 and 100".to_string()),
        },
    )?;

    config::save(&cfg, path)?;
    ui::ok("Saved.");
    Ok(0)
}

/// The word the user types (and the config stores) for a terminal mode.
fn mode_name(mode: TerminalMode) -> &'static str {
    match mode {
        TerminalMode::New => "new",
        TerminalMode::Current => "current",
        TerminalMode::Auto => "auto",
    }
}

/// Parse a typed terminal mode (`new`, `current` or `auto`, case-insensitive); the error is the
/// message shown before asking again.
fn parse_mode(s: &str) -> std::result::Result<TerminalMode, String> {
    match s.trim().to_lowercase().as_str() {
        "new" => Ok(TerminalMode::New),
        "current" => Ok(TerminalMode::Current),
        "auto" => Ok(TerminalMode::Auto),
        _ => Err("enter new, current or auto".to_string()),
    }
}

/// Accept an Agy path only if it is absolute, named like Agy (`config::validate_agy_path`) and an
/// existing file.
fn check_agy_path(value: &str) -> std::result::Result<(), String> {
    config::validate_agy_path(value).map_err(|e| e.to_string())?;
    if Path::new(value).is_file() {
        Ok(())
    } else {
        Err(format!("{value} does not exist or is not a file"))
    }
}

/// Keep asking until `parse` accepts the answer. `default` is shown and used for an empty reply;
/// a rejected answer prints `parse`'s message as a warning and asks again.
fn ask_until<T>(
    prompter: &mut dyn Prompter,
    label: &str,
    default: &str,
    parse: impl Fn(&str) -> std::result::Result<T, String>,
) -> Result<T> {
    loop {
        let raw = prompter.input(label, Some(default))?;
        match parse(&raw) {
            Ok(value) => return Ok(value),
            Err(message) => ui::warn(&message),
        }
    }
}

/// An optional string setting: Enter keeps the current value (or none), `none` clears it.
///
/// The current value is offered as the prompt default, so an empty reply returns `None` only when
/// there was no current value; `check` validates any other answer and a rejection asks again.
fn ask_optional(
    prompter: &mut dyn Prompter,
    label: &str,
    current: &Option<String>,
    check: &dyn Fn(&str) -> std::result::Result<(), String>,
) -> Result<Option<String>> {
    let shown = current.as_deref().unwrap_or("");
    let hint = if current.is_some() {
        format!("{label} (Enter keeps it, \"none\" clears it)")
    } else {
        format!("{label} (Enter = none)")
    };
    loop {
        let raw = prompter.input(&hint, Some(shown))?;
        if raw.is_empty() || raw.eq_ignore_ascii_case("none") {
            return Ok(None);
        }
        match check(&raw) {
            Ok(()) => return Ok(Some(raw)),
            Err(message) => ui::warn(&message),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::ScriptedPrompter;

    fn args(show: bool, reset: bool) -> SetupArgs {
        SetupArgs { show, reset }
    }

    fn some_agy() -> Option<PathBuf> {
        Some(PathBuf::from("agy"))
    }

    #[test]
    fn answers_are_written_to_the_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut answers = vec!["current"];
        if !cfg!(windows) {
            answers.push(""); // terminal emulator override: keep none
        }
        answers.extend(["n", "upstream", "develop", "~/ws", "5"]);
        let mut p = ScriptedPrompter::new(answers);
        assert_eq!(
            run(&args(false, false), &path, &mut p, some_agy()).unwrap(),
            0
        );

        let cfg = config::load_from(&path).unwrap();
        assert_eq!(cfg.agy.terminal_mode, TerminalMode::Current);
        assert!(!cfg.agy.copy_output);
        assert_eq!(cfg.git.default_remote, "upstream");
        assert_eq!(cfg.git.base_branch.as_deref(), Some("develop"));
        assert_eq!(cfg.workspace.base_directory.as_deref(), Some("~/ws"));
        assert_eq!(cfg.sessions.retain, 5);
    }

    #[test]
    fn invalid_answers_are_asked_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut answers = vec!["sometimes", "auto"];
        if !cfg!(windows) {
            answers.push("");
        }
        answers.extend(["y", "-bad", "origin", "", "", "999", "10"]);
        let mut p = ScriptedPrompter::new(answers);
        run(&args(false, false), &path, &mut p, some_agy()).unwrap();
        let cfg = config::load_from(&path).unwrap();
        assert_eq!(cfg.agy.terminal_mode, TerminalMode::Auto);
        assert_eq!(cfg.git.default_remote, "origin");
        assert_eq!(cfg.sessions.retain, 10);
    }

    #[test]
    fn reset_keeps_a_backup_and_writes_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        std::fs::write(&path, r#"{"sessions":{"retain":3}}"#).unwrap();
        let mut p = ScriptedPrompter::new(Vec::<String>::new());
        run(&args(false, true), &path, &mut p, some_agy()).unwrap();
        assert_eq!(config::load_from(&path).unwrap(), Config::default());
        let backups = std::fs::read_dir(dir.path())
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains(".bad-")
            })
            .count();
        assert_eq!(backups, 1);
    }

    #[test]
    fn show_does_not_write_anything() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut p = ScriptedPrompter::new(Vec::<String>::new());
        assert_eq!(
            run(&args(true, false), &path, &mut p, some_agy()).unwrap(),
            0
        );
        assert!(!path.exists());
    }
}
