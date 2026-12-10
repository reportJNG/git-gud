//! Name: Ship Git Changes.
//!
//! Description: Safely commit the current repository changes and push the working branch.
//! Responsibility: Implement only the `work ship` workflow.
//!
//! Order of events (ADR-002 F11): preflight → preview → feature-branch name (if on the base
//! branch) → stage → show what is staged → commit message → ONE confirmation → create branch →
//! commit → push → verify. Never force-pushes, amends, stashes, resets or skips hooks.
//!
//! Safety stops (all exit code 3 unless noted): not a repository, detached HEAD, no commits yet,
//! merge/rebase/cherry-pick in progress, unmerged paths, no Git identity, no remote, ambiguous
//! base branch (both `main` and `master`). A cancelled run exits 130; a commit that could not be
//! pushed exits 4 (`WorkError::Partial`) and leaves the commit local.
//!
//! Invariants: the base branch (`main`, `master`, the configured or detected base) is never
//! pushed; the user's commit message is passed through verbatim; the only questions asked are the
//! branch name, the message and the single "Continue?" (`--yes` skips just that one).
//!
//! All Git access goes through `services::git`. Covered by `tests/ship.rs` (temporary repositories
//! with a local bare repository as the remote) and the unit tests below. Design: `docs/plan/04-ship.md`.

use std::path::Path;

use crate::cli::ShipArgs;
use crate::config::Config;
use crate::errors::{io_err, Result, WorkError};
use crate::services::git::{self, BaseDetection, RemoteBranchCheck, Status};
use crate::ui::{self, Prompter, StdinPrompter};

/// How many changed paths the preview lists before collapsing the rest into "... and N more".
const PREVIEW_LIMIT: usize = 40;

/// Handler for `work ship`: runs [`run`] in the current directory with the stdin prompter.
pub fn main(args: ShipArgs, cfg: &Config) -> Result<u8> {
    let cwd = std::env::current_dir().map_err(io_err("reading the current directory"))?;
    let mut prompter = StdinPrompter;
    run(&args, cfg, &cwd, &mut prompter)
}

/// The whole `ship` workflow with an injectable working directory and [`Prompter`] (tests pass a
/// scripted one). Returns the process exit code: `0` for success or "nothing to commit"; errors
/// carry their own code (see `errors::WorkError::exit_code`).
pub fn run(args: &ShipArgs, cfg: &Config, cwd: &Path, prompter: &mut dyn Prompter) -> Result<u8> {
    ui::heading("ship");

    // ── preflight (read-only) ──────────────────────────────────────────────
    let repo = git::repo_info(cwd)?;
    let root = repo.root.as_path();
    let st = git::status(root)?;
    let branch = match st.branch() {
        Some(b) => b.to_string(),
        None => return Err(WorkError::DetachedHead),
    };
    if st.oid.is_none() {
        return Err(WorkError::Precondition(
            "this repository has no commits yet; WORK will not invent the first commit. Make it yourself (`git commit`) and run `work ship` again."
                .to_string(),
        ));
    }
    if let Some(op) = git::operation_in_progress(&repo.git_dir) {
        return Err(WorkError::Precondition(format!(
            "a {op} is in progress; finish or abort it before shipping"
        )));
    }
    if st.has_unmerged() {
        return Err(WorkError::Precondition(
            "there are unresolved merge conflicts; resolve them first".to_string(),
        ));
    }
    if !git::identity_available(root)? {
        return Err(WorkError::Precondition(
            "Git does not know who you are. Set it with `git config user.name \"Your Name\"` and `git config user.email you@example.com`."
                .to_string(),
        ));
    }
    let remotes = git::remotes(root)?;
    // A branch that already tracks `<remote>/<same name>` keeps pushing there (for example a fork);
    // otherwise the configured or only remote is used.
    let remote = match git::upstream_remote(st.upstream.as_deref(), &branch, &remotes) {
        Some(tracked) => tracked,
        None => git::choose_remote(&cfg.git.default_remote, &remotes)?,
    };

    let repo_name = root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| root.display().to_string());
    ui::info(&format!("Repository: {repo_name}"));
    ui::info(&format!("Current branch: {branch}"));
    ui::info(&format!("Remote: {remote}"));
    ui::blank();

    if st.entries.is_empty() {
        ui::info("Nothing to commit: the working tree is clean.");
        if st.ahead > 0 {
            ui::info(&format!(
                "This branch has {} commit(s) that are not pushed yet; push them with `git push`.",
                st.ahead
            ));
        }
        return Ok(0);
    }

    // ── base branch ────────────────────────────────────────────────────────
    let (detection, configured_missing) =
        git::detect_base(root, &remote, cfg.git.base_branch.as_deref())?;
    if configured_missing {
        ui::warn(&format!(
            "The configured base branch {:?} does not exist in this repository; ignoring it.",
            cfg.git.base_branch.as_deref().unwrap_or("")
        ));
    }
    // Never guess: with both `main` and `master` and nothing to decide between them, stop.
    if matches!(detection, BaseDetection::Ambiguous) {
        return Err(git::require_base(detection).expect_err("an ambiguous base is always an error"));
    }
    let detected = match &detection {
        BaseDetection::Found { name, .. } => Some(name.as_str()),
        _ => None,
    };
    let on_base = is_base_branch(&branch, cfg.git.base_branch.as_deref(), detected);
    if !on_base && args.branch.is_some() {
        ui::warn(&format!(
            "--branch is ignored: you are already on the feature branch {branch}, which is kept."
        ));
    }

    // ── preview ────────────────────────────────────────────────────────────
    print_changes(&st);

    // ── feature branch name (not created yet) ──────────────────────────────
    let new_branch = if on_base {
        ui::info(&format!(
            "You are on the base branch ({branch}). The work will go to a new feature branch."
        ));
        Some(ask_new_branch(args, root, &remote, prompter)?)
    } else {
        None
    };

    // ── stage exactly what was previewed ───────────────────────────────────
    let to_stage = st.paths_to_stage();
    git::stage_paths(root, &to_stage)?;
    let staged = git::staged_names(root)?;
    if staged.is_empty() {
        ui::info("Nothing is staged (the changes may all be ignored files). Nothing to commit.");
        return Ok(0);
    }
    let extra = git::unexpected_staged(&st.change_paths(), &staged);
    if !extra.is_empty() {
        ui::warn("These staged paths were not in the change list shown above:");
        for p in &extra {
            ui::info(&format!("  {p}"));
        }
        if !prompter.confirm("Include them in this commit anyway?", false)? {
            return cancelled(staged.len());
        }
    }

    // ── show what is staged ────────────────────────────────────────────────
    let (names, stat) = git::staged_summary(root)?;
    ui::blank();
    ui::info("Staged changes:");
    ui::info(&names);
    ui::blank();
    ui::info(&stat);
    let flagged = suspicious_paths(&staged);
    if !flagged.is_empty() {
        ui::blank();
        ui::warn("Check these before committing:");
        for (path, why) in &flagged {
            ui::info(&format!("  {path}  ({why})"));
        }
    }
    if !args.yes && prompter.confirm("View the full staged diff?", false)? {
        git::show_staged_diff(root)?;
    }

    // ── commit message ─────────────────────────────────────────────────────
    let message = ask_message(args, prompter)?;

    // ── ONE confirmation ───────────────────────────────────────────────────
    let target = new_branch.clone().unwrap_or_else(|| branch.clone());
    ui::blank();
    ui::info("Plan:");
    let mut step = 1;
    if let Some(nb) = &new_branch {
        ui::info(&format!("  {step}. Create branch {nb} from {branch}"));
        step += 1;
    }
    ui::info(&format!(
        "  {step}. Commit {} staged path(s): {:?}",
        staged.len(),
        ui::truncate_chars(first_line(&message), 70)
    ));
    step += 1;
    ui::info(&format!("  {step}. Push {target} to {remote}"));
    if !args.yes && !prompter.confirm("Continue?", false)? {
        return cancelled(staged.len());
    }
    ui::blank();

    // ── execute ────────────────────────────────────────────────────────────
    if let Some(nb) = &new_branch {
        git::switch_create(root, nb)?;
        ui::ok(&format!("Branch {nb} created"));
    }
    // Defence in depth: the base branch is never pushed by `ship`.
    if is_base_branch(&target, cfg.git.base_branch.as_deref(), detected) {
        return Err(WorkError::Precondition(format!(
            "refusing to push to the base branch {target}"
        )));
    }
    if let Err(e) = git::commit(root, &message) {
        ui::info("Nothing was pushed. Your changes are still staged.");
        if let Some(nb) = &new_branch {
            ui::info(&format!(
                "You are now on the new branch {nb} (created from {branch}); switch back with `git switch {branch}` if you want to."
            ));
        }
        return Err(e);
    }
    let head = git::rev_parse_opt(root, "HEAD")?.unwrap_or_default();
    ui::ok(&format!("Commit created ({})", git::short_sha(&head)));

    let upstream = git::status(root)?.upstream;
    let code = git::push(root, &remote, &target, upstream.as_deref())?;
    if code != 0 {
        return Err(WorkError::Partial(format!(
            "commit {} exists locally on {target} but was NOT pushed (git push exited with {code}). Retry with: git push --set-upstream {remote} {target}",
            git::short_sha(&head)
        )));
    }
    let verification = git::verify_push(root, &remote, &target)?;
    if !verification.matches() {
        return Err(WorkError::Partial(format!(
            "git push reported success but {remote}/{target} does not point at your commit {}; check `git status` and `git log {remote}/{target}`",
            git::short_sha(&head)
        )));
    }
    ui::ok(&format!("Pushed to {remote}/{target}"));
    ui::blank();
    ui::info(&format!(
        "Done: {remote}/{target} ({})",
        git::short_sha(&head)
    ));
    Ok(0)
}

/// Report that the user declined (nothing committed, the paths stay staged) and return
/// `WorkError::Cancelled` (exit code 130).
fn cancelled(staged: usize) -> Result<u8> {
    ui::info(&format!(
        "Nothing was committed. {staged} path(s) remain staged (undo with `git restore --staged .`)."
    ));
    Err(WorkError::Cancelled)
}

/// First line of the commit message, used only for the plan summary.
fn first_line(message: &str) -> &str {
    message.lines().next().unwrap_or("")
}

/// `main`, `master`, the configured base branch and the detected base branch are never shipped
/// from directly.
pub fn is_base_branch(branch: &str, configured: Option<&str>, detected: Option<&str>) -> bool {
    branch == "main" || branch == "master" || configured == Some(branch) || detected == Some(branch)
}

/// Print the change preview (at most [`PREVIEW_LIMIT`] entries) and warn when something is
/// already staged, because that will be part of the commit too.
fn print_changes(st: &Status) {
    ui::info("Changes (first column = already staged, second = working tree):");
    for entry in st.entries.iter().take(PREVIEW_LIMIT) {
        match &entry.orig_path {
            Some(orig) => ui::info(&format!("  {}  {orig} -> {}", entry.label(), entry.path)),
            None => ui::info(&format!("  {}  {}", entry.label(), entry.path)),
        }
    }
    if st.entries.len() > PREVIEW_LIMIT {
        ui::info(&format!(
            "  ... and {} more",
            st.entries.len() - PREVIEW_LIMIT
        ));
    }
    if st.entries.iter().any(|e| e.is_staged()) {
        ui::warn("Some changes are already staged; they will be part of this commit.");
    }
    ui::blank();
}

/// Obtain a usable new feature-branch name: the `--branch` value (an unusable one is an
/// `Invalid` error, since it cannot be re-asked) or an interactive answer that is re-asked until
/// [`check_new_branch`] accepts it.
fn ask_new_branch(
    args: &ShipArgs,
    root: &Path,
    remote: &str,
    prompter: &mut dyn Prompter,
) -> Result<String> {
    let mut preset = args.branch.clone();
    loop {
        let candidate = match preset.take() {
            Some(name) => {
                // A name given by flag cannot be re-asked: a problem is a plain error.
                return match check_new_branch(root, remote, &name)? {
                    Ok(()) => Ok(name),
                    Err(problem) => Err(WorkError::Invalid(problem)),
                };
            }
            None => prompter.input("New branch name", None)?,
        };
        match check_new_branch(root, remote, &candidate)? {
            Ok(()) => return Ok(candidate),
            Err(problem) => ui::warn(&problem),
        }
    }
}

/// Validate a new branch name: syntax, `git check-ref-format`, no local branch, no remote-tracking
/// ref and no branch on the remote itself (a failed `ls-remote` only warns; the push will tell).
///
/// `Ok(Ok(()))` = usable; `Ok(Err(text))` = the user must pick another name; `Err` = Git failed.
fn check_new_branch(
    root: &Path,
    remote: &str,
    name: &str,
) -> Result<std::result::Result<(), String>> {
    if let Err(problem) = git::precheck_branch_name(name) {
        return Ok(Err(problem));
    }
    if !git::check_ref_format_branch(root, name)? {
        return Ok(Err(format!(
            "Git does not accept {name:?} as a branch name"
        )));
    }
    if git::ref_exists(root, &format!("refs/heads/{name}"))? {
        return Ok(Err(format!(
            "a branch named {name:?} already exists locally"
        )));
    }
    if git::ref_exists(root, &format!("refs/remotes/{remote}/{name}"))? {
        return Ok(Err(format!(
            "a branch named {name:?} already exists on {remote}"
        )));
    }
    match git::remote_branch_exists(root, remote, name)? {
        RemoteBranchCheck::Exists => Ok(Err(format!(
            "a branch named {name:?} already exists on {remote}"
        ))),
        RemoteBranchCheck::Missing => Ok(Ok(())),
        RemoteBranchCheck::Unknown(why) => {
            ui::warn(&format!(
                "Could not check {remote} for an existing branch ({why}); continuing — the push will tell."
            ));
            Ok(Ok(()))
        }
    }
}

/// The commit message from `--message` or an interactive prompt. Never trimmed or rewritten (a
/// leading `#` survives); a blank message is an error for the flag and re-asked interactively.
fn ask_message(args: &ShipArgs, prompter: &mut dyn Prompter) -> Result<String> {
    if let Some(m) = &args.message {
        if m.trim().is_empty() {
            return Err(WorkError::Invalid(
                "the commit message must not be empty".to_string(),
            ));
        }
        return Ok(m.clone());
    }
    loop {
        let m = prompter.input("Commit message", None)?;
        if !m.trim().is_empty() {
            return Ok(m);
        }
        ui::warn("The commit message must not be empty.");
    }
}

/// Paths that deserve a second look before they are committed, each with a short reason:
/// `.env*` files (except `.example`/`.sample`/`.template`), key and certificate files, private SSH
/// keys, names containing "credential"/"secret", `.npmrc`/`.pypirc`, build output directories
/// (`node_modules`, `target`, `dist`, ...) and logs/OS litter. Advisory only: nothing is
/// unstaged automatically.
pub fn suspicious_paths(paths: &[String]) -> Vec<(String, &'static str)> {
    let mut flagged = Vec::new();
    for path in paths {
        let lower = path.to_lowercase();
        let name = lower.rsplit('/').next().unwrap_or(&lower);
        let in_dir = |dir: &str| lower.split('/').any(|part| part == dir);
        let reason = if (name == ".env" || name.starts_with(".env."))
            && !name.ends_with(".example")
            && !name.ends_with(".sample")
            && !name.ends_with(".template")
        {
            Some("environment file, may contain secrets")
        } else if [".pem", ".key", ".p12", ".pfx", ".jks", ".keystore"]
            .iter()
            .any(|ext| name.ends_with(ext))
        {
            Some("key or certificate file")
        } else if ["id_rsa", "id_ed25519", "id_ecdsa", "id_dsa"]
            .iter()
            .any(|p| name.starts_with(p))
            && !name.ends_with(".pub")
        {
            Some("looks like a private SSH key")
        } else if name.contains("credential")
            || name.contains("secret")
            || name == ".npmrc"
            || name == ".pypirc"
        {
            Some("may contain secrets")
        } else if [
            "node_modules",
            "target",
            "dist",
            "build",
            "__pycache__",
            ".venv",
            "venv",
        ]
        .iter()
        .any(|d| in_dir(d))
        {
            Some("looks generated")
        } else if name.ends_with(".log") || name == ".ds_store" || name == "thumbs.db" {
            Some("looks generated")
        } else {
            None
        };
        if let Some(reason) = reason {
            flagged.push((path.clone(), reason));
        }
    }
    flagged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_branch_rules() {
        assert!(is_base_branch("main", None, None));
        assert!(is_base_branch("master", None, None));
        assert!(is_base_branch("develop", Some("develop"), None));
        assert!(is_base_branch("trunk", None, Some("trunk")));
        assert!(!is_base_branch("feature/x", Some("develop"), Some("trunk")));
    }

    #[test]
    fn suspicious_path_detection() {
        let paths: Vec<String> = [
            ".env",
            "config/.env.production",
            ".env.example",
            "keys/server.pem",
            "home/id_rsa",
            "home/id_rsa.pub",
            "src/main.rs",
            "web/node_modules/x/index.js",
            "debug.log",
            "aws_credentials.json",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let flagged: Vec<String> = suspicious_paths(&paths)
            .into_iter()
            .map(|(p, _)| p)
            .collect();
        assert!(flagged.contains(&".env".to_string()));
        assert!(flagged.contains(&"config/.env.production".to_string()));
        assert!(!flagged.contains(&".env.example".to_string()));
        assert!(flagged.contains(&"keys/server.pem".to_string()));
        assert!(flagged.contains(&"home/id_rsa".to_string()));
        assert!(!flagged.contains(&"home/id_rsa.pub".to_string()));
        assert!(!flagged.contains(&"src/main.rs".to_string()));
        assert!(flagged.contains(&"web/node_modules/x/index.js".to_string()));
        assert!(flagged.contains(&"debug.log".to_string()));
        assert!(flagged.contains(&"aws_credentials.json".to_string()));
    }

    #[test]
    fn message_flag_must_not_be_blank() {
        let args = ShipArgs {
            branch: None,
            message: Some("  ".to_string()),
            yes: false,
        };
        let mut p = ui::ScriptedPrompter::new(Vec::<String>::new());
        assert!(ask_message(&args, &mut p).is_err());
    }

    #[test]
    fn message_is_kept_verbatim_including_a_leading_hash() {
        let args = ShipArgs {
            branch: None,
            message: Some("#123 fix login".to_string()),
            yes: false,
        };
        let mut p = ui::ScriptedPrompter::new(Vec::<String>::new());
        assert_eq!(ask_message(&args, &mut p).unwrap(), "#123 fix login");
    }
}
