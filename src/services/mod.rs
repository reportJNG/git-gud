//! Shared services used by the four feature commands (`commands/{ship,agent,workspace,rebase}`).
//!
//! Services return data or errors and never prompt the user (the one exception is the runner's
//! terminal-mode question, which goes through a `Prompter`). They hold no feature logic and never
//! call `commands/*`. Layout and dependency direction: `docs/plan/02-architecture.md`.
//!
//! | Module | Responsibility |
//! |---|---|
//! | `git` | The single Git process boundary (`run_git`) plus pure parsers and planners. |
//! | `github` | Read-only pull-request lookup via `gh pr view`; WORK never writes to GitHub. |
//! | `agy_runner` | THE shared Agy runner (parent side): compose prompt, create session, open the worker window. |
//! | `agy_events` | Pure parsing of Agy's stream-json output and evaluation of a finished run. |
//! | `sessions` | One directory per Agy run: `request.json`, `status.json`, logs, retention, UTC time. |
//! | `terminal` | Open exactly one new terminal window that runs `work __worker <session-id>`. |
//! | `clipboard` | Copy the cleaned response to the clipboard with an honest result. |
//! | `workspace_plan` | Pure URL parsing, name validation and plan building for `work workspace`. |

pub mod git;
pub mod agy_events;
pub mod agy_runner;
pub mod sessions;
pub mod clipboard;
pub mod terminal;
pub mod workspace_plan;
pub mod github;
