# Architecture

A code-accurate map of WORK CLI for contributors and AI agents. It describes what the code **is**; the reasons behind it live in [`docs/plan/`](plan/00-overview.md) (the Claude and TUI upgrade: [18-claude-tui-upgrade.md](plan/18-claude-tui-upgrade.md)). Rules for changing it: [CONTRIBUTING.md](../CONTRIBUTING.md) and [AGENTS.md](../AGENTS.md).

**Contents**

1. [Shape of the program](#shape-of-the-program)
2. [Layers and dependency direction](#layers-and-dependency-direction)
3. [Life of a command](#life-of-a-command)
4. [The Claude run pipeline](#the-claude-run-pipeline)
5. [TUI architecture](#tui-architecture)
6. [Module reference](#module-reference)
7. [Database schema and migrations](#database-schema-and-migrations)
8. [Cross-cutting rules](#cross-cutting-rules)
9. [Tests and what guards what](#tests-and-what-guards-what)
10. [Platform differences](#platform-differences)
11. [Verification status](#verification-status)

---

## Shape of the program

* One Cargo package, `git-gud`, with a **library** (`git_gud`) and a thin **binary** (`work`). Integration tests call the same handlers as the real command line.
* Claude Code (`claude -p`, stream-json) is the **only** AI agent. There is no other agent, no provider setting, no terminal-window or clipboard machinery and no worker process.
* Five workflow modules under `src/commands/` (`ship`, `agent`, `workspace`, `rebase`, `project_setup`), a TUI under `src/tui/`, shared logic under `src/services/`, and top-level utilities: `repo.rs` (`work repo`, `work db`), `setup.rs` (configuration) and the plumbing (`cli`, `config`, `errors`, `paths`, `ui`).
* One local SQLite database (`~/.work/work.db`, SQLite compiled in via `rusqlite` `bundled`) holds the repository registry, task *metadata*, settings and task workspaces. Full Claude outputs are Markdown files in `<repo>/.work/history/`.
* No daemon, no server, no telemetry. Every run is a short-lived process; the TUI is the same process with background threads for long jobs.

## Layers and dependency direction

```text
main ─► cli ─► commands/{ship, agent, workspace, rebase, project_setup}, repo, setup, tui

commands/ship ───────────► services/git, ui, config
commands/workspace ──────► services/workspace_plan, services/git, ui, config
commands/rebase ─────────► services/git, services/github, services/claude_runner
commands/agent ──────────► services/claude_runner
commands/project_setup ──► services/claude_runner, registry, repo_scan, history, git
repo ────────────────────► services/registry, db, repo_scan, git, commands/project_setup

services/claude_runner ──► claude_events, history, summary, sanitize, registry, db, clock

tui/mod ─► tui/app (pure state + keys) ─► tui/view (drawing), tui/tree, tui/jobs
tui/jobs ► the same functions as the CLI: agent::execute, project_setup, main_repos,
           task_workspaces, registry, workspace_store
```

| Layer | May | May not |
|---|---|---|
| `commands/*` | talk to the user (prompts, output), call services | call each other; start a Claude process themselves; write reports or database rows for Claude tasks |
| `services/*` | return data or typed errors; run processes through their own boundary | prompt the user |
| `tui/app.rs`, `tui/view.rs` | decide / draw | any I/O (`app` is pure; `view` only reads state) |
| `tui/mod.rs`, `tui/jobs.rs` | own the terminal, database, Git, filesystem and threads on the TUI's behalf | implement a workflow of their own |
| pure modules (`claude_events`, `summary`, `sanitize`, `workspace_plan`, parsers in `git`) | — | do I/O |

`repo.rs` calls `commands::project_setup` for `work repo setup/sync`; that is the one place a non-command calls a command, and it is a thin pass-through.

## Life of a command

1. `main.rs` parses arguments with clap (`cli.rs`). With **no subcommand**: if stdin and stdout are terminals it runs `tui::run`; otherwise it prints help and exits 0.
2. For every command except `setup` (which loads the file tolerantly itself) and `db`, `config::load()` reads `~/.work/config.toml` (missing file ⇒ defaults, or a one-time import of the first release's JSON config; malformed ⇒ a `Precondition` error pointing at `work setup`).
3. The handler runs: `pub fn main(args, cfg) -> Result<u8>` builds a `StdinPrompter` and calls `pub fn run(args, cfg, prompter)`; tests call `run` with a `ScriptedPrompter`.
4. Any `Err(WorkError)` is printed by `ui::error` and mapped to an exit code by `WorkError::exit_code()`. A handler that finishes with a partial result returns its code (for example `4`) as `Ok(code)`.

Exit codes: `0` success · `1` failed · `2` invalid input · `3` precondition not met · `4` partial / incomplete · `130` cancelled / interrupted.

## The Claude run pipeline

`agent`, `rebase` and `project_setup` (setup and sync) differ only in the task text, the `TaskKind` (which picks the tool policy) and an optional read-only verification. Everything else is `claude_runner::run`.

```text
work agent / work rebase / work repo setup|sync / TUI keys 2, 3, 5, 6
   │  build the task text (agent: user's prompt · rebase: prompts/rebase.md filled in
   │                       · setup/sync: prompts/setup.md, sync.md)
   ▼
claude_runner::run(RunRequest { kind, task, repo, verify, cancel, progress })
   │ 1. detect(): locate claude (config path or PATH) → `--version`, `--help` probe
   │    check_auth(): `claude auth status` (only an explicit "not logged in" stops here)
   │    ── errors up to here are `Err`: nothing was spent, nothing recorded ──
   │ 2. history::ensure_dirs → <repo>/.work/history/, `/.work/` in .git/info/exclude
   │    history::reserve_report → YYYY-MM-DD-NNN.md (create_new, never overwritten), `running` stub
   │    registry::insert_task (status running)
   │ 3. compose_prompt = PREAMBLE + summary instructions + nonce-marked untrusted task + reminder
   │    task_args = claude -p --model --effort --output-format stream-json --verbose
   │                --permission-mode acceptEdits --permission-prompts none --strict-mcp-config
   │                --disable-slash-commands --no-session-persistence
   │                --allowedTools <policy(kind).allowed> --disallowedTools <policy(kind).denied>
   │                (only flags `--help` documents; a missing one becomes a note in the report)
   │    prompt on stdin; stream events (claude_events::parse_line_events); keep the complete output
   │    (8 MB cap), activity lines (500), stderr (64 KB); cancel flag → kill, keep what exists
   │ 4. facts = exit code + `result` event (is_error/subtype) + permission denials + interrupted
   │    outcome = claude_events::evaluate(facts)          ◄── never from Claude's wording
   │    caller's verify(): rebase → git::rebase_report; setup → HEAD unchanged, .env* untouched,
   │                       environment.md written. May downgrade Completed → Failed.
   │ 5. summary: <work-summary> block → else second tiny no-tools call (completed runs only)
   │             → else fixed fact-based sentences (failed/interrupted always)
   │    sanitize::redact on everything stored; history::render → atomic write of the report
   │    registry::finish_task (status, report path, EN/AR summary)
   ▼
RunReport { state, reason, summary, report_path, ... } · exit code 0 / 4 / 1 / 130
```

**Run states and exit codes:** `completed` → 0 · `incomplete` (finished but actions were refused) → 4 · `failed` → 1 · `interrupted` → 130. After step 2 every problem is recorded in the report and the database and returned as a finished `RunReport`; a task never silently disappears.

**Tool policy** (`claude_runner::policy(kind, extra)`): `agent` gets read-only Git plus `claude.allowed_tools`; `rebase` adds `git fetch/rebase/add` and exactly `git push --force-with-lease=*`; `setup`/`sync` get `Bash`/`PowerShell` with global installs, publish, `git push/commit` and `gh` denied; every kind has the common deny list (`sudo`, `git reset/clean/stash/restore/checkout`, forced pushes, `rm -r`, system package managers ...). Deny wins; anything not allowed is refused, because `-p` mode cannot ask. This plus the preamble is an allow-list and an instruction, **not a sandbox**.

## TUI architecture

```text
event loop (tui/mod.rs)                     pure state machine (tui/app.rs)
  read key / resize / job message  ──key──►  App::handle_key(KeyEvent) -> Vec<Effect>
  ◄── effects ──────────────────────────────  (state change + things to do)
  perform effects:
    Interactive (ship/rebase/workspace) ► suspend terminal, run handler, resume, discard queued keys
    Job(JobSpec) ───────────────────────► tui/jobs.rs thread (own Db connection, own cancel flag)
    OpenFile / OpenReport / SaveRoots / PlanCreate ... ► filesystem, database
  redraw only when something changed ──►  tui/view.rs render(frame, &App)
```

* **Pure `App::handle_key` → `Effect`s.** `app.rs` has no terminal, database or Git access. Every shortcut (`SHORTCUTS`, which also feeds the legend and help), every screen (`Main`, `Help`, `History`, `Viewer`, repository `Picker`, `Input`, project `Select`, `Confirm`, `Paths`, `Busy`, `Result`) and the busy lockout are tested by feeding keys. A test asserts that every shortcut in `SHORTCUTS` does something.
* **Busy lockout, no duplicate execution.** Starting a job switches the screen to `Busy` *inside* `handle_key`, in the same call that returns the effect. From then on only `Esc` / `Ctrl+C` (cancel) are accepted, so repeated presses cannot start an action twice. Only plain presses count; modifier combinations are not shortcuts.
* **Terminal guard and panic hook.** The terminal is entered and left in one place (raw mode, alternate screen, bracketed paste). A `TerminalGuard` restores it on normal exit, error return and `?` propagation; a panic hook installed once restores it on panic as well (it also runs with `panic = "abort"`). Only key *presses* are handled (Windows also reports releases); the mouse is unused. Interactive commands leave the terminal completely and come back.
* **Jobs** (`tui/jobs.rs`): one thread per long operation (Claude agent task, setup for all repositories, dependency sync, startup/manual update, create/rename/remove of a task workspace) reporting progress lines and one final `Outcome` over a channel. Cancelling sets a shared flag: Claude is killed (output kept), loops stop before their next repository, a workspace creation is rolled back by the service. At most one job runs at a time.
* **Redraws** happen only after a key, a resize, a job message or a spinner tick while busy; an idle TUI uses no CPU. `view.rs` computes the layout from the frame size on every draw and degrades to a one-line hint on a tiny terminal.
* **File tree** (`tui/tree.rs`): a flat, lazily expanded list; directories are read only when opened, `.git` is never listed, one folder shows at most a fixed number of entries.

## Module reference

### Top level

| File | Responsibility | Entry points |
|---|---|---|
| `main.rs` | Parse → dispatch → exit code. Bare `work` → TUI (or help without a terminal). | `main`, `dispatch` |
| `lib.rs` | Declares the modules so tests share the binary's code. | — |
| `cli.rs` | The clap command tree. The `///` on each field/variant is the `--help` text. | `Cli`, `Command`, `RepoCommand`, `*Args` |
| `errors.rs` | `WorkError` and its exit-code mapping; `io_err("doing x")` helper. | `WorkError`, `Result`, `io_err` |
| `ui.rs` | Plain-text output (`heading`, `info`, `ok`, `warn`, `fail`, `error`, `print_run`), the `Prompter` trait and run-progress printing. Result lines → stdout, warnings/errors → stderr. A closed stdin is an error naming the flag to pass, so scripts never hang. Multi-line input ends at a line containing only `.`. | `Prompter`, `StdinPrompter`, `ScriptedPrompter`, `print_run` |
| `paths.rs` | `~/.work` (`WORK_HOME` override), `config_file`, `db_file`, `reports_dir`, `~` expansion, lexical normalisation, **`atomic_write`** (temp file + `sync_all` + rename), `canonical_clean` (no `\\?\` prefix). | `data_dir`, `config_file`, `db_file`, `reports_dir`, `atomic_write` |
| `config.rs` | `Config` (`claude`, `git`, `workspace`), validation, load/save as TOML. `deny_unknown_fields`; a malformed file is copied aside and never deleted; one-time import of the first release's JSON config. | `load`, `load_from`, `load_for_setup`, `save`, `validate`, `import_legacy` |
| `setup.rs` | `work setup`, `--show`, `--reset`. Defaults are the current values, so Enter changes nothing. The Claude path is asked only when `claude` is not on `PATH`. | `main`, `run` |
| `repo.rs` | `work repo add/list/remove/open/info/scan/setup/sync` and `work db`. Removing a repository deletes only its registration. `register` is the one validated "add a repository" function (CLI, scan and TUI share it). | `main`, `register`, `db_main` |

### `commands/` — the workflows

Each starts with an identity block (`Name:`, `Description:`, `Responsibility:`) and exposes `main` + `run`.

| Module | Flow | Notes |
|---|---|---|
| `ship.rs` — *Ship Git Changes* | preflight (read-only) → preview changes → (on the base branch) ask for a branch name → stage → show staged summary and warnings → ask for message → show plan → **one** confirmation → create branch → commit → push → verify push | Never force-pushes, amends, stashes, resets, uses `--no-verify`, or pushes the base branch. Cancel leaves only staged files. A push failure after the commit exits `4`. |
| `agent.rs` — *Run Claude Prompt* | get the task (flag, file, pipe or interactive) → resolve the repository → `claude_runner::run(` | No process, report or database code. `execute` is the part the TUI calls. |
| `workspace.rs` — *Create Branch Workspaces* | ask → `duplicate_problems` → conflict questions → `print_plan` → **one** confirmation → `execute` | Unchanged by the upgrade. Every clone is verified (branch and `origin`); nothing is rolled back; some failures ⇒ `4`, all ⇒ `1`. |
| `rebase.rs` — *Rebase and Update PR* | locate/probe Claude → read-only preflight (+ `git fetch`) → resolve the base (`--base` or the open PR are *confirmed*) → refuse a base branch, missing refs, or a branch behind/diverged → exit 0 if already contains the base → ask "Launch Claude?" → fill `prompts/rebase.md` → `claude_runner::run(` with a `Verification` built from a `RebaseExpect` | The pinned `--force-with-lease` is the only push the tool policy permits. Git is re-checked after the run. |
| `project_setup.rs` — *Claude Project Setup* | for each registered repository: clone if missing → snapshot `HEAD` and `.env*` → run Claude (`prompts/setup.md`) → verify guards → record status and dependency fingerprint → combined report in `~/.work/reports/`; `sync_one` does the same with `prompts/sync.md` | Per-repository failures are isolated. Never runs automatically after `git pull`. |

### `services/`

| File | Responsibility | Entry points |
|---|---|---|
| `git.rs` | **The single Git process boundary.** One private builder creates every `git` command (never a shell, always `current_dir`, `GIT_OPTIONAL_LOCKS=0`). Pure parsers. There is no force-push in this file. Non-UTF-8 file names are refused. `commit` feeds the message on stdin and never uses `--no-verify`. | `run_git`, `run_git_ok`, `run_git_inherit`, `parse_status_v2`, `repo_info`, `status`, `default_branch`, `choose_base`, `detect_base`, `switch_create`, `stage_paths`, `commit`, `push_args`, `verify_push`, `clone_branch`, `clone_local_copy`, `rebase_report`, `evaluate_report`, `RebaseExpect` |
| `github.rs` | The only GitHub access: read-only `gh pr view --json ...`. Every failure becomes `PrLookup::NotAvailable(reason)` so `rebase` can fall back. | `view_current_pr`, `parse_pr_json`, `PrLookup` |
| `claude_runner.rs` | **The shared Claude runner**: probe, auth check, tool `policy`, argument building, prompt composition, process and stream handling, cancel, verification hook, summary call, report and database records. | `run`, `RunRequest`, `RunReport`, `TaskKind`, `policy`, `detect`, `task_args`, `compose_prompt`, `fill_template` |
| `claude_events.rs` | **Pure** parsing of stream-json lines and evaluation of a finished run. Unknown events and fields are ignored. Exit 0 alone is never success. | `parse_line`, `evaluate`, `RunFacts`, `RunState`, `Outcome` |
| `history.rs` | `<repo>/.work/`: unique `YYYY-MM-DD-NNN.md` reports (`create_new`), running stub, rendering, `/.work/` in `.git/info/exclude`. The only place WORK writes inside a repository. | `ensure_dirs`, `reserve_report`, `render`, `write_report` |
| `summary.rs` | **Pure** bilingual `## Result`: `<work-summary>` extraction/validation, fact-based fallbacks, outcome-aware combination. At most 3 bullets per language. | `extract`, `parse_block`, `fallback`, `for_outcome`, `Summary` |
| `sanitize.rs` | **Pure** `strip_ansi` and `redact` (keys, tokens, credential-looking pairs, secret environment values). | `strip_ansi`, `redact` |
| `db.rs` | Opening `~/.work/work.db`, `MIGRATIONS`, `PRAGMA user_version`, corruption recovery (`work.db.corrupt-<ms>`), integrity check. | `Db::open`, `Db::open_at`, `Db::open_memory`, `MIGRATIONS` |
| `registry.rs` | Typed queries over repositories, tasks and settings; `Roots` (the two directories and switches). | `add_repository`, `remove_repository`, `list_repositories`, `insert_task`, `finish_task`, `list_tasks`, `load_roots`, `save_roots` |
| `workspace_store.rs` | Typed records of `workspaces` and `workspace_repos`. No filesystem or Git. | `Workspace`, `WorkspaceRepo`, `Status`, `set_status` |
| `main_repos.rs` | Initialise (discover, validate, clone missing) and safely update (fetch + fast-forward only) the main repositories. Failures isolated per repository; offline switch; network timeouts. | `initialize`, `initialize_one`, `update_main`, `update_all`, `add_project` |
| `env_files.rs` | Copies a main repository's ignored `.env*` files into a new worktree: pure name filter, `create_new` copies, ignored-by-Git check, report of file names only. | `is_env_file_name`, `select_env_paths`, `discover`, `propagate`, `EnvReport` |
| `task_workspaces.rs` | Plan (validate everything first), create (transactional worktrees with rollback of only what it created), rename (preview + undo), move (DB only), remove (refuses when dirty, never `--force`). | `parse_task_name`, `plan_create`, `create`, `plan_rename`, `rename`, `plan_remove`, `remove`, `move_to` |
| `repo_scan.rs` | Find repositories below a folder; dependency manifest fingerprint and sync status. Read-only. | `find_repositories`, `fingerprint`, `sync_status` |
| `clock.rs` | UTC timestamps and dates without a date-time dependency. | — |
| `workspace_plan.rs` | **Pure** planning for `work workspace`: URL parsing, name validation, destination naming, conflict detection, execution plan. | `parse_source`, `validate_segment`, `destination_name`, `detect_conflicts`, `build_exec_plan` |
| `mod.rs` | Module list and the services table. | — |

### `tui/`

| File | Responsibility |
|---|---|
| `mod.rs` | Event loop, terminal guard, panic hook, effect execution (database, Git, files, jobs), suspend/resume for interactive commands. Entry: `run`, `restore_terminal`. |
| `app.rs` | `App`, `Screen`, `Mode`, `Effect`, `SHORTCUTS` and the pure `handle_key`. |
| `theme.rs` | The design system: palette, styles, panels, size classes, pure footer/dialog layout helpers. |
| `view.rs` | `render(frame, &App)`: header, tree, Git status or workspace details, legend, and every screen. |
| `tree.rs` | Lazily expanded file tree of the selected repository. |
| `jobs.rs` | Background jobs and their progress/outcome messages. |

### `prompts/`

`claude_preamble.md` (prepended to every task), `rebase.md`, `setup.md`, `sync.md`. Included with `include_str!`.

## Database schema and migrations

`PRAGMA user_version` records how many entries of `db::MIGRATIONS` have been applied. Each migration runs in its own transaction, so a failed one changes nothing. **Append new migrations; never edit an applied one.** A database written by a newer WORK (higher `user_version`) is refused untouched. Currently there is one migration:

| Table | Columns | Notes |
|---|---|---|
| `repositories` | `id` PK AUTOINCREMENT, `name`, `path` UNIQUE, `remote_url`, `default_branch`, `last_branch`, `registered_at`, `last_opened_at`, `last_setup_status`, `last_setup_at`, `deps_fingerprint`, `project_type`, `branch_prefix` | The registry. |
| `tasks` | `id`, `repository_id` → `repositories` ON DELETE SET NULL, `repo_name`, `repo_path`, `task_type`, `prompt`, `model`, `started_at`, `finished_at`, `status`, `report_path`, `summary_en`, `summary_ar` | Metadata only; the full output is the Markdown report. Survives repository removal. |
| `settings` | `key` PK, `value` | `main_repos_dir`, `working_dir`, `auto_update`, `offline`, `roots_configured`. |
| `workspaces` | `id`, `name` UNIQUE, `path` UNIQUE, `status` CHECK in (`current`, `old`), `created_at`, `last_opened_at` | One per task folder. |
| `workspace_repos` | `id`, `workspace_id` → `workspaces` ON DELETE CASCADE, `repository_id` → `repositories` ON DELETE SET NULL, `project_name`, `dir_name`, `path`, `branch`, `created_at`, UNIQUE (`workspace_id`, `dir_name`) | One per worktree. |

Indexes: `idx_tasks_repository`, `idx_tasks_started`, `idx_tasks_status`, `idx_repositories_opened`, `idx_workspaces_status`, `idx_workspace_repos_workspace`, `idx_workspace_repos_repository`. Foreign keys are on and a busy timeout is set; each thread opens its own connection. A damaged file is moved to `work.db.corrupt-<unix-ms>` and replaced. Tasks left `running` for 12 hours are marked `interrupted` (`recover_stale_tasks`). Never store passwords, tokens, private keys or `.env` contents.

## Cross-cutting rules

* **Errors say what, where and what next.** `WorkError` variants map to exit codes in one place (`errors.rs`).
* **No shell strings.** Every process is started from an argument array.
* **Never overwrite or delete the user's data.** Atomic writes for WORK's own files; reports are `create_new`; existing paths are skipped or reused by explicit answer only; removing a repository registration or a workspace never forces anything.
* **One Claude runner, structured outcomes.** Run state comes from exit code, result status, refused actions and (for rebase/setup) the real repository state, never from wording. Failed/interrupted runs never use Claude's own wording in the summary.
* **No `--dangerously-skip-permissions`, no `--fallback-model`, no writes to GitHub, no edits to Claude Code's settings.**
* **Nothing runs automatically** after `git pull`; setup and sync are explicit.
* **Secrets:** `sanitize::redact` before anything is written to a report or the database; WORK never reads `.env` contents.
* **Output is plain text** outside the TUI (no colour, no cursor control); terminal escape sequences from Claude are stripped before display or storage.
* **Prompts never hang scripts.** Missing input on a non-TTY is an error naming the flag to pass.

## Tests and what guards what

| Test file | Covers |
|---|---|
| unit tests (`#[cfg(test)]` in each module) | parsers, validators, plan builders, outcome evaluation, summary rules, redaction, config rules, exit-code table, migrations and corruption recovery, TUI key handling and rendering (`TestBackend`) |
| `tests/claude.rs` | the real runner against `fake_claude`: outcomes from structured facts, persistent reports, bilingual summary, database records, interruption, error handling |
| `tests/rebase.rs` | rebase preflight, runner and the post-run Git check against real temporary repositories |
| `tests/setup.rs` | Claude Project Setup: clone missing, never touch existing, independent results, guards (no commits, `.env` untouched, `environment.md` written), SQLite records |
| `tests/main_repos.rs` | initialisation, cloning, validation and the fast-forward-only update |
| `tests/task_workspaces.rs` | worktree creation, conflicts, rollback, Current/Old, rename, safe removal, persistence |
| `tests/ship.rs` | `work ship` on temporary repositories with a local bare remote |
| `tests/workspace.rs` | workspace execution (reuse, `--no-reuse`, existing destinations, partial failures) |
| `tests/consistency.rs` | source-level rules (see AGENTS.md), release asset names, draft-only and SHA-pinned workflow |
| `tests/common/mod.rs` | shared helpers: `WORK_HOME` in a temp folder and a copy of `fake_claude` installed as `claude` |
| `tests/support/fake_claude.rs` | a Cargo *example* standing in for Claude Code (scenarios `success`, `denial`, `error`, `setup`, `rebase`, ...); never installed or released |

Plain `cargo test` builds the example; `cargo test --test <name>` needs `cargo build --example fake_claude` first. All integration tests use temporary directories and `WORK_HOME`, so they never touch a real profile. Anything involving real Claude Code, `gh`, a real terminal or the installers is verified by hand: [owner checklist](plan/16-owner-checklist.md).

## Platform differences

| Area | Windows | Linux |
|---|---|---|
| Claude executable | May be a `.cmd` shim, which cannot receive arguments without a shell (WORK never uses one): set `claude.executable` to the real `claude.exe` | `claude` on `PATH` |
| Terminal | crossterm console backend; key release events are filtered out | crossterm / ANSI |
| File permissions | Inherit the user-profile ACLs | WORK's own data directories and files are made private where the code asks for it (`make_private_dir`, `atomic_write`) |
| Stored paths | `\\?\` prefix removed (`canonical_clean`) | as is |
| Installer PATH | User PATH edited in the registry, entries preserved verbatim | Only prints the line to add |
| Dependencies | `rusqlite` (bundled SQLite, needs a C compiler at build time), `ratatui`/`crossterm` | same |

## Verification status

* **Windows** (`x86_64-pc-windows-gnu` toolchain): built and tested.
* **Linux:** only type-checked with `cargo check --target x86_64-unknown-linux-gnu`; it has not been built, linked or run there.
* **The interactive TUI event loop** was not driven in a real terminal. Key handling and rendering are unit-tested with synthetic keys and ratatui's `TestBackend`.
* Real Claude Code, `gh`, installers and network clones are covered by the owner checklist, not by automated tests.
