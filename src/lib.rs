//! WORK CLI library crate.
//!
//! The `work` binary is a thin wrapper around this library so that integration tests call
//! exactly the same handlers as the real command line.
//!
//! Module map (full layout and dependency rules: `docs/ARCHITECTURE.md`):
//!
//! * `cli` — clap command tree; `main.rs` dispatches it.
//! * `commands` — the feature workflows (`ship`, `agent`, `workspace`, `rebase`, `project_setup`).
//! * `tui` — the terminal UI opened by a bare `work`; it calls the same handlers.
//! * `repo`, `setup` — utilities: repository registry commands, WORK's own configuration.
//! * `services` — shared building blocks: Git boundary, GitHub lookup, Claude runner and event
//!   parsing, history reports, SQLite database and registry, text sanitising, workspace planning.
//! * `config`, `paths`, `errors`, `ui` — configuration file, platform directories and atomic
//!   writes, the shared error type with exit codes, and plain-text output plus the `Prompter`.
pub mod cli;
pub mod commands;
pub mod config;
pub mod errors;
pub mod paths;
pub mod repo;
pub mod services;
pub mod setup;
pub mod tui;
pub mod ui;
