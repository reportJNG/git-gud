//! Shared services used by the feature commands, the registry commands and the TUI.
//!
//! Services return data or errors and never prompt the user. They hold no feature logic and never
//! call `commands/*`. Layout and dependency direction: `docs/ARCHITECTURE.md`.
//!
//! | Module | Responsibility |
//! |---|---|
//! | `git` | The single Git process boundary (`run_git`) plus pure parsers and planners. |
//! | `github` | Read-only pull-request lookup via `gh pr view`; WORK never writes to GitHub. |
//! | `claude_runner` | THE shared Claude runner: probe the CLI, run a task, verify, record it. |
//! | `claude_events` | Pure parsing of Claude's stream-json output and evaluation of a finished run. |
//! | `summary` | The tiny bilingual (English + Arabic) result of every task. |
//! | `history` | `<repo>/.work/`: unique Markdown reports, never overwritten. |
//! | `db` | The one SQLite database: opening, migrations, corruption recovery. |
//! | `registry` | Typed queries: repositories (projects), tasks, settings. |
//! | `workspace_store` | Database records of task workspaces and their repositories. |
//! | `main_repos` | The permanent main copies of all projects: initialise, validate, safely update. |
//! | `task_workspaces` | One task, one directory: worktrees with generated branches; rename, remove, move. |
//! | `repo_scan` | Finding repositories on disk; dependency manifest fingerprints. |
//! | `sanitize` | ANSI stripping and secret redaction for anything stored or shown. |
//! | `clock` | UTC timestamps without a date-time dependency. |
//! | `workspace_plan` | Pure URL parsing, name validation and plan building for `work workspace`. |

pub mod claude_events;
pub mod claude_runner;
pub mod clock;
pub mod db;
pub mod env_files;
pub mod git;
pub mod github;
pub mod history;
pub mod main_repos;
pub mod registry;
pub mod repo_scan;
pub mod sanitize;
pub mod summary;
pub mod task_workspaces;
pub mod workspace_plan;
pub mod workspace_store;
