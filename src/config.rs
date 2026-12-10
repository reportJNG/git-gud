//! WORK's own configuration file.
//!
//! Responsibility: a small validated TOML config (see `docs/plan/03-cli-and-config.md`). WORK never
//! stores secrets here. Writes are atomic; a malformed file is copied aside (never deleted) before
//! `work setup` replaces it.
//!
//! File location: `~/.work/config.toml` (see `paths::config_file`; `WORK_HOME` relocates it).
//! Schema, with defaults; every key is optional and unknown keys are rejected
//! (`deny_unknown_fields`):
//!
//! ```text
//! version = 1                    # only 1 is understood
//!
//! [claude]
//! executable = "C:\\...\\claude.exe"   # absolute path to the Claude Code CLI; unset = `claude` on PATH
//! model = "sonnet"               # passed to `claude --model`; never replaced by another model
//! effort = "low"                 # low | medium | high | xhigh | max; passed to `claude --effort`
//! allowed_tools = ["Bash(cargo test *)"]   # optional extra `--allowedTools` for `agent` tasks
//!
//! [git]
//! default_remote = "origin"      # no whitespace, must not start with "-"
//! base_branch = "main"           # optional; same rules; used only if it exists in the repository
//!
//! [workspace]
//! base_directory = "~/workspaces"  # optional; parent for `work workspace`, may start with ~
//! ```
//!
//! The first release stored a JSON file in the platform config directory; [`import_legacy`] copies
//! its `git` and `workspace` values once (the keys of the removed agent integration have no meaning any more).
//!
//! Callers: `main.rs` (`load` for each command), `setup.rs` (`load_for_setup`, `save`). Tests are
//! at the bottom of this file.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::errors::{io_err, Result, WorkError};
use crate::paths;

/// The effort levels the Claude Code CLI documents for `--effort`.
pub const EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// The `claude` section: how WORK finds and configures the Claude Code CLI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClaudeConfig {
    /// Absolute path to the Claude Code executable; `None` = look up `claude` on PATH.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub executable: Option<String>,
    /// Model alias or full name for `--model` (default `sonnet`). WORK never falls back to another.
    pub model: String,
    /// Effort level for `--effort` (default `low`).
    pub effort: String,
    /// Extra tool permissions for `agent` tasks (for example `"Bash(cargo test *)"`), passed to
    /// `--allowedTools`. Empty by default: agent tasks may only read, edit files and inspect Git.
    pub allowed_tools: Vec<String>,
}

impl Default for ClaudeConfig {
    fn default() -> Self {
        Self {
            executable: None,
            model: "sonnet".to_string(),
            effort: "low".to_string(),
            allowed_tools: Vec::new(),
        }
    }
}

/// The `git` section: defaults used by `ship` and `rebase`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GitConfig {
    /// Remote to use when a branch has no upstream of its own (default `origin`).
    pub default_remote: String,
    /// Preferred base branch; only used when it exists in the current repository.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
}

impl Default for GitConfig {
    fn default() -> Self {
        Self {
            default_remote: "origin".to_string(),
            base_branch: None,
        }
    }
}

/// The `workspace` section: defaults for `work workspace`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkspaceConfig {
    /// Default parent directory for `work workspace` (may start with `~`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_directory: Option<String>,
}

/// The whole config file. `Config::default()` is what every command uses when no file exists, so
/// WORK works without running `work setup`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Schema version; only `1` is accepted by [`Config::validate`].
    pub version: u32,
    /// Claude Code location and model settings.
    pub claude: ClaudeConfig,
    /// Git defaults.
    pub git: GitConfig,
    /// Workspace defaults.
    pub workspace: WorkspaceConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: 1,
            claude: ClaudeConfig::default(),
            git: GitConfig::default(),
            workspace: WorkspaceConfig::default(),
        }
    }
}

/// Only the real Claude Code executable names are accepted (Claude is the only supported agent).
pub fn is_claude_file_name(name: &str) -> bool {
    matches!(
        name.to_lowercase().as_str(),
        "claude" | "claude.exe" | "claude.cmd" | "claude.bat"
    )
}

/// `claude.executable` must be an absolute path whose file name passes [`is_claude_file_name`].
pub fn validate_claude_path(value: &str) -> Result<()> {
    let path = Path::new(value);
    if !path.is_absolute() {
        return Err(WorkError::Invalid(format!(
            "claude.executable must be an absolute path, got {value:?}"
        )));
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    if !is_claude_file_name(&name) {
        return Err(WorkError::Invalid(format!(
            "claude.executable must point to the Claude Code executable (claude, claude.exe, claude.cmd or claude.bat), got {name:?}"
        )));
    }
    Ok(())
}

/// Reject a remote or branch name that could be mistaken for a Git option (leading `-`) or that
/// is empty or contains whitespace/control characters. `field` names the key in the message.
pub fn validate_ref_like(field: &str, value: &str) -> Result<()> {
    if value.is_empty()
        || value.starts_with('-')
        || value.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(WorkError::Invalid(format!(
            "{field} must be non-empty, must not start with '-' and must not contain whitespace, got {value:?}"
        )));
    }
    Ok(())
}

impl Config {
    /// Check every constraint listed in the module docs. Returns `Invalid` naming the offending
    /// key; run on every load and before every save.
    pub fn validate(&self) -> Result<()> {
        if self.version != 1 {
            return Err(WorkError::Invalid(format!(
                "unsupported config version {} (this WORK CLI understands version 1)",
                self.version
            )));
        }
        validate_ref_like("claude.model", &self.claude.model)?;
        if !EFFORT_LEVELS.contains(&self.claude.effort.as_str()) {
            return Err(WorkError::Invalid(format!(
                "claude.effort must be one of {}, got {:?}",
                EFFORT_LEVELS.join(", "),
                self.claude.effort
            )));
        }
        if let Some(exe) = &self.claude.executable {
            validate_claude_path(exe)?;
        }
        if let Some(bad) = self
            .claude
            .allowed_tools
            .iter()
            .find(|t| t.trim().is_empty() || t.contains(['\n', ',']))
        {
            return Err(WorkError::Invalid(format!("claude.allowed_tools entries must be non-empty and contain no comma or newline, got {bad:?}")));
        }
        validate_ref_like("git.default_remote", &self.git.default_remote)?;
        if let Some(branch) = &self.git.base_branch {
            validate_ref_like("git.base_branch", branch)?;
        }
        if let Some(dir) = &self.workspace.base_directory {
            if dir.trim().is_empty() {
                return Err(WorkError::Invalid(
                    "workspace.base_directory must not be empty".to_string(),
                ));
            }
        }
        Ok(())
    }
}

/// Parse and validate. The error text already contains the parser's line/column information.
pub fn parse(text: &str) -> std::result::Result<Config, String> {
    let cfg: Config = toml::from_str(text).map_err(|e| e.to_string())?;
    cfg.validate().map_err(|e| e.to_string())?;
    Ok(cfg)
}

/// Load the config for a normal command. A missing file means defaults (after a one-time import of
/// the first release's JSON config, if there is one); a malformed one is an error that points at
/// `work setup` (which keeps a backup before replacing anything).
pub fn load() -> Result<Config> {
    let path = paths::config_file()?;
    if !path.exists() {
        if let Some(imported) = import_legacy(&path)? {
            return Ok(imported);
        }
    }
    load_from(&path)
}

/// [`load`] from an explicit path (used by tests and by `work setup --show`).
pub fn load_from(path: &Path) -> Result<Config> {
    match fs::read_to_string(path) {
        Ok(text) => parse(&text).map_err(|msg| {
            WorkError::Precondition(format!(
                "config file {} is invalid: {msg}\nFix it by hand, or run `work setup` (a backup copy is kept before anything is replaced).",
                path.display()
            ))
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(io_err(format!("reading {}", path.display()))(e)),
    }
}

/// Import the `git` and `workspace` values of the first release's `config.json` into a new
/// `config.toml` at `target`. Runs only when there is no `config.toml`; the old file is left where
/// it is. Anything unreadable is ignored (the defaults apply), because the old file is not WORK's
/// current format and must never block startup.
pub fn import_legacy(target: &Path) -> Result<Option<Config>> {
    let Some(old) = paths::legacy_config_file() else {
        return Ok(None);
    };
    let Ok(text) = fs::read_to_string(&old) else {
        return Ok(None);
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Ok(None);
    };
    let mut cfg = Config::default();
    if let Some(remote) = value["git"]["default_remote"].as_str() {
        cfg.git.default_remote = remote.to_string();
    }
    if let Some(base) = value["git"]["base_branch"].as_str() {
        cfg.git.base_branch = Some(base.to_string());
    }
    if let Some(dir) = value["workspace"]["base_directory"].as_str() {
        cfg.workspace.base_directory = Some(dir.to_string());
    }
    if cfg.validate().is_err() {
        return Ok(None);
    }
    save(&cfg, target)?;
    Ok(Some(cfg))
}

/// What `work setup` found when it looked at an existing config file.
pub struct SetupLoad {
    /// The loaded config, or the defaults when the file was missing or malformed.
    pub config: Config,
    /// Set when the existing file was malformed: (backup path, parse error). Defaults are used.
    pub malformed: Option<(PathBuf, String)>,
}

/// Tolerant load for `work setup`: a malformed file is copied aside with [`backup_file`] and
/// defaults are returned instead of an error, so setup can always start over. The original file
/// is left in place until `save` replaces it.
pub fn load_for_setup(path: &Path) -> Result<SetupLoad> {
    match fs::read_to_string(path) {
        Ok(text) => match parse(&text) {
            Ok(config) => Ok(SetupLoad {
                config,
                malformed: None,
            }),
            Err(msg) => {
                let backup = backup_file(path)?;
                Ok(SetupLoad {
                    config: Config::default(),
                    malformed: Some((backup, msg)),
                })
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SetupLoad {
            config: Config::default(),
            malformed: None,
        }),
        Err(e) => Err(io_err(format!("reading {}", path.display()))(e)),
    }
}

/// Copy `path` to `<name>.bad-<unix-ms>` next to it. The original is left in place.
pub fn backup_file(path: &Path) -> Result<PathBuf> {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "config.toml".to_string());
    let backup = path.with_file_name(format!("{name}.bad-{ms}"));
    fs::copy(path, &backup).map_err(io_err(format!("backing up {}", path.display())))?;
    Ok(backup)
}

/// Serialise `config` as TOML text (what [`save`] writes and `work setup --show` prints).
pub fn to_toml(config: &Config) -> Result<String> {
    toml::to_string_pretty(config)
        .map_err(|e| WorkError::Failed(format!("cannot serialise config: {e}")))
}

/// Validate and write `config` as TOML, atomically (`paths::atomic_write`), creating parent
/// directories as needed.
pub fn save(config: &Config, path: &Path) -> Result<()> {
    config.validate()?;
    paths::atomic_write(path, to_toml(config)?.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_round_trip() {
        let cfg = Config::default();
        let text = to_toml(&cfg).unwrap();
        assert_eq!(parse(&text).unwrap(), cfg);
    }

    #[test]
    fn empty_file_gets_safe_defaults() {
        let cfg = parse("").unwrap();
        assert_eq!(cfg.git.default_remote, "origin");
        assert_eq!(cfg.claude.model, "sonnet");
        assert_eq!(cfg.claude.effort, "low");
        assert!(cfg.claude.executable.is_none());
    }

    #[test]
    fn unknown_keys_are_rejected() {
        assert!(parse("agent_provider = \"other\"").is_err());
        assert!(parse("[claude]\nfallback_model = \"x\"").is_err());
        assert!(parse(
            "[sessions]
retain = 5"
        )
        .is_err());
    }

    #[test]
    fn validation_rules() {
        assert!(parse("version = 2").is_err());
        assert!(parse("[claude]\neffort = \"extreme\"").is_err());
        assert!(parse("[claude]\nmodel = \"\"").is_err());
        assert!(parse("[claude]\nmodel = \"-x\"").is_err());
        assert!(parse("[git]\ndefault_remote = \"-x\"").is_err());
        assert!(parse("[git]\ndefault_remote = \"my remote\"").is_err());
        assert!(parse("[git]\nbase_branch = \"\"").is_err());
        assert!(parse("[workspace]\nbase_directory = \" \"").is_err());
        assert!(parse("[claude]\neffort = \"max\"\nmodel = \"opus\"").is_ok());
    }

    #[test]
    fn claude_path_must_be_absolute_and_named_claude() {
        assert!(is_claude_file_name("CLAUDE.EXE"));
        assert!(!is_claude_file_name("codex"));
        let abs = if cfg!(windows) {
            "C:\\tools\\claude.exe"
        } else {
            "/usr/bin/claude"
        };
        let wrong = if cfg!(windows) {
            "C:\\tools\\codex.exe"
        } else {
            "/usr/bin/codex"
        };
        assert!(validate_claude_path(abs).is_ok());
        assert!(validate_claude_path(wrong).is_err());
        assert!(validate_claude_path("claude").is_err());
    }

    #[test]
    fn save_then_load_and_malformed_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        assert_eq!(load_from(&path).unwrap(), Config::default());
        let mut cfg = Config::default();
        cfg.git.base_branch = Some("develop".to_string());
        cfg.claude.model = "opus".to_string();
        save(&cfg, &path).unwrap();
        assert_eq!(load_from(&path).unwrap(), cfg);
        fs::write(&path, "this is = not [valid").unwrap();
        assert!(matches!(load_from(&path), Err(WorkError::Precondition(_))));
        let loaded = load_for_setup(&path).unwrap();
        let (backup, _msg) = loaded.malformed.expect("malformed file is detected");
        assert_eq!(fs::read_to_string(backup).unwrap(), "this is = not [valid");
        assert_eq!(fs::read_to_string(&path).unwrap(), "this is = not [valid");
        assert_eq!(loaded.config, Config::default());
    }

    #[test]
    fn none_values_are_not_written() {
        let text = to_toml(&Config::default()).unwrap();
        assert!(!text.contains("executable"));
        assert!(!text.contains("base_branch"));
        assert!(text.contains("model = \"sonnet\""));
    }
}
