//! Name: Create Branch Workspaces.
//!
//! Description: Create named workspaces and clone the selected branches into each one.
//! Responsibility: Implement only the `work workspace` workflow.
//!
//! Flow: ask (parent, workspace names, branch URLs) → validate everything → detect conflicts →
//! preview the whole plan → ONE confirmation → create directories → clone. Existing paths are never
//! overwritten or deleted. By default each branch is downloaded once and the other workspaces get a
//! local copy (`--no-reuse` clones every destination from the network). Pure planning lives in
//! `services::workspace_plan`; Git calls live in `services::git`.
//!
//! Entry points: [`main`] (called by `main.rs`, builds the stdin prompter) and [`run`] (same flow
//! with an injectable prompter, working directory and home directory, for tests).
//! [`execute`] does the actual directory creation and cloning and is called directly by
//! `tests/workspace.rs` with hand-built plans.
//!
//! Exit codes: `0` everything cloned (or nothing left to clone); `130` the user declined a question
//! (nothing was created); `2` the plan is invalid (duplicates, a file in the way); `4` some clones
//! failed and some succeeded (nothing is rolled back); `1` every clone failed.
//! Design: `docs/plan/07-workspace.md`.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use crate::cli::WorkspaceArgs;
use crate::config::Config;
use crate::errors::{io_err, Result, WorkError};
use crate::paths;
use crate::services::git;
use crate::services::workspace_plan::{
    build_exec_plan, clone_counts, destination_name, detect_conflicts, duplicate_problems,
    parse_count, parse_source, resolve_parent, validate_segment, CloneSpec, Conflict, ExecPlan,
    Plan, LARGE_PLAN, MAX_COUNT,
};
use crate::ui::{self, Prompter, StdinPrompter};

/// Handler for `work workspace`: reads the current directory and runs [`run`] with the stdin
/// prompter and the real home directory.
pub fn main(args: WorkspaceArgs, cfg: &Config) -> Result<u8> {
    let cwd = std::env::current_dir().map_err(io_err("reading the current directory"))?;
    let mut prompter = StdinPrompter;
    run(
        &args,
        cfg,
        &cwd,
        &mut prompter,
        paths::home_dir().as_deref(),
    )
}

/// The whole `work workspace` flow, testable with a scripted prompter.
///
/// `cwd` resolves a relative parent directory and is where Git validates branch names; `home`
/// expands a leading `~`. Order: ask → duplicate check → conflict questions → preview → one
/// confirmation (`--yes` skips only that one; conflict questions are always asked) → [`execute`].
/// Returns `Ok(0)` on full success or when every destination already exists; see the module docs
/// for the error-to-exit-code mapping.
pub fn run(
    args: &WorkspaceArgs,
    cfg: &Config,
    cwd: &Path,
    prompter: &mut dyn Prompter,
    home: Option<&Path>,
) -> Result<u8> {
    ui::heading("workspace");

    // ── ask ────────────────────────────────────────────────────────────────
    let parent_input = match &args.parent {
        Some(p) => p.to_string_lossy().to_string(),
        None => {
            let default = cfg
                .workspace
                .base_directory
                .as_deref()
                .unwrap_or("~/workspaces");
            prompter.input("Parent directory", Some(default))?
        }
    };
    let parent = resolve_parent(&parent_input, cwd, home);

    let workspace_count = ask_count(prompter, "How many workspace directories?")?;
    let mut workspaces: Vec<String> = Vec::new();
    for i in 1..=workspace_count {
        loop {
            let name = prompter.input(&format!("Workspace {i} name"), None)?;
            if let Err(problem) = validate_segment(&name) {
                ui::warn(&problem);
            } else if workspaces.iter().any(|w| w.eq_ignore_ascii_case(&name)) {
                ui::warn("that workspace name is already used (names are compared ignoring case)");
            } else {
                workspaces.push(name);
                break;
            }
        }
    }

    let branch_count = ask_count(
        prompter,
        "How many branches should be cloned into each workspace?",
    )?;
    let mut clones: Vec<CloneSpec> = Vec::new();
    for i in 1..=branch_count {
        let spec = ask_clone(prompter, cwd, i, &clones)?;
        clones.push(spec);
    }

    ui::blank();
    ui::info("Destination folder inside every workspace:");
    for c in &clones {
        ui::info(&format!(
            "  {}   ({} @ {})",
            c.dest_name, c.clone_url, c.branch
        ));
    }
    let edit = prompter.confirm("Edit any destination name?", false)?;
    finalize_destinations(prompter, &mut clones, edit)?;

    let plan = Plan {
        parent,
        workspaces,
        clones,
    };
    let problems = duplicate_problems(&plan);
    if !problems.is_empty() {
        return Err(WorkError::Invalid(problems.join("; ")));
    }

    // ── conflicts: nothing is overwritten, ever ───────────────────────────
    let conflicts = detect_conflicts(&plan).map_err(WorkError::Invalid)?;
    for conflict in &conflicts {
        let agreed = match conflict {
            Conflict::WorkspaceExists(ws) => prompter.confirm(
                &format!(
                    "The workspace directory {} already exists. Use it? (only missing clone folders are added; nothing inside is touched)",
                    plan.parent.join(ws).display()
                ),
                false,
            )?,
            Conflict::DestinationExists { workspace, dest } => prompter.confirm(
                &format!(
                    "{} already exists. Skip this clone? (it is never overwritten)",
                    plan.parent.join(workspace).join(dest).display()
                ),
                false,
            )?,
        };
        if !agreed {
            ui::info("Nothing was created or cloned.");
            return Err(WorkError::Cancelled);
        }
    }

    let exec = build_exec_plan(&plan).map_err(WorkError::Invalid)?;
    if exec.jobs.is_empty() {
        ui::info("Nothing to clone: every destination already exists.");
        return Ok(0);
    }
    let reuse = !args.no_reuse;

    // ── preview and one confirmation ──────────────────────────────────────
    print_plan(&plan, &exec, reuse);
    if !args.yes && !prompter.confirm("Continue?", false)? {
        ui::info("Nothing was created or cloned.");
        return Err(WorkError::Cancelled);
    }
    ui::blank();

    // ── execute ───────────────────────────────────────────────────────────
    let results = execute(&exec, &plan.clones, reuse, &mut |r: &JobResult| report(r));
    ui::blank();
    let failed: Vec<&JobResult> = results.iter().filter(|r| r.error.is_some()).collect();
    if failed.is_empty() {
        ui::ok("Workspace creation completed.");
        return Ok(0);
    }
    ui::warn(&format!(
        "{} of {} clone(s) failed:",
        failed.len(),
        results.len()
    ));
    for r in &failed {
        ui::info(&format!("  {}", r.path.display()));
    }
    ui::info("Successful clones were kept; nothing was rolled back.");
    let message = format!(
        "{} of {} clone(s) failed (see above)",
        failed.len(),
        results.len()
    );
    if failed.len() < results.len() {
        Err(WorkError::Partial(message))
    } else {
        Err(WorkError::Failed(message))
    }
}

/// Ask for a number from 1 to `MAX_COUNT` (default 1) until the answer is valid.
fn ask_count(prompter: &mut dyn Prompter, label: &str) -> Result<usize> {
    loop {
        let raw = prompter.input(label, Some("1"))?;
        match parse_count(&raw, MAX_COUNT) {
            Ok(n) => return Ok(n),
            Err(problem) => ui::warn(&problem),
        }
    }
}

/// Ask for the branch of a URL that did not name one, until Git accepts it as a branch name.
fn ask_branch(prompter: &mut dyn Prompter, cwd: &Path, url: &str) -> Result<String> {
    loop {
        let branch = prompter.input(&format!("Branch name for {url}"), None)?;
        if branch.is_empty() {
            ui::warn("enter a branch name");
        } else if !git::check_ref_format_branch(cwd, &branch)? {
            ui::warn(&format!("Git does not accept {branch:?} as a branch name"));
        } else {
            return Ok(branch);
        }
    }
}

/// Ask for one repository/branch until it is usable and not a duplicate.
///
/// The URL goes through `parse_source`; a branch taken from the URL (or asked for afterwards) must
/// pass Git's branch-name check. A duplicate is the same clone URL (ignoring case) and the same
/// branch as an entry of `existing`. The default destination folder is `destination_name`.
fn ask_clone(
    prompter: &mut dyn Prompter,
    cwd: &Path,
    number: usize,
    existing: &[CloneSpec],
) -> Result<CloneSpec> {
    loop {
        let raw = prompter.input(&format!("Branch URL {number}"), None)?;
        let source = match parse_source(&raw) {
            Ok(s) => s,
            Err(problem) => {
                ui::warn(&problem);
                continue;
            }
        };
        let branch = match source.branch.clone() {
            Some(b) => {
                if !git::check_ref_format_branch(cwd, &b)? {
                    ui::warn(&format!("Git does not accept {b:?} as a branch name"));
                    continue;
                }
                b
            }
            None => ask_branch(prompter, cwd, &source.clone_url)?,
        };
        if existing
            .iter()
            .any(|c| c.clone_url.eq_ignore_ascii_case(&source.clone_url) && c.branch == branch)
        {
            ui::warn("that repository and branch is already in the list");
            continue;
        }
        return Ok(CloneSpec {
            dest_name: destination_name(&source.repo_name, &branch),
            clone_url: source.clone_url,
            branch,
        });
    }
}

/// Let the user rename destinations; duplicates and invalid names must be fixed.
///
/// With `edit_all` every clone is asked about (the current name is the default, so an empty answer
/// keeps it). Without it only a clone whose name is invalid or equals (ignoring case) an earlier
/// clone's name is asked, and the question repeats until the answer is acceptable.
pub fn finalize_destinations(
    prompter: &mut dyn Prompter,
    clones: &mut [CloneSpec],
    edit_all: bool,
) -> Result<()> {
    for i in 0..clones.len() {
        let mut ask = edit_all;
        loop {
            if !ask {
                let current = clones[i].dest_name.clone();
                let duplicate = clones[..i]
                    .iter()
                    .any(|c| c.dest_name.eq_ignore_ascii_case(&current));
                match validate_segment(&current) {
                    Ok(()) if !duplicate => break,
                    Ok(()) => ui::warn(&format!(
                        "the folder name {current:?} is already used by another clone"
                    )),
                    Err(problem) => ui::warn(&problem),
                }
                ask = true;
            }
            let label = format!(
                "Folder name for {} @ {}",
                clones[i].clone_url, clones[i].branch
            );
            let current = clones[i].dest_name.clone();
            clones[i].dest_name = prompter.input(&label, Some(&current))?;
            ask = false;
        }
    }
    Ok(())
}

/// Print the preview shown before the one confirmation: directories to create, the clone list,
/// how many existing destinations are skipped, and the network/local-copy split. Output only.
fn print_plan(plan: &Plan, exec: &ExecPlan, reuse: bool) {
    ui::blank();
    ui::info("Plan:");
    let parent_state = if plan.parent.exists() {
        "exists"
    } else {
        "will be created"
    };
    ui::info(&format!(
        "  Parent:  {}  ({parent_state})",
        plan.parent.display()
    ));
    for dir in &exec.create_dirs {
        ui::info(&format!("  Create:  {}", dir.display()));
    }
    ui::blank();
    ui::info("  Clone into each workspace:");
    for c in &plan.clones {
        ui::info(&format!(
            "    {}   {}  →  {}",
            c.branch, c.clone_url, c.dest_name
        ));
    }
    let skipped = plan.workspaces.len() * plan.clones.len() - exec.jobs.len();
    if skipped > 0 {
        ui::info(&format!(
            "  Skipping {skipped} destination(s) that already exist."
        ));
    }
    let (network, local) = clone_counts(exec, reuse);
    ui::blank();
    if reuse {
        ui::info(&format!(
            "Total clones: {}  ({network} from the network, {local} local copies; use --no-reuse to clone everything from the network)",
            exec.jobs.len()
        ));
    } else {
        ui::info(&format!(
            "Total clones: {}  (all from the network)",
            exec.jobs.len()
        ));
    }
    if exec.jobs.len() > LARGE_PLAN {
        ui::warn("This is a large plan and may take a while and use a lot of disk space.");
    }
}

// ───────────────────────────── execution ─────────────────────────────

/// How one destination was (or was meant to be) produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// A normal `git clone` from the clone URL.
    Network,
    /// A fast, fully independent local copy of the first successful clone of the same branch.
    LocalCopy,
    /// The local copy failed, so this destination was cloned from the network instead.
    LocalCopyFailedThenNetwork,
}

/// Outcome of one [`Job`](crate::services::workspace_plan::Job); `error` is `None` on success.
#[derive(Debug, Clone)]
pub struct JobResult {
    /// Workspace folder name.
    pub workspace: String,
    /// Full destination folder.
    pub path: PathBuf,
    pub branch: String,
    /// `None` when the job failed before any clone was attempted (a directory could not be
    /// created); otherwise the method used, including for a clone that then failed.
    pub how: Option<Method>,
    /// User-readable reason for a failed clone, including a failed post-clone check.
    pub error: Option<String>,
}

/// Print one result line (`✓` with the method used, or `✗` with the reason).
fn report(r: &JobResult) {
    let place = format!(
        "{}/{}",
        r.workspace,
        r.path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    );
    match (&r.error, r.how) {
        (None, how) => {
            let how = match how {
                Some(Method::LocalCopy) => "local copy",
                Some(Method::LocalCopyFailedThenNetwork) => {
                    "local copy failed, cloned from the network"
                }
                _ => "network",
            };
            ui::ok(&format!("{} → {place}   ({how})", r.branch));
        }
        (Some(e), _) => ui::fail(&format!("{} → {place}: {e}", r.branch)),
    }
}

/// Report a result through the callback right away, then keep it for the final summary.
fn emit(on_result: &mut dyn FnMut(&JobResult), results: &mut Vec<JobResult>, result: JobResult) {
    on_result(&result);
    results.push(result);
}

/// Remove a failed clone's destination only when it is an empty directory (Git normally removes it
/// itself). Anything with content is left alone.
fn remove_if_empty_dir(path: &Path) {
    if path.is_dir()
        && fs::read_dir(path)
            .map(|mut d| d.next().is_none())
            .unwrap_or(false)
    {
        let _ = fs::remove_dir(path);
    }
}

/// `git clone` of one branch into `dest`. On failure an empty leftover `dest` is removed and the
/// reason is returned as text.
fn network_clone(url: &str, branch: &str, dest: &Path) -> std::result::Result<(), String> {
    match git::clone_branch(url, branch, dest) {
        Ok(0) => Ok(()),
        Ok(code) => {
            remove_if_empty_dir(dest);
            Err(format!("git clone exited with code {code}"))
        }
        Err(e) => {
            remove_if_empty_dir(dest);
            Err(e.to_string())
        }
    }
}

/// Branch and origin of a finished clone must be what was asked for.
fn verify(dest: &Path, spec: &CloneSpec) -> std::result::Result<(), String> {
    let (branch, origin) = git::clone_summary(dest).map_err(|e| e.to_string())?;
    if branch.as_deref() != Some(spec.branch.as_str()) {
        return Err(format!(
            "checked out {:?} instead of {:?}",
            branch.unwrap_or_default(),
            spec.branch
        ));
    }
    // Git may rewrite separators of a local path; compare ignoring that.
    let same = |a: &str, b: &str| {
        a.replace('\\', "/").trim_end_matches('/') == b.replace('\\', "/").trim_end_matches('/')
    };
    if !origin
        .as_deref()
        .map(|o| same(o, &spec.clone_url))
        .unwrap_or(false)
    {
        return Err(format!(
            "origin is {:?} instead of {:?}",
            origin.unwrap_or_default(),
            spec.clone_url
        ));
    }
    Ok(())
}

/// Create the directories and make every clone. Nothing is rolled back on failure; only empty
/// directories created by this call are removed at the end. Results are reported as they happen.
///
/// Strategy: jobs are grouped by `clone_index` (one repository + branch). With `reuse`, the first
/// destination of a group that clones and verifies successfully becomes the source of local copies
/// for the rest of the group. A failed local copy is retried from the network unless its
/// destination is left non-empty (then it is reported and left untouched). If no destination of a
/// group succeeded yet, the next one is cloned from the network again. A workspace directory that
/// cannot be created fails only its own jobs; if the parent cannot be created every job fails.
/// Returns one [`JobResult`] per job, in the order they were reported.
pub fn execute(
    exec: &ExecPlan,
    clones: &[CloneSpec],
    reuse: bool,
    on_result: &mut dyn FnMut(&JobResult),
) -> Vec<JobResult> {
    let mut results: Vec<JobResult> = Vec::new();
    let failed_result = |job: &crate::services::workspace_plan::Job, why: String| JobResult {
        workspace: job.workspace.clone(),
        path: job.path.clone(),
        branch: clones[job.clone_index].branch.clone(),
        how: None,
        error: Some(why),
    };

    if let Err(e) = fs::create_dir_all(&exec.parent) {
        for job in &exec.jobs {
            let why = format!("cannot create {}: {e}", exec.parent.display());
            emit(on_result, &mut results, failed_result(job, why));
        }
        return results;
    }

    let mut created: Vec<PathBuf> = Vec::new();
    let mut broken_dirs: HashMap<PathBuf, String> = HashMap::new();
    for dir in &exec.create_dirs {
        match fs::create_dir(dir) {
            Ok(()) => created.push(dir.clone()),
            Err(e) => {
                broken_dirs.insert(dir.clone(), format!("cannot create {}: {e}", dir.display()));
            }
        }
    }

    let order: BTreeSet<usize> = exec.jobs.iter().map(|j| j.clone_index).collect();
    for clone_index in order {
        let spec = &clones[clone_index];
        let mut first_ok: Option<PathBuf> = None;
        for job in exec.jobs.iter().filter(|j| j.clone_index == clone_index) {
            if let Some(why) = job.path.parent().and_then(|ws| broken_dirs.get(ws)) {
                emit(on_result, &mut results, failed_result(job, why.clone()));
                continue;
            }
            let (how, outcome) = match (&first_ok, reuse) {
                (Some(source), true) => {
                    match git::clone_local_copy(source, &spec.branch, &job.path, &spec.clone_url) {
                        Ok(()) => (Method::LocalCopy, Ok(())),
                        Err(_) => {
                            remove_if_empty_dir(&job.path);
                            // a half-made copy must not be left behind or reused
                            if job.path.exists() {
                                (
                                    Method::LocalCopyFailedThenNetwork,
                                    Err(format!(
                                        "the local copy failed and {} is not empty, so it was left untouched",
                                        job.path.display()
                                    )),
                                )
                            } else {
                                (
                                    Method::LocalCopyFailedThenNetwork,
                                    network_clone(&spec.clone_url, &spec.branch, &job.path),
                                )
                            }
                        }
                    }
                }
                _ => (
                    Method::Network,
                    network_clone(&spec.clone_url, &spec.branch, &job.path),
                ),
            };
            let outcome = outcome.and_then(|()| verify(&job.path, spec));
            if outcome.is_ok() && first_ok.is_none() {
                first_ok = Some(job.path.clone());
            }
            emit(
                on_result,
                &mut results,
                JobResult {
                    workspace: job.workspace.clone(),
                    path: job.path.clone(),
                    branch: spec.branch.clone(),
                    how: Some(how),
                    error: outcome.err(),
                },
            );
        }
    }

    // Workspace directories created here that stayed empty are removed again.
    for dir in created {
        remove_if_empty_dir(&dir);
    }
    results
}

/// Prompt-driven tests (counts, destination renaming) using `ScriptedPrompter`. Cloning itself is
/// covered by `tests/workspace.rs`.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::ScriptedPrompter;

    fn spec(url: &str, branch: &str, dest: &str) -> CloneSpec {
        CloneSpec {
            clone_url: url.to_string(),
            branch: branch.to_string(),
            dest_name: dest.to_string(),
        }
    }

    #[test]
    fn counts_are_asked_until_valid() {
        let mut p = ScriptedPrompter::new(["0", "abc", "51", "3"]);
        assert_eq!(ask_count(&mut p, "n?").unwrap(), 3);
        let mut p = ScriptedPrompter::new([""]);
        assert_eq!(
            ask_count(&mut p, "n?").unwrap(),
            1,
            "Enter takes the default of 1"
        );
    }

    #[test]
    fn untouched_valid_destinations_are_not_asked_about() {
        let mut clones = vec![spec("u1", "a", "r--a"), spec("u2", "b", "r--b")];
        let mut p = ScriptedPrompter::new(Vec::<String>::new());
        finalize_destinations(&mut p, &mut clones, false).unwrap();
        assert_eq!(clones[0].dest_name, "r--a");
    }

    #[test]
    fn duplicate_and_invalid_names_must_be_fixed() {
        let mut clones = vec![
            spec("u1", "a", "same"),
            spec("u2", "b", "SAME"),
            spec("u3", "c", "con"),
        ];
        // second: duplicate → asked, first answer still duplicate, second fine; third: reserved name
        let mut p = ScriptedPrompter::new(["same", "other", "fine"]);
        finalize_destinations(&mut p, &mut clones, false).unwrap();
        assert_eq!(clones[1].dest_name, "other");
        assert_eq!(clones[2].dest_name, "fine");
    }

    #[test]
    fn editing_everything_keeps_the_default_on_empty_answers() {
        let mut clones = vec![spec("u1", "a", "r--a"), spec("u2", "b", "r--b")];
        let mut p = ScriptedPrompter::new(["", "custom"]);
        finalize_destinations(&mut p, &mut clones, true).unwrap();
        assert_eq!(clones[0].dest_name, "r--a");
        assert_eq!(clones[1].dest_name, "custom");
    }
}
