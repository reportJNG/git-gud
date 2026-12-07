//! Name: Rebase and Update PR.
//!
//! Description: Run the built-in Agy rebase workflow for the current feature branch and its existing
//! pull request.
//! Responsibility: Implement only the `work rebase` workflow.
//!
//! This is not a second Agy integration: it builds one task and hands it to the shared runner
//! (`services::agy_runner`), exactly like `work agent`. WORK itself never writes to GitHub; the only
//! GitHub access is the read-only `gh pr view` in `services::github`.
//!
//! Flow (`run`):
//! 1. locate Agy, then `inspect` the repository read-only: feature branch (not detached), has
//!    commits, no merge/rebase in progress, no tracked/staged/unmerged changes, an upstream remote
//!    branch that is not local-only;
//! 2. `git fetch` the push remote, then resolve the base (`resolve_base`): `--base` or the open
//!    pull request from `gh pr view` (both count as *confirmed*), otherwise the configured or
//!    detected base, which the user must confirm;
//! 3. refuse a base branch, a missing base/upstream ref, and a branch that is behind or diverged
//!    from its remote branch (the pinned push would drop the remote's newer commits); stop with
//!    exit 0 if the branch already contains the base;
//! 4. show the facts, ask "Launch Agy?" (`--yes` skips it only when the base was confirmed);
//! 5. fill `prompts/rebase.md` with the verified facts (`build_task`) and call
//!    `agy_runner::run(` with a `RebaseExpect` post-check.
//!
//! Agy does the rebase and pushes with `--force-with-lease` pinned to the upstream commit seen in
//! step 3. After Agy exits, the worker re-checks the real Git state (right branch, no rebase in
//! progress, clean tree, on top of the base, pushed); if Git disagrees with Agy the run is
//! reported as failed. WORK itself never rewrites history or pushes in this module.
//!
//! Covered by the unit tests below and `tests/rebase.rs`. Design: `docs/plan/08-rebase.md`.

use std::path::{Path, PathBuf};

use crate::cli::RebaseArgs;
use crate::config::Config;
use crate::errors::{io_err, Result, WorkError};
use crate::services::agy_runner::{self, RunHandle, RunRequest};
use crate::services::git::{self, RebaseExpect};
use crate::services::github::{self, PrLookup, PullRequest};
use crate::services::sessions::{Origin, SessionState};
use crate::ui::{self, Prompter, StdinPrompter};

/// The task template (`src/prompts/rebase.md`) with `{{NAME}}` placeholders. The runner prepends
/// the global pre-prompt.
pub const REBASE_TEMPLATE: &str = include_str!("../prompts/rebase.md");

/// Facts WORK verified before asking Agy to rebase; each one fills a `{{PLACEHOLDER}}` of the
/// task template in `build_task`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebaseFacts {
    /// Repository root.
    pub repo_path: String,
    /// Current feature branch.
    pub branch: String,
    /// Commit `HEAD` pointed at when the preflight ran.
    pub head_sha: String,
    /// Remote the branch pushes to.
    pub push_remote: String,
    /// Branch name on the push remote (usually the same as `branch`).
    pub upstream_branch: String,
    /// Tip of `push_remote/upstream_branch` after the fetch; the pin for `--force-with-lease`.
    pub upstream_sha: String,
    /// Remote that holds the base branch (differs from `push_remote` for fork pull requests).
    pub base_remote: String,
    /// Branch to rebase onto.
    pub base_branch: String,
    /// Pull request URL, or `None` when WORK could not identify one.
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
                WorkError::Failed(format!(
                    "the rebase template uses an unknown placeholder {{{{{key}}}}}"
                ))
            })?;
        out.push_str(value);
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The rebase task for Agy, filled with the real repository facts. Without a pull request the
/// task says so explicitly instead of inventing one.
pub fn build_task(facts: &RebaseFacts) -> Result<String> {
    let pr = facts.pr_url.clone().unwrap_or_else(|| {
        "not identified by WORK (the GitHub CLI was not available or found no pull request)"
            .to_string()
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

// ───────────────────────────── preflight ─────────────────────────────

/// What the read-only preflight found out about the repository.
#[derive(Debug, Clone)]
pub struct Preflight {
    /// Repository root; Agy runs here.
    pub root: PathBuf,
    /// Current branch.
    pub branch: String,
    /// Full commit id of `HEAD`.
    pub head: String,
    /// Remote and branch name the current branch pushes to (from its upstream configuration).
    pub push_remote: String,
    /// Branch name on `push_remote` (the `branch.<name>.merge` ref without `refs/heads/`).
    pub upstream_branch: String,
    /// Untracked paths; allowed, but shown because Agy may see them.
    pub untracked: Vec<String>,
}

/// Everything that must be true before Agy is allowed near the repository. Read-only: a branch
/// (not detached), at least one commit, no operation in progress, no tracked, staged or unmerged
/// changes, and a remote upstream. Every failure is a `Precondition` error (exit code 3) that
/// says what to do; WORK never stashes or discards anything.
pub fn inspect(cwd: &Path) -> Result<Preflight> {
    let repo = git::repo_info(cwd)?;
    let st = git::status(&repo.root)?;
    let branch = st
        .branch()
        .map(str::to_string)
        .ok_or(WorkError::DetachedHead)?;
    let head = st.oid.clone().ok_or_else(|| {
        WorkError::Precondition(
            "this repository has no commits yet; there is nothing to rebase".to_string(),
        )
    })?;
    if let Some(op) = git::operation_in_progress(&repo.git_dir) {
        return Err(WorkError::Precondition(format!(
            "a {op} is already in progress; finish or abort it first"
        )));
    }
    if st.has_tracked_changes() {
        return Err(WorkError::Precondition(
            "there are uncommitted, staged or unmerged changes. Commit or stash them yourself first: WORK never stashes or discards your work."
                .to_string(),
        ));
    }
    let remote = git::config_get(&repo.root, &format!("branch.{branch}.remote"))?;
    let merge = git::config_get(&repo.root, &format!("branch.{branch}.merge"))?;
    let (Some(push_remote), Some(merge)) = (remote, merge) else {
        return Err(WorkError::Precondition(format!(
            "branch {branch} has no upstream, so WORK cannot tell which branch the pull request uses. Push it first (for example with `work ship`)."
        )));
    };
    if push_remote == "." {
        return Err(WorkError::Precondition(format!(
            "branch {branch} tracks a local branch, not a remote one"
        )));
    }
    let upstream_branch = merge
        .strip_prefix("refs/heads/")
        .unwrap_or(&merge)
        .to_string();
    Ok(Preflight {
        root: repo.root,
        branch,
        head,
        push_remote,
        upstream_branch,
        untracked: st.untracked().iter().map(|e| e.path.clone()).collect(),
    })
}

/// Which remote holds the base branch. Priority: `--base-remote` (must be a real remote); for a
/// pull request from a fork, a remote named `upstream`; otherwise the push remote.
pub fn choose_base_remote(
    cross_repository: bool,
    flag: Option<&str>,
    push_remote: &str,
    remotes: &[String],
) -> Result<String> {
    if let Some(chosen) = flag {
        return if remotes.iter().any(|r| r == chosen) {
            Ok(chosen.to_string())
        } else {
            Err(WorkError::Invalid(format!(
                "--base-remote {chosen:?} is not a remote of this repository ({})",
                remotes.join(", ")
            )))
        };
    }
    if cross_repository {
        return if remotes.iter().any(|r| r == "upstream") {
            Ok("upstream".to_string())
        } else {
            Err(WorkError::Precondition(
                "this pull request comes from a fork. Add a remote called `upstream` for the base repository, or pass --base-remote <remote>."
                    .to_string(),
            ))
        };
    }
    Ok(push_remote.to_string())
}

/// The pull request must be open and must belong to the branch we are about to update.
pub fn validate_pr(pr: &PullRequest, upstream_branch: &str) -> Result<()> {
    if pr.state != "OPEN" {
        return Err(WorkError::Precondition(format!(
            "pull request #{} is {}; there is nothing to update",
            pr.number, pr.state
        )));
    }
    if pr.head_branch != upstream_branch {
        return Err(WorkError::Precondition(format!(
            "pull request #{} is for branch {:?}, but this branch pushes to {:?}; WORK is not confident which one to update",
            pr.number, pr.head_branch, upstream_branch
        )));
    }
    Ok(())
}

/// Refuse to rebase a base branch (`main`, `master` or the resolved base) onto itself.
pub fn check_not_base(branch: &str, base_branch: &str) -> Result<()> {
    if branch == base_branch || branch == "main" || branch == "master" {
        return Err(WorkError::Precondition(format!(
            "you are on {branch}, which is a base branch; check out your feature branch first"
        )));
    }
    Ok(())
}

/// The resolved base branch and where it came from.
struct BaseChoice {
    branch: String,
    remote: String,
    /// The matching pull request, when `gh pr view` found one.
    pr: Option<PullRequest>,
    /// Confirmed by a pull request or by `--base` (otherwise the user must confirm).
    confirmed: bool,
}

/// Decide the base branch: `--base` wins, then the open pull request (checked with
/// `validate_pr`), then the configured or detected base. Only the last case is unconfirmed.
fn resolve_base(
    args: &RebaseArgs,
    cfg: &Config,
    pre: &Preflight,
    remotes: &[String],
    lookup: &dyn Fn(&Path) -> PrLookup,
) -> Result<BaseChoice> {
    if let Some(base) = &args.base {
        git::precheck_branch_name(base).map_err(WorkError::Invalid)?;
        let remote = choose_base_remote(
            false,
            args.base_remote.as_deref(),
            &pre.push_remote,
            remotes,
        )?;
        return Ok(BaseChoice {
            branch: base.clone(),
            remote,
            pr: None,
            confirmed: true,
        });
    }
    match lookup(&pre.root) {
        PrLookup::Found(pr) => {
            validate_pr(&pr, &pre.upstream_branch)?;
            let remote = choose_base_remote(
                pr.cross_repository,
                args.base_remote.as_deref(),
                &pre.push_remote,
                remotes,
            )?;
            Ok(BaseChoice {
                branch: pr.base_branch.clone(),
                remote,
                pr: Some(pr),
                confirmed: true,
            })
        }
        PrLookup::NotAvailable(why) => {
            ui::warn(&format!(
                "No pull request information ({why}); using the configured or detected base branch."
            ));
            let (detection, configured_missing) =
                git::detect_base(&pre.root, &pre.push_remote, cfg.git.base_branch.as_deref())?;
            if configured_missing {
                ui::warn(
                    "The configured base branch does not exist in this repository; ignoring it.",
                );
            }
            let branch = git::require_base(detection)?;
            let remote = choose_base_remote(
                false,
                args.base_remote.as_deref(),
                &pre.push_remote,
                remotes,
            )?;
            Ok(BaseChoice {
                branch,
                remote,
                pr: None,
                confirmed: false,
            })
        }
    }
}

/// `git fetch <remote>`; a non-zero exit stops the command before anything is changed.
fn fetch_remote(root: &Path, remote: &str) -> Result<()> {
    let code = git::fetch(root, remote)?;
    if code != 0 {
        return Err(WorkError::Failed(format!(
            "`git fetch {remote}` failed (exit {code}); nothing was changed"
        )));
    }
    Ok(())
}

// ───────────────────────────── the command ─────────────────────────────

/// Handler for `work rebase`: runs [`run`] in the current directory with the stdin prompter and
/// the real `gh pr view` lookup.
pub fn main(args: RebaseArgs, cfg: &Config) -> Result<u8> {
    let cwd = std::env::current_dir().map_err(io_err("reading the current directory"))?;
    let mut prompter = StdinPrompter;
    run(&args, cfg, &cwd, &mut prompter, &github::view_current_pr)
}

/// The `rebase` workflow with an injectable prompter and pull-request lookup (tests pass a fake,
/// so no `gh` is needed). Returns `0` when launched in a window or when there is nothing to
/// rebase; with `--terminal current` it returns the runner's exit code, where the post-check
/// result is already folded in.
pub fn run(
    args: &RebaseArgs,
    cfg: &Config,
    cwd: &Path,
    prompter: &mut dyn Prompter,
    lookup: &dyn Fn(&Path) -> PrLookup,
) -> Result<u8> {
    ui::heading("rebase");
    let agy = agy_runner::locate(cfg)?;
    let pre = inspect(cwd)?;

    ui::info(&format!("Repository:  {}", pre.root.display()));
    ui::info(&format!(
        "Branch:      {}  (HEAD {})",
        pre.branch,
        git::short_sha(&pre.head)
    ));
    ui::info(&format!("Agy:         {}", agy.display()));
    if !pre.untracked.is_empty() {
        ui::warn(&format!(
            "{} untracked file(s) are present; Agy may see them:",
            pre.untracked.len()
        ));
        for p in pre.untracked.iter().take(10) {
            ui::info(&format!("  {p}"));
        }
        if pre.untracked.len() > 10 {
            ui::info(&format!("  ... and {} more", pre.untracked.len() - 10));
        }
    }
    ui::blank();

    // Fetch first: the base and the push target must be current before anything is decided.
    fetch_remote(&pre.root, &pre.push_remote)?;
    let remotes = git::remotes(&pre.root)?;
    let base = resolve_base(args, cfg, &pre, &remotes, lookup)?;
    if base.remote != pre.push_remote {
        fetch_remote(&pre.root, &base.remote)?;
    }
    check_not_base(&pre.branch, &base.branch)?;

    let base_ref = format!("refs/remotes/{}/{}", base.remote, base.branch);
    if git::rev_parse_opt(&pre.root, &base_ref)?.is_none() {
        return Err(WorkError::Precondition(format!(
            "{}/{} was not found after fetching; check the base branch name",
            base.remote, base.branch
        )));
    }
    let upstream_ref = format!("refs/remotes/{}/{}", pre.push_remote, pre.upstream_branch);
    let Some(upstream_sha) = git::rev_parse_opt(&pre.root, &upstream_ref)? else {
        return Err(WorkError::Precondition(format!(
            "{}/{} was not found after fetching; push the branch first (for example with `work ship`)",
            pre.push_remote, pre.upstream_branch
        )));
    };
    // The push at the end is pinned to the remote's *current* tip. If that tip has commits this
    // branch lacks (a collaborator pushed, or local and remote diverged), the pinned push would
    // succeed and silently drop them. So the remote tip must already be part of the local branch.
    if !git::is_ancestor(&pre.root, &upstream_ref, "HEAD")? {
        return Err(WorkError::Precondition(format!(
            "{}/{} has commits that your local branch {} does not have (it is behind or has diverged). Rebasing and pushing now could overwrite them, so WORK stops. Bring them in first (for example `git pull --rebase`), then run `work rebase` again.",
            pre.push_remote, pre.upstream_branch, pre.branch
        )));
    }
    if git::is_ancestor(&pre.root, &base_ref, "HEAD")? {
        ui::info(&format!(
            "{} already contains {}/{}; there is nothing to rebase.",
            pre.branch, base.remote, base.branch
        ));
        return Ok(0);
    }

    ui::info(&format!(
        "Push target: {}/{}  (at {})",
        pre.push_remote,
        pre.upstream_branch,
        git::short_sha(&upstream_sha)
    ));
    match &base.pr {
        Some(pr) => {
            ui::info(&format!(
                "Base:        {}/{}  (from pull request #{})",
                base.remote, base.branch, pr.number
            ));
            ui::info(&format!(
                "PR:          {}  ({})",
                pr.url,
                pr.state.to_lowercase()
            ));
        }
        None => {
            ui::info(&format!("Base:        {}/{}", base.remote, base.branch));
            ui::info("PR:          not identified");
        }
    }
    ui::blank();
    ui::info("Agy will fetch, rebase the branch onto the base, resolve conflicts, and update the push target with");
    ui::info("--force-with-lease pinned to the commit shown above. It is told not to run tests or builds and not");
    ui::info("to post any pull-request comment or review. Agy uses YOUR Agy permissions: if git commands are not");
    ui::info(
        "allowed there, Agy will be refused and WORK will report the run as incomplete or failed.",
    );
    ui::blank();

    let must_ask = !base.confirmed;
    if must_ask {
        ui::warn("The base branch was not confirmed by a pull request; please check it above.");
    }
    if !(args.yes && !must_ask) && !prompter.confirm("Launch Agy?", false)? {
        return Err(WorkError::Cancelled);
    }

    let facts = RebaseFacts {
        repo_path: pre.root.to_string_lossy().to_string(),
        branch: pre.branch.clone(),
        head_sha: pre.head.clone(),
        push_remote: pre.push_remote.clone(),
        upstream_branch: pre.upstream_branch.clone(),
        upstream_sha,
        base_remote: base.remote.clone(),
        base_branch: base.branch.clone(),
        pr_url: base.pr.as_ref().map(|p| p.url.clone()),
    };
    let task = build_task(&facts)?;
    let mode = args.terminal.unwrap_or(cfg.agy.terminal_mode);
    let copy = cfg.agy.copy_output && !args.no_copy;
    let handle = agy_runner::run(
        RunRequest {
            task,
            cwd: pre.root.clone(),
            title: "WORK rebase".to_string(),
            origin: Origin::Rebase,
            copy_output: copy,
            terminal_mode: mode,
            post_check: Some(RebaseExpect {
                branch: pre.branch,
                push_remote: pre.push_remote,
                upstream_branch: pre.upstream_branch,
                base_remote: base.remote,
                base_branch: base.branch,
                head_before: pre.head,
            }),
        },
        cfg,
        prompter,
    )?;

    match handle {
        RunHandle::Launched { session_id, dir } => {
            ui::ok(&format!(
                "Agy started in a new window (session {session_id})"
            ));
            ui::info("When it finishes, the window shows a read-only check of the real Git state.");
            ui::info(&format!("Session folder: {}", dir.display()));
            Ok(0)
        }
        RunHandle::Finished {
            state,
            exit_code,
            dir,
            ..
        } => {
            if state != SessionState::Completed {
                ui::info(&format!("Session folder: {}", dir.display()));
            }
            Ok(exit_code)
        }
    }
}

#[cfg(test)]
mod flow_tests {
    use super::*;

    fn pr(state: &str, head: &str, cross: bool) -> PullRequest {
        PullRequest {
            number: 7,
            url: "https://github.com/o/r/pull/7".into(),
            state: state.into(),
            base_branch: "main".into(),
            head_branch: head.into(),
            cross_repository: cross,
        }
    }

    fn remotes(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn base_remote_choice() {
        let r = remotes(&["origin", "upstream"]);
        assert_eq!(
            choose_base_remote(false, None, "origin", &r).unwrap(),
            "origin"
        );
        assert_eq!(
            choose_base_remote(true, None, "origin", &r).unwrap(),
            "upstream"
        );
        assert_eq!(
            choose_base_remote(true, Some("origin"), "origin", &r).unwrap(),
            "origin"
        );
        assert!(choose_base_remote(true, None, "origin", &remotes(&["origin"])).is_err());
        assert!(choose_base_remote(false, Some("nope"), "origin", &r).is_err());
    }

    #[test]
    fn only_an_open_pull_request_for_this_branch_is_accepted() {
        assert!(validate_pr(&pr("OPEN", "feat", false), "feat").is_ok());
        assert!(validate_pr(&pr("MERGED", "feat", false), "feat")
            .unwrap_err()
            .to_string()
            .contains("MERGED"));
        assert!(validate_pr(&pr("CLOSED", "feat", false), "feat").is_err());
        assert!(validate_pr(&pr("OPEN", "other", false), "feat")
            .unwrap_err()
            .to_string()
            .contains("not confident"));
    }

    #[test]
    fn base_branches_are_refused() {
        assert!(check_not_base("main", "main").is_err());
        assert!(check_not_base("master", "develop").is_err());
        assert!(check_not_base("develop", "develop").is_err());
        assert!(check_not_base("feature/x", "main").is_ok());
    }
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
        assert_eq!(
            fill_template("a {{YES}} b {{YES}}", &[("YES", "1")]).unwrap(),
            "a 1 b 1"
        );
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
