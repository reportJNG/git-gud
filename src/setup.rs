//! `work setup` — configure WORK itself.
//!
//! Responsibility: ask a handful of questions and write WORK's own config file
//! (`~/.work/config.toml`). This is a small utility, deliberately **not** a feature module (so
//! `commands/` contains only the workflows). It never reads or writes Claude Code's own settings,
//! never runs Claude, and stores no secrets. It is unrelated to the *Claude Project Setup* workflow
//! (`commands::project_setup`), which prepares repositories.
//!
//! Modes: interactive (default), `--show` (print the file or the defaults, write nothing) and
//! `--reset` (back the file up, then write the defaults). Each question shows the current value as
//! its default, so pressing Enter changes nothing; an invalid answer is explained and asked again.
//! A malformed existing file is copied aside (never deleted) and setup starts from the defaults.
//! The Claude path is asked only when `claude` is not on `PATH` or an override already exists.
//!
//! `main` is the thin handler (real config path, real prompter, a `PATH` lookup); `run` takes all of
//! those as parameters so tests can drive it. The schema and validation live in `config.rs`; the
//! design is in `docs/plan/03-cli-and-config.md`. Tests are at the bottom of this file.

use std::path::{Path, PathBuf};

use crate::cli::SetupArgs;
use crate::config::{self, Config, EFFORT_LEVELS};
use crate::errors::Result;
use crate::paths;
use crate::ui::{self, Prompter, StdinPrompter};

/// Handler for `work setup`.
pub fn main(args: SetupArgs) -> Result<u8> {
    let path = paths::config_file()?;
    let mut prompter = StdinPrompter;
    let claude_on_path = which::which("claude").ok();
    run(&args, &path, &mut prompter, claude_on_path)
}

/// Testable core of `work setup`: `path` is the config file, `prompter` supplies answers and
/// `claude_on_path` is the result of looking up `claude` on `PATH`. Returns exit code 0 on success;
/// the config is validated by `config::save` before it is written atomically.
pub fn run(
    args: &SetupArgs,
    path: &Path,
    prompter: &mut dyn Prompter,
    claude_on_path: Option<PathBuf>,
) -> Result<u8> {
    ui::heading("setup");
    ui::info(&format!("Config file: {}", path.display()));

    if args.show {
        let cfg = config::load_from(path)?;
        if !path.exists() {
            ui::info("(no config file yet; these are the defaults)");
        }
        ui::info(&config::to_toml(&cfg)?);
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

    match &claude_on_path {
        Some(p) => ui::info(&format!("Claude Code: found on PATH → {}", p.display())),
        None => ui::warn("Claude Code was not found on PATH (needed for the Claude workflows)."),
    }
    ui::blank();

    // Executable override: only when auto-detection fails or an override already exists.
    if claude_on_path.is_none() || cfg.claude.executable.is_some() {
        cfg.claude.executable = ask_optional(
            prompter,
            "Full path to the Claude Code executable",
            &cfg.claude.executable,
            &check_claude_path,
        )?;
    }
    cfg.claude.model = ask_until(prompter, "Claude model", &cfg.claude.model.clone(), |s| {
        config::validate_ref_like("claude.model", s)
            .map(|_| s.to_string())
            .map_err(|e| e.to_string())
    })?;
    cfg.claude.effort = ask_until(
        prompter,
        &format!("Claude effort ({})", EFFORT_LEVELS.join(" / ")),
        &cfg.claude.effort.clone(),
        |s| {
            let level = s.trim().to_lowercase();
            if EFFORT_LEVELS.contains(&level.as_str()) {
                Ok(level)
            } else {
                Err(format!("enter one of: {}", EFFORT_LEVELS.join(", ")))
            }
        },
    )?;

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

    config::save(&cfg, path)?;
    ui::ok("Saved.");
    Ok(0)
}

/// Accept a Claude path only if it is absolute, named like Claude (`config::validate_claude_path`)
/// and an existing file.
fn check_claude_path(value: &str) -> std::result::Result<(), String> {
    config::validate_claude_path(value).map_err(|e| e.to_string())?;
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

    fn some_claude() -> Option<PathBuf> {
        Some(PathBuf::from("claude"))
    }

    #[test]
    fn answers_are_written_to_the_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut p = ScriptedPrompter::new(["opus", "HIGH", "upstream", "develop", "~/ws"]);
        assert_eq!(
            run(&args(false, false), &path, &mut p, some_claude()).unwrap(),
            0
        );
        let cfg = config::load_from(&path).unwrap();
        assert_eq!(cfg.claude.model, "opus");
        assert_eq!(cfg.claude.effort, "high");
        assert_eq!(cfg.git.default_remote, "upstream");
        assert_eq!(cfg.git.base_branch.as_deref(), Some("develop"));
        assert_eq!(cfg.workspace.base_directory.as_deref(), Some("~/ws"));
    }

    #[test]
    fn invalid_answers_are_asked_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut p = ScriptedPrompter::new([
            "-bad", "sonnet", "extreme", "medium", "-x", "origin", "", "",
        ]);
        run(&args(false, false), &path, &mut p, some_claude()).unwrap();
        let cfg = config::load_from(&path).unwrap();
        assert_eq!(cfg.claude.model, "sonnet");
        assert_eq!(cfg.claude.effort, "medium");
        assert_eq!(cfg.git.default_remote, "origin");
    }

    #[test]
    fn a_missing_claude_asks_for_its_path_and_rejects_a_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let exe = dir.path().join(if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        });
        std::fs::write(&exe, "").unwrap();
        let mut p = ScriptedPrompter::new([
            "relative/claude".to_string(),
            exe.to_string_lossy().to_string(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
        ]);
        run(&args(false, false), &path, &mut p, None).unwrap();
        let cfg = config::load_from(&path).unwrap();
        assert_eq!(
            cfg.claude.executable.as_deref(),
            Some(exe.to_string_lossy().as_ref())
        );
    }

    #[test]
    fn reset_keeps_a_backup_and_writes_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[claude]\nmodel = \"opus\"\n").unwrap();
        let mut p = ScriptedPrompter::new(Vec::<String>::new());
        run(&args(false, true), &path, &mut p, some_claude()).unwrap();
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
        let path = dir.path().join("config.toml");
        let mut p = ScriptedPrompter::new(Vec::<String>::new());
        assert_eq!(
            run(&args(true, false), &path, &mut p, some_claude()).unwrap(),
            0
        );
        assert!(!path.exists());
    }
}
