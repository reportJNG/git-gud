//! Entry point of the `work` binary: parse arguments, dispatch to a command handler, and map the
//! result to a process exit code. No feature logic lives here.

use std::process::ExitCode;

use clap::Parser;

use git_gud::cli::{Cli, Command};
use git_gud::commands::{agent, rebase, ship, workspace};
use git_gud::errors::Result;
use git_gud::{config, repo, setup, tui, ui};

/// Parse the command line, run the chosen handler and turn its result into the process exit
/// code. Errors are printed once through `ui::error`; their exit code comes from
/// `WorkError::exit_code`.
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

/// Route a parsed command to its handler. The configuration is loaded (and validated) only for
/// the commands that are handed it, so `work setup` can still repair a broken config file (it
/// loads the file itself, tolerantly).
fn dispatch(cli: Cli) -> Result<u8> {
    let Some(command) = cli.command else {
        // A bare `work` opens the TUI; without a terminal there is nothing to draw, so show help.
        if ui::stdin_is_tty() && std::io::IsTerminal::is_terminal(&std::io::stdout()) {
            return tui::run(&config::load()?, None);
        }
        use clap::CommandFactory;
        let _ = Cli::command().print_help();
        println!();
        return Ok(0);
    };
    match command {
        Command::Setup(args) => setup::main(args),
        Command::Ship(args) => ship::main(args, &config::load()?),
        Command::Agent(args) => agent::main(args, &config::load()?),
        Command::Workspace(args) => workspace::main(args, &config::load()?),
        Command::Rebase(args) => rebase::main(args, &config::load()?),
        Command::Repo(command) => repo::main(command, &config::load()?),
        Command::Db => repo::db_main(),
    }
}
