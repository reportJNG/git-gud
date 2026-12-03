//! WORK CLI library crate.
//!
//! The `work` binary is a thin wrapper around this library so that integration tests call
//! exactly the same handlers as the real command line. Modules are added by the roadmap steps
//! in `docs/plan/11-roadmap.md`.
pub mod errors;
pub mod ui;
pub mod paths;
pub mod config;
pub mod cli;
pub mod setup;
pub mod services;
pub mod commands;
pub mod worker;
