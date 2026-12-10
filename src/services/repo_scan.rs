//! Finding repositories on disk and noticing when their dependencies changed.
//!
//! Responsibility, two read-only jobs:
//!
//! * [`find_repositories`] walks a directory (shallowly) and lists the folders that contain a
//!   `.git` entry, never descending into a repository it found and skipping the usual heavy folders.
//! * [`fingerprint`] hashes the dependency manifests and lockfiles of a repository (names and
//!   contents). The registry stores the fingerprint when setup or sync succeeds; comparing it with
//!   the current one tells the TUI that "dependencies changed since the environment was prepared"
//!   (see [`sync_status`]) without ever running anything.
//!
//! Nothing here writes, executes or reads `.env` files.
//!
//! Callers: `repo.rs`, `commands::project_setup`, the TUI.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

/// Folders never searched or hashed into.
const SKIP_DIRS: [&str; 10] = [
    "node_modules",
    "target",
    ".git",
    ".work",
    "vendor",
    "dist",
    "build",
    ".venv",
    "venv",
    "__pycache__",
];

/// Dependency manifests and lockfiles (file names, any language). Only existing ones count.
pub const MANIFESTS: [&str; 34] = [
    "package.json",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    "bun.lockb",
    "bun.lock",
    "Cargo.toml",
    "Cargo.lock",
    "pyproject.toml",
    "requirements.txt",
    "requirements-dev.txt",
    "poetry.lock",
    "uv.lock",
    "Pipfile",
    "Pipfile.lock",
    "setup.py",
    "go.mod",
    "go.sum",
    "Gemfile",
    "Gemfile.lock",
    "composer.json",
    "composer.lock",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "gradle.lockfile",
    "mix.exs",
    "mix.lock",
    "pubspec.yaml",
    "pubspec.lock",
    "Package.swift",
    "Package.resolved",
    "global.json",
];

/// Largest manifest that is hashed in full (anything bigger is hashed by its length only).
const MAX_HASHED_BYTES: u64 = 4 * 1024 * 1024;

/// Git repositories at most `depth` levels below `root` (`root` itself counts as level 0).
/// Results are sorted. A folder containing `.git` is reported and not searched further.
pub fn find_repositories(root: &Path, depth: usize) -> Vec<PathBuf> {
    let mut found = Vec::new();
    walk(root, depth, &mut found);
    found.sort();
    found
}

fn walk(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    if dir.join(".git").exists() {
        found.push(dir.to_path_buf());
        return;
    }
    if depth == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        // `is_dir` follows symlinks on purpose only for real directories; a link loop is bounded
        // by `depth`.
        if path.is_dir() && !SKIP_DIRS.contains(&name.as_str()) && !name.starts_with('.') {
            walk(&path, depth - 1, found);
        }
    }
}

/// Manifest files of `repo`: those at its root and in its direct, non-skipped subfolders (so
/// simple monorepos are covered). Sorted for a stable hash.
pub fn manifest_files(repo: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut dirs = vec![repo.to_path_buf()];
    if let Ok(entries) = fs::read_dir(repo) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if entry.path().is_dir()
                && !SKIP_DIRS.contains(&name.as_str())
                && !name.starts_with('.')
            {
                dirs.push(entry.path());
            }
        }
    }
    for dir in dirs {
        for name in MANIFESTS {
            let candidate = dir.join(name);
            if candidate.is_file() {
                files.push(candidate);
            }
        }
    }
    files.sort();
    files
}

/// A hash of the manifests and lockfiles of `repo` (relative names and contents), as 16 hex
/// digits. `None` when the repository has none of them.
pub fn fingerprint(repo: &Path) -> Option<String> {
    let files = manifest_files(repo);
    if files.is_empty() {
        return None;
    }
    let mut hasher = DefaultHasher::new();
    for file in &files {
        let relative = file.strip_prefix(repo).unwrap_or(file);
        relative
            .to_string_lossy()
            .replace('\\', "/")
            .hash(&mut hasher);
        match fs::metadata(file) {
            Ok(meta) if meta.len() <= MAX_HASHED_BYTES => {
                fs::read(file).unwrap_or_default().hash(&mut hasher);
            }
            Ok(meta) => meta.len().hash(&mut hasher),
            Err(_) => 0u8.hash(&mut hasher),
        }
    }
    Some(format!("{:016x}", hasher.finish()))
}

/// How a repository's dependencies relate to its last successful setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncStatus {
    /// No manifests: nothing to synchronise.
    NoDependencies,
    /// Setup never succeeded, so there is nothing to compare with.
    NeverPrepared,
    /// Manifests and lockfiles are as they were at the last successful setup or sync.
    UpToDate,
    /// They changed (for example after `git pull`): a sync is recommended.
    NeedsSync,
}

/// Compare the stored fingerprint with the current one. Pure.
pub fn sync_status(stored: Option<&str>, current: Option<&str>) -> SyncStatus {
    match (stored, current) {
        (_, None) => SyncStatus::NoDependencies,
        (None, Some(_)) => SyncStatus::NeverPrepared,
        (Some(a), Some(b)) if a == b => SyncStatus::UpToDate,
        (Some(_), Some(_)) => SyncStatus::NeedsSync,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_dir(root: &Path, name: &str) -> PathBuf {
        let dir = root.join(name);
        fs::create_dir_all(dir.join(".git")).unwrap();
        dir
    }

    #[test]
    fn repositories_are_found_to_the_given_depth_and_not_searched_inside() {
        let tmp = tempfile::tempdir().unwrap();
        let a = repo_dir(tmp.path(), "a");
        let b = repo_dir(&tmp.path().join("group"), "b");
        let nested = repo_dir(&a, "inner-checkout");
        let hidden = repo_dir(&tmp.path().join("node_modules"), "pkg");
        let deep = repo_dir(&tmp.path().join("x").join("y").join("z"), "too-deep");
        let found = find_repositories(tmp.path(), 2);
        assert!(found.contains(&a));
        assert!(found.contains(&b));
        assert!(
            !found.contains(&nested),
            "a found repository is not searched"
        );
        assert!(!found.contains(&hidden), "node_modules is skipped");
        assert!(!found.contains(&deep), "deeper than the limit");
    }

    #[test]
    fn the_fingerprint_changes_with_a_lockfile_and_ignores_other_files() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        assert_eq!(fingerprint(repo), None);
        fs::write(repo.join("package.json"), "{}").unwrap();
        let first = fingerprint(repo).unwrap();
        assert_eq!(first.len(), 16);
        fs::write(repo.join("README.md"), "hello").unwrap();
        fs::write(repo.join(".env"), "SECRET=1").unwrap();
        assert_eq!(fingerprint(repo).unwrap(), first);
        fs::write(repo.join("package-lock.json"), "{\"v\":1}").unwrap();
        let second = fingerprint(repo).unwrap();
        assert_ne!(second, first);
        fs::write(repo.join("package-lock.json"), "{\"v\":2}").unwrap();
        assert_ne!(fingerprint(repo).unwrap(), second);
    }

    #[test]
    fn manifests_one_level_down_count_but_dependency_folders_do_not() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("web")).unwrap();
        fs::create_dir_all(tmp.path().join("node_modules")).unwrap();
        fs::write(tmp.path().join("web").join("package.json"), "{}").unwrap();
        fs::write(tmp.path().join("node_modules").join("package.json"), "{}").unwrap();
        let files = manifest_files(tmp.path());
        assert_eq!(files, vec![tmp.path().join("web").join("package.json")]);
    }

    #[test]
    fn sync_status_cases() {
        assert_eq!(sync_status(Some("a"), None), SyncStatus::NoDependencies);
        assert_eq!(sync_status(None, Some("a")), SyncStatus::NeverPrepared);
        assert_eq!(sync_status(Some("a"), Some("a")), SyncStatus::UpToDate);
        assert_eq!(sync_status(Some("a"), Some("b")), SyncStatus::NeedsSync);
    }
}
