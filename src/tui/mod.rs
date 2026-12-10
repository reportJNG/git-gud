//! The terminal UI opened by a bare `work`.
//!
//! Responsibility: the event loop and everything that touches the outside world on the TUI's
//! behalf — the terminal, the database, Git, the filesystem and background jobs. What to *decide* is
//! in [`app`] (pure, unit-tested), what to *draw* in [`view`], the file tree in [`tree`] and the
//! background jobs in [`jobs`]. The TUI implements no workflow of its own: ship, rebase and
//! workspace run through their normal handlers with the TUI suspended, and Claude tasks, setup and
//! workspace operations call the same service functions as the command line.
//!
//! **Terminal safety.** The terminal is entered and left in exactly one place ([`Terminal`]'s guard):
//! raw mode, alternate screen and bracketed paste on entry, the reverse on every exit path — normal
//! quit, error return, `?` propagation (the guard's `Drop`) and panic (a hook installed once, which
//! also runs with `panic = "abort"`). Interactive commands leave the terminal completely, run, and
//! come back; key presses that queued up meanwhile are discarded. Only key *presses* are handled
//! (Windows also reports releases), and nothing here needs the mouse.
//!
//! **Redraws.** The screen is drawn only after something changed (a key, a resize, a job message, a
//! spinner tick while busy), so an idle TUI uses no CPU.
//!
//! Callers: `main.rs` (bare `work`) and `repo::open`.

pub mod app;
pub mod jobs;
pub mod theme;
pub mod tree;
pub mod view;

use std::io::{self, BufRead, Stdout, Write};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Once;
use std::time::Duration;

use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyEvent, KeyEventKind,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};

use crate::cli::{RebaseArgs, ShipArgs, WorkspaceArgs};
use crate::commands::{rebase, ship, workspace};
use crate::config::Config;
use crate::errors::{Result, WorkError};
use crate::paths;
use crate::services::db::Db;
use crate::services::git;
use crate::services::github;
use crate::services::main_repos;
use crate::services::registry::{self, Roots};
use crate::services::repo_scan;
use crate::services::task_workspaces as tw;
use crate::services::workspace_store::{self as store, Status as WsStatus};
use crate::ui::{self, StdinPrompter};

use app::{
    App, ConfirmAction, ConfirmState, Effect, HistoryState, InputKind, InputState, Interactive,
    JobSpec, Mode, PathsForm, Screen, ViewerState,
};
use jobs::{Job, JobContext, JobMsg, Outcome};
use tree::FileTree;

type Term = ratatui::Terminal<CrosstermBackend<Stdout>>;

// ───────────────────────────── terminal handling ─────────────────────────────

/// Put the terminal back the way it was. Safe to call twice and from a panic hook.
pub fn restore_terminal() {
    let mut out = io::stdout();
    let _ = execute!(out, DisableBracketedPaste, LeaveAlternateScreen);
    let _ = disable_raw_mode();
    let _ = out.flush();
}

fn enter_terminal() -> Result<Term> {
    enable_raw_mode().map_err(crate::errors::io_err("switching the terminal to raw mode"))?;
    let mut out = io::stdout();
    if let Err(e) = execute!(out, EnterAlternateScreen, EnableBracketedPaste) {
        restore_terminal();
        return Err(crate::errors::io_err("opening the alternate screen")(e));
    }
    ratatui::Terminal::new(CrosstermBackend::new(out)).map_err(|e| {
        restore_terminal();
        crate::errors::io_err("creating the terminal")(e)
    })
}

/// Restores the terminal when dropped, whatever way the TUI is left.
struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

/// Install (once) a panic hook that restores the terminal before the message is printed.
fn install_panic_hook() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore_terminal();
            previous(info);
        }));
    });
}

/// Throw away key presses that arrived while the TUI was not looking (for example during an
/// interactive command), so they cannot trigger anything afterwards.
fn drain_events() {
    while event::poll(Duration::from_millis(0)).unwrap_or(false) {
        let _ = event::read();
    }
}

// ───────────────────────────── data ─────────────────────────────

/// What effects need: configuration and database.
struct Ctx {
    cfg: Config,
    db: Db,
}

fn job_context(app: &App, ctx: &Ctx) -> JobContext {
    JobContext {
        cfg: ctx.cfg.clone(),
        repo: app.repo().cloned(),
        roots: app.roots.clone(),
    }
}

/// Re-read repositories, the selected repository's Git state, the tree, tasks and workspaces.
fn reload(app: &mut App, ctx: &Ctx) {
    let selected_id = app.repo().map(|r| r.id);
    if let Ok(repos) = registry::list_repositories(ctx.db.conn()) {
        app.repos = repos;
    }
    app.current = selected_id
        .and_then(|id| app.repos.iter().position(|r| r.id == id))
        .or(if app.repos.is_empty() { None } else { Some(0) });
    reload_repo_view(app, ctx);
    if let Ok(list) = store::list_workspaces(ctx.db.conn()) {
        app.workspaces = list;
    }
    let rows = app.ws_rows().len();
    app.ws_cursor = app.ws_cursor.min(rows.saturating_sub(1));
}

/// Git state, tree and recent tasks of the current root folder.
fn reload_repo_view(app: &mut App, ctx: &Ctx) {
    let Some(root) = app.root_dir() else {
        app.view = Default::default();
        app.tree = FileTree::default();
        app.tasks.clear();
        return;
    };
    let sync = app.repo().map(|r| {
        repo_scan::sync_status(
            r.deps_fingerprint.as_deref(),
            repo_scan::fingerprint(Path::new(&r.path)).as_deref(),
        )
    });
    app.view = if !root.is_dir() {
        app::RepoView {
            error: Some(format!(
                "{} does not exist (press 5 to clone it again)",
                root.display()
            )),
            sync,
            ..Default::default()
        }
    } else {
        match git::status(&root) {
            Ok(st) => app::RepoView::from_status(&st, sync),
            Err(e) => app::RepoView {
                error: Some(e.to_string()),
                sync,
                ..Default::default()
            },
        }
    };
    if app.tree.root != root {
        app.tree = FileTree::new(&root);
    } else {
        app.tree.reload();
    }
    app.tasks = app
        .repo()
        .map(|r| registry::list_tasks(ctx.db.conn(), Some(r.id), 5).unwrap_or_default())
        .unwrap_or_default();
}

fn load_history(app: &mut App, ctx: &Ctx) {
    let only = match &app.screen {
        Screen::History(h) => h.only_current,
        _ => app.history.only_current,
    };
    let repo_filter = if only { app.repo().map(|r| r.id) } else { None };
    let tasks = if only && repo_filter.is_none() {
        Vec::new()
    } else {
        registry::list_tasks(ctx.db.conn(), repo_filter, 200).unwrap_or_default()
    };
    app.history = HistoryState {
        tasks: tasks.clone(),
        cursor: 0,
        only_current: only,
    };
    if let Screen::History(h) = &mut app.screen {
        h.tasks = tasks;
        h.cursor = 0;
    }
}

/// Read a text file for the viewer: at most 2000 lines, and only text.
fn read_for_viewer(path: &Path) -> Vec<String> {
    const MAX_BYTES: usize = 1024 * 1024;
    let Ok(bytes) = std::fs::read(path) else {
        return vec!["(this file could not be read)".to_string()];
    };
    let slice = &bytes[..bytes.len().min(MAX_BYTES)];
    match std::str::from_utf8(slice) {
        Ok(text) => {
            let mut lines: Vec<String> = text
                .lines()
                .take(2000)
                .map(|l| l.replace('\t', "    "))
                .collect();
            if bytes.len() > MAX_BYTES || text.lines().count() > 2000 {
                lines.push(String::new());
                lines.push("… (shortened)".to_string());
            }
            if lines.is_empty() {
                lines.push("(empty file)".to_string());
            }
            lines
        }
        Err(_) => vec!["(binary file: not shown)".to_string()],
    }
}

fn open_viewer(app: &mut App, title: String, lines: Vec<String>, from_history: bool) {
    let max = lines.len().saturating_sub(1);
    app.screen = Screen::Viewer(ViewerState {
        title,
        lines,
        scroll: 0,
        max_scroll: std::cell::Cell::new(max),
        from_history,
    });
}

// ───────────────────────────── effects ─────────────────────────────

/// Everything the event loop keeps between iterations.
struct State {
    job: Option<Job>,
    first_run: bool,
}

/// Run one effect. Returns `true` when the TUI should end.
fn execute_effect(
    effect: Effect,
    app: &mut App,
    ctx: &Ctx,
    state: &mut State,
    terminal: &mut Term,
) -> Result<bool> {
    match effect {
        Effect::Quit => return Ok(true),
        Effect::Interactive(which) => run_interactive(which, app, ctx, terminal)?,
        Effect::Job(spec) => start_job(spec, app, ctx, state),
        Effect::CancelJob => {
            if let Some(job) = &state.job {
                job.cancel.store(true, Ordering::SeqCst);
            }
        }
        Effect::Reload => reload(app, ctx),
        Effect::SwitchRepo(index) => {
            app.current = Some(index);
            app.open_dir = None;
            if let Some(repo) = app.repo().cloned() {
                let branch = git::status(Path::new(&repo.path))
                    .ok()
                    .and_then(|s| s.branch().map(str::to_string));
                let _ = registry::touch_opened(ctx.db.conn(), repo.id, branch.as_deref());
            }
            reload_repo_view(app, ctx);
        }
        Effect::AddRepo { input } => add_repo_step(app, input),
        Effect::AddRepoFinish { input, prefix } => add_repo_finish(app, ctx, &input, &prefix),
        Effect::OpenFile(path) => {
            let title = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            open_viewer(app, title, read_for_viewer(&path), false);
        }
        Effect::OpenReport(index) => {
            let task = match &app.screen {
                Screen::History(h) => h.tasks.get(index).cloned(),
                _ => None,
            };
            if let Some(task) = task {
                let lines = match &task.report_path {
                    Some(p) if Path::new(p).is_file() => read_for_viewer(Path::new(p)),
                    Some(p) => vec![
                        format!("The report file {p} no longer exists."),
                        "The task is still recorded in the database.".to_string(),
                    ],
                    None => vec!["This task has no report file.".to_string()],
                };
                open_viewer(
                    app,
                    format!("Task #{} — {} — {}", task.id, task.task_type, task.status),
                    lines,
                    true,
                );
            }
        }
        Effect::OpenReportPath(path) => {
            open_viewer(
                app,
                path.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default(),
                read_for_viewer(&path),
                false,
            );
        }
        Effect::ReloadHistory => load_history(app, ctx),
        Effect::SaveRoots(roots) => save_roots(app, ctx, state, roots),
        Effect::PlanCreate { name, ids } => plan_create(app, ctx, state, name, ids),
        Effect::PlanRename { id, name } => match tw::plan_rename(&ctx.db, &app.roots, id, &name) {
            Ok(plan) => {
                let mut lines = vec!["These changes will be made:".to_string(), String::new()];
                lines.extend(plan.preview());
                app.screen = Screen::Confirm(ConfirmState {
                    title: format!("Rename {} → {}", plan.old_name, plan.new.name),
                    lines,
                    action: ConfirmAction::Job(JobSpec::RenameWorkspace(plan)),
                });
            }
            Err(e) => app.show_result("Rename workspace", false, jobs::error_lines(&e), None),
        },
        Effect::PlanRemove(id) => match tw::plan_remove(&ctx.db, id) {
            Ok(plan) if !plan.blockers.is_empty() => {
                let mut lines = vec![
                    "Nothing was removed. Fix these first:".to_string(),
                    String::new(),
                ];
                lines.extend(plan.blockers.iter().map(|b| format!("• {b}")));
                app.show_result(
                    &format!("Remove {}", plan.workspace.name),
                    false,
                    lines,
                    None,
                );
            }
            Ok(plan) => {
                let mut lines = vec![
                    format!(
                        "Remove the worktrees of {} ({} project(s)).",
                        plan.workspace.name,
                        plan.workspace.repos.len()
                    ),
                    "Only clean worktrees are removed, never with force.".to_string(),
                ];
                lines.extend(plan.kept.iter().map(|k| format!("• {k}")));
                if plan.kept.is_empty() {
                    lines.push(
                        "All branches are merged and will be deleted with their worktrees."
                            .to_string(),
                    );
                }
                app.screen = Screen::Confirm(ConfirmState {
                    title: format!("Remove {}", plan.workspace.name),
                    lines,
                    action: ConfirmAction::Job(JobSpec::RemoveWorkspace(plan)),
                });
            }
            Err(e) => app.show_result("Remove workspace", false, jobs::error_lines(&e), None),
        },
        Effect::MoveWorkspace(id) => {
            if let Some(ws) = app.workspaces.iter().find(|w| w.id == id).cloned() {
                let target = ws.status.flipped();
                match tw::move_to(&ctx.db, id, target) {
                    Ok(()) => {
                        reload(app, ctx);
                        let label = if target == WsStatus::Old {
                            "Old"
                        } else {
                            "Current"
                        };
                        app.say(format!(
                            "{} moved to {label}. Nothing on disk changed.",
                            ws.name
                        ));
                    }
                    Err(e) => app.say(e.to_string()),
                }
            }
        }
        Effect::OpenWorkspaceRepo { workspace_id, path } => {
            let _ = store::touch_opened(ctx.db.conn(), workspace_id);
            if path.is_dir() {
                app.open_dir = Some(path.clone());
                app.mode = Mode::Files;
                reload_repo_view(app, ctx);
                app.say(format!("Showing {}", path.display()));
            } else {
                app.say(format!("{} does not exist any more.", path.display()));
            }
        }
    }
    Ok(false)
}

fn start_job(spec: JobSpec, app: &mut App, ctx: &Ctx, state: &mut State) {
    if state.job.is_some() {
        return; // never two jobs at once
    }
    if !app.is_busy() {
        app.start_busy("Working");
    }
    state.job = Some(jobs::spawn(spec, job_context(app, ctx)));
}

fn add_repo_step(app: &mut App, input: String) {
    let ready = if main_repos::looks_like_url(&input) {
        Ok(())
    } else {
        let path = paths::expand_tilde(&input);
        match paths::canonical_clean(&path) {
            Ok(p) => git::repo_info(&p).map(|_| ()),
            Err(e) => Err(WorkError::Invalid(format!("{}: {e}", path.display()))),
        }
    };
    match ready {
        Ok(()) => {
            app.screen = Screen::Input(InputState {
                kind: InputKind::AddRepoPrefix { input },
                title: "Branch prefix".to_string(),
                hint: "Used for task branches, e.g. fdz → fdz-71 · Enter to skip · Esc cancels"
                    .to_string(),
                text: String::new(),
                multiline: false,
                error: None,
            });
        }
        Err(e) => {
            if let Screen::Input(i) = &mut app.screen {
                i.error = Some(e.to_string());
            }
        }
    }
}

fn add_repo_finish(app: &mut App, ctx: &Ctx, input: &str, prefix: &str) {
    let prefix = (!prefix.is_empty()).then_some(prefix);
    let result = if main_repos::looks_like_url(input) {
        main_repos::add_project(&ctx.db, &app.roots, input, None, prefix, None)
    } else {
        crate::repo::register(&ctx.db, &paths::expand_tilde(input), None, prefix, None)
    };
    match result {
        Ok(repo) => {
            app.say(format!(
                "Registered #{} {}{}",
                repo.id,
                repo.name,
                if main_repos::looks_like_url(input) {
                    " (press U or restart to clone it)"
                } else {
                    ""
                }
            ));
            reload(app, ctx);
            if let Some(i) = app.repos.iter().position(|r| r.id == repo.id) {
                app.current = Some(i);
                app.open_dir = None;
                reload_repo_view(app, ctx);
            }
        }
        Err(e) => app.say(e.to_string()),
    }
}

fn save_roots(app: &mut App, ctx: &Ctx, state: &mut State, roots: Roots) {
    if let Err(e) = registry::save_roots(ctx.db.conn(), &roots) {
        if let Screen::Paths(f) = &mut app.screen {
            f.error = Some(e.to_string());
        }
        return;
    }
    if let Err(e) = main_repos::prepare_directories(&roots) {
        if let Screen::Paths(f) = &mut app.screen {
            f.error = Some(e.to_string());
        }
        return;
    }
    app.roots = roots;
    app.screen = Screen::Main;
    app.say("Directories saved.");
    if state.first_run {
        state.first_run = false;
        app.start_busy("Main repositories");
        start_job(JobSpec::Startup, app, ctx, state);
    }
}

fn plan_create(app: &mut App, ctx: &Ctx, state: &mut State, name: String, ids: Vec<i64>) {
    match tw::plan_create(&ctx.db, &app.roots, &name, &ids) {
        Err(e) => {
            // keep the selection screen's context: show the problems and return to the main screen
            app.show_result(
                &format!("Create {name}"),
                false,
                jobs::error_lines(&e),
                None,
            );
        }
        Ok(plan) => {
            let missing = plan.missing_main();
            if missing.is_empty() {
                app.start_busy(&format!("Create {name}"));
                start_job(
                    JobSpec::CreateWorkspace {
                        name,
                        ids,
                        init_missing: false,
                    },
                    app,
                    ctx,
                    state,
                );
            } else {
                let mut lines = vec!["These main repositories do not exist yet:".to_string()];
                lines.extend(
                    missing
                        .iter()
                        .map(|p| format!("• {} → {}", p.repo.name, p.repo.path)),
                );
                lines.push(String::new());
                lines.push(
                    "Continue to initialise (clone) them first, then create the workspace."
                        .to_string(),
                );
                app.screen = Screen::Confirm(ConfirmState {
                    title: format!("Create {name}"),
                    lines,
                    action: ConfirmAction::Job(JobSpec::CreateWorkspace {
                        name,
                        ids,
                        init_missing: true,
                    }),
                });
            }
        }
    }
}

/// Leave the TUI, run an interactive command in the plain terminal, and come back.
fn run_interactive(
    which: Interactive,
    app: &mut App,
    ctx: &Ctx,
    terminal: &mut Term,
) -> Result<()> {
    let dir = app.action_dir();
    restore_terminal();
    let _ = terminal.show_cursor();
    println!();
    let outcome = run_command(which, dir.as_deref(), &ctx.cfg);
    match outcome {
        Ok(0) => ui::ok("Finished."),
        Ok(code) => ui::warn(&format!("Finished with exit code {code}.")),
        Err(WorkError::Cancelled) => ui::warn("Cancelled."),
        Err(e) => ui::error(&e),
    }
    print!("\nPress Enter to return to WORK… ");
    let _ = io::stdout().flush();
    let mut line = String::new();
    let _ = io::stdin().lock().read_line(&mut line);
    // back into the TUI
    *terminal = enter_terminal()?;
    drain_events();
    let _ = terminal.clear();
    reload(app, ctx);
    Ok(())
}

fn run_command(which: Interactive, dir: Option<&Path>, cfg: &Config) -> Result<u8> {
    let mut prompter = StdinPrompter;
    let cwd = match dir {
        Some(d) => d.to_path_buf(),
        None => std::env::current_dir()
            .map_err(crate::errors::io_err("reading the current directory"))?,
    };
    match which {
        Interactive::Ship => ship::run(
            &ShipArgs {
                branch: None,
                message: None,
                yes: false,
            },
            cfg,
            &cwd,
            &mut prompter,
        ),
        Interactive::Rebase => rebase::run(
            &RebaseArgs {
                base: None,
                base_remote: None,
                yes: false,
            },
            cfg,
            &cwd,
            &mut prompter,
            &github::view_current_pr,
        ),
        Interactive::Workspace => workspace::run(
            &WorkspaceArgs {
                parent: None,
                no_reuse: false,
                yes: false,
            },
            cfg,
            &cwd,
            &mut prompter,
            paths::home_dir().as_deref(),
        ),
    }
}

// ───────────────────────────── the loop ─────────────────────────────

/// Handle a message from the running job. Returns `true` when the job has ended.
fn poll_job(app: &mut App, ctx: &Ctx, state: &mut State) -> bool {
    let Some(job) = &state.job else { return false };
    let mut finished: Option<Outcome> = None;
    let mut dirty = false;
    while let Ok(msg) = job.rx.try_recv() {
        dirty = true;
        match msg {
            JobMsg::Line(line) => app.push_busy_line(line),
            JobMsg::Done(outcome) => finished = Some(outcome),
        }
    }
    if let Some(outcome) = finished {
        state.job = None;
        if let Some(note) = &outcome.note {
            app.startup_note = Some(note.clone());
        }
        reload(app, ctx);
        if outcome.ok && outcome.quiet {
            app.screen = Screen::Main;
        } else {
            app.show_result(&outcome.title, outcome.ok, outcome.lines, outcome.report);
        }
        return true;
    }
    dirty
}

/// Run the TUI. `initial` selects a registered repository (by id) to start on.
pub fn run(cfg: &Config, initial: Option<i64>) -> Result<u8> {
    let db = Db::open()?;
    let _ = registry::recover_stale_tasks(db.conn());
    let roots = registry::load_roots(db.conn())?;
    let first_run = !registry::roots_configured(db.conn())?;
    let ctx = Ctx {
        cfg: cfg.clone(),
        db,
    };

    let mut app = App::new(roots.clone());
    reload(&mut app, &ctx);
    if let Some(id) = initial {
        if let Some(i) = app.repos.iter().position(|r| r.id == id) {
            app.current = Some(i);
            reload_repo_view(&mut app, &ctx);
            let branch = app.view.branch.clone();
            let _ = registry::touch_opened(ctx.db.conn(), id, branch.as_deref());
        }
    } else if let Some(repo) = app.repo().cloned() {
        let _ = registry::touch_opened(ctx.db.conn(), repo.id, app.view.branch.as_deref());
    }

    let mut state = State {
        job: None,
        first_run,
    };
    if first_run {
        app.screen = Screen::Paths(PathsForm {
            main_dir: roots.main_dir.to_string_lossy().to_string(),
            working_dir: roots.working_dir.to_string_lossy().to_string(),
            auto_update: roots.auto_update,
            offline: roots.offline,
            field: 0,
            first_run: true,
            error: None,
        });
    }

    install_panic_hook();
    let mut terminal = enter_terminal()?;
    let _guard = TerminalGuard;

    if !first_run {
        // initialise and update the main repositories first (Esc skips the rest); one failing
        // repository never stops the others
        app.start_busy("Main repositories");
        start_job(JobSpec::Startup, &mut app, &ctx, &mut state);
    }

    let mut dirty = true;
    loop {
        if dirty {
            terminal
                .draw(|f| view::render(f, &app))
                .map_err(crate::errors::io_err("drawing the screen"))?;
            dirty = false;
        }
        if poll_job(&mut app, &ctx, &mut state) {
            dirty = true;
        }
        let wait = if app.is_busy() {
            Duration::from_millis(100)
        } else {
            Duration::from_millis(400)
        };
        if event::poll(wait).map_err(crate::errors::io_err("reading the keyboard"))? {
            match event::read().map_err(crate::errors::io_err("reading the keyboard"))? {
                Event::Key(key) if accept_key(&key, &app) => {
                    let effects = app.handle_key(key);
                    dirty = true;
                    for effect in effects {
                        if execute_effect(effect, &mut app, &ctx, &mut state, &mut terminal)? {
                            return Ok(0);
                        }
                    }
                }
                Event::Paste(text) => {
                    app.paste(&text);
                    dirty = true;
                }
                Event::Resize(..) => {
                    let _ = terminal.autoresize();
                    dirty = true;
                }
                _ => {}
            }
        } else if app.is_busy() {
            app.spinner = app.spinner.wrapping_add(1);
            dirty = true;
        }
    }
}

/// Only key presses count (Windows also reports releases). Auto-repeat is accepted for movement and
/// typing but never for the one-shot keys of the screens that act on a single press.
fn accept_key(key: &KeyEvent, app: &App) -> bool {
    match key.kind {
        KeyEventKind::Press => true,
        KeyEventKind::Repeat => {
            use ratatui::crossterm::event::KeyCode;
            let one_shot_screen = matches!(
                app.screen,
                Screen::Main
                    | Screen::Confirm(_)
                    | Screen::Select(_)
                    | Screen::Result(_)
                    | Screen::Busy(_)
            );
            !(one_shot_screen
                && matches!(
                    key.code,
                    KeyCode::Char(_) | KeyCode::Enter | KeyCode::Esc | KeyCode::Tab
                ))
        }
        KeyEventKind::Release => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::{KeyCode, KeyModifiers};

    #[test]
    fn only_presses_and_safe_repeats_are_accepted() {
        let app = App::new(Roots::defaults());
        let mut key = KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE);
        assert!(accept_key(&key, &app));
        key.kind = KeyEventKind::Release;
        assert!(!accept_key(&key, &app));
        key.kind = KeyEventKind::Repeat;
        assert!(!accept_key(&key, &app), "a held 1 must not ship twice");
        let down = KeyEvent {
            code: KeyCode::Down,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Repeat,
            state: key.state,
        };
        assert!(accept_key(&down, &app), "a held arrow keeps scrolling");
    }

    #[test]
    fn the_viewer_shows_text_shortens_long_files_and_refuses_binaries() {
        let tmp = tempfile::tempdir().unwrap();
        let text = tmp.path().join("a.txt");
        std::fs::write(&text, "one\n\ttwo\n").unwrap();
        assert_eq!(read_for_viewer(&text), ["one", "    two"]);
        let long = tmp.path().join("long.txt");
        std::fs::write(&long, "x\n".repeat(2500)).unwrap();
        let lines = read_for_viewer(&long);
        assert_eq!(lines.len(), 2002);
        assert_eq!(lines.last().unwrap(), "… (shortened)");
        let bin = tmp.path().join("b.bin");
        std::fs::write(&bin, [0u8, 159, 146, 150]).unwrap();
        assert_eq!(read_for_viewer(&bin), ["(binary file: not shown)"]);
        assert_eq!(
            read_for_viewer(&tmp.path().join("missing")),
            ["(this file could not be read)"]
        );
        let empty = tmp.path().join("e.txt");
        std::fs::write(&empty, "").unwrap();
        assert_eq!(read_for_viewer(&empty), ["(empty file)"]);
    }

    #[test]
    fn restoring_the_terminal_twice_is_harmless() {
        restore_terminal();
        restore_terminal();
    }
}
