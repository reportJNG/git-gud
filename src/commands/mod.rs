//! The four feature commands. Each module has one workflow and one independent handler.
//! Nothing else lives in this directory (see docs/plan/02-architecture.md).
//!
//! | Module | `work` command | Identity |
//! |---|---|---|
//! | `ship` | `work ship` | Ship Git Changes: branch if needed, stage, commit, push |
//! | `agent` | `work agent` | Run Agy Prompt: one task through Agy, response copied |
//! | `workspace` | `work workspace` | Create Branch Workspaces: clone branches into named folders |
//! | `rebase` | `work rebase` | Rebase and Update PR: Agy rebases, WORK verifies |
//!
//! Contract for every module here: an identity block (`Name:`, `Description:`, `Responsibility:`)
//! at the top, a `main(args, cfg)` handler that builds the real prompter, and a `run(...)`
//! function with injectable dependencies for tests. Commands talk to the user and call
//! `services::*`; they never call each other, and `agent` and `rebase` reach Agy only through
//! `services::agy_runner`. A fifth module needs its reason written into the architecture doc first
//! (`tests/consistency.rs` enforces the list).

pub mod agent;
pub mod rebase;
pub mod ship;
pub mod workspace;
