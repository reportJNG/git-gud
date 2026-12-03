//! Name: Rebase and Update PR.
//!
//! Description: Run the built-in Agy rebase workflow for the current feature branch and its existing
//! pull request.
//! Responsibility: Implement only the `work rebase` workflow.
//!
//! This is not a second Agy integration: it builds one task and hands it to the shared runner
//! (`services::agy_runner`), exactly like `work agent`. WORK itself never writes to GitHub; the only
//! GitHub access is the read-only `gh pr view` in `services::github`.

use crate::errors::{Result, WorkError};

/// The task template. The runner prepends the global pre-prompt.
pub const REBASE_TEMPLATE: &str = include_str!("../prompts/rebase.md");

/// Facts WORK verified before asking Agy to rebase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebaseFacts {
    pub repo_path: String,
    pub branch: String,
    pub head_sha: String,
    pub push_remote: String,
    /// Branch name on the push remote (usually the same as `branch`).
    pub upstream_branch: String,
    pub upstream_sha: String,
    pub base_remote: String,
    pub base_branch: String,
    pub pr_url: Option<String>,
}

/// Replace every `{{NAME}}` with its value in one pass. Values are copied to the output and never
/// scanned again, so a value that itself contains `{{X}}` cannot inject another placeholder. An
/// unknown placeholder or an unclosed `{{` is an error.
pub fn fill_template(template: &str, values: &[(&str, &str)]) -> Result<String> {
    let mut out = String::with_capacity(template.len() + 256);
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let end = after.find("}}").ok_or_else(|| {
            WorkError::Failed("the rebase template has an unclosed {{ placeholder".to_string())
        })?;
        let key = &after[..end];
        let value = values
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, v)| *v)
            .ok_or_else(|| {
                WorkError::Failed(format!("the rebase template uses an unknown placeholder {{{{{key}}}}}"))
            })?;
        out.push_str(value);
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The rebase task for Agy, filled with the real repository facts.
pub fn build_task(facts: &RebaseFacts) -> Result<String> {
    let pr = facts.pr_url.clone().unwrap_or_else(|| {
        "not identified by WORK (the GitHub CLI was not available or found no pull request)".to_string()
    });
    fill_template(
        REBASE_TEMPLATE,
        &[
            ("REPO_PATH", &facts.repo_path),
            ("BRANCH", &facts.branch),
            ("HEAD_SHA", &facts.head_sha),
            ("PUSH_REMOTE", &facts.push_remote),
            ("UPSTREAM_BRANCH", &facts.upstream_branch),
            ("UPSTREAM_SHA", &facts.upstream_sha),
            ("BASE_REMOTE", &facts.base_remote),
            ("BASE_BRANCH", &facts.base_branch),
            ("PR_URL", &pr),
        ],
    )
}

#[cfg(test)]
mod template_tests {
    use super::*;

    fn facts() -> RebaseFacts {
        RebaseFacts {
            repo_path: "/work/fantasy-api".into(),
            branch: "fdz-120-fix".into(),
            head_sha: "9f8e7d6".into(),
            push_remote: "origin".into(),
            upstream_branch: "fdz-120-fix".into(),
            upstream_sha: "41c2d3e".into(),
            base_remote: "origin".into(),
            base_branch: "main".into(),
            pr_url: Some("https://github.com/o/r/pull/482".into()),
        }
    }

    #[test]
    fn every_placeholder_is_filled_and_none_is_left() {
        let task = build_task(&facts()).unwrap();
        assert!(!task.contains("{{"), "{task}");
        assert!(!task.contains("}}"));
        for expected in [
            "/work/fantasy-api",
            "fdz-120-fix",
            "9f8e7d6",
            "41c2d3e",
            "origin/main",
            "https://github.com/o/r/pull/482",
            "--force-with-lease=refs/heads/fdz-120-fix:41c2d3e origin fdz-120-fix:fdz-120-fix",
        ] {
            assert!(task.contains(expected), "missing: {expected}");
        }
    }

    #[test]
    fn the_template_forbids_what_the_owner_requires() {
        for needle in [
            "Do not run tests, builds, linters, formatters, type checks",
            "Do not use the GitHub CLI, the GitHub API",
            "git rebase --abort",
            "never retry with a different force option",
            "Never resolve conflicts by blindly taking all",
            "do not post it anywhere",
        ] {
            assert!(REBASE_TEMPLATE.contains(needle), "missing: {needle}");
        }
        assert!(!REBASE_TEMPLATE.contains("push --force "));
        assert!(!REBASE_TEMPLATE.contains(" -f "));
    }

    #[test]
    fn values_are_never_scanned_again() {
        let mut f = facts();
        f.branch = "evil{{PR_URL}}".to_string();
        let task = build_task(&f).unwrap();
        assert!(task.contains("evil{{PR_URL}}"));
    }

    #[test]
    fn unknown_and_unclosed_placeholders_are_errors() {
        assert!(fill_template("hello {{NOPE}}", &[("YES", "1")]).is_err());
        assert!(fill_template("hello {{YES", &[("YES", "1")]).is_err());
        assert_eq!(fill_template("a {{YES}} b {{YES}}", &[("YES", "1")]).unwrap(), "a 1 b 1");
        assert_eq!(fill_template("plain", &[]).unwrap(), "plain");
    }

    #[test]
    fn a_missing_pull_request_is_stated_honestly() {
        let mut f = facts();
        f.pr_url = None;
        assert!(build_task(&f).unwrap().contains("not identified by WORK"));
    }

    #[test]
    fn the_template_only_uses_the_placeholders_that_build_task_provides() {
        let mut f = facts();
        f.pr_url = Some("x".into());
        // build_task fails on any placeholder it does not supply
        assert!(build_task(&f).is_ok());
    }
}
