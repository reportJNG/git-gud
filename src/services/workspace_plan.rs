//! Pure planning logic for `work workspace`: URL parsing, name validation, destination naming and
//! the clone plan. No terminal, no network, no Git here, so it is fully unit-testable.
//!
//! Safety stance: only `https://`, `ssh://` and scp-like `user@host:path` sources are accepted.
//! That allow-list also keeps Git's dangerous transports (`ext::`, `fd::`, `file://`, local paths)
//! and plain `http://` out. Credentials inside a URL are rejected: Git's own credential helper and
//! SSH keys are used instead.

use percent_encoding::percent_decode_str;

/// A parsed repository source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub clone_url: String,
    /// `None` = the URL did not name a branch; the user is asked.
    pub branch: Option<String>,
    pub repo_name: String,
}

type Parsed<T> = std::result::Result<T, String>;

fn strip_scheme<'a>(input: &'a str, scheme: &str) -> Option<&'a str> {
    input
        .get(..scheme.len())
        .filter(|prefix| prefix.eq_ignore_ascii_case(scheme))
        .map(|_| &input[scheme.len()..])
}

fn decode_segment(segment: &str) -> Parsed<String> {
    let decoded = percent_decode_str(segment)
        .decode_utf8()
        .map_err(|_| "the URL contains invalid percent-encoding".to_string())?
        .to_string();
    if decoded.chars().any(|c| c.is_control()) {
        return Err("the URL contains control characters".to_string());
    }
    Ok(decoded)
}

fn valid_user(user: &str) -> bool {
    !user.is_empty()
        && !user.starts_with('-')
        && user
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// A host name, optionally with `:port` (not for scp-like sources).
fn validate_host(host_and_port: &str, allow_port: bool) -> Parsed<()> {
    let (host, port) = match host_and_port.rsplit_once(':') {
        Some((h, p)) if allow_port => (h, Some(p)),
        Some(_) => return Err("the host must not contain ':'".to_string()),
        None => (host_and_port, None),
    };
    if host.is_empty()
        || host.starts_with('-')
        || host.starts_with('.')
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        return Err(format!("{host:?} is not a valid host name"));
    }
    if let Some(p) = port {
        if p.is_empty() || p.len() > 5 || !p.chars().all(|c| c.is_ascii_digit()) {
            return Err(format!("{p:?} is not a valid port"));
        }
    }
    Ok(())
}

fn split_authority(rest: &str) -> (&str, &str) {
    match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    }
}

fn repo_name_of(last_segment: &str) -> Parsed<String> {
    let name = last_segment.strip_suffix(".git").unwrap_or(last_segment);
    if name.is_empty() || name.chars().all(|c| c == '.') {
        return Err("could not work out the repository name from the URL".to_string());
    }
    Ok(name.to_string())
}

fn github_name(part: &str, what: &str) -> Parsed<String> {
    let decoded = decode_segment(part)?;
    let ok = !decoded.is_empty()
        && !decoded.chars().all(|c| c == '.')
        && decoded
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if ok {
        Ok(decoded)
    } else {
        Err(format!("{decoded:?} is not a valid GitHub {what}"))
    }
}

fn parse_github(segments: &[&str]) -> Parsed<Source> {
    let owner = github_name(segments[0], "owner")?;
    let repo_raw = decode_segment(segments[1])?;
    let repo = github_name(repo_raw.strip_suffix(".git").unwrap_or(&repo_raw), "repository name")?;
    let branch = match segments.get(2) {
        None => None,
        Some(&"tree") => {
            let rest = &segments[3..];
            if rest.is_empty() {
                return Err("the URL ends with /tree/ but names no branch".to_string());
            }
            let mut parts = Vec::new();
            for raw in rest {
                let part = decode_segment(raw)?;
                if part.is_empty() || part == "." || part == ".." {
                    return Err("the branch part of the URL is not valid".to_string());
                }
                parts.push(part);
            }
            // everything after /tree/, slashes kept: `feature/x-1` is one branch name
            Some(parts.join("/"))
        }
        Some(other) => {
            return Err(format!(
                "GitHub /{other}/ URLs are not supported; use https://github.com/OWNER/REPO/tree/BRANCH or a clone URL"
            ))
        }
    };
    Ok(Source {
        clone_url: format!("https://github.com/{owner}/{repo}.git"),
        branch,
        repo_name: repo,
    })
}

fn parse_https(rest: &str) -> Parsed<Source> {
    let (authority, path_and_more) = split_authority(rest);
    if authority.contains('@') {
        return Err(
            "do not put credentials in the URL; Git uses your configured credential helper or SSH keys"
                .to_string(),
        );
    }
    validate_host(authority, true)?;
    let path = path_and_more.split(['?', '#']).next().unwrap_or("");
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return Err("the URL has no repository path".to_string());
    }
    let host = authority.to_ascii_lowercase();
    if host == "github.com" || host == "www.github.com" {
        if segments.len() < 2 {
            return Err("a GitHub URL needs OWNER/REPO".to_string());
        }
        return parse_github(&segments);
    }
    // Other providers: a normal clone URL; the branch is asked for. No provider-specific guessing.
    let repo_name = repo_name_of(&decode_segment(segments[segments.len() - 1])?)?;
    Ok(Source {
        clone_url: format!("https://{host}/{}", segments.join("/")),
        branch: None,
        repo_name,
    })
}

fn parse_ssh_url(rest: &str) -> Parsed<Source> {
    if rest.contains('?') || rest.contains('#') {
        return Err("remove the query or fragment from the ssh:// URL".to_string());
    }
    let (authority, path) = split_authority(rest);
    let host_part = match authority.rsplit_once('@') {
        Some((user, host)) => {
            if !valid_user(user) {
                return Err(format!("{user:?} is not a valid user name"));
            }
            host
        }
        None => authority,
    };
    validate_host(host_part, true)?;
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return Err("the URL has no repository path".to_string());
    }
    let repo_name = repo_name_of(segments[segments.len() - 1])?;
    Ok(Source {
        clone_url: format!("ssh://{authority}/{}", segments.join("/")),
        branch: None,
        repo_name,
    })
}

fn parse_scp_like(input: &str) -> Parsed<Source> {
    let unsupported = || {
        format!("{input:?} is not a supported repository URL; use https://…, ssh://… or user@host:owner/repo.git")
    };
    let (left, path) = input.split_once(':').ok_or_else(unsupported)?;
    let (user, host) = left.split_once('@').ok_or_else(unsupported)?;
    if !valid_user(user) {
        return Err(format!("{user:?} is not a valid user name"));
    }
    validate_host(host, false)?;
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() || path.starts_with('-') {
        return Err(unsupported());
    }
    let repo_name = repo_name_of(segments[segments.len() - 1])?;
    Ok(Source {
        clone_url: input.to_string(),
        branch: None,
        repo_name,
    })
}

/// Parse what the user typed for one repository/branch.
pub fn parse_source(input: &str) -> Parsed<Source> {
    let input = input.trim();
    if input.is_empty() {
        return Err("enter a repository or branch URL".to_string());
    }
    if input.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("a URL must not contain spaces or control characters".to_string());
    }
    if let Some(rest) = strip_scheme(input, "https://") {
        return parse_https(rest);
    }
    if input.get(..7).map(|p| p.eq_ignore_ascii_case("http://")).unwrap_or(false) {
        return Err("plain http:// URLs are not supported; use https:// or ssh".to_string());
    }
    if let Some(rest) = strip_scheme(input, "ssh://") {
        return parse_ssh_url(rest);
    }
    if input.contains("://") || input.contains("::") {
        return Err(format!(
            "unsupported URL scheme in {input:?}; use https://, ssh:// or user@host:owner/repo.git"
        ));
    }
    parse_scp_like(input)
}

// ───────────────────────────── names and destinations ─────────────────────────────

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::paths;

/// Upper bound for the number of workspaces and for the number of branches.
pub const MAX_COUNT: usize = 50;
/// More clones than this get an extra "large plan" line in the preview.
pub const LARGE_PLAN: usize = 25;

const WINDOWS_RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
    "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

fn is_forbidden_char(c: char) -> bool {
    matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
}

/// A workspace or destination name must be one portable path segment. The same rules apply on every
/// OS so a workspace folder can be synced or shared between Windows and Linux.
pub fn validate_segment(name: &str) -> Parsed<()> {
    if name.is_empty() {
        return Err("the name is empty".to_string());
    }
    if name.len() > 255 {
        return Err("the name is longer than 255 bytes".to_string());
    }
    if name == "." || name == ".." {
        return Err(format!("{name:?} is not allowed"));
    }
    if let Some(bad) = name.chars().find(|c| is_forbidden_char(*c)) {
        return Err(format!(
            "the name must not contain {:?} (no path separators, drive letters, wildcards or control characters)",
            bad
        ));
    }
    if name.trim() != name {
        return Err("the name must not start or end with a space".to_string());
    }
    if name.ends_with('.') {
        return Err("the name must not end with a dot".to_string());
    }
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    if WINDOWS_RESERVED.contains(&stem.as_str()) {
        return Err(format!("{name:?} is a reserved device name on Windows"));
    }
    Ok(())
}

fn sanitize_part(part: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for c in part.chars() {
        let c = if is_forbidden_char(c) || c.is_whitespace() { '-' } else { c };
        if c == '-' {
            if !last_dash {
                out.push('-');
            }
            last_dash = true;
        } else {
            out.push(c);
            last_dash = false;
        }
    }
    out.trim_matches('-').trim_end_matches(['.', ' ']).to_string()
}

/// `<repo>--<branch>` with `/` and other unsafe characters turned into `-`.
pub fn destination_name(repo_name: &str, branch: &str) -> String {
    let repo = sanitize_part(repo_name);
    let branch = sanitize_part(branch);
    format!(
        "{}--{}",
        if repo.is_empty() { "repo" } else { &repo },
        if branch.is_empty() { "branch" } else { &branch }
    )
}

/// A whole number from `1` to `max`.
pub fn parse_count(input: &str, max: usize) -> Parsed<usize> {
    match input.trim().parse::<usize>() {
        Ok(n) if (1..=max).contains(&n) => Ok(n),
        _ => Err(format!("enter a whole number from 1 to {max}")),
    }
}

/// Expand `~`, make the path absolute against `cwd` and normalise `.`/`..` (it need not exist).
pub fn resolve_parent(input: &str, cwd: &Path, home: Option<&Path>) -> PathBuf {
    paths::absolute_normalized(&paths::expand_tilde_with(input.trim(), home), cwd)
}

// ───────────────────────────── plan ─────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloneSpec {
    pub clone_url: String,
    pub branch: String,
    /// Folder name inside every workspace, e.g. `fantasy-api--feature-x`.
    pub dest_name: String,
}

/// What the user asked for: every clone goes into every workspace.
#[derive(Debug, Clone)]
pub struct Plan {
    pub parent: PathBuf,
    pub workspaces: Vec<String>,
    pub clones: Vec<CloneSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Conflict {
    /// The workspace directory already exists (it may be reused; nothing inside is touched).
    WorkspaceExists(String),
    /// This destination already exists inside an existing workspace (it is never overwritten).
    DestinationExists { workspace: String, dest: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub workspace: String,
    pub clone_index: usize,
    pub path: PathBuf,
}

/// The work that remains after conflicts were decided: directories to create and clones to make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecPlan {
    pub parent: PathBuf,
    pub create_dirs: Vec<PathBuf>,
    pub jobs: Vec<Job>,
}

/// Problems that make the plan impossible, found before anything is touched.
pub fn duplicate_problems(plan: &Plan) -> Vec<String> {
    let mut problems = Vec::new();
    let mut seen = HashSet::new();
    for name in &plan.workspaces {
        if !seen.insert(name.to_lowercase()) {
            problems.push(format!("the workspace name {name:?} is used twice (names are compared ignoring case)"));
        }
    }
    let mut pairs = HashSet::new();
    let mut dests = HashSet::new();
    for c in &plan.clones {
        if !pairs.insert((c.clone_url.to_lowercase(), c.branch.clone())) {
            problems.push(format!("{} @ {} is listed twice", c.clone_url, c.branch));
        }
        if !dests.insert(c.dest_name.to_lowercase()) {
            problems.push(format!("the destination folder {:?} is used twice", c.dest_name));
        }
    }
    problems
}

fn meta(path: &Path) -> Parsed<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot inspect {}: {e}", path.display())),
    }
}

/// Look at the file system and list everything that already exists. A path that exists but is
/// not a plain directory (a file, a symlink) is a hard error: it is never reused or replaced.
pub fn detect_conflicts(plan: &Plan) -> Parsed<Vec<Conflict>> {
    if let Some(m) = meta(&plan.parent)? {
        if !m.is_dir() {
            return Err(format!("{} exists and is not a directory", plan.parent.display()));
        }
    }
    let mut conflicts = Vec::new();
    for ws in &plan.workspaces {
        let ws_path = plan.parent.join(ws);
        let Some(m) = meta(&ws_path)? else { continue };
        if m.file_type().is_symlink() || !m.is_dir() {
            return Err(format!(
                "{} already exists and is not a plain directory; choose another workspace name",
                ws_path.display()
            ));
        }
        conflicts.push(Conflict::WorkspaceExists(ws.clone()));
        for clone in &plan.clones {
            if meta(&ws_path.join(&clone.dest_name))?.is_some() {
                conflicts.push(Conflict::DestinationExists {
                    workspace: ws.clone(),
                    dest: clone.dest_name.clone(),
                });
            }
        }
    }
    Ok(conflicts)
}

/// Directories still to create and clones still to make. Destinations that already exist are left
/// out (they are never touched); the caller has already agreed to skip them.
pub fn build_exec_plan(plan: &Plan) -> Parsed<ExecPlan> {
    let mut create_dirs = Vec::new();
    let mut jobs = Vec::new();
    for ws in &plan.workspaces {
        let ws_path = plan.parent.join(ws);
        let ws_exists = meta(&ws_path)?.is_some();
        if !ws_exists {
            create_dirs.push(ws_path.clone());
        }
        for (index, clone) in plan.clones.iter().enumerate() {
            let path = ws_path.join(&clone.dest_name);
            if ws_exists && meta(&path)?.is_some() {
                continue;
            }
            jobs.push(Job {
                workspace: ws.clone(),
                clone_index: index,
                path,
            });
        }
    }
    Ok(ExecPlan {
        parent: plan.parent.clone(),
        create_dirs,
        jobs,
    })
}

/// `(network clones, local copies)` for the preview. With reuse, each branch is fetched once.
pub fn clone_counts(exec: &ExecPlan, reuse: bool) -> (usize, usize) {
    if !reuse {
        return (exec.jobs.len(), 0);
    }
    let distinct: HashSet<usize> = exec.jobs.iter().map(|j| j.clone_index).collect();
    (distinct.len(), exec.jobs.len() - distinct.len())
}

#[cfg(test)]
mod plan_tests {
    use super::*;

    #[test]
    fn segment_rules() {
        for good in ["fantasy-api", "a.b", "name with spaces inside", "日本語", "x--y", ".hidden"] {
            assert!(validate_segment(good).is_ok(), "{good}");
        }
        for bad in [
            "", ".", "..", "a/b", "a\\b", "C:", "con", "CON", "con.txt", "NUL", "lpt1", "Com9.log",
            "trailing.", "trailing ", " leading", "star*", "q?", "a|b", "a<b", "a\"b", "tab\there", "nul\0byte",
        ] {
            assert!(validate_segment(bad).is_err(), "{bad:?}");
        }
        assert!(validate_segment(&"x".repeat(256)).is_err());
        assert!(validate_segment("console").is_ok());
    }

    #[test]
    fn destination_names_are_safe_and_follow_repo_dash_dash_branch() {
        assert_eq!(destination_name("fantasy-api", "fdz-120-player-fix"), "fantasy-api--fdz-120-player-fix");
        assert_eq!(destination_name("repo", "feature/x"), "repo--feature-x");
        assert_eq!(destination_name("repo", "a//b:c*d"), "repo--a-b-c-d");
        assert_eq!(destination_name("repo", "dots."), "repo--dots");
        assert_eq!(destination_name("", "///"), "repo--branch");
        for (r, b) in [("repo", "feature/x"), ("r", "CON"), ("r", "a:b")] {
            assert!(validate_segment(&destination_name(r, b)).is_ok());
        }
    }

    #[test]
    fn counts() {
        assert_eq!(parse_count("2", 50), Ok(2));
        assert_eq!(parse_count(" 50 ", 50), Ok(50));
        for bad in ["0", "51", "-1", "two", "", "1.5"] {
            assert!(parse_count(bad, 50).is_err(), "{bad}");
        }
    }

    #[test]
    fn parent_resolution() {
        let home = PathBuf::from("/home/me");
        let cwd = PathBuf::from("/work");
        assert_eq!(resolve_parent("~/workspaces", &cwd, Some(&home)), PathBuf::from("/home/me/workspaces"));
        assert_eq!(resolve_parent("a/../b", &cwd, Some(&home)), PathBuf::from("/work/b"));
        assert_eq!(resolve_parent("/abs/./x", &cwd, Some(&home)), PathBuf::from("/abs/x"));
    }

    fn spec(url: &str, branch: &str, dest: &str) -> CloneSpec {
        CloneSpec {
            clone_url: url.to_string(),
            branch: branch.to_string(),
            dest_name: dest.to_string(),
        }
    }

    fn plan(parent: &Path) -> Plan {
        Plan {
            parent: parent.to_path_buf(),
            workspaces: vec!["one".to_string(), "two".to_string()],
            clones: vec![
                spec("https://github.com/o/r.git", "a", "r--a"),
                spec("https://github.com/o/r.git", "b", "r--b"),
            ],
        }
    }

    #[test]
    fn duplicates_are_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let mut p = plan(tmp.path());
        assert!(duplicate_problems(&p).is_empty());
        p.workspaces.push("ONE".to_string());
        p.clones.push(spec("https://GITHUB.com/o/r.git", "a", "other"));
        p.clones.push(spec("https://github.com/o/x.git", "c", "R--A"));
        let problems = duplicate_problems(&p);
        assert_eq!(problems.len(), 3, "{problems:?}");
    }

    #[test]
    fn a_fresh_parent_has_no_conflicts_and_everything_is_planned() {
        let tmp = tempfile::tempdir().unwrap();
        let p = plan(&tmp.path().join("not-created-yet"));
        assert!(detect_conflicts(&p).unwrap().is_empty());
        let exec = build_exec_plan(&p).unwrap();
        assert_eq!(exec.create_dirs.len(), 2);
        assert_eq!(exec.jobs.len(), 4);
        assert_eq!(clone_counts(&exec, true), (2, 2));
        assert_eq!(clone_counts(&exec, false), (4, 0));
    }

    #[test]
    fn existing_workspaces_and_destinations_are_found_and_skipped_not_touched() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("one").join("r--a")).unwrap();
        fs::write(tmp.path().join("one").join("r--a").join("keep.txt"), "mine").unwrap();
        let p = plan(tmp.path());

        let conflicts = detect_conflicts(&p).unwrap();
        assert_eq!(
            conflicts,
            vec![
                Conflict::WorkspaceExists("one".to_string()),
                Conflict::DestinationExists {
                    workspace: "one".to_string(),
                    dest: "r--a".to_string()
                }
            ]
        );
        let exec = build_exec_plan(&p).unwrap();
        assert_eq!(exec.create_dirs, vec![tmp.path().join("two")]);
        let targets: Vec<PathBuf> = exec.jobs.iter().map(|j| j.path.clone()).collect();
        assert!(!targets.contains(&tmp.path().join("one").join("r--a")));
        assert!(targets.contains(&tmp.path().join("one").join("r--b")));
        assert_eq!(exec.jobs.len(), 3);
        // nothing was modified by planning
        assert_eq!(fs::read_to_string(tmp.path().join("one").join("r--a").join("keep.txt")).unwrap(), "mine");
    }

    #[test]
    fn a_file_in_the_way_is_a_hard_error() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("one"), "i am a file").unwrap();
        assert!(detect_conflicts(&plan(tmp.path())).is_err());

        let parent_file = tmp.path().join("parent-file");
        fs::write(&parent_file, "x").unwrap();
        assert!(detect_conflicts(&plan(&parent_file)).is_err());
    }
}

#[cfg(test)]
mod source_tests {
    use super::*;

    fn ok(input: &str) -> Source {
        parse_source(input).unwrap_or_else(|e| panic!("{input}: {e}"))
    }

    #[test]
    fn github_branch_urls_keep_slashes_in_the_branch() {
        let s = ok("https://github.com/OWNER/REPO/tree/feature/x-1");
        assert_eq!(s.clone_url, "https://github.com/OWNER/REPO.git");
        assert_eq!(s.branch.as_deref(), Some("feature/x-1"));
        assert_eq!(s.repo_name, "REPO");

        let deep = ok("https://github.com/o/r/tree/user/team/topic/part-2");
        assert_eq!(deep.branch.as_deref(), Some("user/team/topic/part-2"));
    }

    #[test]
    fn query_fragment_trailing_slash_and_percent_encoding_are_handled() {
        assert_eq!(
            ok("https://github.com/o/r/tree/feat/x?tab=readme#top").branch.as_deref(),
            Some("feat/x")
        );
        assert_eq!(ok("https://github.com/o/r/tree/feat%2Fx").branch.as_deref(), Some("feat/x"));
        assert_eq!(ok("https://github.com/o/r/tree/main/").branch.as_deref(), Some("main"));
        assert_eq!(ok("https://github.com/o/r/tree/日本語").branch.as_deref(), Some("日本語"));
        assert_eq!(ok("https://github.com/o/r/tree/%E6%97%A5").branch.as_deref(), Some("日"));
    }

    #[test]
    fn plain_github_clone_urls_ask_for_a_branch() {
        for input in [
            "https://github.com/o/r",
            "https://github.com/o/r/",
            "https://github.com/o/r.git",
            "https://www.github.com/o/r.git",
            "HTTPS://GitHub.com/o/r",
        ] {
            let s = ok(input);
            assert_eq!(s.clone_url, "https://github.com/o/r.git", "{input}");
            assert_eq!(s.branch, None);
            assert_eq!(s.repo_name, "r");
        }
    }

    #[test]
    fn ssh_and_scp_like_sources() {
        let scp = ok("git@github.com:OWNER/REPO.git");
        assert_eq!(scp.clone_url, "git@github.com:OWNER/REPO.git");
        assert_eq!(scp.repo_name, "REPO");
        assert_eq!(scp.branch, None);

        let ssh = ok("ssh://git@example.com:2222/team/project.git");
        assert_eq!(ssh.clone_url, "ssh://git@example.com:2222/team/project.git");
        assert_eq!(ssh.repo_name, "project");
    }

    #[test]
    fn other_providers_are_taken_as_plain_clone_urls() {
        let s = ok("https://gitlab.example.com/group/sub/project.git");
        assert_eq!(s.clone_url, "https://gitlab.example.com/group/sub/project.git");
        assert_eq!(s.repo_name, "project");
        assert_eq!(s.branch, None);
        // no provider-specific guessing: /tree/ is not interpreted outside GitHub
        assert_eq!(ok("https://gitlab.example.com/g/p/-/tree/main").branch, None);
    }

    #[test]
    fn unsafe_or_unsupported_inputs_are_rejected() {
        for bad in [
            "",
            "   ",
            "http://github.com/o/r",
            "HTTP://github.com/o/r",
            "git://github.com/o/r.git",
            "file:///tmp/repo",
            "ext::sh -c touch% /tmp/pwned",
            "fd::3",
            "/home/me/repo",
            "C:\\work\\repo",
            "./repo",
            "https://user:pass@github.com/o/r",
            "https://token@github.com/o/r",
            "https://github.com/o/r/pull/12",
            "https://github.com/o/r/blob/main/README.md",
            "https://github.com/o/r/tree/",
            "https://github.com/o",
            "https://github.com/",
            "https://-oProxyCommand=evil/o/r",
            "git@-oProxyCommand=x:o/r.git",
            "-oProxyCommand=x@host:o/r.git",
            "git@host:",
            "https://github.com/o/r/tree/a/../b",
            "https://github.com/o/r with space",
            "ssh://git@host/repo.git?x=1",
            "https://exa mple.com/r",
        ] {
            assert!(parse_source(bad).is_err(), "should be rejected: {bad:?}");
        }
    }

    #[test]
    fn errors_say_what_to_do() {
        let e = parse_source("http://github.com/o/r").unwrap_err();
        assert!(e.contains("https"), "{e}");
        let e = parse_source("https://github.com/o/r/pull/1").unwrap_err();
        assert!(e.contains("/tree/BRANCH"), "{e}");
        let e = parse_source("https://u:p@github.com/o/r").unwrap_err();
        assert!(e.contains("credential"), "{e}");
    }
}
