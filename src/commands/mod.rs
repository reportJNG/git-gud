//! The four feature commands. Each module has one workflow and one independent handler.
//! Nothing else lives in this directory (see docs/plan/02-architecture.md).

pub mod agent;
pub mod rebase;
pub mod ship;
pub mod workspace;
