//! Entry point of the `work` binary: parse arguments, dispatch to a command handler, and map the
//! result to a process exit code. No feature logic lives here.

use std::process::ExitCode;

use clap::{CommandFactory, Parser};

use git_gud::cli::{Cli, Command};
use git_gud::commands::{agent, ship, workspace};
use git_gud::errors::{Result, WorkError};
use git_gud::{config, setup, ui, worker};

fn main() -> ExitCode {
    let cli = Cli::parse();
    match dispatch(cli) {
        Ok(code) => ExitCode::from(code),
        Err(err) => {
            ui::error(&err);
            ExitCode::from(err.exit_code())
        }
    }
}

fn dispatch(cli: Cli) -> Result<u8> {
    let Some(command) = cli.command else {
        // `work` alone shows compact help and never starts a workflow.
        let _ = Cli::command().print_help();
        println!();
        return Ok(0);
    };
    match command {
        Command::Setup(args) => setup::main(args),
        Command::Ship(args) => ship::main(args, &config::load()?),
        Command::Agent(args) => agent::main(args, &config::load()?),
        Command::Worker(args) => worker::main(args),
        Command::Workspace(args) => workspace::main(args, &config::load()?),
        Command::Rebase(_) => {
            Err(not_available_yet())
        }
    }
}

fn not_available_yet() -> WorkError {
    WorkError::Failed(
        "this command is not available in this build yet (see docs/plan/11-roadmap.md)".to_string(),
    )
}
