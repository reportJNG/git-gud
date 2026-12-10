//! Read-only GitHub access: look up the pull request of the current branch with `gh pr view`.
//!
//! Responsibility: this is the **only** place WORK talks to the GitHub CLI, and the only command it
//! ever runs is `gh pr view --json <fields>`. WORK never creates, edits, comments on, reviews or
//! otherwise writes to anything on GitHub. `gh` is optional: when it is missing, not signed in, or
//! finds no pull request, the caller falls back to the configured/detected base branch and asks the
//! user to confirm it.
//!
//! Caller: `commands/rebase.rs` (base-branch discovery). Design: `docs/plan/08-rebase.md`.
//!
//! Entry points: `view_current_pr` (the only function that starts a process) and `parse_pr_json`
//! (pure). A test in this file fails if the production code gains any write-style usage.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Deserialize;

/// The one and only `gh` invocation (after the program name).
pub const PR_VIEW_ARGS: [&str; 4] = [
    "pr",
    "view",
    "--json",
    "number,url,state,baseRefName,headRefName,isCrossRepository",
];

/// Upper bound for the lookup; a slower `gh` is killed and reported as not available.
const GH_TIMEOUT: Duration = Duration::from_secs(15);

/// The fields of a pull request that WORK uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    /// Pull request number.
    pub number: u64,
    /// Web address of the pull request.
    pub url: String,
    /// `OPEN`, `CLOSED` or `MERGED`.
    pub state: String,
    /// Branch the pull request targets (`baseRefName`).
    pub base_branch: String,
    /// Branch the pull request comes from (`headRefName`).
    pub head_branch: String,
    /// `true` when the pull request comes from a fork, so the base lives on another remote.
    pub cross_repository: bool,
}

/// Result of `view_current_pr`. Never an error: a missing pull request is a normal case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrLookup {
    /// `gh` found the pull request of the current branch.
    Found(PullRequest),
    /// No pull request information is available; carries the reason.
    NotAvailable(String),
}

/// Serde shape of the JSON that `gh pr view --json` prints (camelCase keys).
#[derive(Deserialize)]
struct Raw {
    number: u64,
    url: String,
    state: String,
    #[serde(rename = "baseRefName")]
    base_ref_name: String,
    #[serde(rename = "headRefName")]
    head_ref_name: String,
    #[serde(rename = "isCrossRepository", default)]
    is_cross_repository: bool,
}

/// Parse the JSON printed by `gh pr view --json ...` (see `PR_VIEW_ARGS`). Pure. The state is
/// upper-cased; a missing `isCrossRepository` counts as `false`. Bad input is an `Err` with a
/// readable message, never a panic.
pub fn parse_pr_json(text: &str) -> std::result::Result<PullRequest, String> {
    let raw: Raw = serde_json::from_str(text)
        .map_err(|e| format!("could not understand the output of `gh pr view`: {e}"))?;
    Ok(PullRequest {
        number: raw.number,
        url: raw.url,
        state: raw.state.to_uppercase(),
        base_branch: raw.base_ref_name,
        head_branch: raw.head_ref_name,
        cross_repository: raw.is_cross_repository,
    })
}

/// First non-empty trimmed line of `text`, or an empty string; used to show `gh`'s error briefly.
fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_string()
}

/// Ask `gh` about the pull request of the branch checked out in `root`. Never prompts, never waits
/// longer than 15 seconds, never writes anything.
///
/// Every failure (not installed, not signed in, no pull request, timeout, unreadable output) is
/// returned as `PrLookup::NotAvailable` with a reason, so the caller can fall back to another base.
pub fn view_current_pr(root: &Path) -> PrLookup {
    let Ok(gh) = which::which("gh") else {
        return PrLookup::NotAvailable("the GitHub CLI (gh) is not installed".to_string());
    };
    let mut child = match Command::new(gh)
        .args(PR_VIEW_ARGS)
        .current_dir(root)
        .env("GH_PROMPT_DISABLED", "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return PrLookup::NotAvailable(format!("could not start gh: {e}")),
    };

    let deadline = Instant::now() + GH_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return PrLookup::NotAvailable(
                    "`gh pr view` took longer than 15 seconds".to_string(),
                );
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return PrLookup::NotAvailable(format!("waiting for gh failed: {e}")),
        }
    };

    let mut stdout = String::new();
    let mut stderr = String::new();
    if let Some(mut pipe) = child.stdout.take() {
        let _ = pipe.read_to_string(&mut stdout);
    }
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_string(&mut stderr);
    }
    if !status.success() {
        let reason = first_line(&stderr);
        return PrLookup::NotAvailable(if reason.is_empty() {
            format!("gh exited with {}", status.code().unwrap_or(-1))
        } else {
            reason
        });
    }
    match parse_pr_json(&stdout) {
        Ok(pr) => PrLookup::Found(pr),
        Err(e) => PrLookup::NotAvailable(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_open_merged_and_fork_pull_requests() {
        let open = parse_pr_json(
            r#"{"number":482,"url":"https://github.com/o/r/pull/482","state":"OPEN","baseRefName":"main","headRefName":"fdz-120","isCrossRepository":false}"#,
        )
        .unwrap();
        assert_eq!(open.number, 482);
        assert_eq!(open.base_branch, "main");
        assert_eq!(open.head_branch, "fdz-120");
        assert!(!open.cross_repository);
        assert_eq!(open.state, "OPEN");

        let merged = parse_pr_json(
            r#"{"number":1,"url":"u","state":"merged","baseRefName":"develop","headRefName":"h","isCrossRepository":true}"#,
        )
        .unwrap();
        assert_eq!(merged.state, "MERGED");
        assert!(merged.cross_repository);

        // a missing isCrossRepository is treated as false
        assert!(
            !parse_pr_json(
                r#"{"number":2,"url":"u","state":"OPEN","baseRefName":"b","headRefName":"h"}"#
            )
            .unwrap()
            .cross_repository
        );
    }

    #[test]
    fn garbage_is_an_error_not_a_panic() {
        assert!(parse_pr_json("").is_err());
        assert!(parse_pr_json("not json").is_err());
        assert!(parse_pr_json(r#"{"number":"x"}"#).is_err());
    }

    #[test]
    fn the_only_gh_command_is_pr_view() {
        assert_eq!(PR_VIEW_ARGS[0], "pr");
        assert_eq!(PR_VIEW_ARGS[1], "view");
        assert_eq!(PR_VIEW_ARGS[2], "--json");
    }

    /// WORK has no GitHub write path: the production half of this file mentions none of the
    /// subcommands or endpoints that could post, edit, review or merge anything.
    #[test]
    fn the_production_code_has_no_write_style_gh_usage() {
        let source = include_str!("github.rs");
        let production = source.split("#[cfg(test)]").next().unwrap();
        for forbidden in [
            "\"comment\"",
            "\"review\"",
            "\"edit\"",
            "\"create\"",
            "\"merge\"",
            "\"close\"",
            "\"api\"",
            "\"POST\"",
            "\"PATCH\"",
            "api.github.com",
        ] {
            assert!(
                !production.contains(forbidden),
                "found {forbidden} in production code"
            );
        }
    }

    #[test]
    fn first_line_picks_the_first_non_empty_line() {
        assert_eq!(
            first_line("\n  \n no pull requests found \nmore"),
            "no pull requests found"
        );
        assert_eq!(first_line(""), "");
    }
}
