//! Shared services used by the four feature commands.
//!
//! Services return data or errors and never prompt the user.

pub mod git;
pub mod agy_events;
pub mod agy_runner;
pub mod sessions;
pub mod clipboard;
pub mod terminal;
pub mod workspace_plan;
pub mod github;
