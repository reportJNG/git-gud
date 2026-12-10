//! The feature workflows. Each module has one workflow and one independent handler.
//! Nothing else lives in this directory (see docs/plan/02-architecture.md).
//!
//! | Module | `work` command | Identity |
//! |---|---|---|
//! | `ship` | `work ship` | Ship Git Changes: branch if needed, stage, commit, push |
//! | `agent` | `work agent` | Run Claude Prompt: one task through Claude Code, full record kept |
//! | `workspace` | `work workspace` | Create Branch Workspaces: clone branches into named folders |
//! | `rebase` | `work rebase` | Rebase and Update PR: Claude rebases, WORK verifies |
//! | `project_setup` | `work repo setup` / TUI `5` | Claude Project Setup: prepare every registered repository |
//!
//! Contract for every module here: an identity block (`Name:`, `Description:`, `Responsibility:`)
//! at the top and a handler with injectable dependencies for tests. Commands talk to the user and
//! call `services::*`; they never call each other, and `agent`, `rebase` and `project_setup` reach
//! Claude only through `services::claude_runner`. A further module needs its reason written into
//! the architecture doc first (`tests/consistency.rs` enforces the list).

pub mod agent;
pub mod project_setup;
pub mod rebase;
pub mod ship;
pub mod workspace;
