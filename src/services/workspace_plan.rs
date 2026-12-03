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
