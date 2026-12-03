//! WORK's own configuration file.
//!
//! Responsibility: a small validated JSON config (see `docs/plan/03-cli-and-config.md`). WORK never
//! reads or writes Agy's settings and never stores secrets. Writes are atomic; a malformed file is
//! copied aside (never deleted) before `work setup` replaces it.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::errors::{io_err, Result, WorkError};
use crate::paths;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum TerminalMode {
    /// Always open a separate terminal window; stop if that is impossible.
    #[default]
    New,
    /// Run in the current terminal.
    Current,
    /// Open a new window when possible, otherwise ask before using the current terminal.
    Auto,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgyConfig {
    /// Absolute path to the Agy executable; `None` = look up `agy` on PATH.
    pub executable: Option<String>,
    pub terminal_mode: TerminalMode,
    /// Linux terminal emulator override (path or name of a supported emulator).
    pub terminal_executable: Option<String>,
    pub copy_output: bool,
}

impl Default for AgyConfig {
    fn default() -> Self {
        Self {
            executable: None,
            terminal_mode: TerminalMode::New,
            terminal_executable: None,
            copy_output: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GitConfig {
    pub default_remote: String,
    /// Preferred base branch; only used when it exists in the current repository.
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

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkspaceConfig {
    /// Default parent directory for `work workspace` (may start with `~`).
    pub base_directory: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SessionsConfig {
    pub retain: u32,
}

impl Default for SessionsConfig {
    fn default() -> Self {
        Self { retain: 10 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub version: u32,
    pub agy: AgyConfig,
    pub git: GitConfig,
    pub workspace: WorkspaceConfig,
    pub sessions: SessionsConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: 1,
            agy: AgyConfig::default(),
            git: GitConfig::default(),
            workspace: WorkspaceConfig::default(),
            sessions: SessionsConfig::default(),
        }
    }
}

/// Only the real Agy executable names are accepted (Agy is the only supported agent).
pub fn is_agy_file_name(name: &str) -> bool {
    matches!(
        name.to_lowercase().as_str(),
        "agy" | "agy.exe" | "agy.cmd" | "agy.bat"
    )
}

pub fn validate_agy_path(value: &str) -> Result<()> {
    let path = Path::new(value);
    if !path.is_absolute() {
        return Err(WorkError::Invalid(format!(
            "agy.executable must be an absolute path, got {value:?}"
        )));
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    if !is_agy_file_name(&name) {
        return Err(WorkError::Invalid(format!(
            "agy.executable must point to the Agy executable (agy, agy.exe, agy.cmd or agy.bat), got {name:?}"
        )));
    }
    Ok(())
}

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
    pub fn validate(&self) -> Result<()> {
        if self.version != 1 {
            return Err(WorkError::Invalid(format!(
                "unsupported config version {} (this WORK CLI understands version 1)",
                self.version
            )));
        }
        if !(1..=100).contains(&self.sessions.retain) {
            return Err(WorkError::Invalid(format!(
                "sessions.retain must be between 1 and 100, got {}",
                self.sessions.retain
            )));
        }
        validate_ref_like("git.default_remote", &self.git.default_remote)?;
        if let Some(branch) = &self.git.base_branch {
            validate_ref_like("git.base_branch", branch)?;
        }
        if let Some(exe) = &self.agy.executable {
            validate_agy_path(exe)?;
        }
        if let Some(term) = &self.agy.terminal_executable {
            if term.trim().is_empty() {
                return Err(WorkError::Invalid(
                    "agy.terminal_executable must not be empty".to_string(),
                ));
            }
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

/// Parse and validate. The error text already contains serde's line/column information.
pub fn parse(text: &str) -> std::result::Result<Config, String> {
    let cfg: Config = serde_json::from_str(text).map_err(|e| e.to_string())?;
    cfg.validate().map_err(|e| e.to_string())?;
    Ok(cfg)
}

/// Load the config for a normal command. A missing file means defaults; a malformed one is an
/// error that points at `work setup` (which keeps a backup before replacing anything).
pub fn load() -> Result<Config> {
    load_from(&paths::config_file()?)
}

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

/// What `work setup` found when it looked at an existing config file.
pub struct SetupLoad {
    pub config: Config,
    /// Set when the existing file was malformed: (backup path, parse error). Defaults are used.
    pub malformed: Option<(PathBuf, String)>,
}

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
        .unwrap_or_else(|| "config.json".to_string());
    let backup = path.with_file_name(format!("{name}.bad-{ms}"));
    fs::copy(path, &backup).map_err(io_err(format!("backing up {}", path.display())))?;
    Ok(backup)
}

pub fn save(config: &Config, path: &Path) -> Result<()> {
    config.validate()?;
    let mut bytes = serde_json::to_vec_pretty(config)
        .map_err(|e| WorkError::Failed(format!("cannot serialise config: {e}")))?;
    bytes.push(b'\n');
    paths::atomic_write(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_round_trip() {
        let cfg = Config::default();
        let text = serde_json::to_string(&cfg).unwrap();
        assert_eq!(parse(&text).unwrap(), cfg);
    }

    #[test]
    fn empty_object_gets_safe_defaults() {
        let cfg = parse("{}").unwrap();
        assert_eq!(cfg.git.default_remote, "origin");
        assert_eq!(cfg.sessions.retain, 10);
        assert_eq!(cfg.agy.terminal_mode, TerminalMode::New);
        assert!(cfg.agy.copy_output);
    }

    #[test]
    fn unknown_keys_are_rejected() {
        assert!(parse(r#"{"agent_provider":"other"}"#).is_err());
        assert!(parse(r#"{"agy":{"model":"x"}}"#).is_err());
    }

    #[test]
    fn validation_rules() {
        assert!(parse(r#"{"version":2}"#).is_err());
        assert!(parse(r#"{"sessions":{"retain":0}}"#).is_err());
        assert!(parse(r#"{"sessions":{"retain":101}}"#).is_err());
        assert!(parse(r#"{"git":{"default_remote":"-x"}}"#).is_err());
        assert!(parse(r#"{"git":{"default_remote":"my remote"}}"#).is_err());
        assert!(parse(r#"{"git":{"base_branch":""}}"#).is_err());
        assert!(parse(r#"{"agy":{"terminal_mode":"sometimes"}}"#).is_err());
    }

    #[test]
    fn agy_path_must_be_absolute_and_named_agy() {
        assert!(!is_agy_file_name("claude"));
        assert!(is_agy_file_name("AGY.EXE"));
        let abs = if cfg!(windows) { "C:\\tools\\agy.exe" } else { "/usr/bin/agy" };
        let wrong = if cfg!(windows) { "C:\\tools\\codex.exe" } else { "/usr/bin/codex" };
        assert!(validate_agy_path(abs).is_ok());
        assert!(validate_agy_path(wrong).is_err());
        assert!(validate_agy_path("agy").is_err());
    }

    #[test]
    fn save_then_load_and_malformed_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");

        assert_eq!(load_from(&path).unwrap(), Config::default());

        let mut cfg = Config::default();
        cfg.git.base_branch = Some("develop".to_string());
        save(&cfg, &path).unwrap();
        assert_eq!(load_from(&path).unwrap(), cfg);

        fs::write(&path, "{ not json").unwrap();
        assert!(matches!(load_from(&path), Err(WorkError::Precondition(_))));
        let loaded = load_for_setup(&path).unwrap();
        let (backup, _msg) = loaded.malformed.expect("malformed file is detected");
        assert_eq!(fs::read_to_string(backup).unwrap(), "{ not json");
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ not json");
        assert_eq!(loaded.config, Config::default());
    }
}
