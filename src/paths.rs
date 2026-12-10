//! Platform directories, `~` expansion, lexical path normalisation and atomic file writes.
//!
//! Responsibility: every filesystem location WORK owns and the one safe way to write a file (temp
//! file + `sync_all` + rename). WORK keeps all of its own state in one directory, `~/.work`:
//!
//! ```text
//! ~/.work/
//!   work.db        SQLite: repository registry and task metadata
//!   config.toml    WORK's own settings
//!   reports/       multi-repository setup reports
//! ```
//!
//! Inside a user's repository WORK writes only to `<repo>/.work/` (see `services::history`).
//!
//! `WORK_HOME` (optional) relocates the whole directory. It exists so tests never touch a real user
//! profile; it is not needed in normal use.

use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use directories::{BaseDirs, ProjectDirs};

use crate::errors::{io_err, Result, WorkError};

/// The `WORK_HOME` directory, if set and non-empty.
fn work_home_override() -> Option<PathBuf> {
    std::env::var_os("WORK_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// WORK's data directory: `$WORK_HOME`, else `~/.work`.
pub fn data_dir() -> Result<PathBuf> {
    if let Some(home) = work_home_override() {
        return Ok(home);
    }
    home_dir()
        .map(|h| h.join(".work"))
        .ok_or_else(|| WorkError::Failed("cannot determine your home directory".to_string()))
}

/// Path of WORK's config file: `<data dir>/config.toml`.
pub fn config_file() -> Result<PathBuf> {
    Ok(data_dir()?.join("config.toml"))
}

/// Path of the SQLite database: `<data dir>/work.db`.
pub fn db_file() -> Result<PathBuf> {
    Ok(data_dir()?.join("work.db"))
}

/// Directory of multi-repository setup reports: `<data dir>/reports`.
pub fn reports_dir() -> Result<PathBuf> {
    Ok(data_dir()?.join("reports"))
}

/// Where the first release (JSON config, platform directories) kept its config file, so it can be
/// imported once. `None` when `WORK_HOME` is set (tests) or the platform has no such directory.
pub fn legacy_config_file() -> Option<PathBuf> {
    if work_home_override().is_some() {
        return None;
    }
    ProjectDirs::from("", "", "work-cli").map(|d| d.config_dir().join("config.json"))
}

/// The user's home directory, if the platform can tell.
pub fn home_dir() -> Option<PathBuf> {
    BaseDirs::new().map(|b| b.home_dir().to_path_buf())
}

/// Expand a leading `~`, `~/` or `~\` using `home`. Anything else is returned unchanged.
pub fn expand_tilde_with(input: &str, home: Option<&Path>) -> PathBuf {
    if let Some(home) = home {
        if input == "~" {
            return home.to_path_buf();
        }
        if let Some(rest) = input
            .strip_prefix("~/")
            .or_else(|| input.strip_prefix("~\\"))
        {
            return home.join(rest);
        }
    }
    PathBuf::from(input)
}

/// [`expand_tilde_with`] using the real home directory.
pub fn expand_tilde(input: &str) -> PathBuf {
    let home = home_dir();
    expand_tilde_with(input, home.as_deref())
}

/// The canonical form of an existing path without the Windows `\?` verbatim prefix, so stored
/// paths read normally and compare equal to what users type.
pub fn canonical_clean(path: &Path) -> io::Result<PathBuf> {
    let canonical = fs::canonicalize(path)?;
    let text = canonical.to_string_lossy();
    Ok(match text.strip_prefix("\\\\?\\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => canonical,
    })
}

/// Make `path` absolute (relative to `cwd`) and resolve `.` and `..` lexically. The path does not
/// need to exist. Symlinks are not resolved.
pub fn absolute_normalized(path: &Path, cwd: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };
    let mut out = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Make a directory WORK created readable by its owner only (Unix; a no-op elsewhere). Errors are
/// ignored: the directory is still usable, just with the platform's default permissions.
pub fn make_private_dir(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// Write `bytes` to `path` atomically: temp file in the same directory, flushed to disk, then
/// renamed over the target. A reader sees either the old or the new content, never a mix.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| WorkError::Failed(format!("cannot write to {}", path.display())))?;
    fs::create_dir_all(parent).map_err(io_err(format!("creating {}", parent.display())))?;
    let name = path
        .file_name()
        .ok_or_else(|| WorkError::Failed(format!("cannot write to {}", path.display())))?
        .to_string_lossy()
        .to_string();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = parent.join(format!(".{name}.tmp-{}-{nanos}", std::process::id()));

    let written = (|| -> io::Result<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        // Config and session files may hold prompts and other private text: owner-only on Unix
        // (Windows files inherit the owner-only ACL of the user profile folders WORK writes to).
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(io_err(format!("writing {}", tmp.display()))(e));
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(io_err(format!("replacing {}", path.display()))(e));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tilde_expansion() {
        let home = PathBuf::from("/home/me");
        assert_eq!(expand_tilde_with("~", Some(&home)), home);
        assert_eq!(
            expand_tilde_with("~/work", Some(&home)),
            PathBuf::from("/home/me/work")
        );
        assert_eq!(
            expand_tilde_with("~\\work", Some(&home)),
            PathBuf::from("/home/me").join("work")
        );
        assert_eq!(
            expand_tilde_with("~other", Some(&home)),
            PathBuf::from("~other")
        );
        assert_eq!(expand_tilde_with("~/x", None), PathBuf::from("~/x"));
        assert_eq!(
            expand_tilde_with("rel/dir", Some(&home)),
            PathBuf::from("rel/dir")
        );
    }

    #[test]
    fn normalisation_is_lexical() {
        let cwd = Path::new("/base/dir");
        assert_eq!(
            absolute_normalized(Path::new("a/./b/../c"), cwd),
            PathBuf::from("/base/dir/a/c")
        );
        assert_eq!(
            absolute_normalized(Path::new("/x/y/../z"), cwd),
            PathBuf::from("/x/z")
        );
    }

    #[test]
    fn atomic_write_creates_replaces_and_leaves_no_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("nested").join("file.json");
        atomic_write(&target, b"one").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"one");
        atomic_write(&target, b"two").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"two");
        let leftovers: Vec<_> = fs::read_dir(target.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(leftovers, vec!["file.json".to_string()]);
    }
}
