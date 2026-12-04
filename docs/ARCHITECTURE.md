# Architecture

A code-accurate map of WORK CLI for contributors and AI agents. It describes what the code **is**; the reasons behind it live in [`docs/plan/`](plan/00-overview.md) (decisions: [ADR-002](plan/15-final-decisions.md)). Rules for changing it: [CONTRIBUTING.md](../CONTRIBUTING.md) and [AGENTS.md](../AGENTS.md).

**Contents**

1. [Shape of the program](#shape-of-the-program)
2. [Layers and dependency direction](#layers-and-dependency-direction)
3. [Life of a command](#life-of-a-command)
4. [The Agy run pipeline](#the-agy-run-pipeline)
5. [Module reference](#module-reference)
6. [Cross-cutting rules](#cross-cutting-rules)
7. [Tests and what guards what](#tests-and-what-guards-what)
8. [Platform differences](#platform-differences)

---

## Shape of the program

* One Cargo package, `git-gud`, with a **library** (`git_gud`) and a thin **binary** (`work`). Integration tests call the same handlers as the real command line.
* Four feature modules under `src/commands/` (`ship`, `agent`, `workspace`, `rebase`), shared logic under `src/services/`, and three non-feature files at the top level: `setup.rs` (configuration), `worker.rs` (the hidden session process) and the plumbing (`cli`, `config`, `errors`, `paths`, `ui`).
* No daemon, no server, no database, no background process. Every run is a short-lived process; the only second process is the **worker**, started in a new terminal window to run Agy.

## Layers and dependency direction

```text
main ─► cli ─► commands/{ship, agent, workspace, rebase}, setup, worker

commands/ship ───────► services/git, ui, config
commands/workspace ──► services/workspace_plan, services/git, ui, config
commands/rebase ─────► services/git, services/github, services/agy_runner
commands/agent ──────► services/agy_runner
services/agy_runner ─► agy_events, sessions, terminal, worker (in-process for --terminal current)
worker ──────────────► sessions, agy_events, clipboard, services/git (rebase post-check)
```

| Layer | May | May not |
|---|---|---|
| `commands/*` | talk to the user (prompts, output), call services | call each other; start processes for Agy; touch sessions or the clipboard |
| `services/*` | return data or typed errors; run processes through their own boundary | prompt the user (single exception: the runner's terminal-mode question, through a `Prompter`) |
| `worker.rs` | run Agy, write the session folder, talk to the user in its own window | be called by a command other than through the runner |
| pure modules (`agy_events`, `workspace_plan`, parsers in `git`) | — | do I/O |

## Life of a command

1. `main.rs` parses arguments with clap (`cli.rs`). With no subcommand it prints help and exits 0.
2. For every command except `setup` and `__worker`, `config::load()` reads the config (missing file ⇒ defaults; malformed ⇒ `Precondition` error pointing at `work setup`).
3. The handler runs: `pub fn main(args, cfg) -> Result<u8>` builds a `StdinPrompter` and calls `pub fn run(args, cfg, prompter)`; tests call `run` with a `ScriptedPrompter`.
4. Any `Err(WorkError)` is printed by `ui::error` and mapped to an exit code by `WorkError::exit_code()`. A handler that finishes with a partial result returns its code (for example `4`) as `Ok(code)`.

Exit codes: `0` success · `1` failed · `2` invalid input · `3` precondition not met · `4` partial · `130` cancelled.

## The Agy run pipeline

`agent` and `rebase` differ only in the task text (and rebase's post-check). Everything else is shared.

```text
work agent / work rebase
   │  build the task text (agent: user's prompt · rebase: src/prompts/rebase.md filled in)
   ▼
agy_runner::run(RunRequest, cfg, prompter)
   │  compose_prompt = GLOBAL_PRE_PROMPT + nonce-marked untrusted task + reminder
   │  create session folder (sessions.rs), write request.json, prune old sessions
   ├─ --terminal current ─► worker::run_session(...)  in this process
   └─ --terminal new/auto ─► terminal::open_worker → new window runs `work __worker <id>`
   │                          runner waits ≤ 25 s for status.json to leave "pending", then returns
   ▼
worker (its own process / window)
   │  validate_request: prompt must begin with GLOBAL_PRE_PROMPT
   │  spawn Agy: agy --input-format stream-json --output-format stream-json
   │             --disable-slash-commands --add-dir <cwd>      (prompt = ONE stream-json user event on stdin)
   │  read stdout events (agy_events::parse_line), show them, tee to stdout.log / combined.log
   │  Ctrl+C: 10 s grace for Agy, then kill; second Ctrl+C kills at once
   │  facts = exit code + result.status + refused actions + interrupted flag
   │  outcome = agy_events::evaluate(facts)           ◄── never from Agy's wording
   │  rebase only: git::rebase_report + evaluate_report may downgrade Completed → Failed
   │  completed/incomplete only: clipboard::copy(response); a copy failure never changes the outcome
   ▼
status.json (final state) · response.txt · exit code 0 / 4 / 1 / 130
```

**Run states and exit codes:** `completed` → 0 · `incomplete` (finished but Agy reported refused actions) → 4 · `failed` → 1 · `interrupted` → 130. A failure before Agy starts is reported as `failed` (exit 1), not as an `Err`.

**Session folder** (`<cache>/sessions/<id>/`): `request.json` (written once by the runner), `status.json` (owned by the worker after start), `stdout.log` (raw events), `stderr.log`, `combined.log` (what the window showed), `response.txt`. Directories and files are owner-only on Unix; old sessions are pruned to `sessions.retain`, and pruning only ever deletes valid-id direct child directories that are finished (or untouched for a day).

**Memory caps** in the worker: 8 MB per line, 4 MB of streamed text, 64 KB of stderr, 100 recorded denials. Raw logs on disk are not capped.

## Module reference

### Top level

| File | Responsibility | Entry points |
|---|---|---|
| `main.rs` | Parse → dispatch → exit code. | `main`, `dispatch` |
| `lib.rs` | Declares the modules so tests share the binary's code. | — |
| `cli.rs` | The clap command tree. The `///` on each field/variant is the `--help` text. Hidden `__worker`. | `Cli`, `Command`, `*Args` |
| `errors.rs` | `WorkError` and its exit-code mapping; `io_err("doing x")` helper. | `WorkError`, `Result`, `io_err` |
| `ui.rs` | Plain-text output (`heading`, `info`, `ok`, `warn`, `fail`, `error`) and the `Prompter` trait. Result lines → stdout, warnings and errors → stderr. A closed stdin is `Cancelled` on a TTY and an `Invalid` error naming the flag otherwise, so scripts never hang. Multi-line input ends at a line containing only `.`. | `Prompter`, `StdinPrompter`, `ScriptedPrompter` |
| `paths.rs` | Platform directories (`WORK_HOME` override), `~` expansion, lexical normalisation, **`atomic_write`** (temp file + `sync_all` + rename; mode `0600` on Unix). | `config_file`, `sessions_dir`, `atomic_write` |
| `config.rs` | `Config` (+ sub-structs), validation, load/save. `deny_unknown_fields`; malformed files are copied to `.bad-<ms>` and never deleted. | `load`, `load_from`, `load_for_setup`, `save`, `validate` |
| `setup.rs` | `work setup`, `--show`, `--reset`. Defaults are the current values, so Enter changes nothing. The Agy-path question is asked only when `agy` is not on `PATH`; the terminal-emulator question only on non-Windows. | `main`, `run` |
| `worker.rs` | The hidden `work __worker <id>` process (see the pipeline above). | `main`, `run_session`, `validate_request`, `exit_code_for` |

### `services/`

| File | Responsibility | Entry points |
|---|---|---|
| `git.rs` | **The single Git process boundary.** One private builder creates every `git` command (never a shell, always `current_dir`, `GIT_OPTIONAL_LOCKS=0`). Intention-named public functions on top; parsers are pure. Network-touching commands in the whole product: `push`, `ls-remote`, `clone`, `fetch`. There is no force-push anywhere in this file. Non-UTF-8 file names are refused (`Precondition`). `commit` feeds the message on stdin with `--cleanup=whitespace`, so a leading `#` survives, and never uses `--no-verify`. | `run_git`, `run_git_ok`, `run_git_inherit`, `parse_status_v2`, `repo_info`, `status`, `choose_base`, `detect_base`, `require_base`, `switch_create`, `stage_paths`, `commit`, `push_args`, `push`, `verify_push`, `clone_branch`, `clone_local_copy`, `rebase_report`, `evaluate_report`, `RebaseExpect` |
| `github.rs` | The only GitHub access: read-only `gh pr view --json number,url,state,baseRefName,headRefName,isCrossRepository`. Every failure becomes `PrLookup::NotAvailable(reason)` (never an error) so `rebase` can fall back. 15 s timeout, prompts disabled, null stdin. | `view_current_pr`, `parse_pr_json`, `PrLookup` |
| `agy_runner.rs` | **The shared Agy runner** (parent side). Builds the prompt, creates the session, launches the worker, waits for start-up. Fixed Agy arguments for both commands; never a shell; on Linux Agy is tied to the worker with `PR_SET_PDEATHSIG`. Prompt cap 1 MiB. | `run`, `RunRequest`, `RunHandle`, `compose_prompt`, `GLOBAL_PRE_PROMPT`, `agy_args` |
| `agy_events.rs` | **Pure** parsing of stream-json lines and evaluation of a finished run. Unknown events become `Event::Other`; unknown fields are ignored. Exit 0 alone is never success. | `parse_line`, `evaluate`, `RunFacts`, `RunState`, `Outcome` |
| `sessions.rs` | Session folders, request/status files, ids (validated before they become paths), retention, UTC timestamps. | `create`, `open`, `prune`, `write_status`, `read_status`, `Session`, `SessionState` |
| `terminal.rs` | Open exactly one new window running `work __worker <id>`. Windows: `CREATE_NEW_CONSOLE`. Linux: needs `WAYLAND_DISPLAY` or `DISPLAY`, first of gnome-terminal, konsole, xfce4-terminal, kitty, alacritty, xterm (or the configured one), own process group. Returns right after spawning. | `open_worker`, `Unavailable` |
| `clipboard.rs` | Copy with an honest result. Windows: `arboard`. Linux: `wl-copy` / `xclip` / `xsel` (Wayland first). Helper stdout/stderr are null so a forking clipboard server cannot hold WORK open. Also `strip_ansi`, used by the worker for everything it shows or logs. | `copy`, `CopyResult`, `strip_ansi` |
| `workspace_plan.rs` | **Pure** planning for `work workspace`: URL parsing, name validation, destination naming, conflict detection, execution plan. | `parse_source`, `validate_segment`, `destination_name`, `detect_conflicts`, `build_exec_plan` |

### `commands/` — the four feature modules

Each starts with an identity block (`Name:`, `Description:`, `Responsibility:`) that `tests/consistency.rs` checks, and exposes `main` + `run`.

| Module | Flow | Notes |
|---|---|---|
| `ship.rs` — *Ship Git Changes* | preflight (read-only) → preview changes → (on the base branch) ask for a branch name → stage → show staged summary and warnings → ask for message → show plan → **one** confirmation → create branch → commit → push → verify push | Cancel leaves only staged files. A push failure after the commit exits `4` with the commit still local. A branch that tracks a remote keeps pushing there. |
| `agent.rs` — *Run Agy Prompt* | get the task (flag, file, pipe or interactive) → resolve cwd → `agy_runner::run(` | Contains no process or session code. |
| `workspace.rs` — *Create Branch Workspaces* | ask → `duplicate_problems` → conflict questions → `print_plan` → **one** confirmation → `execute` | `--yes` skips only the final confirmation. With reuse, the first successful destination of a repo+branch is the source for local copies; a failed local copy is retried from the network. Every clone is verified (branch and `origin`). Nothing is rolled back; some failures ⇒ `4`, all ⇒ `1`. |
| `rebase.rs` — *Rebase and Update PR* | locate Agy → read-only preflight (+ `git fetch`) → resolve the base (`--base` or the open PR are *confirmed*; a configured or detected base must be confirmed by the user) → refuse a base branch, missing refs, or a branch behind/diverged from its remote → exit 0 if it already contains the base → show facts, ask "Launch Agy?" (`--yes` skips only for a confirmed base) → fill `prompts/rebase.md` (`build_task`) → `agy_runner::run(` with a `RebaseExpect` → the worker re-checks the real Git state | Refuses a branch that is behind or has diverged from its remote branch (the pinned `--force-with-lease` would drop commits). |

## Cross-cutting rules

* **Errors say what, where and what next.** `WorkError` variants map to exit codes in one place (`errors.rs`).
* **No shell strings.** Every process is started from an argument array.
* **Never overwrite or delete the user's data.** Atomic writes for WORK's own files; existing workspace paths are skipped or reused by explicit answer only.
* **Output is plain text.** No colour, cursor control or raw mode; terminal escape sequences from Agy are stripped before display or logging.
* **Honest reporting.** Success lines only for real success; "Copied" only after a real copy; "completed" only without refused actions.
* **Prompts never hang scripts.** Missing input on a non-TTY is an error naming the flag to pass.

## Tests and what guards what

| Test file | Covers |
|---|---|
| unit tests (`#[cfg(test)]` in each module) | parsers, validators, plan builders, outcome evaluation, config rules, exit-code table |
| `tests/ship.rs` | `work ship` on temporary repositories with a local bare remote |
| `tests/workspace.rs` | workspace execution (reuse, `--no-reuse`, existing destinations, partial failures) against a local bare repository |
| `tests/runner.rs` | the real runner and worker in `--terminal current` mode against `fake_agy` |
| `tests/rebase.rs` | rebase preflight, runner, worker and the post-run Git check |
| `tests/consistency.rs` | source-level rules: four-module layout, shared runner, no Agy-settings access, no GitHub writes, release asset names, draft-only and SHA-pinned workflow |
| `tests/support/fake_agy.rs` | a Cargo *example* that stands in for Agy; never installed or released |

All integration tests use temporary directories and `WORK_HOME`, so they never touch a real profile. Anything involving real Agy, terminals, clipboards, GitHub or the installers is verified by hand: [owner checklist](plan/16-owner-checklist.md).

## Platform differences

| Area | Windows | Linux |
|---|---|---|
| New window | `CREATE_NEW_CONSOLE` | A supported emulator in a graphical session; otherwise `--terminal current` |
| Worker console | UTF-8 code page (65001) set once via a hand-declared FFI call; writes to `CONOUT$`, reads Enter from `CONIN$` | Normal stdio |
| Closing the window | No Job Object: the console close signal reaches Agy (leftover process unverified) | `PR_SET_PDEATHSIG` ties Agy to the worker |
| Clipboard | `arboard` | `wl-copy` / `xclip` / `xsel` |
| File permissions | Inherit the user-profile ACLs | Session and config files `0600`, directories `0700` |
| Installer PATH | User PATH edited in the registry, entries preserved verbatim | Only prints the line to add |
