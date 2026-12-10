//! The terminal UI (placeholder until the real one lands in the next commit).
use crate::config::Config;
use crate::errors::Result;

/// Open the TUI, optionally focused on a registered repository.
pub fn run(_cfg: &Config, _initial: Option<i64>) -> Result<u8> {
    Ok(0)
}
