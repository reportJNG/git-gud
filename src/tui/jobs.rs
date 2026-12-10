//! Background jobs of the TUI.
//!
//! Responsibility: run one long operation on its own thread so the interface stays responsive, and
//! report back through a channel: progress lines while it runs and one final [`Outcome`]. A job owns
//! everything it needs (a clone of the configuration, its own database connection, a cancel flag),
//! and calls the same service and command functions as the command line — it implements nothing of
//! its own beyond looping over repositories and formatting lines.
//!
//! Jobs: a Claude task (`agent`), Claude Project Setup for all repositories, a dependency sync,
//! the startup / manual update of the main repositories, and the create / rename / remove of a task
//! workspace. At most one job runs at a time (the app locks its input while one does, see
//! `tui::app`).
//!
//! Cancelling sets the shared flag: Claude runs are killed (the output so far is kept), loops stop
//! before their next repository, and workspace creation is rolled back by the service.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use crate::commands::{agent, project_setup};
use crate::config::Config;
use crate::errors::WorkError;
use crate::paths;
use crate::services::claude_events::RunState;
use crate::services::claude_runner::{Progress, RepoRef};
use crate::services::db::Db;
use crate::services::main_repos::{self, InitStatus, UpdateStatus};
use crate::services::registry::{self, Repository, Roots};
use crate::services::task_workspaces as tw;
use crate::tui::app::JobSpec;

/// What a finished job reports.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub title: String,
    pub ok: bool,
    pub lines: Vec<String>,
    /// A Claude report the user can open with `O`.
    pub report: Option<PathBuf>,
    /// A one-line summary for the header (startup updates).
    pub note: Option<String>,
    /// Go straight back to the main screen when `ok` (nothing worth reading).
    pub quiet: bool,
}

impl Outcome {
    fn failure(title: &str, message: String) -> Outcome {
        Outcome {
            title: title.to_string(),
            ok: false,
            lines: vec![message],
            report: None,
            note: None,
            quiet: false,
        }
    }
}

/// Messages from a job to the event loop.
pub enum JobMsg {
    Line(String),
    Done(Outcome),
}

/// A running job.
pub struct Job {
    pub rx: Receiver<JobMsg>,
    pub cancel: Arc<AtomicBool>,
    _handle: JoinHandle<()>,
}

/// What a job needs to know about the selection when it starts.
#[derive(Clone)]
pub struct JobContext {
    pub cfg: Config,
    pub repo: Option<Repository>,
    pub roots: Roots,
}

/// Start `spec` on a new thread.
pub fn spawn(spec: JobSpec, ctx: JobContext) -> Job {
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let handle = thread::spawn(move || {
        let outcome = run(spec, &ctx, &flag, &tx);
        let _ = tx.send(JobMsg::Done(outcome));
    });
    Job {
        rx,
        cancel,
        _handle: handle,
    }
}

fn say(tx: &Sender<JobMsg>, line: impl Into<String>) {
    let _ = tx.send(JobMsg::Line(line.into()));
}

/// One progress event as a single line.
pub fn progress_line(p: &Progress) -> Option<String> {
    match p {
        Progress::Started { task_id, report } => {
            Some(format!("Task #{task_id} · report: {}", report.display()))
        }
        Progress::Note(n) => Some(format!("! {n}")),
        Progress::Model(m) => Some(format!("model in use: {m}")),
        Progress::Text(t) => t
            .lines()
            .find(|l| !l.trim().is_empty())
            .map(|l| format!("  {l}")),
        Progress::Tool(t) => Some(format!("  · {t}")),
    }
}

fn run(spec: JobSpec, ctx: &JobContext, cancel: &Arc<AtomicBool>, tx: &Sender<JobMsg>) -> Outcome {
    let db = match paths::db_file().and_then(|p| Db::open_at(&p)) {
        Ok(db) => db,
        Err(e) => return Outcome::failure("Database", e.to_string()),
    };
    match spec {
        JobSpec::Agent { prompt } => run_agent(prompt, ctx, &db, cancel, tx),
        JobSpec::Setup => run_setup(ctx, &db, cancel, tx),
        JobSpec::Sync { repo_id } => run_sync(repo_id, ctx, &db, cancel, tx),
        JobSpec::Startup => run_main_repos(ctx, &db, cancel, tx, true),
        JobSpec::UpdateMain => run_main_repos(ctx, &db, cancel, tx, false),
        JobSpec::CreateWorkspace {
            name,
            ids,
            init_missing,
        } => run_create(&name, &ids, init_missing, ctx, &db, cancel, tx),
        JobSpec::RenameWorkspace(plan) => match tw::rename(&db, &plan) {
            Ok(notes) => {
                let mut lines = vec![format!("Renamed {} → {}", plan.old_name, plan.new.name)];
                lines.extend(plan.preview());
                lines.extend(notes);
                Outcome {
                    title: "Rename workspace".into(),
                    ok: true,
                    lines,
                    report: None,
                    note: None,
                    quiet: false,
                }
            }
            Err(e) => Outcome::failure("Rename workspace", e.to_string()),
        },
        JobSpec::RemoveWorkspace(plan) => match tw::remove(&db, &plan) {
            Ok(notes) => {
                let mut lines = vec![format!("Removed workspace {}", plan.workspace.name)];
                lines.extend(notes);
                Outcome {
                    title: "Remove workspace".into(),
                    ok: true,
                    lines,
                    report: None,
                    note: None,
                    quiet: false,
                }
            }
            Err(e) => Outcome::failure("Remove workspace", e.to_string()),
        },
    }
}

fn run_agent(
    prompt: String,
    ctx: &JobContext,
    db: &Db,
    cancel: &Arc<AtomicBool>,
    tx: &Sender<JobMsg>,
) -> Outcome {
    let Some(repo) = &ctx.repo else {
        return Outcome::failure("Claude task", "no repository is selected".to_string());
    };
    let repo_ref = RepoRef {
        id: Some(repo.id),
        name: repo.name.clone(),
        path: PathBuf::from(&repo.path),
    };
    let result = agent::execute(prompt, repo_ref, &ctx.cfg, db, cancel.clone(), &mut |p| {
        if let Some(line) = progress_line(&p) {
            say(tx, line);
        }
    });
    match result {
        Ok(report) => {
            let mut lines = vec![report.reason.clone(), String::new(), "EN".to_string()];
            lines.extend(report.summary.en.iter().map(|b| format!("  - {b}")));
            lines.push("AR".to_string());
            lines.extend(report.summary.ar.iter().map(|b| format!("  - {b}")));
            lines.push(String::new());
            lines.push(format!("Report: {}", report.report_path.display()));
            Outcome {
                title: "Claude task".into(),
                ok: report.state == RunState::Completed,
                lines,
                report: Some(report.report_path),
                note: None,
                quiet: false,
            }
        }
        Err(e) => Outcome::failure("Claude task", e.to_string()),
    }
}

fn run_setup(ctx: &JobContext, db: &Db, cancel: &Arc<AtomicBool>, tx: &Sender<JobMsg>) -> Outcome {
    let result = project_setup::run_all(
        &ctx.cfg,
        db,
        None,
        cancel.clone(),
        &mut |event| match event {
            project_setup::SetupEvent::Repo { index, total, name } => {
                say(tx, format!("[{index}/{total}] {name}"))
            }
            project_setup::SetupEvent::Cloning { name } => say(tx, format!("  cloning {name}")),
            project_setup::SetupEvent::Claude(p) => {
                if let Some(line) = progress_line(&p) {
                    say(tx, line);
                }
            }
            project_setup::SetupEvent::Finished(o) => {
                say(tx, format!("  → {}: {}", o.status, o.note))
            }
        },
    );
    match result {
        Ok(outcomes) => {
            let done = outcomes.iter().filter(|o| o.status == "completed").count();
            let mut lines = vec![
                format!("{done} of {} repositories completed.", outcomes.len()),
                String::new(),
            ];
            for o in &outcomes {
                lines.push(format!(
                    "{:<11} {}{}",
                    o.status,
                    o.name,
                    if o.cloned { " (cloned)" } else { "" }
                ));
                lines.push(format!("            {}", o.note));
                if let Some(r) = &o.report {
                    lines.push(format!("            {}", r.display()));
                }
            }
            Outcome {
                title: "Claude Project Setup".into(),
                ok: done == outcomes.len(),
                lines,
                report: None,
                note: None,
                quiet: false,
            }
        }
        Err(e) => Outcome::failure("Claude Project Setup", e.to_string()),
    }
}

fn run_sync(
    repo_id: i64,
    ctx: &JobContext,
    db: &Db,
    cancel: &Arc<AtomicBool>,
    tx: &Sender<JobMsg>,
) -> Outcome {
    let repo = match registry::get_repository(db.conn(), repo_id) {
        Ok(Some(r)) => r,
        Ok(None) => {
            return Outcome::failure(
                "Dependency sync",
                "that repository is no longer registered".to_string(),
            )
        }
        Err(e) => return Outcome::failure("Dependency sync", e.to_string()),
    };
    match project_setup::sync_one(&ctx.cfg, db, &repo, cancel.clone(), &mut |p| {
        if let Some(line) = progress_line(&p) {
            say(tx, line);
        }
    }) {
        Ok(report) => {
            let mut lines = vec![report.reason.clone(), String::new()];
            lines.extend(report.summary.en.iter().map(|b| format!("  - {b}")));
            lines.extend(report.summary.ar.iter().map(|b| format!("  - {b}")));
            Outcome {
                title: "Dependency sync".into(),
                ok: report.state == RunState::Completed,
                lines,
                report: Some(report.report_path),
                note: None,
                quiet: false,
            }
        }
        Err(e) => Outcome::failure("Dependency sync", e.to_string()),
    }
}

/// Startup (`init` = true: also create directories, register and clone) or manual update of the
/// main repositories. A failing repository never stops the others; cancelling stops between them.
fn run_main_repos(
    ctx: &JobContext,
    db: &Db,
    cancel: &Arc<AtomicBool>,
    tx: &Sender<JobMsg>,
    init: bool,
) -> Outcome {
    let title = if init {
        "Main repositories"
    } else {
        "Updating main repositories"
    };
    let mut lines = Vec::new();
    let (mut updated, mut skipped, mut failed, mut cloned) = (0, 0, 0, 0);
    if init {
        if let Err(e) = main_repos::prepare_directories(&ctx.roots) {
            return Outcome::failure(title, e.to_string());
        }
        match main_repos::discover(db, &ctx.roots) {
            Ok(found) => {
                for r in found {
                    lines.push(format!(
                        "registered {} (found in the main directory)",
                        r.name
                    ));
                }
            }
            Err(e) => lines.push(format!("! discovery failed: {e}")),
        }
    }
    let repos = match registry::list_repositories(db.conn()) {
        Ok(mut r) => {
            r.sort_by_key(|r| r.id);
            r
        }
        Err(e) => return Outcome::failure(title, e.to_string()),
    };
    for repo in &repos {
        if cancel.load(Ordering::SeqCst) {
            lines.push("stopped before the remaining repositories".to_string());
            break;
        }
        say(tx, format!("{} …", repo.name));
        let mut present = true;
        if init {
            match main_repos::initialize_one(db, repo, ctx.roots.offline) {
                InitStatus::Present | InitStatus::Discovered => {}
                InitStatus::Cloned => {
                    cloned += 1;
                    lines.push(format!("{}: cloned from its remote", repo.name));
                }
                InitStatus::Skipped(why) => {
                    present = false;
                    skipped += 1;
                    lines.push(format!("{}: skipped — {why}", repo.name));
                }
                InitStatus::Failed(why) => {
                    present = false;
                    failed += 1;
                    lines.push(format!("{}: FAILED — {why}", repo.name));
                }
            }
        }
        if !present || (init && !ctx.roots.auto_update) {
            continue;
        }
        let status = if ctx.roots.offline {
            UpdateStatus::Skipped("offline mode".to_string())
        } else {
            main_repos::update_main(repo)
        };
        match &status {
            UpdateStatus::Updated(_) => {
                updated += 1;
                lines.push(format!("{}: {}", repo.name, status.note()));
            }
            UpdateStatus::UpToDate(note) => {
                if !init || note != "already current" {
                    lines.push(format!("{}: {note}", repo.name));
                }
            }
            UpdateStatus::Skipped(why) => {
                skipped += 1;
                lines.push(format!("{}: skipped — {why}", repo.name));
            }
            UpdateStatus::Failed(why) => {
                failed += 1;
                lines.push(format!("{}: FAILED — {why}", repo.name));
            }
        }
    }
    let note = format!(
        "Main repositories: {updated} updated, {cloned} cloned, {skipped} skipped, {failed} failed"
    );
    lines.insert(0, note.clone());
    let attention = failed > 0 || skipped > 0;
    Outcome {
        title: title.into(),
        ok: failed == 0,
        lines,
        report: None,
        note: Some(note),
        quiet: !attention,
    }
}

fn run_create(
    name: &str,
    ids: &[i64],
    init_missing: bool,
    ctx: &JobContext,
    db: &Db,
    cancel: &Arc<AtomicBool>,
    tx: &Sender<JobMsg>,
) -> Outcome {
    let title = format!("Create {name}");
    let mut plan = match tw::plan_create(db, &ctx.roots, name, ids) {
        Ok(p) => p,
        Err(e) => return Outcome::failure(&title, e.to_string()),
    };
    if !plan.missing_main().is_empty() {
        if !init_missing {
            return Outcome::failure(
                &title,
                "a main repository is missing; initialise it first".to_string(),
            );
        }
        let missing: Vec<Repository> = plan.missing_main().iter().map(|p| p.repo.clone()).collect();
        for repo in missing {
            say(tx, format!("initialising {} …", repo.name));
            match main_repos::initialize_one(db, &repo, ctx.roots.offline) {
                InitStatus::Present | InitStatus::Cloned | InitStatus::Discovered => {}
                InitStatus::Skipped(why) | InitStatus::Failed(why) => {
                    return Outcome::failure(
                        &title,
                        format!("{} could not be initialised: {why}", repo.name),
                    );
                }
            }
        }
        plan = match tw::plan_create(db, &ctx.roots, name, ids) {
            Ok(p) => p,
            Err(e) => return Outcome::failure(&title, e.to_string()),
        };
    }
    match tw::create(db, &plan, cancel, &mut |m| say(tx, m)) {
        Ok(report) => {
            let mut lines = vec![
                format!("{} is ready in {}", name, report.folder.display()),
                String::new(),
            ];
            for c in &report.created {
                lines.push(format!(
                    "{:<22} branch {:<12} {}",
                    c.project,
                    c.branch,
                    c.path.display()
                ));
                lines.push(format!("{:<22} {}", "", c.env.summary()));
            }
            lines.push(String::new());
            lines.push("Select it with W and Enter to browse its files.".to_string());
            Outcome {
                title,
                ok: true,
                lines,
                report: None,
                note: None,
                quiet: false,
            }
        }
        Err(failure) => Outcome::failure(&title, failure.to_string()),
    }
}

/// An error as one readable block for a result screen.
pub fn error_lines(e: &WorkError) -> Vec<String> {
    e.to_string().lines().map(str::to_string).collect()
}
