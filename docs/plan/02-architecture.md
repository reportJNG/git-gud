> **Historical.** Parts of this document describe the Agy integration, which was removed. Where it differs from the code, [ADR-003 (18-claude-tui-upgrade.md)](18-claude-tui-upgrade.md) and [docs/ARCHITECTURE.md](../ARCHITECTURE.md) govern.

# 02 — Architecture

> **Rewritten 2026-12-03 per ADR-002 (15).** Layout is `src/commands/` (the four feature modules) + `src/services/` (shared). Library crate + thin binary.

## 1. Repository layout

```text
git-gud/
├── Cargo.toml                 # package "git-gud": [lib] git_gud, [[bin]] work
├── src/
│   ├── main.rs                # parse args → dispatch → map errors to exit codes. Nothing else.
│   ├── lib.rs                 # pub mod …  (so tests call the same handlers as the binary)
│   ├── cli.rs                 # clap definitions only
│   ├── errors.rs              # WorkError + exit codes
│   ├── ui.rs                  # output helpers + Prompter trait (stdin implementation)
│   ├── paths.rs               # directories, ~ expansion, atomic_write
│   ├── config.rs              # Config, validation, load/save
│   ├── setup.rs               # `work setup` (utility, NOT a feature module)
│   ├── worker.rs              # hidden `work __worker <id>`: runs one Agy session
│   ├── commands/              # THE FOUR FEATURE MODULES — nothing else lives here
│   │   ├── mod.rs
│   │   ├── ship.rs            # Name: Ship Git Changes
│   │   ├── agent.rs           # Name: Run Agy Prompt
│   │   ├── workspace.rs       # Name: Create Branch Workspaces
│   │   └── rebase.rs          # Name: Rebase and Update PR
│   ├── services/              # shared, no feature logic
│   │   ├── mod.rs
│   │   ├── git.rs             # the single git process boundary + parsers
│   │   ├── github.rs          # read-only `gh pr view`
│   │   ├── agy_runner.rs      # THE shared Agy runner (parent side)
│   │   ├── agy_events.rs      # pure stream-json parsing + outcome evaluation
│   │   ├── sessions.rs        # session dirs, status, retention, UTC time
│   │   ├── terminal.rs        # open one new terminal window
│   │   ├── clipboard.rs       # copy with an honest result
│   │   └── workspace_plan.rs  # pure URL parsing / name validation / plan building
│   └── prompts/
│       ├── global_pre_prompt.md   # GLOBAL_PRE_PROMPT (always prepended)
│       └── rebase.md              # rebase task template
├── tests/                     # integration tests + tests/support/fake_agy.rs (example target)
├── scripts/{install.ps1,install.sh}
├── .github/workflows/release.yml
├── docs/{spec,plan}/  README.md  LICENSE  CONTRIBUTING.md  CHANGELOG.md
```

## 2. Dependency direction

```text
main ─► cli ─► commands/{ship,agent,workspace,rebase}, setup, worker
commands/ship ───────► services/git, ui, config
commands/workspace ──► services/workspace_plan, services/git, ui, config
commands/agent ──────┐
commands/rebase ─────┴► services/agy_runner ─► agy_events, sessions, terminal, clipboard, worker
commands/rebase ─────► services/git, services/github
worker ─────────────► sessions, agy_events, clipboard, services/git (rebase post-check)
```

Rules:
- `commands/*` call `services/*`; **commands never call each other.**
- `services/*` return data or errors and never prompt (only `commands/*`, `setup` and `worker` talk to the user).
- `agent` and `rebase` reach Agy **only** through `agy_runner::run`. If either imports `std::process` for Agy, that is a review failure.

## 3. Feature module contract

Every file in `src/commands/` starts with an identity doc block:

```rust
//! Name: Ship Git Changes.
//! Description: Safely commit the current repository changes and push the working branch.
//! Responsibility: Implement only the `work ship` workflow.
```

and exposes an independent handler `pub fn main(args: XArgs, cfg: &Config) -> Result<u8>` (constructs the stdin prompter) plus `pub fn run(args, cfg, prompter)` for tests. A fifth feature module requires a written reason here first.

## 4. Shared Agy runner

```rust
pub struct RunRequest { task, cwd, title, origin: Origin, copy_output, terminal_mode, post_check: Option<RebaseExpect> }
pub enum RunHandle { Launched { session_id, dir }, Finished { session_id, dir, state, exit_code } }
pub fn run(req: RunRequest, cfg: &Config, prompter: &mut dyn Prompter) -> Result<RunHandle>
```
Design: [05](05-agy-runner.md).

## 5. Git boundary

One private `run_git(cwd, args, stdin, envs)` builds every `Command::new("git")` (never a shell, always `current_dir`, `GIT_OPTIONAL_LOCKS=0`). Public functions are intention-named. Parsers (`parse_status_v2`, `choose_base`, `push_args`, `evaluate_report`) are pure and unit-tested without Git.

Network-touching Git commands in the whole product: `push` and `ls-remote` (ship), `clone` (workspace), `fetch` (rebase preflight and post-check). Agy's own Git work is Agy's.

## 6. Errors and exit codes

| Code | Meaning |
|---|---|
| 0 | Success |
| 1 | Operation failed |
| 2 | Invalid input / usage |
| 3 | Precondition not met (not a repo, dirty tree, detached HEAD, missing tool, bad config) |
| 4 | Partial result (commit made but push failed; some clones failed; run `incomplete`) |
| 130 | Cancelled / interrupted |

Messages say what failed, where, and what to do next. Result lines go to stdout, warnings and errors to stderr.

## 7. Output style

`WORK / SHIP` heading, `✓` / `!` / `✗` lines, no colour, no animation, no alternate screen, no raw mode. Prompts are plain line reads; a missing answer on a non-TTY stdin is an error that names the flag to use, never a hang.
