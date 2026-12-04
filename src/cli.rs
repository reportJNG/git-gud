//! Command-line definitions (clap) for `work`.
//!
//! Responsibility: describe the command tree, flags and help text — nothing else. Dispatch lives
//! in `main.rs`; behaviour lives in `commands/*`, `setup.rs` and `worker.rs`.
//!
//! Command tree: `work [ship | agent | workspace | rebase | setup]` plus the hidden `__worker`
//! (started by the runner in the Agy window, never typed by users). `work` alone prints help.
//!
//! Note for editors: in clap's derive API the `///` comment on a field or variant IS its `--help`
//! text, and a `///` comment on the `Args`/`Subcommand` types themselves would also feed the help
//! output. That is why the type-level comments in this file are plain `//` comments, and why a
//! help string must be reworded only deliberately. `tests/consistency.rs` also reads this file
//! (the "WORK CLI" text in the `about` string is the marker the installers look for).

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use crate::config::TerminalMode;

// Root of the command line. `command` is optional so that a bare `work` shows help.
#[derive(Debug, Parser)]
#[command(
    name = "work",
    version,
    about = "WORK CLI: ship, agent, workspace and rebase workflows",
    propagate_version = true,
    after_help = "Run `work setup` once to configure WORK. Agy (Google Antigravity CLI) is a separate prerequisite for `agent` and `rebase`."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

// The subcommands: four features, `setup`, and the hidden internal worker.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Ship Git Changes: stage, commit and push the current work on a feature branch.
    Ship(ShipArgs),
    /// Run Agy Prompt: send a task to Agy in a separate terminal and copy its response.
    Agent(AgentArgs),
    /// Create Branch Workspaces: create named directories and clone the chosen branches into each.
    Workspace(WorkspaceArgs),
    /// Rebase and Update PR: have Agy rebase the current branch onto its base and push it.
    Rebase(RebaseArgs),
    /// Configure WORK (terminal mode, clipboard, defaults). Never touches Agy's settings.
    Setup(SetupArgs),
    /// Internal: runs one Agy session in the window opened by `work agent` / `work rebase`.
    #[command(name = "__worker", hide = true)]
    Worker(WorkerArgs),
}

// Flags of `work ship` (handler: `commands::ship`).
#[derive(Debug, Args)]
pub struct ShipArgs {
    /// Name for the new feature branch (used only when you are on the base branch).
    #[arg(short, long)]
    pub branch: Option<String>,
    /// Commit message.
    #[arg(short, long)]
    pub message: Option<String>,
    /// Skip the final confirmation (safety stops still apply).
    #[arg(short, long)]
    pub yes: bool,
}

// Flags of `work agent` (handler: `commands::agent`). `--prompt` and `--prompt-file` conflict.
#[derive(Debug, Args)]
pub struct AgentArgs {
    /// The task for Agy (otherwise you are asked for it, or it is read from a pipe).
    #[arg(short, long, conflicts_with = "prompt_file")]
    pub prompt: Option<String>,
    /// Read the task from a UTF-8 text file.
    #[arg(short = 'f', long)]
    pub prompt_file: Option<PathBuf>,
    /// Where to run Agy: new window, this terminal, or auto (default: from `work setup`).
    #[arg(long, value_enum)]
    pub terminal: Option<TerminalMode>,
    /// Do not copy Agy's response to the clipboard.
    #[arg(long)]
    pub no_copy: bool,
    /// Working directory for Agy (default: the Git repository root, else the current directory).
    #[arg(long)]
    pub cwd: Option<PathBuf>,
}

// Flags of `work workspace` (handler: `commands::workspace`).
#[derive(Debug, Args)]
pub struct WorkspaceArgs {
    /// Parent directory for the new workspaces (default: from `work setup`, else ~/workspaces).
    #[arg(long)]
    pub parent: Option<PathBuf>,
    /// Clone every destination from the network instead of reusing the first local copy.
    #[arg(long)]
    pub no_reuse: bool,
    /// Skip the final confirmation (conflicts are still asked about).
    #[arg(short, long)]
    pub yes: bool,
}

// Flags of `work rebase` (handler: `commands::rebase`).
#[derive(Debug, Args)]
pub struct RebaseArgs {
    /// Base branch to rebase onto (skips pull-request detection).
    #[arg(long)]
    pub base: Option<String>,
    /// Remote that holds the base branch (needed for pull requests from a fork).
    #[arg(long)]
    pub base_remote: Option<String>,
    /// Where to run Agy: new window, this terminal, or auto (default: from `work setup`).
    #[arg(long, value_enum)]
    pub terminal: Option<TerminalMode>,
    /// Do not copy Agy's response to the clipboard.
    #[arg(long)]
    pub no_copy: bool,
    /// Skip the final confirmation when the base branch was confirmed by a pull request or --base.
    #[arg(short, long)]
    pub yes: bool,
}

// Flags of `work setup` (handler: `setup::main`). `--show` and `--reset` conflict.
#[derive(Debug, Args)]
pub struct SetupArgs {
    /// Print the config file location and current values, then exit.
    #[arg(long, conflicts_with = "reset")]
    pub show: bool,
    /// Back up the config file and start again from the defaults.
    #[arg(long)]
    pub reset: bool,
}

// Argument of the hidden `work __worker <session_id>` (handler: `worker::main`).
#[derive(Debug, Args)]
pub struct WorkerArgs {
    /// Session id created by the runner.
    pub session_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn command_definitions_are_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn no_subcommand_is_allowed() {
        let cli = Cli::try_parse_from(["work"]).unwrap();
        assert!(cli.command.is_none());
    }

    #[test]
    fn four_features_plus_setup_parse() {
        for name in ["ship", "agent", "workspace", "rebase", "setup"] {
            assert!(Cli::try_parse_from(["work", name]).is_ok(), "{name}");
        }
    }

    #[test]
    fn worker_is_hidden_but_parses() {
        let cli = Cli::try_parse_from(["work", "__worker", "abc"]).unwrap();
        assert!(matches!(cli.command, Some(Command::Worker(_))));
        let help = Cli::command().render_help().to_string();
        assert!(!help.contains("__worker"));
    }

    #[test]
    fn prompt_and_prompt_file_conflict() {
        assert!(Cli::try_parse_from(["work", "agent", "-p", "x", "-f", "y.txt"]).is_err());
    }

    #[test]
    fn terminal_flag_accepts_only_known_modes() {
        assert!(Cli::try_parse_from(["work", "agent", "--terminal", "current"]).is_ok());
        assert!(Cli::try_parse_from(["work", "agent", "--terminal", "sometimes"]).is_err());
    }

    #[test]
    fn workspace_has_no_reuse_flag() {
        let cli = Cli::try_parse_from(["work", "workspace", "--no-reuse"]).unwrap();
        match cli.command {
            Some(Command::Workspace(a)) => assert!(a.no_reuse),
            _ => panic!("expected workspace"),
        }
    }
}
