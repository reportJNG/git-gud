//! Command-line definitions (clap) for `work`.
//!
//! Responsibility: describe the command tree, flags and help text — nothing else. Dispatch lives
//! in `main.rs`; behaviour lives in `commands/*`, `repo.rs`, `setup.rs` and the TUI.
//!
//! Command tree: `work` (no arguments) opens the TUI; `work [ship | agent | workspace | rebase |
//! repo | db | setup]` are the non-interactive entry points, all kept working exactly as before
//! except that `agent` and `rebase` now use Claude Code.
//!
//! Note for editors: in clap's derive API the `///` comment on a field or variant IS its `--help`
//! text, and a `///` comment on the `Args`/`Subcommand` types themselves would also feed the help
//! output. That is why the type-level comments in this file are plain `//` comments, and why a
//! help string must be reworded only deliberately. `tests/consistency.rs` also reads this file
//! (the "WORK CLI" text in the `about` string is the marker the installers look for).

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

// Root of the command line. `command` is optional so that a bare `work` opens the TUI.
#[derive(Debug, Parser)]
#[command(
    name = "work",
    version,
    about = "WORK CLI: a small terminal workspace for your repositories (ship, rebase, workspaces, Claude tasks)",
    propagate_version = true,
    after_help = "Run `work` with no arguments to open the TUI. Run `work setup` once to configure WORK. Claude Code is a separate prerequisite for `agent`, `rebase` and Claude Project Setup."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

// The subcommands: the four classic features, repository registry, database info, and setup.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Ship Git Changes: stage, commit and push the current work on a feature branch.
    Ship(ShipArgs),
    /// Run Claude Prompt: send a task to Claude Code and keep a complete record of the answer.
    Agent(AgentArgs),
    /// Create Branch Workspaces: create named directories and clone the chosen branches into each.
    Workspace(WorkspaceArgs),
    /// Rebase and Update PR: have Claude rebase the current branch onto its base and push it.
    Rebase(RebaseArgs),
    /// Manage the registered repositories (stored in the local SQLite database).
    #[command(subcommand)]
    Repo(RepoCommand),
    /// Show the local database: location, schema version, counts and integrity.
    Db,
    /// Configure WORK (Claude model and effort, Git defaults, directories).
    Setup(SetupArgs),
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
    /// The task for Claude (otherwise you are asked for it, or it is read from a pipe).
    #[arg(short, long, conflicts_with = "prompt_file")]
    pub prompt: Option<String>,
    /// Read the task from a UTF-8 text file.
    #[arg(short = 'f', long)]
    pub prompt_file: Option<PathBuf>,
    /// Working directory for Claude (default: the Git repository root, else the current directory).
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

// Subcommands of `work repo` (handler: `repo::main`).
#[derive(Debug, Subcommand)]
pub enum RepoCommand {
    /// Register an existing Git repository.
    Add(RepoAddArgs),
    /// List the registered repositories.
    List,
    /// Remove a repository's registration. The directory itself is never touched.
    Remove(RepoRemoveArgs),
    /// Mark a repository as opened and show it in the TUI.
    Open(RepoIdArgs),
    /// Show everything WORK knows about a repository.
    Info(RepoIdArgs),
    /// Find Git repositories below a directory and register the new ones.
    Scan(RepoScanArgs),
    /// Claude Project Setup: prepare one repository, or all of them when no id is given.
    Setup(RepoSetupArgs),
    /// Safely synchronise a repository's dependencies after its manifests changed.
    Sync(RepoIdArgs),
}

// Arguments of `work repo add`.
#[derive(Debug, Args)]
pub struct RepoAddArgs {
    /// Path of the repository (any folder inside it also works).
    pub path: PathBuf,
    /// Display name (default: the folder name).
    #[arg(long)]
    pub name: Option<String>,
    /// Branch prefix used when creating task workspaces, for example `fdz`.
    #[arg(long)]
    pub prefix: Option<String>,
    /// Project type label, for example `api` or `web`.
    #[arg(long = "type")]
    pub project_type: Option<String>,
}

// Arguments of `work repo remove`.
#[derive(Debug, Args)]
pub struct RepoRemoveArgs {
    /// Repository id (see `work repo list`).
    pub id: i64,
    /// Do not ask for confirmation.
    #[arg(short, long)]
    pub yes: bool,
}

// A command that only needs a repository id.
#[derive(Debug, Args)]
pub struct RepoIdArgs {
    /// Repository id (see `work repo list`).
    pub id: i64,
}

// Arguments of `work repo scan`.
#[derive(Debug, Args)]
pub struct RepoScanArgs {
    /// Directory to search (up to three levels deep).
    pub directory: PathBuf,
    /// Register what was found without asking.
    #[arg(short, long)]
    pub yes: bool,
}

// Arguments of `work repo setup`.
#[derive(Debug, Args)]
pub struct RepoSetupArgs {
    /// Repository id; without it every registered repository is prepared.
    pub id: Option<i64>,
    /// Do not ask for confirmation.
    #[arg(short, long)]
    pub yes: bool,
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
    fn the_classic_commands_still_parse() {
        for name in ["ship", "agent", "workspace", "rebase", "setup", "db"] {
            assert!(Cli::try_parse_from(["work", name]).is_ok(), "{name}");
        }
    }

    #[test]
    fn agy_leftovers_are_gone() {
        assert!(Cli::try_parse_from(["work", "agent", "--terminal", "current"]).is_err());
        assert!(Cli::try_parse_from(["work", "rebase", "--no-copy"]).is_err());
        assert!(Cli::try_parse_from(["work", "__worker", "abc"]).is_err());
        let help = Cli::command().render_help().to_string().to_lowercase();
        assert!(!help.contains("agy") && !help.contains("antigravity"));
    }

    #[test]
    fn prompt_and_prompt_file_conflict() {
        assert!(Cli::try_parse_from(["work", "agent", "-p", "x", "-f", "y.txt"]).is_err());
    }

    #[test]
    fn repo_subcommands_parse() {
        for args in [
            vec!["work", "repo", "add", "."],
            vec!["work", "repo", "add", ".", "--prefix", "fdz", "--type", "api"],
            vec!["work", "repo", "list"],
            vec!["work", "repo", "remove", "3", "--yes"],
            vec!["work", "repo", "open", "3"],
            vec!["work", "repo", "info", "3"],
            vec!["work", "repo", "scan", "/work"],
            vec!["work", "repo", "setup"],
            vec!["work", "repo", "setup", "2"],
            vec!["work", "repo", "sync", "2"],
        ] {
            assert!(Cli::try_parse_from(&args).is_ok(), "{args:?}");
        }
        assert!(Cli::try_parse_from(["work", "repo", "remove"]).is_err());
        assert!(Cli::try_parse_from(["work", "repo", "open", "abc"]).is_err());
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
