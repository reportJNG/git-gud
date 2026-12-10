//! TUI state and key handling — pure, no terminal and no I/O.
//!
//! Responsibility: everything the TUI *decides*. [`App::handle_key`] turns one key press into a state
//! change and a list of [`Effect`]s (things the event loop must *do*: run a command, start a
//! background job, read a file). Because nothing here touches the terminal, the database or Git,
//! the whole interaction — every shortcut, every screen, the busy-state lockout — is unit-tested by
//! feeding keys (see the tests at the bottom).
//!
//! Screens: `Main` (file tree or workspace tree, selected by [`Mode`]), `Help`, `History` and a
//! `Viewer` for saved Markdown reports and files, the repository `Picker`, `Input` prompts, the task
//! project `Select`ion, `Confirm`ations, the `Paths` form, the `Busy` screen of a running job and the
//! `Result` of a finished one.
//!
//! **No duplicate execution.** Starting a job switches the screen to `Busy` *inside* `handle_key`, in
//! the same call that returns the effect; from then on only Esc / Ctrl+C (cancel) are accepted, so
//! repeated key presses cannot start the action twice. Interactive commands (ship, rebase,
//! workspace) are a single effect that the loop runs while the TUI is suspended, after which queued
//! key presses are discarded.
//!
//! Callers: `tui::mod` (event loop) and `tui::view` (drawing).

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::time::Instant;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::services::git::Status as GitStatus;
use crate::services::registry::{Repository, Roots, Task};
use crate::services::repo_scan::SyncStatus;
use crate::services::task_workspaces::{self as tw, RemovePlan, RenamePlan};
use crate::services::workspace_store::{Status as WsStatus, Workspace};
use crate::tui::tree::FileTree;

/// Which tree fills the left pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The files of the selected repository.
    Files,
    /// The Current / Old task workspaces.
    Workspaces,
}

/// A command that talks to the user line by line and therefore runs with the TUI suspended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interactive {
    Ship,
    Rebase,
    Workspace,
}

/// A background job. The job owns its own database connection and reports through messages.
#[derive(Debug, Clone)]
pub enum JobSpec {
    Agent {
        prompt: String,
    },
    Setup,
    Sync {
        repo_id: i64,
    },
    /// Initialise missing main repositories, then update all of them (startup).
    Startup,
    /// Update the main repositories now.
    UpdateMain,
    CreateWorkspace {
        name: String,
        ids: Vec<i64>,
        init_missing: bool,
    },
    RenameWorkspace(RenamePlan),
    RemoveWorkspace(RemovePlan),
}

/// What the event loop has to do after a key press.
#[derive(Debug, Clone)]
pub enum Effect {
    Quit,
    Interactive(Interactive),
    Job(JobSpec),
    /// Ask the running job to stop.
    CancelJob,
    /// Re-read the repository, trees and lists.
    Reload,
    /// Make repository number `index` (in `App::repos`) the current one.
    SwitchRepo(usize),
    /// First step of adding a repository: a path or a Git URL.
    AddRepo {
        input: String,
    },
    /// Second step: the branch prefix (may be empty).
    AddRepoFinish {
        input: String,
        prefix: String,
    },
    /// Show the contents of a file (from the file tree) in the viewer.
    OpenFile(PathBuf),
    /// Show the saved report of the task at this index of `App::history.tasks`.
    OpenReport(usize),
    /// Show a report by path (from a finished job).
    OpenReportPath(PathBuf),
    /// Reload the history list (the filter changed).
    ReloadHistory,
    SaveRoots(Roots),
    PlanCreate {
        name: String,
        ids: Vec<i64>,
    },
    PlanRename {
        id: i64,
        name: String,
    },
    PlanRemove(i64),
    MoveWorkspace(i64),
    /// Mark a workspace opened and use its repository folder as the file tree root.
    OpenWorkspaceRepo {
        workspace_id: i64,
        path: PathBuf,
    },
}

// ───────────────────────────── screens ─────────────────────────────

/// What an input prompt is asking for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputKind {
    AgentPrompt,
    AddRepo,
    AddRepoPrefix { input: String },
    TaskName,
    Rename { id: i64 },
}

#[derive(Debug, Clone)]
pub struct InputState {
    pub kind: InputKind,
    pub title: String,
    pub hint: String,
    pub text: String,
    pub multiline: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SelectItem {
    pub repo_id: i64,
    pub name: String,
    pub prefix: Option<String>,
    pub checked: bool,
}

#[derive(Debug, Clone)]
pub struct SelectState {
    pub task: String,
    pub number: String,
    pub items: Vec<SelectItem>,
    pub cursor: usize,
    pub error: Option<String>,
}

/// What a confirmation will start.
#[derive(Debug, Clone)]
pub enum ConfirmAction {
    Job(JobSpec),
}

#[derive(Debug, Clone)]
pub struct ConfirmState {
    pub title: String,
    pub lines: Vec<String>,
    pub action: ConfirmAction,
}

#[derive(Debug, Clone)]
pub struct HistoryState {
    pub tasks: Vec<Task>,
    pub cursor: usize,
    /// Only the tasks of the current repository.
    pub only_current: bool,
}

#[derive(Debug, Clone)]
pub struct ViewerState {
    pub title: String,
    pub lines: Vec<String>,
    pub scroll: usize,
    /// Largest useful scroll position; the view updates it while drawing (it knows the wrapping).
    pub max_scroll: std::cell::Cell<usize>,
    /// Esc goes back to the history list instead of the main screen.
    pub from_history: bool,
}

#[derive(Debug, Clone)]
pub struct PathsForm {
    pub main_dir: String,
    pub working_dir: String,
    pub auto_update: bool,
    pub offline: bool,
    /// 0 main, 1 working, 2 auto-update, 3 offline.
    pub field: usize,
    pub first_run: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct BusyState {
    pub title: String,
    pub lines: VecDeque<String>,
    pub started: Instant,
    pub cancelling: bool,
    pub report: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct ResultState {
    pub title: String,
    pub ok: bool,
    pub lines: Vec<String>,
    pub scroll: usize,
    pub report: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub enum Screen {
    Main,
    Help,
    History(HistoryState),
    Viewer(ViewerState),
    Picker { cursor: usize },
    Input(InputState),
    Select(SelectState),
    Confirm(ConfirmState),
    Paths(PathsForm),
    Busy(BusyState),
    Result(ResultState),
}

// ───────────────────────────── data shown on the main screen ─────────────────────────────

/// What is known about the selected repository's Git state.
#[derive(Debug, Clone, Default)]
pub struct RepoView {
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// `(label, path)` for every changed path.
    pub changes: Vec<(String, String)>,
    pub error: Option<String>,
    pub sync: Option<SyncStatus>,
}

impl RepoView {
    /// Build from a parsed `git status`.
    pub fn from_status(st: &GitStatus, sync: Option<SyncStatus>) -> RepoView {
        RepoView {
            branch: st.branch().map(str::to_string),
            upstream: st.upstream.clone(),
            ahead: st.ahead,
            behind: st.behind,
            changes: st
                .entries
                .iter()
                .map(|e| (e.label(), e.path.clone()))
                .collect(),
            error: None,
            sync,
        }
    }
}

/// A row of the workspace tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsRow {
    Header(WsStatus),
    Workspace(usize),
    Repo(usize, usize),
}

/// The whole TUI state.
pub struct App {
    pub screen: Screen,
    pub mode: Mode,
    pub repos: Vec<Repository>,
    pub current: Option<usize>,
    pub view: RepoView,
    pub tree: FileTree,
    pub tasks: Vec<Task>,
    pub workspaces: Vec<Workspace>,
    pub collapsed: HashSet<&'static str>,
    pub expanded_ws: HashSet<i64>,
    pub ws_cursor: usize,
    pub history: HistoryState,
    pub roots: Roots,
    /// One-line message under the header (cleared by the next key).
    pub notice: Option<String>,
    /// Update results of the last startup/manual update, shown in the header area.
    pub startup_note: Option<String>,
    pub spinner: usize,
    /// A workspace worktree opened with Enter: it replaces the repository folder as the tree root
    /// until another repository is selected.
    pub open_dir: Option<PathBuf>,
}

impl App {
    /// An empty app on the main screen.
    pub fn new(roots: Roots) -> App {
        App {
            screen: Screen::Main,
            mode: Mode::Files,
            repos: Vec::new(),
            current: None,
            view: RepoView::default(),
            tree: FileTree::default(),
            tasks: Vec::new(),
            workspaces: Vec::new(),
            collapsed: HashSet::new(),
            expanded_ws: HashSet::new(),
            ws_cursor: 0,
            history: HistoryState {
                tasks: Vec::new(),
                cursor: 0,
                only_current: false,
            },
            roots,
            notice: None,
            startup_note: None,
            spinner: 0,
            open_dir: None,
        }
    }

    /// The repository selected as the current one.
    pub fn repo(&self) -> Option<&Repository> {
        self.current.and_then(|i| self.repos.get(i))
    }

    /// Whether a job is running (the busy screen is showing).
    pub fn is_busy(&self) -> bool {
        matches!(self.screen, Screen::Busy(_))
    }

    /// The rows of the workspace tree, in display order.
    pub fn ws_rows(&self) -> Vec<WsRow> {
        let mut rows = Vec::new();
        for status in [WsStatus::Current, WsStatus::Old] {
            rows.push(WsRow::Header(status));
            if self.collapsed.contains(status.as_str()) {
                continue;
            }
            for (i, ws) in self
                .workspaces
                .iter()
                .enumerate()
                .filter(|(_, w)| w.status == status)
            {
                rows.push(WsRow::Workspace(i));
                if self.expanded_ws.contains(&ws.id) {
                    rows.extend((0..ws.repos.len()).map(|r| WsRow::Repo(i, r)));
                }
            }
        }
        rows
    }

    /// `(current, old)` workspace counts, calculated from the list.
    pub fn ws_counts(&self) -> (usize, usize) {
        let current = self
            .workspaces
            .iter()
            .filter(|w| w.status == WsStatus::Current)
            .count();
        (current, self.workspaces.len() - current)
    }

    /// The workspace under the workspace cursor (a workspace row or one of its repository rows).
    pub fn selected_workspace(&self) -> Option<&Workspace> {
        match self.ws_rows().get(self.ws_cursor)? {
            WsRow::Workspace(i) | WsRow::Repo(i, _) => self.workspaces.get(*i),
            WsRow::Header(_) => None,
        }
    }

    /// The folder commands run in: the selected worktree in the workspace tree, otherwise the
    /// current repository.
    pub fn action_dir(&self) -> Option<PathBuf> {
        if self.mode == Mode::Workspaces {
            if let Some(WsRow::Repo(w, r)) = self.ws_rows().get(self.ws_cursor) {
                return self
                    .workspaces
                    .get(*w)
                    .and_then(|ws| ws.repos.get(*r))
                    .map(|r| PathBuf::from(&r.path));
            }
        }
        self.root_dir()
    }

    /// The folder the file tree shows: an opened worktree, else the current repository.
    pub fn root_dir(&self) -> Option<PathBuf> {
        self.open_dir
            .clone()
            .or_else(|| self.repo().map(|r| PathBuf::from(&r.path)))
    }

    /// Show a message under the header.
    pub fn say(&mut self, text: impl Into<String>) {
        self.notice = Some(text.into());
    }

    /// Show a finished job or a plan result.
    pub fn show_result(
        &mut self,
        title: &str,
        ok: bool,
        lines: Vec<String>,
        report: Option<PathBuf>,
    ) {
        self.screen = Screen::Result(ResultState {
            title: title.to_string(),
            ok,
            lines,
            scroll: 0,
            report,
        });
    }

    /// Open the busy screen for a job.
    pub fn start_busy(&mut self, title: &str) {
        self.screen = Screen::Busy(BusyState {
            title: title.to_string(),
            lines: VecDeque::new(),
            started: Instant::now(),
            cancelling: false,
            report: None,
        });
    }

    /// Append a progress line to the busy screen (keeps the last 200).
    pub fn push_busy_line(&mut self, line: String) {
        if let Screen::Busy(b) = &mut self.screen {
            if b.lines.len() >= 200 {
                b.lines.pop_front();
            }
            b.lines.push_back(line);
        }
    }

    /// Paste text into the active input (newlines only where a prompt is multi-line).
    pub fn paste(&mut self, text: &str) {
        if let Screen::Input(input) = &mut self.screen {
            let clean: String = text.replace("\r\n", "\n").replace('\r', "\n");
            if input.multiline {
                input.text.push_str(&clean);
            } else {
                input.text.push_str(&clean.replace('\n', " "));
            }
        } else if let Screen::Paths(form) = &mut self.screen {
            let clean = text.replace(['\r', '\n'], "");
            match form.field {
                0 => form.main_dir.push_str(&clean),
                1 => form.working_dir.push_str(&clean),
                _ => {}
            }
        }
    }

    // ───────────────────────────── key handling ─────────────────────────────

    /// Handle one key press. Returns the effects to run, in order.
    pub fn handle_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let ctrl_c =
            key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL);
        self.notice = None;
        match &self.screen {
            Screen::Busy(_) => self.key_busy(key, ctrl_c),
            Screen::Main => self.key_main(key, ctrl_c),
            Screen::Help => {
                if matches!(
                    key.code,
                    KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q' | '?')
                ) || ctrl_c
                {
                    self.screen = Screen::Main;
                }
                Vec::new()
            }
            Screen::History(_) => self.key_history(key, ctrl_c),
            Screen::Viewer(_) => self.key_viewer(key, ctrl_c),
            Screen::Picker { .. } => self.key_picker(key, ctrl_c),
            Screen::Input(_) => self.key_input(key, ctrl_c),
            Screen::Select(_) => self.key_select(key, ctrl_c),
            Screen::Confirm(_) => self.key_confirm(key, ctrl_c),
            Screen::Paths(_) => self.key_paths(key, ctrl_c),
            Screen::Result(_) => self.key_result(key, ctrl_c),
        }
    }

    fn key_busy(&mut self, key: KeyEvent, ctrl_c: bool) -> Vec<Effect> {
        // Everything except cancel is ignored: no key can start a second action.
        if key.code == KeyCode::Esc || ctrl_c {
            if let Screen::Busy(b) = &mut self.screen {
                if !b.cancelling {
                    b.cancelling = true;
                    return vec![Effect::CancelJob];
                }
            }
        }
        Vec::new()
    }

    fn key_main(&mut self, key: KeyEvent, ctrl_c: bool) -> Vec<Effect> {
        if ctrl_c {
            return vec![Effect::Quit];
        }
        // movement and Enter work in both modes
        match key.code {
            KeyCode::Up => {
                self.move_cursor(-1);
                return Vec::new();
            }
            KeyCode::Down => {
                self.move_cursor(1);
                return Vec::new();
            }
            KeyCode::PageUp => {
                self.move_cursor(-10);
                return Vec::new();
            }
            KeyCode::PageDown => {
                self.move_cursor(10);
                return Vec::new();
            }
            KeyCode::Home => {
                self.jump(false);
                return Vec::new();
            }
            KeyCode::End => {
                self.jump(true);
                return Vec::new();
            }
            KeyCode::Left => {
                if self.mode == Mode::Files {
                    self.tree.collapse_or_parent();
                } else {
                    self.collapse_ws_row();
                }
                return Vec::new();
            }
            KeyCode::Right | KeyCode::Enter => return self.activate(),
            KeyCode::Esc => return Vec::new(),
            KeyCode::Tab => {
                if self.repos.is_empty() {
                    self.say("No repositories are registered yet. Press A to add one.");
                } else {
                    self.screen = Screen::Picker {
                        cursor: self.current.unwrap_or(0),
                    };
                }
                return Vec::new();
            }
            _ => {}
        }
        let KeyCode::Char(c) = key.code else {
            return Vec::new();
        };
        if key.modifiers.contains(KeyModifiers::CONTROL)
            || key.modifiers.contains(KeyModifiers::ALT)
        {
            return Vec::new();
        }
        match c.to_ascii_lowercase() {
            'q' => vec![Effect::Quit],
            '?' => {
                self.screen = Screen::Help;
                Vec::new()
            }
            '1' => self.interactive(Interactive::Ship),
            '3' => self.interactive(Interactive::Rebase),
            '4' => self.interactive(Interactive::Workspace),
            '2' => {
                if self.repo().is_none() {
                    self.say("Register a repository first (press A).");
                } else {
                    self.screen = Screen::Input(InputState {
                        kind: InputKind::AgentPrompt,
                        title: format!(
                            "Claude task for {}",
                            self.repo().map(|r| r.name.as_str()).unwrap_or("")
                        ),
                        hint: "Enter sends · Ctrl+O new line · Esc cancels".to_string(),
                        text: String::new(),
                        multiline: true,
                        error: None,
                    });
                }
                Vec::new()
            }
            '5' => {
                if self.repos.is_empty() {
                    self.say("No repositories are registered yet. Press A to add one.");
                    return Vec::new();
                }
                self.screen = Screen::Confirm(ConfirmState {
                    title: "Claude Project Setup".to_string(),
                    lines: vec![
                        format!("Claude will prepare all {} registered repositories, one after another:", self.repos.len()),
                        "• missing repositories are cloned from their registered remote".to_string(),
                        "• dependencies are installed only when safe (never system-wide)".to_string(),
                        "• relevant checks are run; .work/environment.md is written".to_string(),
                        "• nothing is committed or pushed; .env files and databases are never overwritten".to_string(),
                    ],
                    action: ConfirmAction::Job(JobSpec::Setup),
                });
                Vec::new()
            }
            '6' => {
                let Some(repo) = self.repo() else {
                    self.say("Register a repository first (press A).");
                    return Vec::new();
                };
                match self.view.sync {
                    Some(SyncStatus::NeedsSync) => {
                        let id = repo.id;
                        self.screen = Screen::Confirm(ConfirmState {
                            title: "Synchronise dependencies".to_string(),
                            lines: vec![
                                "The manifests or lockfiles changed since the environment was prepared.".to_string(),
                                "Claude will run only the project's own lockfile-respecting install step,".to_string(),
                                "never commit or push, and never touch .env files.".to_string(),
                            ],
                            action: ConfirmAction::Job(JobSpec::Sync { repo_id: id }),
                        });
                    }
                    Some(SyncStatus::NeverPrepared) => {
                        self.say("Not prepared yet: press 5 for Claude Project Setup.")
                    }
                    Some(SyncStatus::NoDependencies) => {
                        self.say("No dependency manifests found; nothing to synchronise.")
                    }
                    _ => self.say("Dependencies are up to date."),
                }
                Vec::new()
            }
            'h' => {
                self.history.cursor = 0;
                self.screen = Screen::History(self.history.clone());
                vec![Effect::ReloadHistory]
            }
            'a' => {
                self.screen = Screen::Input(InputState {
                    kind: InputKind::AddRepo,
                    title: "Add repository".to_string(),
                    hint: "A local path or a Git URL · Enter continues · Esc cancels".to_string(),
                    text: String::new(),
                    multiline: false,
                    error: None,
                });
                Vec::new()
            }
            'n' => {
                if self.repos.is_empty() {
                    self.say("Register your projects first (press A).");
                } else {
                    self.screen = Screen::Input(InputState {
                        kind: InputKind::TaskName,
                        title: "CREATE NEW TASK".to_string(),
                        hint: "Task name, for example fdz-71 · Enter continues · Esc cancels"
                            .to_string(),
                        text: String::new(),
                        multiline: false,
                        error: None,
                    });
                }
                Vec::new()
            }
            'w' => {
                self.mode = if self.mode == Mode::Files {
                    Mode::Workspaces
                } else {
                    Mode::Files
                };
                Vec::new()
            }
            'p' => {
                self.screen = Screen::Paths(PathsForm {
                    main_dir: self.roots.main_dir.to_string_lossy().to_string(),
                    working_dir: self.roots.working_dir.to_string_lossy().to_string(),
                    auto_update: self.roots.auto_update,
                    offline: self.roots.offline,
                    field: 0,
                    first_run: false,
                    error: None,
                });
                Vec::new()
            }
            'u' => {
                self.start_busy("Updating main repositories");
                vec![Effect::Job(JobSpec::UpdateMain)]
            }
            'r' if self.mode == Mode::Files => vec![Effect::Reload],
            'r' => self.ws_rename(),
            'm' if self.mode == Mode::Workspaces => match self.selected_workspace() {
                Some(ws) => vec![Effect::MoveWorkspace(ws.id)],
                None => {
                    self.say("Select a workspace first.");
                    Vec::new()
                }
            },
            'd' if self.mode == Mode::Workspaces => match self.selected_workspace() {
                Some(ws) => vec![Effect::PlanRemove(ws.id)],
                None => {
                    self.say("Select a workspace first.");
                    Vec::new()
                }
            },
            _ => Vec::new(),
        }
    }

    fn interactive(&mut self, which: Interactive) -> Vec<Effect> {
        if self.action_dir().is_none() {
            // `work workspace` does not need a repository
            if which != Interactive::Workspace {
                self.say("Register a repository first (press A).");
                return Vec::new();
            }
        }
        vec![Effect::Interactive(which)]
    }

    fn ws_rename(&mut self) -> Vec<Effect> {
        let Some(ws) = self.selected_workspace() else {
            self.say("Select a workspace first.");
            return Vec::new();
        };
        let (id, name) = (ws.id, ws.name.clone());
        self.screen = Screen::Input(InputState {
            kind: InputKind::Rename { id },
            title: format!("Rename {name}"),
            hint: "New task name · Enter previews the changes · Esc cancels".to_string(),
            text: name,
            multiline: false,
            error: None,
        });
        Vec::new()
    }

    fn move_cursor(&mut self, delta: isize) {
        match self.mode {
            Mode::Files => self.tree.move_by(delta),
            Mode::Workspaces => {
                let last = self.ws_rows().len() as isize - 1;
                self.ws_cursor = (self.ws_cursor as isize + delta).clamp(0, last.max(0)) as usize;
            }
        }
    }

    fn jump(&mut self, to_end: bool) {
        match self.mode {
            Mode::Files => self.tree.jump(to_end),
            Mode::Workspaces => {
                self.ws_cursor = if to_end {
                    self.ws_rows().len().saturating_sub(1)
                } else {
                    0
                }
            }
        }
    }

    fn collapse_ws_row(&mut self) {
        match self.ws_rows().get(self.ws_cursor).cloned() {
            Some(WsRow::Header(s)) => {
                self.collapsed.insert(s.as_str());
            }
            Some(WsRow::Workspace(i)) => {
                if let Some(ws) = self.workspaces.get(i) {
                    self.expanded_ws.remove(&ws.id);
                }
            }
            Some(WsRow::Repo(i, _)) => {
                if let Some(ws) = self.workspaces.get(i) {
                    self.expanded_ws.remove(&ws.id);
                }
                let rows = self.ws_rows();
                if let Some(p) = rows.iter().position(|r| *r == WsRow::Workspace(i)) {
                    self.ws_cursor = p;
                }
            }
            None => {}
        }
    }

    /// Enter / Right on the selected row.
    fn activate(&mut self) -> Vec<Effect> {
        if self.mode == Mode::Files {
            let Some(node) = self.tree.current().cloned() else {
                return Vec::new();
            };
            if node.filler {
                return Vec::new();
            }
            if node.is_dir {
                self.tree.toggle();
                return Vec::new();
            }
            return vec![Effect::OpenFile(node.path)];
        }
        match self.ws_rows().get(self.ws_cursor).cloned() {
            Some(WsRow::Header(s)) => {
                if !self.collapsed.remove(s.as_str()) {
                    self.collapsed.insert(s.as_str());
                }
                Vec::new()
            }
            Some(WsRow::Workspace(i)) => {
                if let Some(ws) = self.workspaces.get(i) {
                    if !self.expanded_ws.remove(&ws.id) {
                        self.expanded_ws.insert(ws.id);
                    }
                }
                Vec::new()
            }
            Some(WsRow::Repo(w, r)) => match self
                .workspaces
                .get(w)
                .and_then(|ws| ws.repos.get(r).map(|rr| (ws.id, rr.path.clone())))
            {
                Some((workspace_id, path)) => vec![Effect::OpenWorkspaceRepo {
                    workspace_id,
                    path: PathBuf::from(path),
                }],
                None => Vec::new(),
            },
            None => Vec::new(),
        }
    }

    fn key_picker(&mut self, key: KeyEvent, ctrl_c: bool) -> Vec<Effect> {
        let len = self.repos.len();
        let Screen::Picker { cursor } = &mut self.screen else {
            return Vec::new();
        };
        match key.code {
            KeyCode::Up => *cursor = cursor.saturating_sub(1),
            KeyCode::Down => *cursor = (*cursor + 1).min(len.saturating_sub(1)),
            KeyCode::Enter => {
                let index = *cursor;
                self.screen = Screen::Main;
                return vec![Effect::SwitchRepo(index)];
            }
            KeyCode::Tab => *cursor = (*cursor + 1) % len.max(1),
            KeyCode::Esc | KeyCode::Char('q') => self.screen = Screen::Main,
            _ if ctrl_c => self.screen = Screen::Main,
            _ => {}
        }
        Vec::new()
    }

    fn key_history(&mut self, key: KeyEvent, ctrl_c: bool) -> Vec<Effect> {
        let Screen::History(h) = &mut self.screen else {
            return Vec::new();
        };
        match key.code {
            KeyCode::Up => h.cursor = h.cursor.saturating_sub(1),
            KeyCode::Down => h.cursor = (h.cursor + 1).min(h.tasks.len().saturating_sub(1)),
            KeyCode::PageUp => h.cursor = h.cursor.saturating_sub(10),
            KeyCode::PageDown => h.cursor = (h.cursor + 10).min(h.tasks.len().saturating_sub(1)),
            KeyCode::Home => h.cursor = 0,
            KeyCode::End => h.cursor = h.tasks.len().saturating_sub(1),
            KeyCode::Tab => {
                h.only_current = !h.only_current;
                self.history.only_current = h.only_current;
                return vec![Effect::ReloadHistory];
            }
            KeyCode::Enter => {
                if h.tasks.is_empty() {
                    return Vec::new();
                }
                return vec![Effect::OpenReport(h.cursor)];
            }
            KeyCode::Esc | KeyCode::Char('q') => self.screen = Screen::Main,
            _ if ctrl_c => self.screen = Screen::Main,
            _ => {}
        }
        Vec::new()
    }

    fn key_viewer(&mut self, key: KeyEvent, ctrl_c: bool) -> Vec<Effect> {
        let Screen::Viewer(v) = &mut self.screen else {
            return Vec::new();
        };
        let last = v.max_scroll.get();
        match key.code {
            KeyCode::Up => v.scroll = v.scroll.saturating_sub(1),
            KeyCode::Down => v.scroll = (v.scroll + 1).min(last),
            KeyCode::PageUp => v.scroll = v.scroll.saturating_sub(20),
            KeyCode::PageDown => v.scroll = (v.scroll + 20).min(last),
            KeyCode::Home => v.scroll = 0,
            KeyCode::End => v.scroll = last,
            KeyCode::Esc | KeyCode::Char('q') => {
                let back = v.from_history;
                self.screen = if back {
                    Screen::History(self.history.clone())
                } else {
                    Screen::Main
                };
            }
            _ if ctrl_c => self.screen = Screen::Main,
            _ => {}
        }
        Vec::new()
    }

    fn key_result(&mut self, key: KeyEvent, ctrl_c: bool) -> Vec<Effect> {
        let Screen::Result(r) = &mut self.screen else {
            return Vec::new();
        };
        let last = r.lines.len().saturating_sub(1);
        match key.code {
            KeyCode::Up => r.scroll = r.scroll.saturating_sub(1),
            KeyCode::Down => r.scroll = (r.scroll + 1).min(last),
            KeyCode::PageUp => r.scroll = r.scroll.saturating_sub(10),
            KeyCode::PageDown => r.scroll = (r.scroll + 10).min(last),
            KeyCode::Char('o' | 'O') => {
                if let Some(path) = r.report.clone() {
                    return vec![Effect::OpenReportPath(path)];
                }
            }
            KeyCode::Enter | KeyCode::Esc | KeyCode::Char('q') => {
                self.screen = Screen::Main;
                return vec![Effect::Reload];
            }
            _ if ctrl_c => {
                self.screen = Screen::Main;
                return vec![Effect::Reload];
            }
            _ => {}
        }
        Vec::new()
    }

    fn key_confirm(&mut self, key: KeyEvent, ctrl_c: bool) -> Vec<Effect> {
        let Screen::Confirm(c) = &self.screen else {
            return Vec::new();
        };
        match key.code {
            KeyCode::Enter | KeyCode::Char('y' | 'Y') => {
                let ConfirmAction::Job(spec) = c.action.clone();
                let title = c.title.clone();
                self.start_busy(&title);
                vec![Effect::Job(spec)]
            }
            KeyCode::Esc | KeyCode::Char('n' | 'N' | 'q') => {
                self.screen = Screen::Main;
                Vec::new()
            }
            _ if ctrl_c => {
                self.screen = Screen::Main;
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn key_input(&mut self, key: KeyEvent, ctrl_c: bool) -> Vec<Effect> {
        if ctrl_c {
            self.screen = Screen::Main;
            return Vec::new();
        }
        let Screen::Input(input) = &mut self.screen else {
            return Vec::new();
        };
        input.error = None;
        match key.code {
            KeyCode::Esc => {
                self.screen = Screen::Main;
                Vec::new()
            }
            KeyCode::Backspace => {
                input.text.pop();
                Vec::new()
            }
            KeyCode::Char('o')
                if key.modifiers.contains(KeyModifiers::CONTROL) && input.multiline =>
            {
                input.text.push('\n');
                Vec::new()
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                input.text.push(c);
                Vec::new()
            }
            KeyCode::Enter => self.submit_input(),
            _ => Vec::new(),
        }
    }

    fn submit_input(&mut self) -> Vec<Effect> {
        let Screen::Input(input) = &mut self.screen else {
            return Vec::new();
        };
        let text = input.text.clone();
        let optional = matches!(input.kind, InputKind::AddRepoPrefix { .. });
        if text.trim().is_empty() && !optional {
            input.error = Some("Type something first.".to_string());
            return Vec::new();
        }
        match input.kind.clone() {
            InputKind::AgentPrompt => {
                self.start_busy("Claude task");
                vec![Effect::Job(JobSpec::Agent { prompt: text })]
            }
            InputKind::AddRepo => vec![Effect::AddRepo {
                input: text.trim().to_string(),
            }],
            InputKind::AddRepoPrefix { input: path } => {
                self.screen = Screen::Main;
                vec![Effect::AddRepoFinish {
                    input: path,
                    prefix: text.trim().to_string(),
                }]
            }
            InputKind::TaskName => match tw::parse_task_name(&text) {
                Err(e) => {
                    input.error = Some(e.to_string());
                    Vec::new()
                }
                Ok(task) => {
                    let items = self
                        .repos
                        .iter()
                        .map(|r| SelectItem {
                            repo_id: r.id,
                            name: r.name.clone(),
                            prefix: r.branch_prefix.clone(),
                            checked: false,
                        })
                        .collect();
                    self.screen = Screen::Select(SelectState {
                        task: task.name,
                        number: task.number,
                        items,
                        cursor: 0,
                        error: None,
                    });
                    Vec::new()
                }
            },
            InputKind::Rename { id } => {
                self.screen = Screen::Main;
                vec![Effect::PlanRename {
                    id,
                    name: text.trim().to_string(),
                }]
            }
        }
    }

    fn key_select(&mut self, key: KeyEvent, ctrl_c: bool) -> Vec<Effect> {
        let Screen::Select(s) = &mut self.screen else {
            return Vec::new();
        };
        s.error = None;
        match key.code {
            KeyCode::Up => s.cursor = s.cursor.saturating_sub(1),
            KeyCode::Down => s.cursor = (s.cursor + 1).min(s.items.len().saturating_sub(1)),
            KeyCode::Char(' ') => {
                if let Some(item) = s.items.get_mut(s.cursor) {
                    item.checked = !item.checked;
                }
            }
            KeyCode::Char('a' | 'A') => {
                let all = s.items.iter().all(|i| i.checked);
                s.items.iter_mut().for_each(|i| i.checked = !all);
            }
            KeyCode::Enter => {
                let ids: Vec<i64> = s
                    .items
                    .iter()
                    .filter(|i| i.checked)
                    .map(|i| i.repo_id)
                    .collect();
                if ids.is_empty() {
                    s.error = Some("Select at least one project (Space).".to_string());
                    return Vec::new();
                }
                return vec![Effect::PlanCreate {
                    name: s.task.clone(),
                    ids,
                }];
            }
            KeyCode::Esc => self.screen = Screen::Main,
            _ if ctrl_c => self.screen = Screen::Main,
            _ => {}
        }
        Vec::new()
    }

    fn key_paths(&mut self, key: KeyEvent, ctrl_c: bool) -> Vec<Effect> {
        let Screen::Paths(f) = &mut self.screen else {
            return Vec::new();
        };
        f.error = None;
        match key.code {
            KeyCode::Up => f.field = f.field.saturating_sub(1),
            KeyCode::Down | KeyCode::Tab => f.field = (f.field + 1).min(3),
            KeyCode::Backspace => match f.field {
                0 => {
                    f.main_dir.pop();
                }
                1 => {
                    f.working_dir.pop();
                }
                _ => {}
            },
            KeyCode::Char(' ') if f.field >= 2 => {
                if f.field == 2 {
                    f.auto_update = !f.auto_update;
                } else {
                    f.offline = !f.offline;
                }
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => match f.field {
                0 => f.main_dir.push(c),
                1 => f.working_dir.push(c),
                _ => {}
            },
            KeyCode::Enter => {
                let roots = Roots {
                    main_dir: PathBuf::from(f.main_dir.trim()),
                    working_dir: PathBuf::from(f.working_dir.trim()),
                    auto_update: f.auto_update,
                    offline: f.offline,
                };
                return vec![Effect::SaveRoots(roots)];
            }
            KeyCode::Esc => self.screen = Screen::Main,
            _ if ctrl_c => self.screen = Screen::Main,
            _ => {}
        }
        Vec::new()
    }
}

// ───────────────────────────── the shortcut table ─────────────────────────────

/// One shortcut: the key as shown, what it does (long form for help, short form for the legend), and
/// where it applies.
pub struct Shortcut {
    pub key: &'static str,
    pub what: &'static str,
    pub short: &'static str,
    /// Only in the workspace tree (`W`).
    pub workspaces_only: bool,
}

/// Every shortcut of the main screen. The legend, the help screen and the tests all read this.
pub const SHORTCUTS: &[Shortcut] = &[
    Shortcut {
        key: "↑/↓",
        what: "Navigate",
        short: "↑↓ move",
        workspaces_only: false,
    },
    Shortcut {
        key: "Enter",
        what: "Open / expand",
        short: "Enter open",
        workspaces_only: false,
    },
    Shortcut {
        key: "Tab",
        what: "Switch repository",
        short: "Tab repo",
        workspaces_only: false,
    },
    Shortcut {
        key: "1",
        what: "Ship",
        short: "1 ship",
        workspaces_only: false,
    },
    Shortcut {
        key: "2",
        what: "Claude agent",
        short: "2 claude",
        workspaces_only: false,
    },
    Shortcut {
        key: "3",
        what: "Rebase",
        short: "3 rebase",
        workspaces_only: false,
    },
    Shortcut {
        key: "4",
        what: "Workspace (clone branches)",
        short: "4 workspace",
        workspaces_only: false,
    },
    Shortcut {
        key: "5",
        what: "Claude Project Setup",
        short: "5 setup",
        workspaces_only: false,
    },
    Shortcut {
        key: "6",
        what: "Sync dependencies",
        short: "6 sync",
        workspaces_only: false,
    },
    Shortcut {
        key: "N",
        what: "New task workspace",
        short: "N new task",
        workspaces_only: false,
    },
    Shortcut {
        key: "W",
        what: "Files ⇄ Workspaces",
        short: "W files/workspaces",
        workspaces_only: false,
    },
    Shortcut {
        key: "R",
        what: "Rename (workspaces) / refresh (files)",
        short: "R rename/refresh",
        workspaces_only: false,
    },
    Shortcut {
        key: "M",
        what: "Move Current ⇄ Old",
        short: "M move current/old",
        workspaces_only: true,
    },
    Shortcut {
        key: "D",
        what: "Remove workspace",
        short: "D remove",
        workspaces_only: true,
    },
    Shortcut {
        key: "U",
        what: "Update main repositories",
        short: "U update",
        workspaces_only: false,
    },
    Shortcut {
        key: "P",
        what: "Directories & update settings",
        short: "P paths",
        workspaces_only: false,
    },
    Shortcut {
        key: "H",
        what: "History",
        short: "H history",
        workspaces_only: false,
    },
    Shortcut {
        key: "A",
        what: "Add repository",
        short: "A add",
        workspaces_only: false,
    },
    Shortcut {
        key: "?",
        what: "Help",
        short: "? help",
        workspaces_only: false,
    },
    Shortcut {
        key: "Esc",
        what: "Back / cancel",
        short: "Esc back",
        workspaces_only: false,
    },
    Shortcut {
        key: "Q",
        what: "Quit",
        short: "Q quit",
        workspaces_only: false,
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::workspace_store::WorkspaceRepo;

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn code(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn repo(id: i64, name: &str, prefix: Option<&str>) -> Repository {
        Repository {
            id,
            name: name.to_string(),
            path: format!("/work/{name}"),
            remote_url: None,
            default_branch: Some("main".into()),
            last_branch: None,
            registered_at: "t".into(),
            last_opened_at: None,
            last_setup_status: None,
            last_setup_at: None,
            deps_fingerprint: None,
            project_type: None,
            branch_prefix: prefix.map(str::to_string),
        }
    }

    fn ws(id: i64, name: &str, status: WsStatus, repos: usize) -> Workspace {
        Workspace {
            id,
            name: name.to_string(),
            path: format!("/w/{name}"),
            status,
            created_at: "t".into(),
            last_opened_at: None,
            repos: (0..repos)
                .map(|i| WorkspaceRepo {
                    id: id * 10 + i as i64,
                    workspace_id: id,
                    repository_id: Some(i as i64 + 1),
                    project_name: format!("p{i}"),
                    dir_name: format!("p{i}"),
                    path: format!("/w/{name}/p{i}"),
                    branch: format!("b-{id}"),
                    created_at: "t".into(),
                })
                .collect(),
        }
    }

    fn app() -> App {
        let mut a = App::new(Roots::defaults());
        a.repos = vec![
            repo(1, "fantasy-api", Some("fdz")),
            repo(2, "fantasy-web-app", Some("fdz")),
            repo(3, "narqa-app", Some("nrq")),
        ];
        a.current = Some(0);
        a
    }

    fn effects_debug(e: &[Effect]) -> String {
        format!("{e:?}")
    }

    #[test]
    fn q_quits_and_esc_never_does() {
        let mut a = app();
        assert!(a.handle_key(code(KeyCode::Esc)).is_empty());
        assert!(matches!(a.handle_key(key('q'))[..], [Effect::Quit]));
        assert!(matches!(a.handle_key(key('Q'))[..], [Effect::Quit]));
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(matches!(a.handle_key(ctrl_c)[..], [Effect::Quit]));
    }

    #[test]
    fn number_keys_start_the_existing_commands() {
        let mut a = app();
        assert!(matches!(
            a.handle_key(key('1'))[..],
            [Effect::Interactive(Interactive::Ship)]
        ));
        assert!(matches!(
            a.handle_key(key('3'))[..],
            [Effect::Interactive(Interactive::Rebase)]
        ));
        assert!(matches!(
            a.handle_key(key('4'))[..],
            [Effect::Interactive(Interactive::Workspace)]
        ));
        a.repos.clear();
        a.current = None;
        assert!(a.handle_key(key('1')).is_empty(), "ship needs a repository");
        assert!(a
            .notice
            .as_deref()
            .unwrap()
            .contains("Register a repository"));
        assert!(
            matches!(
                a.handle_key(key('4'))[..],
                [Effect::Interactive(Interactive::Workspace)]
            ),
            "workspace needs none"
        );
    }

    #[test]
    fn the_agent_prompt_is_typed_then_sent_as_one_job_and_the_screen_locks() {
        let mut a = app();
        assert!(a.handle_key(key('2')).is_empty());
        assert!(matches!(a.screen, Screen::Input(_)));
        for c in "fix the q bug".chars() {
            assert!(
                a.handle_key(key(c)).is_empty(),
                "letters like q and h are text here, not shortcuts"
            );
        }
        a.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        for c in "second line".chars() {
            a.handle_key(key(c));
        }
        let effects = a.handle_key(code(KeyCode::Enter));
        match &effects[..] {
            [Effect::Job(JobSpec::Agent { prompt })] => {
                assert_eq!(prompt, "fix the q bug\nsecond line")
            }
            other => panic!("{other:?}"),
        }
        assert!(a.is_busy());
    }

    #[test]
    fn while_a_job_runs_no_key_can_start_anything_else() {
        let mut a = app();
        a.handle_key(key('2'));
        a.handle_key(key('x'));
        a.handle_key(code(KeyCode::Enter));
        assert!(a.is_busy());
        for c in ['1', '2', '3', '4', '5', '6', 'n', 'u', 'a', 'h', 'q'] {
            assert!(
                a.handle_key(key(c)).is_empty(),
                "{c} must be ignored while busy"
            );
        }
        assert!(a.handle_key(code(KeyCode::Enter)).is_empty());
        assert!(a.is_busy());
        // Esc cancels exactly once
        assert!(matches!(
            a.handle_key(code(KeyCode::Esc))[..],
            [Effect::CancelJob]
        ));
        assert!(
            a.handle_key(code(KeyCode::Esc)).is_empty(),
            "a second Esc does not cancel twice"
        );
    }

    #[test]
    fn setup_asks_first_and_starts_one_job_on_yes() {
        let mut a = app();
        assert!(a.handle_key(key('5')).is_empty());
        let Screen::Confirm(c) = &a.screen else {
            panic!()
        };
        assert!(c.lines.iter().any(|l| l.contains("never overwritten")));
        assert!(a.handle_key(key('n')).is_empty());
        assert!(matches!(a.screen, Screen::Main));
        a.handle_key(key('5'));
        assert!(matches!(
            a.handle_key(key('y'))[..],
            [Effect::Job(JobSpec::Setup)]
        ));
        assert!(a.is_busy());
    }

    #[test]
    fn sync_is_offered_only_when_dependencies_changed() {
        let mut a = app();
        a.view.sync = Some(SyncStatus::UpToDate);
        assert!(a.handle_key(key('6')).is_empty());
        assert!(a.notice.as_deref().unwrap().contains("up to date"));
        a.view.sync = Some(SyncStatus::NeverPrepared);
        a.handle_key(key('6'));
        assert!(a.notice.as_deref().unwrap().contains("press 5"));
        a.view.sync = Some(SyncStatus::NeedsSync);
        a.handle_key(key('6'));
        assert!(matches!(a.screen, Screen::Confirm(_)));
        assert!(matches!(
            a.handle_key(code(KeyCode::Enter))[..],
            [Effect::Job(JobSpec::Sync { repo_id: 1 })]
        ));
    }

    #[test]
    fn tab_switches_repository_through_a_picker() {
        let mut a = app();
        a.handle_key(code(KeyCode::Tab));
        assert!(matches!(a.screen, Screen::Picker { cursor: 0 }));
        a.handle_key(code(KeyCode::Down));
        a.handle_key(code(KeyCode::Down));
        a.handle_key(code(KeyCode::Down));
        let effects = a.handle_key(code(KeyCode::Enter));
        assert!(matches!(effects[..], [Effect::SwitchRepo(2)]));
        assert!(matches!(a.screen, Screen::Main));
        a.handle_key(code(KeyCode::Tab));
        a.handle_key(code(KeyCode::Esc));
        assert!(matches!(a.screen, Screen::Main));
    }

    #[test]
    fn history_opens_filters_and_goes_back() {
        let mut a = app();
        let effects = a.handle_key(key('h'));
        assert!(matches!(effects[..], [Effect::ReloadHistory]));
        assert!(matches!(a.screen, Screen::History(_)));
        let Screen::History(h) = &mut a.screen else {
            panic!()
        };
        h.tasks = vec![Task {
            id: 1,
            repository_id: Some(1),
            repo_name: "x".into(),
            repo_path: "/x".into(),
            task_type: "agent".into(),
            prompt: "p".into(),
            model: None,
            started_at: "t".into(),
            finished_at: None,
            status: "completed".into(),
            report_path: Some("/x/.work/history/2026-12-10-001.md".into()),
            summary_en: None,
            summary_ar: None,
        }];
        assert!(matches!(
            a.handle_key(code(KeyCode::Enter))[..],
            [Effect::OpenReport(0)]
        ));
        assert!(matches!(
            a.handle_key(code(KeyCode::Tab))[..],
            [Effect::ReloadHistory]
        ));
        a.handle_key(code(KeyCode::Esc));
        assert!(matches!(a.screen, Screen::Main));
    }

    #[test]
    fn the_viewer_scrolls_within_bounds_and_returns_to_where_it_came_from() {
        let mut a = app();
        a.screen = Screen::Viewer(ViewerState {
            title: "r".into(),
            lines: (0..50).map(|i| i.to_string()).collect(),
            scroll: 0,
            max_scroll: std::cell::Cell::new(49),
            from_history: true,
        });
        a.handle_key(code(KeyCode::PageDown));
        a.handle_key(code(KeyCode::PageDown));
        a.handle_key(code(KeyCode::PageDown));
        let Screen::Viewer(v) = &a.screen else {
            panic!()
        };
        assert_eq!(v.scroll, 49);
        a.handle_key(code(KeyCode::Home));
        a.handle_key(code(KeyCode::Up));
        let Screen::Viewer(v) = &a.screen else {
            panic!()
        };
        assert_eq!(v.scroll, 0);
        a.handle_key(code(KeyCode::Esc));
        assert!(matches!(a.screen, Screen::History(_)));
    }

    #[test]
    fn adding_a_repository_takes_a_path_then_a_prefix() {
        let mut a = app();
        a.handle_key(key('a'));
        assert!(a.handle_key(code(KeyCode::Enter)).is_empty());
        let Screen::Input(i) = &a.screen else {
            panic!()
        };
        assert!(i.error.is_some(), "an empty answer is refused");
        for c in "/work/x".chars() {
            a.handle_key(key(c));
        }
        assert!(
            matches!(&a.handle_key(code(KeyCode::Enter))[..], [Effect::AddRepo { input }] if input == "/work/x")
        );
        // the loop moves on to the prefix prompt
        a.screen = Screen::Input(InputState {
            kind: InputKind::AddRepoPrefix {
                input: "/work/x".into(),
            },
            title: "p".into(),
            hint: String::new(),
            text: String::new(),
            multiline: false,
            error: None,
        });
        assert!(
            matches!(&a.handle_key(code(KeyCode::Enter))[..], [Effect::AddRepoFinish { prefix, .. }] if prefix.is_empty()),
            "the prefix may be skipped"
        );
    }

    #[test]
    fn creating_a_task_validates_the_name_then_selects_projects() {
        let mut a = app();
        assert!(a.handle_key(key('n')).is_empty());
        for c in "fdz".chars() {
            a.handle_key(key(c));
        }
        a.handle_key(code(KeyCode::Enter));
        let Screen::Input(i) = &a.screen else {
            panic!("a name without a number stays on the prompt")
        };
        assert!(i.error.as_deref().unwrap().contains("task number"));
        for c in "-71".chars() {
            a.handle_key(key(c));
        }
        a.handle_key(code(KeyCode::Enter));
        let Screen::Select(s) = &a.screen else {
            panic!()
        };
        assert_eq!((s.task.as_str(), s.number.as_str()), ("fdz-71", "71"));
        assert_eq!(s.items.len(), 3);
        // nothing selected: refused
        assert!(a.handle_key(code(KeyCode::Enter)).is_empty());
        // select the first and the third
        a.handle_key(key(' '));
        a.handle_key(code(KeyCode::Down));
        a.handle_key(code(KeyCode::Down));
        a.handle_key(key(' '));
        let effects = a.handle_key(code(KeyCode::Enter));
        assert!(
            matches!(&effects[..], [Effect::PlanCreate { name, ids }] if name == "fdz-71" && ids == &vec![1, 3]),
            "{}",
            effects_debug(&effects)
        );
        // select-all toggles
        a.handle_key(key('a'));
        let Screen::Select(s) = &a.screen else {
            panic!()
        };
        assert!(s.items.iter().all(|i| i.checked));
        a.handle_key(key('a'));
        let Screen::Select(s) = &a.screen else {
            panic!()
        };
        assert!(s.items.iter().all(|i| !i.checked));
        a.handle_key(code(KeyCode::Esc));
        assert!(matches!(a.screen, Screen::Main));
    }

    #[test]
    fn the_workspace_tree_groups_current_and_old_with_dynamic_counts() {
        let mut a = app();
        a.workspaces = vec![
            ws(1, "fdz-71", WsStatus::Current, 3),
            ws(2, "nrq-82", WsStatus::Current, 1),
            ws(3, "fdz-60", WsStatus::Old, 2),
        ];
        assert_eq!(a.ws_counts(), (2, 1));
        let rows = a.ws_rows();
        assert_eq!(rows[0], WsRow::Header(WsStatus::Current));
        assert_eq!(
            rows.len(),
            2 + 1 + 1 + 1,
            "two headers, three workspaces, repos hidden until expanded"
        );
        a.handle_key(key('w'));
        assert_eq!(a.mode, Mode::Workspaces);
        a.handle_key(code(KeyCode::Down)); // fdz-71
        a.handle_key(code(KeyCode::Enter)); // expand
        assert_eq!(a.ws_rows().len(), 8);
        a.handle_key(code(KeyCode::Down)); // its first repo
        assert_eq!(
            a.action_dir().unwrap(),
            PathBuf::from("/w/fdz-71/p0"),
            "commands run in the selected worktree"
        );
        let effects = a.handle_key(code(KeyCode::Enter));
        assert!(matches!(
            &effects[..],
            [Effect::OpenWorkspaceRepo {
                workspace_id: 1,
                ..
            }]
        ));
        a.handle_key(code(KeyCode::Left)); // collapse back to the workspace row
        assert_eq!(a.ws_rows().len(), 5);
        assert_eq!(a.selected_workspace().unwrap().name, "fdz-71");
    }

    #[test]
    fn workspace_keys_are_contextual() {
        let mut a = app();
        a.workspaces = vec![ws(1, "fdz-71", WsStatus::Current, 1)];
        // in the file view m and d do nothing
        assert!(a.handle_key(key('m')).is_empty());
        assert!(a.handle_key(key('d')).is_empty());
        assert!(matches!(a.handle_key(key('r'))[..], [Effect::Reload]));
        a.handle_key(key('w'));
        assert!(
            a.handle_key(key('m')).is_empty() && a.notice.is_some(),
            "a header row is not a workspace"
        );
        a.handle_key(code(KeyCode::Down));
        assert!(matches!(
            a.handle_key(key('m'))[..],
            [Effect::MoveWorkspace(1)]
        ));
        assert!(matches!(
            a.handle_key(key('d'))[..],
            [Effect::PlanRemove(1)]
        ));
        assert!(a.handle_key(key('r')).is_empty());
        let Screen::Input(i) = &a.screen else {
            panic!()
        };
        assert_eq!(i.text, "fdz-71", "rename starts from the current name");
        for _ in 0..6 {
            a.handle_key(code(KeyCode::Backspace));
        }
        for c in "fdz-72".chars() {
            a.handle_key(key(c));
        }
        assert!(
            matches!(&a.handle_key(code(KeyCode::Enter))[..], [Effect::PlanRename { id: 1, name }] if name == "fdz-72")
        );
    }

    #[test]
    fn category_headers_collapse_and_expand() {
        let mut a = app();
        a.workspaces = vec![
            ws(1, "fdz-71", WsStatus::Current, 1),
            ws(3, "fdz-60", WsStatus::Old, 1),
        ];
        a.handle_key(key('w'));
        assert_eq!(a.ws_rows().len(), 4);
        a.handle_key(code(KeyCode::Enter)); // header: collapse Current
        assert_eq!(a.ws_rows().len(), 3);
        a.handle_key(code(KeyCode::Enter));
        assert_eq!(a.ws_rows().len(), 4);
    }

    #[test]
    fn the_paths_form_edits_text_toggles_flags_and_saves() {
        let mut a = app();
        a.handle_key(key('p'));
        let Screen::Paths(f) = &mut a.screen else {
            panic!()
        };
        f.main_dir.clear();
        for c in "/data/repo".chars() {
            a.handle_key(key(c));
        }
        a.handle_key(code(KeyCode::Down));
        a.handle_key(code(KeyCode::Down));
        a.handle_key(key(' ')); // auto-update off
        a.handle_key(code(KeyCode::Down));
        a.handle_key(key(' ')); // offline on
        let effects = a.handle_key(code(KeyCode::Enter));
        match &effects[..] {
            [Effect::SaveRoots(r)] => {
                assert_eq!(r.main_dir, PathBuf::from("/data/repo"));
                assert!(!r.auto_update && r.offline);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn help_u_and_the_remaining_keys_work() {
        let mut a = app();
        a.handle_key(key('?'));
        assert!(matches!(a.screen, Screen::Help));
        a.handle_key(code(KeyCode::Esc));
        assert!(matches!(a.screen, Screen::Main));
        assert!(matches!(
            a.handle_key(key('u'))[..],
            [Effect::Job(JobSpec::UpdateMain)]
        ));
        assert!(a.is_busy());
    }

    #[test]
    fn every_listed_shortcut_does_something() {
        // each key of the legend must change the state or produce an effect
        for shortcut in SHORTCUTS {
            let sendable = match shortcut.key {
                "↑/↓" | "Enter" | "Esc" => continue, // covered by the navigation tests
                "Tab" => KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
                k => key(k.chars().next().unwrap().to_ascii_lowercase()),
            };
            let mut a = app();
            a.workspaces = vec![ws(1, "fdz-71", WsStatus::Current, 1)];
            a.view.sync = Some(SyncStatus::NeedsSync);
            if shortcut.workspaces_only {
                a.mode = Mode::Workspaces;
                a.ws_cursor = 1;
            }
            let effects = a.handle_key(sendable);
            let changed = !effects.is_empty()
                || !matches!(a.screen, Screen::Main)
                || a.notice.is_some()
                || a.mode != Mode::Files;
            assert!(
                changed,
                "shortcut {} ({}) does nothing",
                shortcut.key, shortcut.what
            );
        }
    }

    #[test]
    fn modifier_combinations_are_not_shortcuts() {
        let mut a = app();
        assert!(a
            .handle_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::ALT))
            .is_empty());
        assert!(a
            .handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL))
            .is_empty());
        assert!(matches!(a.screen, Screen::Main));
    }

    #[test]
    fn a_result_screen_returns_to_main_and_reloads() {
        let mut a = app();
        a.show_result(
            "Done",
            true,
            vec!["ok".into()],
            Some(PathBuf::from("/r.md")),
        );
        assert!(matches!(
            &a.handle_key(key('o'))[..],
            [Effect::OpenReportPath(_)]
        ));
        assert!(matches!(
            a.handle_key(code(KeyCode::Enter))[..],
            [Effect::Reload]
        ));
        assert!(matches!(a.screen, Screen::Main));
    }

    #[test]
    fn busy_lines_are_capped() {
        let mut a = app();
        a.start_busy("x");
        for i in 0..500 {
            a.push_busy_line(format!("line {i}"));
        }
        let Screen::Busy(b) = &a.screen else { panic!() };
        assert_eq!(b.lines.len(), 200);
        assert_eq!(b.lines.back().unwrap(), "line 499");
    }

    #[test]
    fn pasted_text_goes_into_the_prompt_without_triggering_shortcuts() {
        let mut a = app();
        a.handle_key(key('2'));
        a.paste("line one\r\nline two with q and 1 and n");
        let Screen::Input(i) = &a.screen else {
            panic!()
        };
        assert_eq!(i.text, "line one\nline two with q and 1 and n");
        a.handle_key(code(KeyCode::Esc));
        a.handle_key(key('a'));
        a.paste("a\nb");
        let Screen::Input(i) = &a.screen else {
            panic!()
        };
        assert_eq!(i.text, "a b", "single-line prompts flatten pasted newlines");
    }
}
