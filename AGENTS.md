# AGENTS.md — guide for AI coding agents

This file is the entry point for any automated agent (Claude Code, Antigravity, Codex, …) working in this repository. Humans should start with [README.md](README.md) and [CONTRIBUTING.md](CONTRIBUTING.md).

**WORK CLI** (`git-gud` crate, binary `work`) is a small native Rust tool for four developer workflows on Windows and Linux: `ship`, `agent`, `workspace`, `rebase`, plus `work setup`. The product goals, in priority order: **fast, safe, terminal-safe, simple, cross-platform, small.**

## 1. Read this first: the rules for agents

1. **Do not execute anything unless the owner tells you to in the current session.** That means no `cargo` of any kind (`build`, `check`, `test`, `fmt`, `clippy`, `generate-lockfile`), no installers, no release scripts, no `work` binary, no `agy`, no `gh`, no validation commands. Read and write files, review by reading, and use Git only to inspect and commit. The owner runs the checks ([owner checklist](docs/plan/16-owner-checklist.md)). If the owner does ask you to run something, report the real output, failures included.
2. **Never claim something builds, passes or was verified when it was not run.** The code has been written and reviewed by reading only; see [Verification status](#7-verification-status).
3. **Commits:** small, one logical step each, Conventional Commit style (`feat(ship): …`, `fix(git): …`, `docs: …`, `test(runner): …`). **Do not add an AI attribution or `Co-Authored-By` trailer.** Never commit to `main`, amend, force-push or rewrite shared history. Work on a branch (currently `impl/work-cli`).
4. **Releases are the owner's job.** Never tag, publish or edit the release workflow's draft-only behaviour.
5. **Every new file, command, dependency, option or abstraction needs a stated reason** (single responsibility, why it cannot live in an existing module, what complexity or risk it removes). If there is no strong reason, do not add it.

## 2. Repository map

```text
src/
  main.rs            entry point: parse → dispatch → exit code. No feature logic.
  lib.rs             library crate `git_gud` (tests call the same handlers as the binary)
  cli.rs             clap command tree, flags and --help text. Nothing else.
  errors.rs          WorkError + the exit-code mapping + io_err helper
  ui.rs              plain-text output helpers and the Prompter trait (stdin implementation)
  paths.rs           platform directories, ~ expansion, atomic_write, WORK_HOME override
  config.rs          Config schema, validation, load/save, malformed-file backup
  setup.rs           `work setup` (a utility, deliberately NOT in commands/)
  worker.rs          hidden `work __worker <id>`: the process that actually runs one Agy session
  commands/          THE FOUR FEATURE MODULES — and nothing else
    ship.rs          Name: Ship Git Changes
    agent.rs         Name: Run Agy Prompt
    workspace.rs     Name: Create Branch Workspaces
    rebase.rs        Name: Rebase and Update PR
  services/          shared logic used by the commands; never prompts the user
    git.rs           the single Git process boundary + pure parsers
    github.rs        read-only `gh pr view` (the only GitHub access)
    agy_runner.rs    THE shared Agy runner (parent side) — the only way to reach Agy
    agy_events.rs    pure stream-json parsing and outcome evaluation
    sessions.rs      session folders, status files, retention, UTC timestamps
    terminal.rs      open exactly one new terminal window
    clipboard.rs     copy with an honest result
    workspace_plan.rs  pure URL parsing, name validation, plan building for `workspace`
  prompts/
    global_pre_prompt.md   prepended to EVERY Agy task, no switch
    rebase.md              the rebase task template
tests/               integration tests; support/fake_agy.rs is a test-only stand-in for Agy
scripts/             install.ps1 (Windows) and install.sh (Linux) — prebuilt-binary installers
.github/workflows/   release.yml — tag-triggered, builds binaries, creates a DRAFT release only
docs/ARCHITECTURE.md   code-accurate map: data flow, invariants, per-module notes (read this next)
docs/USAGE.md          full user-facing command reference and troubleshooting
docs/plan/             design documents and decisions (ADR-002 = 15-final-decisions.md governs)
docs/spec/             the original Python specification — HISTORICAL, do not follow
```

Dependency direction: `main → cli → commands/*, setup, worker`; `commands/* → services/*`; `agent` and `rebase → agy_runner → agy_events, sessions, terminal, clipboard`. **Commands never call each other.** Details and diagrams: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## 3. Architectural invariants (do not weaken)

| # | Invariant | Where it is enforced |
|---|---|---|
| 1 | Exactly four feature modules in `src/commands/`; each starts with an identity block (`Name:`, `Description:`, `Responsibility:`) and has an independent `main()` handler. | `tests/consistency.rs` |
| 2 | **One shared Agy runner.** `agent` and `rebase` only build a task and call `agy_runner::run(`. They never start a process, open a terminal, or touch sessions or the clipboard. | `tests/consistency.rs` |
| 3 | **Agy only, stream-json only.** The prompt goes over stdin as one JSON `user` event, never on argv. No `--print` fallback, no other agent, no provider setting. Never `--dangerously-skip-permissions`. | review; ADR-002 F2/F5 |
| 4 | **WORK never reads or writes Agy's settings.** | `tests/consistency.rs` |
| 5 | **WORK never writes to GitHub.** The only GitHub call is read-only `gh pr view` in `services/github.rs`. | `tests/consistency.rs` |
| 6 | `GLOBAL_PRE_PROMPT` is prepended to every task; the worker refuses to start Agy otherwise. It is an *instruction*, not a sandbox, and docs must keep saying so. | `worker.rs`, tests |
| 7 | Run outcome comes from **structured facts** (exit code, `result.status`, refused actions, and for rebase the real Git state), never from Agy's wording. States: `completed`, `incomplete`, `failed`, `interrupted`. | `agy_events.rs`, `worker.rs` |
| 8 | Safety defaults: `ship` never force-pushes, amends, stashes, resets or uses `--no-verify`; `rebase` may only use `--force-with-lease` pinned to a known commit; existing paths are never overwritten or deleted; no shell strings — always argument arrays. | `git.rs`, `ship.rs`, tests |
| 9 | Honest reporting: no success line for a failure, no "Copied" for a failed copy, no "completed" for a run with refused actions. | review |
| 10 | Tiny dependency list: `clap`, `serde`, `serde_json`, `directories`, `which`, `thiserror`, `ctrlc`, `percent-encoding`; `arboard` (Windows), `libc` (Unix); dev: `tempfile`. No GUI, server, database, daemon, telemetry, plugin system or TUI framework. | `Cargo.toml`, review |
| 11 | Windows **and** Linux x86-64 must both work. macOS and other CPUs are out of scope for v1. | review |

### Tripwire tests that scan source text

`tests/consistency.rs` reads every file under `src/` as plain text, **comments included**. To avoid breaking `cargo test` with a doc comment:

* Never write `.gemini`, `antigravity-cli`, `settings.json`, `which("gh")` or `Command::new("gh")` anywhere in `src/` (the last two are allowed only as real code in `services/github.rs`). Say "Agy's settings file" instead.
* `agy_runner::command(` may appear only in `agy_runner.rs` and `worker.rs`.
* `commands/agent.rs` and `commands/rebase.rs` must not contain the text `std::process` and must contain `agy_runner::run(`.
* `commands/mod.rs` must declare exactly `agent`, `rebase`, `ship` and `workspace` (one `pub mod x;` line each, in that order), and the directory must hold exactly `agent.rs mod.rs rebase.rs ship.rs workspace.rs`.
* Release asset names must agree between `Cargo.toml`, both installers and `release.yml`; every action in `release.yml` must be pinned to a full commit SHA with a ` # v…` comment; the workflow may only build and create a **draft** release.

## 4. Conventions

* **Layering.** `commands/*` talk to the user; `services/*` return data or typed errors and never prompt (the one exception is the runner's terminal-mode question, which goes through a `Prompter`). Decision logic (parsers, validators, plan builders, outcome evaluation) is pure and unit-tested next to the code; process and file code stays thin.
* **Errors.** Return `WorkError` (see `errors.rs`) with a message that says *what* failed, *where*, and *what to do next*. Avoid panics for expected user or environment problems. Exit codes: `0` success · `1` failed · `2` invalid input · `3` precondition not met · `4` partial result · `130` cancelled/interrupted.
* **Processes.** Every Git call goes through `services/git.rs` (`run_git`: never a shell, always `current_dir`, `GIT_OPTIONAL_LOCKS=0`). Use argument arrays everywhere.
* **Output.** Plain text only: `WORK / SHIP`-style headings, `✓` / `!` / `✗` lines, no colour, no cursor control, no raw mode. Result lines go to stdout, warnings and errors to stderr. A missing answer on a non-TTY stdin is an error that names the flag to use, never a hang.
* **Handlers.** Each feature exposes `pub fn main(args, cfg) -> Result<u8>` (builds the stdin prompter) and `pub fn run(args, cfg, prompter)` (used by tests with a scripted prompter).
* **Config & paths.** Config is `config.json` under the platform config dir; sessions under the cache dir; `WORK_HOME` relocates both (tests use it). Writes go through `paths::atomic_write`. Nothing is ever written into the user's repositories.
* **Rust docs.** Every module starts with a `//!` header (responsibility, callers, invariants, pointer to the matching `docs/plan/*.md`). Document public items with `///`. **`cargo test` compiles doc examples:** use ```` ```text ```` fences, never an untagged fence or a 4-space-indented block. Use `//` (not `///`) for comments inside function bodies. Match the surrounding comment density.
* **Style.** `cargo fmt` defaults; `clippy -D warnings` must stay clean. Match the surrounding naming and idiom.

## 5. Common tasks — where to change what

| Task | Touch | Also update |
|---|---|---|
| Add or change a flag | `src/cli.rs` (the `///` on the field is the `--help` text), then the command's `run` | `docs/USAGE.md`, `CHANGELOG.md`, `tests/` (and `README.md` if it lists the flag) |
| Change a Git behaviour | `src/services/git.rs` (add a pure parser + unit test first) | `docs/plan/04-ship.md` or `08-rebase.md` if the flow changes |
| Change what Agy is told | `src/prompts/global_pre_prompt.md` or `rebase.md` | `docs/USAGE.md` "global pre-prompt" section, `docs/plan/05`/`08` |
| Change how Agy output is judged | `src/services/agy_events.rs` (pure) + fixtures in its tests | `docs/plan/05-agy-runner.md`, `13-agy-facts.md` |
| Change workspace URL rules | `src/services/workspace_plan.rs` | `docs/plan/07-workspace.md`, `docs/USAGE.md` |
| Add a config key | `src/config.rs` (struct, default, `validate`, test), `src/setup.rs` | `docs/plan/03-cli-and-config.md`, `docs/USAGE.md` |
| Add an exit-code case | `src/errors.rs` (+ its test) | `docs/USAGE.md` exit-code table, `docs/ARCHITECTURE.md` |
| Change install or release | `scripts/*`, `.github/workflows/release.yml` (keep asset names in sync) | `docs/plan/09-install-and-release.md`, `tests/consistency.rs` |
| Add a dependency | `Cargo.toml` — needs a written reason in the PR | invariant 10 above, `CONTRIBUTING.md` |
| Add a *fifth* feature module | Needs the reason written into `docs/plan/02-architecture.md` **first** | `tests/consistency.rs`, this file |

## 6. Testing (run by the owner)

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test      # builds the fake_agy example that tests/runner.rs and tests/rebase.rs need
```

* Unit tests sit beside the code in `#[cfg(test)]` modules; integration tests are in `tests/` (`ship`, `workspace`, `runner`, `rebase`, `consistency`).
* Integration tests use temporary directories, `WORK_HOME`, local bare repositories as the "remote" and `tests/support/fake_agy.rs`. They never touch real configs, Agy, clipboards or GitHub, but they do start real `git` processes.
* Things only the owner can check (real Agy, terminals, clipboard, GitHub, installers) are listed in [docs/plan/16-owner-checklist.md](docs/plan/16-owner-checklist.md).

## 7. Verification status

The code is **complete but unverified**: it was written and statically reviewed (see [docs/plan/17-static-review.md](docs/plan/17-static-review.md)) without compiling or running anything. Expect compile errors or test failures on the first `cargo build` / `cargo test`, and fix them with ordinary commits. `Cargo.lock` is intentionally not committed yet (`cargo generate-lockfile` is an owner step); the release workflow refuses to run without it. No release has been published.

## 8. Where to find the reasons

Start at [docs/plan/00-overview.md](docs/plan/00-overview.md) (reading order and which documents govern). The decisions that currently govern the code are [ADR-002](docs/plan/15-final-decisions.md); the executable roadmap is [11-roadmap.md](docs/plan/11-roadmap.md); facts about Agy are in [13-agy-facts.md](docs/plan/13-agy-facts.md). `docs/spec/` is historical and mentions Python, `agy --print` and rule sets that no longer apply — never follow it.
