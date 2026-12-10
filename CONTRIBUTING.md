# Contributing to WORK CLI

WORK CLI is deliberately small. Please keep it that way: fast, predictable, safe, and easy to read in one sitting. The design and the reasons for it are in [`docs/plan/`](docs/plan/00-overview.md); the decisions that govern the code are in [ADR-002](docs/plan/15-final-decisions.md).

## The rules that shape every change

**1. Exactly five workflow modules.** `src/commands/` contains `ship.rs`, `agent.rs`, `workspace.rs`, `rebase.rs` and `project_setup.rs` — nothing else. Each has its own purpose, an identity doc block at the top (name, description, responsibility), and an independent handler. `work setup` (`src/setup.rs`) and the registry commands (`src/repo.rs`) are utilities, and the TUI (`src/tui/`) is a layer above the commands; none of them lives in `commands/`.

**2. Every new file, command, dependency, option or abstraction needs a reason.** Before adding one, answer in the pull request: *what single responsibility does it own, why can that not live in an existing module, and does it reduce complexity, duplication, risk or a platform problem?* If there is no strong answer, do not add it. A fifth feature module needs the reason written into `docs/plan/02-architecture.md` first. Do not split a file just to hold a few lines.

**3. One shared Claude runner.** `agent`, `rebase` and `project_setup` use `services/claude_runner.rs` and nothing else to reach Claude. They only build a task and call `claude_runner::run`. If a command ever starts a process for Claude, builds its flags, or writes a task report itself, that is a review failure. There must never be a second runner.

**4. Claude Code is the only agent, and stream-json over stdin is the only transport.** No other AI CLI, no provider setting, no generic agent abstraction. The prompt goes over stdin, never on a command line. Only flags the installed CLI documents are used (probed from `--help`). **Never pass `--fallback-model`, `--dangerously-skip-permissions` or `bypassPermissions`.** WORK never reads or edits Claude's settings.

**5. The preamble and the tool policy are mandatory.** `PREAMBLE` is prepended to every Claude task by the runner and `claude_runner::policy` decides what each kind of task may run; there is no switch. Do not weaken them. The preamble is an instruction, not a sandbox, and the docs must keep saying so.

**6. WORK never writes to GitHub.** The only GitHub access is the read-only `gh pr view --json …` in `services/github.rs`. No comments, reviews, edits, merges or API calls. A test guards this; keep it passing.

**7. Safety defaults.** Never force-push in `ship`; the only force a rebase may use is `--force-with-lease` pinned to a known commit. Never `reset --hard`, `clean`, stash or discard the user's work. Never overwrite or delete an existing path. Never `--no-verify`. Use argument arrays and `shell=False`-style process APIs, never a shell string. Report real outcomes: no success message for something that failed, no "Copied" for a failed copy, no "completed" for a run with refused actions.

**8. Keep the dependency list tiny.** Current runtime dependencies: `clap`, `serde`, `serde_json`, `directories`, `which`, `thiserror`, `ctrlc`, `percent-encoding`, `rusqlite` (bundled SQLite: the one local database), `toml` (`config.toml`) and `ratatui` with its `crossterm` backend (the TUI). Do not add a library to wrap a few lines of standard-library code. No GUI, web server, daemon, background process, telemetry or plugin system.

**9. Windows and Linux only (v1).** Both must work; paths, processes and terminals differ, so say which you tested. macOS and other architectures are out of scope.

## Code layout and style

* `commands/*` talk to the user; `services/*` return data or errors and never prompt (the one exception is the runner's terminal-mode question, which goes through a `Prompter`). Commands never call each other.
* Decision logic (parsers, validators, plan builders, outcome evaluation) is pure and unit-tested next to the code. Process and file code stays thin.
* Errors are typed (`WorkError`) and say *what* failed, *where*, and *what to do next*. Avoid panics for expected user or environment problems.
* Match the surrounding code: comment density, naming, idiom. Output is plain text (no colour, no cursor control).
* Update `docs/plan/`, [`docs/USAGE.md`](docs/USAGE.md) and the README when behaviour changes; keep `CHANGELOG.md` accurate.
* Document every module (`//!` header) and public item (`///`). `cargo test` compiles doc examples, so use ```` ```text ```` fences, never an untagged fence. `tests/consistency.rs` scans source text including comments; the forbidden strings are listed in [AGENTS.md](AGENTS.md#tripwire-tests-that-scan-source-text).

## Commits

* Small, reviewable commits, one logical step each, with a short Conventional Commit style message (`feat(ship): …`, `fix(git): …`, `docs: …`, `test(runner): …`).
* **Never** add an AI attribution or co-author trailer.
* Never rewrite history that others may have seen (no amend, no force-push) and never commit to `main` directly; use a branch and a pull request.

## Testing and verification

Tests live beside the code (`#[cfg(test)]`) and in `tests/`. Integration tests use temporary Git repositories, local bare repositories as "remotes", `WORK_HOME`, and `tests/support/fake_claude.rs` (a test-only Cargo example that stands in for Claude Code; it is never installed or released). The TUI is tested through its pure state machine and ratatui's `TestBackend`. Real Claude runs, real terminals and real GitHub are checked by hand: see the [owner checklist](docs/plan/16-owner-checklist.md).

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test            # plain `cargo test` also builds the fake_claude example the integration tests need
```

### For automated coding agents working on this repository

Start with [AGENTS.md](AGENTS.md) (code map, invariants, tripwire tests, where to change what) and [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

Rules for agents: **do not run** tests, builds, `cargo` commands, installers, release scripts, the `work` binary, `claude`, `gh` or any validation command unless the owner asks for it in the current session; never claim that something builds, passes, or was verified when it was not run; commit to a non-`main` branch unless the owner says otherwise. See [AGENTS.md](AGENTS.md).

## Releases

Releases are made by the owner only: bump the version in `Cargo.toml` and the changelog, push a `v*` tag, review the **draft** release that the workflow creates, and publish it by hand. Nobody else tags or publishes.
