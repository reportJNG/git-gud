# 02 — Architecture

## 1. Repository layout

```text
git-gud/
├── Cargo.toml                     # package "git-gud", [[bin]] name = "work"
├── Cargo.lock                     # committed (binary crate)
├── src/
│   ├── main.rs                    # Parse args, dispatch, map errors → exit codes. Nothing else.
│   ├── cli.rs                     # clap definitions only (Cli, Command enum, per-command Args)
│   ├── config.rs                  # Config struct, defaults, validation, load/save (atomic)
│   ├── paths.rs                   # ProjectDirs: config / cache / sessions / logs
│   ├── errors.rs                  # WorkError (thiserror) + exit-code mapping
│   ├── ui.rs                      # Heading, ✓/!/✗ lines, confirm/input wrappers, NO_COLOR
│   │
│   ├── scripts/                   # THE FOUR FEATURE SCRIPTS (one workflow each)
│   │   ├── mod.rs
│   │   ├── ship.rs                # Name: Ship Git Changes
│   │   ├── agent.rs               # Name: Run Agy Prompt
│   │   ├── workspace.rs           # Name: Create Branch Workspaces
│   │   └── rebase.rs              # Name: Rebase and Update PR
│   │
│   ├── services/                  # Shared, non-entry-point code
│   │   ├── mod.rs
│   │   ├── git.rs                 # Safe git wrapper + porcelain parsers
│   │   ├── agy.rs                 # The ONE Agy adapter: locate exe, fixed argv, stream-json events
│   │   ├── agy_policy.rs          # Read Agy settings; install WORK rule sets (setup only, with consent)
│   │   ├── runner.rs              # Shared Agy Runner used by agent + rebase
│   │   ├── terminal.rs            # Open one new terminal (Windows / Linux) or report why not
│   │   ├── sessions.rs            # Session dir create, atomic status, retention
│   │   ├── clipboard.rs           # Copy with honest result
│   │   ├── workspace_plan.rs      # URL parsing, name validation, destination planning
│   │   └── safety.rs              # fs::atomic_write, path checks, preflight helpers
│   │
│   ├── worker.rs                  # Internal: body of hidden `work __worker <id>`
│   └── prompts/
│       └── rebase.md              # Embedded with include_str!
├── scripts/
│   ├── install.ps1                # Windows installer
│   └── install.sh                 # Linux installer
├── tests/                         # Integration tests (temp git repos) — see 10
├── docs/
│   ├── spec/WORK_CLI_SPEC.md
│   └── plan/*.md
├── README.md  LICENSE  CONTRIBUTING.md  CHANGELOG.md  .gitignore  .gitattributes
```

> `src/scripts/` is named after the spec's "four feature scripts" so the contract stays visible in the tree. **No other user-facing entry point may be added** (spec 0.3/0.4).

## 2. Dependency direction

```text
main.rs ──► cli.rs
   │
   ├──► scripts/ship.rs ─────┐
   ├──► scripts/agent.rs ────┼──► services/runner.rs ──► agy.rs, terminal.rs, sessions.rs, clipboard.rs
   ├──► scripts/rebase.rs ───┘            ▲      (rebase also reads services/agy_policy.rs, read-only)
   ├──► scripts/workspace.rs ──► services/workspace_plan.rs
   │                    \__________ all scripts ──► services/git.rs, ui.rs, config.rs, safety.rs
   ├──► setup (in main CLI) ──► config.rs, services/agy_policy.rs
   └──► worker.rs (hidden) ──► sessions.rs, agy.rs, clipboard.rs, git.rs (rebase post-check)
```

Rules:
- `scripts/*` may call `services/*`; **scripts never call each other**.
- `services/*` never print prompts or ask questions — they return data/errors. Only `scripts/*` and `worker.rs` talk to the user (through `ui.rs`). This keeps services unit-testable.
- `agent.rs` and `rebase.rs` reach Agy **only** through `runner::run(RunRequest)`.

## 3. Feature module contract

Every file in `src/scripts/` starts with:

```rust
//! Name: Ship Git Changes.
//!
//! Description: Safely commit the current repository changes and push the working branch.
//! Responsibility: Implement only the `work ship` workflow.
```

and exposes exactly:

```rust
pub fn main(args: ShipArgs, cfg: &Config) -> Result<Outcome, WorkError>;
```

`main.rs` calls this for `work ship`. For development, `cargo run -- ship` hits the same function (deviation D4).

**Exactly four feature modules** — `ship.rs`, `agent.rs`, `workspace.rs`, `rebase.rs` — each with its own name, description, and independent command handler (`main`). `setup` is a small flow inside the main CLI, and `__worker` is the internal runner process; neither is a feature module. Adding a fifth feature module requires a written reason in this document first (spec 0.4).

`services/agy_policy.rs` is a service, not a script. It is separate from `agy.rs` because it does a different job: it edits another program's settings file, with backups and consent. Keeping that file I/O out of the adapter keeps the adapter small and easy to audit.

## 4. Shared Agy Runner interface (the most important seam)

```rust
pub struct RunRequest {
    pub prompt: String,          // exact text, never rewritten
    pub cwd: PathBuf,            // repo root or current dir
    pub title: String,           // terminal window title
    pub copy_output: bool,
    pub origin: Origin,          // Agent | Rebase  (metadata only)
    pub mode: TerminalMode,      // New | Current | Auto (from config, overridable by flag)
    pub post_check: Option<RebaseCheck>, // data-only; worker calls git::rebase_report() after Agy exits (08 §5)
}

pub enum RunHandle {
    Launched { session: SessionId, dir: PathBuf },   // new terminal; parent returns
    Finished { session: SessionId, status: FinalStatus }, // current-terminal mode
}

pub fn run(req: RunRequest, cfg: &Config) -> Result<RunHandle, WorkError>;
```

Full design: [05-agy-runner.md](05-agy-runner.md).

## 5. Git service shape

One private function does every git call:

```rust
fn git(cwd: &Path, args: &[&OsStr]) -> Result<GitOutput, WorkError>
// Command::new(git_exe).args(args).current_dir(cwd)
//   .env("GIT_TERMINAL_PROMPT", ...)   // only where noted
//   .stdin(null or piped)  -- never shell, never string-joined
```

Public functions are intention-named (`repo_root`, `status`, `branch_exists_local`, `create_branch`, `stage_all`, `commit_message_from_stdin`, `push`, `clone_branch`, ...). Parsers for `--porcelain=v2 -z` live next to them and are pure functions (unit-tested without git).

The **only** network-touching git commands in the whole product: `push` (ship), `ls-remote --heads` (ship branch-conflict check), `clone` (workspace). `rebase`'s fetch/push are done by Agy, not by us.

## 6. Error model and exit codes

```rust
#[derive(thiserror::Error, Debug)]
pub enum WorkError {
    #[error("not inside a Git repository")]                NotARepo,
    #[error("HEAD is detached; check out a branch first")] DetachedHead,
    #[error("no Git remote configured")]                   NoRemote,
    #[error("`{0}` was not found on PATH")]                MissingTool(&'static str),
    #[error("cancelled")]                                  Cancelled,
    #[error("{0}")]                                        Invalid(String),   // user input
    #[error("git {cmd} failed (exit {code}): {stderr}")]   Git { cmd: String, code: i32, stderr: String },
    #[error("{0}")]                                        Io(#[from] std::io::Error),
    // ...
}
```

| Exit code | Meaning |
|---|---|
| 0 | Success |
| 1 | Operation failed (git/agy/io error) |
| 2 | Usage / invalid input (clap uses 2 too) |
| 3 | Precondition not met (not a repo, dirty tree, detached HEAD, missing tool) |
| 4 | Partial success (e.g. commit created but push failed; some clones failed) |
| 130 | Cancelled by user / Ctrl+C |

Every error message names **what** failed, **where**, and **what the user can do next**. Diagnostics go to stderr; result lines to stdout (spec 12).

## 7. Output style (`ui.rs`)

- `heading("SHIP")` → `WORK / SHIP`
- `ok("Commit created")` → `✓ Commit created`, `warn` → `! ...`, `fail` → `✗ ...`
- Symbols fall back to `[ok]` / `[!]` / `[x]` when the console can't render UTF-8 (legacy cmd code page) so meaning never depends on color or glyphs.
- `NO_COLOR` set or stdout not a TTY → no ANSI.
- Prompts via `dialoguer` (line-based; never raw/alternate screen). If stdin is not a TTY and a required answer is missing → error with the flag that supplies it, never a hang.

## 8. Logging

Tiny internal logger (no crate): append-only `work.log` in the data dir, one line per command start/end + error kind. Never prompts, outputs, env vars, URLs with credentials, or tokens. Off by default; `WORK_LOG=1` enables. (Spec 6.6 / 13.1.)
