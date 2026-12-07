//! WORK CLI library crate.
//!
//! The `work` binary is a thin wrapper around this library so that integration tests call
//! exactly the same handlers as the real command line. Modules are added by the roadmap steps
//! in `docs/plan/11-roadmap.md`.
//!
//! Module map (full layout and dependency rules: `docs/plan/02-architecture.md`):
//!
//! * `cli` — clap command tree; `main.rs` dispatches it.
//! * `commands` — the four feature modules (`ship`, `agent`, `workspace`, `rebase`).
//! * `setup` — `work setup`, WORK's own configuration questions (a utility, not a feature).
//! * `worker` — the hidden `work __worker <session>` process that runs one Agy session.
//! * `services` — shared building blocks: Git boundary, GitHub lookup, Agy runner and event
//!   parsing, sessions, terminal launcher, clipboard, workspace planning.
//! * `config`, `paths`, `errors`, `ui` — configuration file, platform directories and atomic
//!   writes, the shared error type with exit codes, and plain-text output plus the `Prompter`.
pub mod cli;
pub mod commands;
pub mod config;
pub mod errors;
pub mod paths;
pub mod services;
pub mod setup;
pub mod ui;
pub mod worker;
