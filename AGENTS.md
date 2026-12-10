# AGENTS.md — guide for AI coding agents

This file is the entry point for any automated agent (Claude Code, Codex, …) working in this repository. Humans should start with [README.md](README.md) and [CONTRIBUTING.md](CONTRIBUTING.md).

**WORK CLI** (`git-gud` crate, binary `work`) is a small native Rust tool: a terminal workspace for your repositories. A bare `work` opens a TUI (file tree, Git status, repository switcher, Claude task history, task workspaces); the classic commands `ship`, `agent`, `workspace`, `rebase` and the new `repo` / `db` / `setup` commands keep working non-interactively. **Claude Code is the only AI agent** (Google Antigravity / `agy` was removed). The product goals, in priority order: **fast, safe, terminal-safe, simple, cross-platform, small.**

## 1. Read this first: the rules for agents

1. **Do not execute anything unless the owner tells you to in the current session.** That means no `cargo` of any kind, no installers, no release scripts, no `work` binary, no `claude`, no `gh`, no validation commands. Read and write files, review by reading, and use Git only to inspect and commit. If the owner does ask you to run something, report the real output, failures included. (The owner can run the checks themselves: [owner checklist](docs/plan/16-owner-checklist.md).)
2. **Never claim something builds, passes or was verified when it was not run.** See [Verification status](#7-verification-status) for what was actually run.
3. **Commits:** small, one logical step each, Conventional Commit style (`feat(ship): …`, `fix(git): …`, `docs: …`, `test(runner): …`). **Do not add an AI attribution or `Co-Authored-By` trailer.** Work on a branch; never amend, force-push or rewrite shared history. Committing to or pushing `main` happens only when the owner says so explicitly in the current session.
4. **Releases are the owner's job.** Never tag, publish or edit the release workflow's draft-only behaviour.
5. **Every new file, command, dependency, option or abstraction needs a stated reason** (single responsibility, why it cannot live in an existing module, what complexity or risk it removes). If there is no strong reason, do not add it.

## 2. Repository map

```text
src/
  main.rs            entry point: parse → dispatch → exit code. Bare `work` opens the TUI. No feature logic.
  lib.rs             library crate `git_gud` (tests call the same handlers as the binary)
  cli.rs             clap command tree, flags and --help text. Nothing else.
  errors.rs          WorkError + the exit-code mapping + io_err helper
  ui.rs              plain-text output helpers and the Prompter trait (stdin implementation)
  paths.rs           ~/.work layout (WORK_HOME override), ~ expansion, canonical_clean, atomic_write
  config.rs          config.toml schema, validation, load/save, malformed-file backup, legacy import
  setup.rs           `work setup` (configuration utility, deliberately NOT in commands/)
  repo.rs            `work repo …` and `work db` (registry utility, deliberately NOT in commands/)
  commands/          THE FIVE WORKFLOWS — and nothing else
    ship.rs            Ship Git Changes
    agent.rs           Run Claude Prompt
    workspace.rs       Create Branch Workspaces (clone branches into named folders)
    rebase.rs          Rebase and Update PR
    project_setup.rs   Claude Project Setup (+ safe dependency sync)
  services/          shared logic used by commands and the TUI; never prompts the user
    git.rs             the single Git process boundary + pure parsers; worktree/ff helpers
    github.rs          read-only `gh pr view` (the only GitHub access)
    claude_runner.rs   THE shared Claude runner — the only way to reach Claude
    claude_events.rs   pure stream-json parsing and outcome evaluation
    summary.rs         the tiny bilingual (EN + AR) result of every task
    history.rs         <repo>/.work/: unique Markdown reports, never overwritten
    db.rs              the one SQLite database: open, migrate, corruption recovery
    registry.rs        repositories (projects), tasks, settings/roots queries
    workspace_store.rs task workspace rows (workspaces, workspace_repos)
    main_repos.rs      main repositories: initialise, validate, safe fast-forward updates
    task_workspaces.rs one task, one directory: worktrees, rename, remove, move
    repo_scan.rs       find repositories on disk; dependency-manifest fingerprints
    sanitize.rs        ANSI stripping and secret redaction
    clock.rs           UTC timestamps (no date-time dependency)
    workspace_plan.rs  pure URL parsing, name validation, plan building for `work workspace`
  tui/               the terminal UI: app.rs (pure state + keys → Effects), view.rs (drawing),
                     tree.rs (file tree), jobs.rs (background jobs), mod.rs (loop, terminal guard)
  prompts/
    claude_preamble.md   prepended to EVERY Claude task, no switch
    rebase.md            the rebase task template
    setup.md, sync.md    the project setup / dependency sync task templates
tests/               integration tests; support/fake_claude.rs is a test-only stand-in for Claude
scripts/             install.ps1 (Windows) and install.sh (Linux) — prebuilt-binary installers
.github/workflows/   release.yml — tag-triggered, builds binaries, creates a DRAFT release only
docs/ARCHITECTURE.md   code-accurate map: data flow, invariants, per-module notes (read this next)
docs/USAGE.md          full user-facing command and TUI reference and troubleshooting
docs/plan/             design documents and decisions (ADR-003 = 18-claude-tui-upgrade.md governs where it differs from ADR-002)
docs/spec/             the original Python specification — HISTORICAL, do not follow
```

Dependency direction: `main → cli → commands/*, repo, setup, tui`; `commands/*, tui → services/*`; `agent`, `rebase` and `project_setup → claude_runner → claude_events, history, summary, registry, db`. **Commands never call each other** (the TUI is a layer above and may call any command or service). Details and diagrams: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## 3. Architectural invariants (do not weaken)

| # | Invariant | Where it is enforced |
|---|---|---|
| 1 | Exactly five workflow modules in `src/commands/`; each starts with an identity block (`Name:`, `Description:`, `Responsibility:`). Registry (`repo.rs`) and configuration (`setup.rs`) are utilities, not workflows. | `tests/consistency.rs` |
| 2 | **One shared Claude runner.** `agent`, `rebase` and `project_setup` only build a task and call `claude_runner::run(`. They never start a process or know the CLI's flags. | `tests/consistency.rs` |
| 3 | **Claude Code only, stream-json only.** The prompt goes over stdin, never on argv. Only flags the installed CLI documents are passed (probed from `--help`); a missing optional flag is reported, never silently dropped. **No `--fallback-model`, never `--dangerously-skip-permissions` / `bypassPermissions`.** The configured model is the model that runs. | `claude_runner.rs`, `tests/consistency.rs`, `tests/claude.rs` |
| 4 | **WORK never reads or writes Claude's settings** (or any other tool's). | `tests/consistency.rs` |
| 5 | **WORK never writes to GitHub.** The only GitHub call is read-only `gh pr view` in `services/github.rs`. | `tests/consistency.rs` |
| 6 | `PREAMBLE` is prepended to every task. It is an *instruction*, not a sandbox, and docs must keep saying so; the per-task tool allow/deny policy (`claude_runner::policy`) is the enforced part. | `claude_runner.rs`, tests |
| 7 | Run outcome comes from **structured facts** (exit code, `result` event, refused actions, interruption, and the caller's read-only verification of the real state), never from Claude's wording. States: `completed`, `incomplete`, `failed`, `interrupted`. A failed or interrupted run's summary never uses Claude's own words. | `claude_events.rs`, `summary.rs`, tests |
| 8 | Safety defaults: `ship` never force-pushes, amends, stashes, resets, pushes the base branch or uses `--no-verify`; `rebase` may only use `--force-with-lease` pinned to a known commit (and the runner's policy allows no other push); existing paths are never overwritten or deleted; no shell strings — always argument arrays. | `git.rs`, `ship.rs`, tests |
| 9 | Honest reporting: no success line for a failure, no "completed" for a run with refused actions or failed verification. | review, tests |
| 10 | **Every Claude task has a complete persistent record**: a unique never-overwritten `<repo>/.work/history/YYYY-MM-DD-NNN.md` plus a metadata row in SQLite (no outputs in the database). Secrets are redacted before anything is stored. | `history.rs`, `sanitize.rs`, `tests/claude.rs` |
| 11 | **Removing a repository registration never touches the directory.** Setup never commits, pushes, overwrites `.env` files or installs system-wide; its guards turn violations into `failed`. | `repo.rs`, `project_setup.rs`, tests |
| 12 | **Main repositories are only moved fast-forward, and only when safe** (clean, no diverged/local commits, no operation in progress); task workspaces are Git worktrees created transactionally, never overwrite anything, never use `--force`, and keep unmerged branches. | `main_repos.rs`, `task_workspaces.rs`, tests |
| 13 | **The TUI restores the terminal on every exit path** (guard + panic hook), handles only key presses, locks all input but cancel while a job runs (no duplicate actions), and implements no workflow of its own. | `tui/`, tests |
| 14 | Dependency list: `clap`, `serde`, `serde_json`, `directories`, `which`, `thiserror`, `ctrlc`, `percent-encoding`, `rusqlite` (bundled SQLite), `toml`, `ratatui` (+ its `crossterm`); dev: `tempfile`. No GUI, server, daemon, telemetry or plugin system. | `Cargo.toml`, review |
| 15 | Windows **and** Linux x86-64 must both work. macOS and other CPUs are out of scope for v1. | review |

### Tripwire tests that scan source text

`tests/consistency.rs` reads every file under `src/` as plain text, **comments included**. To avoid breaking `cargo test` with a doc comment:

* Never write the name of the removed agent integration or its vendor, `.gemini`, `settings.json`, `.claude/`, `which("gh")` or `Command::new("gh")` anywhere in `src/` (the last two are allowed only as real code in `services/github.rs`). Say "Claude's settings" generically instead.
* Claude's flag names (`--output-format`, `--permission-mode`, `--allowedTools`) may appear in code only in `claude_runner.rs`. `--fallback-model`, `--dangerously-skip-permissions` and `bypassPermissions` may appear only in comments or in an `assert`.
* `agent.rs`, `rebase.rs` and `project_setup.rs` must not contain the text `std::process` and must contain `claude_runner::run(`.
* `commands/mod.rs` must declare exactly `agent`, `project_setup`, `rebase`, `ship` and `workspace` (one `pub mod x;` line each, in that order), and the directory must hold exactly `agent.rs mod.rs project_setup.rs rebase.rs ship.rs workspace.rs`.
* No `--force…`/`-f` option string in `git.rs` outside `force-with-lease`; no `--force`, `--no-verify`, `reset --hard` or `"stash"` in `ship.rs`.
* Release asset names must agree between `Cargo.toml`, both installers and `release.yml`; every action in `release.yml` must be pinned to a full commit SHA with a ` # v…` comment; the workflow may only build and create a **draft** release.

## 4. Conventions

* **Layering.** `commands/*` and the TUI talk to the user; `services/*` return data or typed errors and never prompt. Decision logic (parsers, validators, plan builders, outcome evaluation, TUI key handling) is pure and unit-tested next to the code; process, file and terminal code stays thin.
* **Errors.** Return `WorkError` (see `errors.rs`) with a message that says *what* failed, *where*, and *what to do next*. Avoid panics for expected user or environment problems. Exit codes: `0` success · `1` failed · `2` invalid input · `3` precondition not met · `4` partial result / incomplete run · `130` cancelled/interrupted.
* **Processes.** Every Git call goes through `services/git.rs` (`run_git`: never a shell, always `current_dir`, `GIT_OPTIONAL_LOCKS=0`; remote commands use `run_git_timeout`). Every Claude call goes through `claude_runner.rs`. Use argument arrays everywhere.
* **Output.** The plain commands print plain text only: `WORK / SHIP`-style headings, `✓` / `!` / `✗` lines, no colour, no cursor control. Result lines go to stdout, warnings and errors to stderr. A missing answer on a non-TTY stdin is an error that names the flag to use, never a hang. The TUI is the only place with raw mode / alternate screen.
* **Handlers.** Each workflow exposes `pub fn main(args, cfg) -> Result<u8>` (builds the stdin prompter) and `pub fn run(args, cfg, …, prompter)` (used by tests with a scripted prompter). Anything the TUI also needs is a separate `execute`-style function.
* **Config, data & paths.** Everything WORK owns is in `~/.work` (`WORK_HOME` relocates it; tests use it): `config.toml`, `work.db`, `reports/`. Writes go through `paths::atomic_write`. The only thing written inside a user's repository is `<repo>/.work/` (and one line in `.git/info/exclude`).
* **Database.** One SQLite file, migrations in `services/db.rs` (`PRAGMA user_version`; append, never edit an applied one), foreign keys on, each thread opens its own connection. Never store passwords, tokens, private keys or `.env` contents.
* **Rust docs.** Every module starts with a `//!` header (responsibility, callers, invariants, pointer to the matching `docs/plan/*.md`). Document public items with `///`. **`cargo test` compiles doc examples:** use ```` ```text ```` fences, never an untagged fence or a 4-space-indented block. Use `//` (not `///`) for comments inside function bodies. Match the surrounding comment density.
* **Style.** `cargo fmt` defaults; `clippy -D warnings` must stay clean. Match the surrounding naming and idiom.

## 5. Common tasks — where to change what

| Task | Touch | Also update |
|---|---|---|
| Add or change a flag | `src/cli.rs` (the `///` on the field is the `--help` text), then the command's `run` | `docs/USAGE.md`, `CHANGELOG.md`, `tests/` (and `README.md` if it lists the flag) |
| Add or change a TUI shortcut | `SHORTCUTS` and `App::key_*` in `src/tui/app.rs`, drawing in `view.rs` | the key-handling tests in `app.rs`, `docs/USAGE.md` shortcut table, `README.md` |
| Change a Git behaviour | `src/services/git.rs` (add a pure parser + unit test first) | `docs/plan/04-ship.md` or `08-rebase.md` if the flow changes |
| Change what Claude is told | `src/prompts/*.md` | `docs/USAGE.md`, `docs/plan/18-claude-tui-upgrade.md` |
| Change what Claude may run | `claude_runner::policy` (+ its tests) | `docs/USAGE.md` permission section |
| Change how a run is judged | `src/services/claude_events.rs` (pure) + tests | `docs/ARCHITECTURE.md` |
| Change the report or summary format | `history.rs` / `summary.rs` (+ tests) | `docs/USAGE.md` example |
| Change the database | append a migration in `services/db.rs`, queries in `registry.rs` / `workspace_store.rs`, tests | `docs/ARCHITECTURE.md` schema |
| Change workspace URL rules | `src/services/workspace_plan.rs` | `docs/plan/07-workspace.md`, `docs/USAGE.md` |
| Change task workspaces / main repositories | `task_workspaces.rs`, `main_repos.rs`, `workspace_store.rs` (+ `tests/task_workspaces.rs`, `tests/main_repos.rs`) | `docs/USAGE.md`, `docs/plan/18-claude-tui-upgrade.md` |
| Add a config key | `src/config.rs` (struct, default, `validate`, test), `src/setup.rs` | `docs/USAGE.md` |
| Add an exit-code case | `src/errors.rs` (+ its test) | `docs/USAGE.md` exit-code table, `docs/ARCHITECTURE.md` |
| Change install or release | `scripts/*`, `.github/workflows/release.yml` (keep asset names in sync) | `docs/plan/09-install-and-release.md`, `tests/consistency.rs` |
| Add a dependency | `Cargo.toml` — needs a written reason in the PR | invariant 14 above, `CONTRIBUTING.md` |
| Add a further workflow module | Needs the reason written into `docs/plan/02-architecture.md` / the ADR **first** | `tests/consistency.rs`, this file |

## 6. Testing

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test      # builds the fake_claude example that the integration tests need
```

* Unit tests sit beside the code in `#[cfg(test)]` modules; integration tests are in `tests/` (`claude`, `rebase`, `setup`, `main_repos`, `task_workspaces`, `ship`, `workspace`, `consistency`). Running one with `cargo test --test <name>` needs `cargo build --example fake_claude` first.
* Integration tests use temporary directories, `WORK_HOME`, local bare repositories as "remotes" and `tests/support/fake_claude.rs`. They never touch real configs, a real Claude, or GitHub, but they do start real `git` processes.
* The TUI is tested through its pure state machine (synthetic key events) and ratatui's `TestBackend`; the event loop itself needs a real terminal and is part of the owner checklist.
* Things only the owner can check (real Claude runs, real terminals on Windows/Linux, GitHub, installers) are listed in [docs/plan/16-owner-checklist.md](docs/plan/16-owner-checklist.md).

## 7. Verification status

Built and tested on **Windows** (`x86_64-pc-windows-gnu` toolchain, mingw-w64 gcc for the bundled SQLite): `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass. A single real `work agent` run against the installed Claude Code CLI was made to confirm the flags are accepted. **Linux** was type-checked only (`cargo check --target x86_64-unknown-linux-gnu`); its tests were not run. The **TUI event loop** was not driven in a real terminal. The **MSVC** release build, installers and release workflow were not run. No release has been published. See the final report of the upgrade in [CHANGELOG.md](CHANGELOG.md) and [docs/plan/18-claude-tui-upgrade.md](docs/plan/18-claude-tui-upgrade.md).

## 8. Where to find the reasons

Start at [docs/plan/00-overview.md](docs/plan/00-overview.md) (reading order and which documents govern). The decisions that currently govern the code are [ADR-003](docs/plan/18-claude-tui-upgrade.md) (Claude, TUI, SQLite, workspaces) on top of [ADR-002](docs/plan/15-final-decisions.md); the other plan documents that mention the removed agent integration are historical and carry a banner saying so. `docs/spec/` is historical and mentions Python and rule sets that no longer apply — never follow it.
