> **HISTORICAL — SUPERSEDED.** This is the original Python-based product specification, kept for reference only. The implementation source of truth is `docs/plan/` (start at `00-overview.md`, final decisions in `15-final-decisions.md`). Python, pipx, `agy --print`, and the prompt-only enforcement described below no longer apply.

# WORK CLI — Full Project Implementation Prompt

> **Document purpose:** This is the complete product specification for building WORK CLI. Give this file to the coding agent responsible for implementing the project. It defines the product, the four scripts, architecture, Agy integration, installation, safety rules, and the exact restrictions the coding agent must follow while working.
>
> **Read Section 0 before doing anything. The no-execution rule is mandatory.**

---

# 0. Non-negotiable project and implementation rules

These rules take priority over every other section in this document.

## 0.1 Do not execute tests, builds, installs, or validation commands

**The coding agent implementing this specification must not run tests or execute the project.** Do not run commands just to see whether the code works. The user explicitly wants implementation without test runs or other heavy terminal activity.

During implementation, do not execute any of the following:

- Unit tests, integration tests, test runners, test scripts, or test-related commands.
- Linters, formatters, type checkers, static-analysis tools, coverage tools, or benchmarks.
- Build, packaging, wheel, distribution, or release commands.
- Dependency installation, dependency upgrades, package resolution, or environment creation.
- `pip`, `pipx`, `uv`, `pytest`, `unittest`, `ruff`, `mypy`, `tox`, `nox`, `build`, or equivalent commands.
- The WORK CLI application, any newly created `.py` entry point, an installer, or an application worker.
- `agy`, an Agy prompt, an Agy session, or another AI-agent command.
- Database, migration, server, Docker, or infrastructure commands.
- Git commands that change the repository, branches, commits, index, remotes, or working tree.
- Any command that downloads files, changes system configuration, opens a new terminal, or causes avoidable CPU/network activity.

Use **read-only repository inspection** only when needed to understand the existing files. Examples include viewing files, listing directories, reading `git status`, and inspecting existing diffs. Prefer the coding environment's file-reading and editing tools over shell commands. Do not execute code to validate code.

You may write or edit source files and documentation. You may reason through the implementation and perform careful static code review by reading the resulting files. Do not claim that anything passed a test or was executed. The final report must say that tests and runtime checks were **not run, by instruction**.

This restriction applies to the coding agent performing this implementation task. It does not prevent an end user from later using the installed WORK CLI. When the user runs a WORK command, that command performs only the Git or Agy operations explicitly required for that feature.

## 0.2 Agy is the only supported AI agent

The only supported AI coding agent is **Google Antigravity CLI**, whose executable is:

```bash
agy
```

Do not add support for Claude, Codex, Gemini CLI, OpenCode, Aider, or any other agent. Do not create a generic multi-agent/provider abstraction. Do not ask the user to choose an AI provider.

WORK CLI must call the actual `agy` executable. It may allow the user to provide the full filesystem path to the same `agy` executable if it is not on `PATH`; this is a path override, not support for another agent.

Use Agy's documented non-interactive print mode for automated prompt execution:

```bash
agy --print "<prompt>"
```

Google's Antigravity CLI documentation describes `--print` as running one prompt non-interactively and printing the response. The `-p` option is its short alias. See the official Google Codelab listed in Section 18. Do not invent flags or use undocumented command syntax.

Never pass `--dangerously-skip-permissions`. Never bypass Agy's permission system. If Agy requires an approval that cannot be provided in the selected mode, stop and report that limitation rather than automatically granting permission.

## 0.3 Every user-facing script must have one distinct purpose

The project must contain **exactly four main feature scripts** in its first release:

1. `ship.py` — safely stage, commit, and push the current Git work.
2. `agent.py` — send a custom prompt to Agy, capture its response, and copy the response to the clipboard.
3. `workspace.py` — create named workspace directories and clone selected branches into each one.
4. `rebase.py` — send a predefined rebase-and-update-PR task to the same Agy Runner used by `agent.py`.

Each feature script must:

- Have its own clearly named `.py` file.
- Have its own `main()` entry point and be independently runnable with `python -m ...`.
- Have a module-level description explaining its name, purpose, and responsibility.
- Have its own command description and help text in the CLI and README.
- Implement only its own workflow and call shared services where appropriate.
- Be understandable without reading unrelated feature scripts.

The normal user experience is still one clean command namespace:

```bash
work ship
work agent
work workspace
work rebase
```

The four command modules must also be individually runnable for direct use and development, for example:

```bash
python -m workcli.scripts.ship
python -m workcli.scripts.agent
python -m workcli.scripts.workspace
python -m workcli.scripts.rebase
```

Both invocation paths must call the same feature implementation. Do not duplicate business logic between the `work` command and the standalone module entry points.

## 0.4 Do not add scripts without a concrete reason

Before adding any new `.py`, `.ps1`, `.sh`, or other executable script, ask:

1. What single responsibility does this script have?
2. Why can that responsibility not live in one of the four existing feature scripts or a shared service module?
3. Does it provide a real user-facing workflow or an essential isolated process?
4. Does it have a clear name and a one-sentence description?

If there is no strong answer, **do not add the script**.

Do not create duplicate launchers, alternative versions of the same command, generic helper scripts, speculative utilities, or scripts just to make the repository look larger. Shared implementation helpers belong in ordinary service modules, not in extra user-facing scripts.

The only additional executable files expected in the first release are the two necessary operating-system installers:

- `install.ps1` — Windows PowerShell installer.
- `install.sh` — Linux shell installer.

An internal Agy worker module is allowed only because the new-terminal workflow needs a separate child process to capture Agy's output without taking over the user's original terminal. It is an internal implementation detail, not a fifth feature or an additional user command. Document its single responsibility.

## 0.5 Keep the terminal safe, lightweight, and unchanged

WORK CLI must not take over, corrupt, or reconfigure the user's existing terminal.

- Do not switch the parent terminal into raw mode or alternate-screen mode.
- Do not change terminal input settings, shell profile files, aliases, prompts, startup scripts, or environment variables.
- Do not inject keystrokes into another terminal window.
- Do not use `pyautogui`, keyboard automation, clipboard pasting into Agy, or fixed sleeps to guess when Agy is ready.
- Do not run Agy in the parent terminal by default.
- Do not install a background daemon, service, shell hook, or persistent process.
- Do not keep polling in a CPU-intensive loop. Use sensible low-frequency status checks only where required.
- Do not add a full-screen TUI framework or heavy dependency stack.
- Do not open multiple terminal windows for one command.
- Do not leave orphan worker processes intentionally.
- Do not silently fall back to a method that cannot reliably capture output.

The preferred Agy flow is a small worker in a **separate terminal window**, using `agy --print`. The original terminal should remain in its normal state and return to the user after the new session has been launched.

If a separate terminal cannot be opened, tell the user and offer an explicit current-terminal fallback. Never pretend that a new terminal was opened when it was not.

## 0.6 Keep the product local and simple

- No GUI.
- No web application.
- No local or remote server.
- No database.
- No telemetry or analytics.
- No cloud service owned by WORK CLI.
- No account system for WORK CLI.
- No plugin marketplace or agent-provider framework.
- No unnecessary abstractions or dependencies.
- No automatic commits, pushes, releases, or publication by the coding agent implementing this specification.

The result must be a small open-source developer utility that is easy to clone, install, understand, and use directly from Windows and Linux terminals.

---

# 1. Project overview

Build **WORK CLI**, a lightweight, polished, open-source command-line application for four everyday development workflows.

The user installs it once. After installation, the `work` command is available globally from PowerShell, Command Prompt, Windows Terminal, or a Linux terminal, regardless of the current directory.

The product is deliberately small. It should do four things well rather than grow into a general-purpose developer platform.

## The four workflows

| Command | Name | Description |
|---|---|---|
| `work ship` | Ship Git Changes | Create a feature branch when needed, stage changes, ask for a commit message, commit, and push the branch. |
| `work agent` | Run Agy Prompt | Ask for a custom prompt, launch Agy in a separate terminal, capture its response, and copy the response to the clipboard. |
| `work workspace` | Create Branch Workspaces | Create multiple named directories and clone the selected branches into every directory. |
| `work rebase` | Rebase and Update PR | Use the same Agy Runner as `work agent`, with a built-in prompt to rebase the current branch, resolve conflicts, and push the existing PR branch without posting comments. |

`agent` and `rebase` are two different user workflows, but they must use the same Agy execution, terminal, session, output-capture, and clipboard implementation.

## Product goals

- **Fast:** low startup cost, few dependencies, no background process.
- **Simple:** four obvious commands and short interactive prompts.
- **Safe:** preview important actions, prevent overwrites, and stop when state is unclear.
- **Cross-platform:** native Windows and Linux support.
- **Agy-only:** one known agent integration, not a generic agent framework.
- **Open source:** clear README, license, installation steps, and maintainable code.
- **Terminal-safe:** never disturb the user's existing terminal session.

---

# 2. Language and dependencies

Use **Python 3.11 or newer**.

Python is used for command parsing, filesystem work, process management, Git orchestration, Agy process launching, terminal integration, and packaging.

## Small runtime dependency set

| Library | Purpose |
|---|---|
| `typer` | One clean command namespace and command help. |
| `rich` | Restrained colors, status messages, concise prompts, and readable errors. |
| `platformdirs` | Correct per-user configuration, cache, and session paths on Windows/Linux. |
| `pyperclip` | Copy Agy output to the operating-system clipboard when supported. |

Use the Python standard library for everything else wherever practical:

- `subprocess` for Git and Agy processes.
- `pathlib` for cross-platform paths.
- `json` for configuration and session metadata.
- `shutil.which` for executable discovery.
- `dataclasses` or simple typed structures for internal data.
- `logging` for small local diagnostic logs.
- `argparse` only if required by a standalone worker; do not add it as a second CLI framework for the main application.

Do not add GitPython. Use the installed Git executable through `subprocess` with argument arrays and `shell=False`.

Do not add `pexpect`, `pyautogui`, Playwright, a PTY automation library, an AI SDK, an ORM, a database, a web framework, or a GUI dependency. The Agy integration uses Agy's documented print mode and does not need keystroke automation.

Keep runtime dependencies minimal. Do not add a library merely to wrap a few lines of standard-library code.

---

# 3. Command layout and individual script responsibilities

The public command namespace is:

```text
work
├── ship
├── agent
├── workspace
├── rebase
└── setup
```

`setup` is a small first-run configuration flow inside the main CLI. It is not a fifth feature script and must not become a separate user-facing `.py` script.

The main CLI should support:

```bash
work --help
work --version
work ship --help
work agent --help
work workspace --help
work rebase --help
work setup
```

Running `work` without a subcommand should show a compact help view. It must not start a workflow automatically.

## 3.1 Required feature script identity

Each of the four feature modules must begin with a short module docstring in this style:

```python
"""Name: Ship Git Changes.

Description: Safely stage, commit, and push the current repository changes.
Responsibility: Implement only the `work ship` workflow.
"""
```

Use an equivalent description for each of the other three scripts.

| Module | Name | One-sentence description |
|---|---|---|
| `ship.py` | Ship Git Changes | Safely commit the current repository changes and push the working branch. |
| `agent.py` | Run Agy Prompt | Run one custom prompt through Agy and capture/copy its response. |
| `workspace.py` | Create Branch Workspaces | Create named workspaces and clone the selected branches into each one. |
| `rebase.py` | Rebase and Update PR | Run the built-in Agy rebase workflow for the current feature branch and its existing PR. |

Do not combine all feature logic into one large `cli.py`. The central CLI only registers commands and delegates to the four feature modules.

## 3.2 Standalone entry points

Each feature module must expose a `main()` function and support direct module execution. The standalone entry point and the `work <command>` route must use the same function or command callback.

Do not implement a separate second version of the feature for standalone execution.

---

# 4. Architecture and repository structure

Use a clean `src` package layout. Keep the four feature scripts separate from shared services.

Suggested structure:

```text
work-cli/
├── src/
│   └── workcli/
│       ├── __init__.py
│       ├── cli.py                     # Main `work` command dispatcher only
│       ├── config.py                  # Small validated user configuration
│       ├── paths.py                   # platformdirs-based paths
│       ├── errors.py                  # Small shared user-facing errors
│       │
│       ├── scripts/                   # Four user-facing feature scripts
│       │   ├── __init__.py
│       │   ├── ship.py                # Name: Ship Git Changes
│       │   ├── agent.py               # Name: Run Agy Prompt
│       │   ├── workspace.py           # Name: Create Branch Workspaces
│       │   └── rebase.py              # Name: Rebase and Update PR
│       │
│       ├── services/                  # Shared non-entry-point modules
│       │   ├── __init__.py
│       │   ├── git.py                 # Shared safe Git operations
│       │   ├── agy.py                 # The one supported Agy adapter
│       │   ├── terminal.py            # New-terminal launch and fallback
│       │   ├── sessions.py            # Agy session files and lifecycle
│       │   ├── clipboard.py           # Clipboard copy with fallback
│       │   ├── workspace.py           # Workspace planning and path validation
│       │   └── safety.py              # Shared confirmations and preflight rules
│       │
│       ├── worker.py                  # Internal child process for a new Agy terminal
│       │
│       └── prompts/
│           └── rebase.md              # Packaged built-in rebase prompt
│
├── scripts/
│   ├── install.ps1                    # Windows installer
│   └── install.sh                     # Linux installer
│
├── pyproject.toml
├── README.md
├── LICENSE
├── CONTRIBUTING.md
├── CHANGELOG.md
└── .gitignore
```

This is a suggested structure, not permission to add more scripts. Every file must have a clear purpose. If a service can reasonably stay inside an existing module without making that module confusing, keep it there instead of adding another file.

`worker.py` is permitted only for the Agy new-terminal process. It must have one purpose: read a prepared session, run the approved Agy invocation, stream and save the output, update session state, and copy the result. It must not become another public workflow.

`prompts/rebase.md` is a text resource, not a Python script. Ensure it is packaged correctly so it works after installation through pipx.

---

# 5. `work ship` — Ship Git Changes

## Purpose

Make committing and pushing current work quick without requiring the user to remember the Git command sequence.

## Expected user experience

```text
WORK / SHIP

Repository: fantasy-api
Current branch: main

Changes:
  M  src/services/player.ts
  M  src/routes/players.ts
  A  tests/player.test.ts

You are on the base branch.
? New branch name: fdz-120-fix-player-data

? Commit message: Fix player data synchronization

Plan:
  1. Create fdz-120-fix-player-data
  2. Stage all repository changes
  3. Commit with the message above
  4. Push to origin and set upstream

? Continue? Yes

✓ Branch created
✓ Changes staged
✓ Commit created
✓ Branch pushed

Done: origin/fdz-120-fix-player-data
```

The exact styling may vary, but keep the workflow short and the planned actions explicit.

## Required behavior

1. Confirm the current directory is inside a Git repository and resolve its root.
2. Detect the current branch, default remote, upstream, and base branch.
3. Inspect `git status --short` and show the changed paths before staging.
4. If there are no changes to commit, stop. Never create an empty commit.
5. Detect the base branch. Prefer the configured base branch; otherwise inspect the repository's remote HEAD and then detect `main` or `master` carefully.
6. If the user is on the base branch, ask for a new feature branch name. Never commit directly to the detected base branch by default.
7. Validate the branch name using Git's branch-name validation capability. Check whether the name already exists locally or remotely. Never silently switch to or reuse a conflicting branch.
8. If the user is already on a non-base feature branch, keep that branch. Show its name in the plan.
9. Ask for one confirmation covering the complete planned action: branch creation if needed, staging, commit, and push. Do not make the user confirm every small step separately.
10. Stage all intended repository changes from the repository root, including additions, modifications, and deletions. Use `git add -A` so deleted files are included. Respect `.gitignore`.
11. Show a staged summary before the commit. If the staged set differs from what was previewed in a surprising way, stop and ask again.
12. Ask for a non-empty commit message. Preserve the exact message the user entered.
13. Create the commit. If it fails, stop and do not push.
14. Push automatically after a successful commit, as the user requested. If there is no upstream, use `git push --set-upstream <remote> <branch>`. If an upstream already exists, use a normal push.
15. Verify the push result and show the remote and branch.
16. If push fails, preserve the local commit and explain that the commit exists locally but has not been pushed. Do not reset, amend, or delete it automatically.

## Safety rules

- Detect detached HEAD and stop with a clear explanation.
- If no remote exists, stop and explain what must be configured.
- Do not silently include a pre-existing staged change without showing it to the user.
- Do not stash, reset, clean, amend, squash, rebase, or rewrite commits.
- Never use `--force` or `--force-with-lease` in `ship`.
- Never push to the base branch as part of normal behavior.
- Do not run tests, builds, linters, formatters, type checkers, or other project commands as part of `ship`.
- If the user cancels, stop without performing later actions.
- Use argument arrays and `shell=False` for all Git subprocess calls.

---

# 6. Shared Agy Runner — used by `work agent` and `work rebase`

This is the most important shared service in the application.

## 6.1 Agy-only integration

The only supported executable is `agy`.

At runtime:

1. Discover `agy` using `shutil.which("agy")`.
2. If it is not found, explain that Google Antigravity CLI must be installed and available on `PATH`.
3. Allow `work setup` to save an explicit path to the same `agy` executable if the user has a non-standard installation location.
4. Do not support configuring a different executable name or AI provider.
5. Do not install, update, authenticate, or manage Agy for the user. Agy is a separate prerequisite.

Use Agy's documented non-interactive print interface:

```bash
agy --print "<prompt>"
```

Pass the executable and prompt as separate subprocess arguments. Do not build a shell command string and do not use `shell=True`.

Do not use `--dangerously-skip-permissions`. Do not use undocumented flags. Do not create generic agent adapters or provider configuration.

## 6.2 Why print mode is required

The purpose is to prevent Agy's interactive TUI from taking over or damaging the user's original terminal. `agy --print` accepts one prompt, runs non-interactively, and prints the response. This allows WORK CLI to capture output as a normal child process.

The normal flow should therefore:

- Collect the prompt in the user's current terminal.
- Save the prompt in a unique local session file.
- Open one separate terminal window.
- Start the internal WORK CLI worker in that window.
- Let the worker run `agy --print <prompt>`.
- Stream output to the new window and capture it to a session log.
- Copy the completed response to the clipboard.
- Leave the original terminal in its normal state.

Do not try to drive Agy's interactive UI using simulated typing, `pyautogui`, clipboard injection, screen scraping, or fixed delays.

## 6.3 Shared runner interface

Implement one shared function/service that accepts:

- The exact prompt text.
- The repository or working directory.
- A display title for the new terminal window/session.
- The output-copy preference.
- Optional session metadata identifying whether the request came from `agent` or `rebase`.

Both `agent.py` and `rebase.py` must call this same service. They must not each implement their own Agy subprocess, terminal launch, polling, session file, output handling, or clipboard logic.

## 6.4 `work agent` workflow

1. Confirm that Agy is available. Do not run an Agy command merely to test it; executable discovery is sufficient at this stage.
2. Ask the user for a multi-line prompt. Support a sensible `--prompt` option and `--prompt-file` option where practical.
3. Preserve the prompt exactly. Do not append hidden instructions or rewrite the user's request.
4. Detect the current working directory. If the user is inside a Git repository, use the repository root as the Agy working directory; otherwise use the current directory.
5. Show a short preview of the request and the selected working directory. Do not print the entire prompt again if it is long.
6. Create a unique session directory and store the request locally.
7. Open one new terminal window and launch the worker.
8. Return control to the original terminal after the worker has been launched successfully. The user can continue using their original terminal.
9. The new terminal must show the Agy response/output while the worker captures it.
10. When Agy exits, save the final output and exit status.
11. Copy Agy's standard output to the clipboard when the process has completed successfully and clipboard support is available.
12. If Agy fails, preserve and report partial output. Never show a success message for a failed process.
13. If clipboard access fails, show the exact path to the saved output file and explain that the response was not copied.
14. Keep the new terminal open long enough for the user to read the result. Show a clear completion message; do not close it immediately.

## 6.5 New terminal behavior

### Windows

- Prefer using Windows' native new-console process creation so the worker opens in a separate console window without taking over the parent terminal.
- Where Windows Terminal is available and can be launched safely, it may be used as an optional presentation improvement.
- PowerShell and Command Prompt must remain supported.
- Do not modify PowerShell profiles, CMD AutoRun settings, registry keys, system PATH, execution policy, or terminal preferences.
- Do not use a shell command containing user prompt text.

### Linux

- Detect a small, explicit set of common terminal emulators, such as GNOME Terminal, Konsole, XFCE Terminal, and xterm.
- Use each terminal's documented execute arguments and pass only the Python worker module plus a session identifier.
- Do not insert the user prompt into the terminal-launch command. The worker reads it from the local session file.
- If no terminal emulator is available, explain the issue and offer a current-terminal fallback.
- Do not install a terminal emulator automatically.

### Fallback behavior

Support a simple terminal preference such as:

- `new` — require a separate terminal window; if unavailable, stop and explain how to configure one.
- `current` — execute in the current terminal using the same worker/runner service.
- `auto` — open a new terminal when reliably available; otherwise ask before using the current terminal.

Default to `new` when supported. Do not silently choose a mode that the user did not agree to.

## 6.6 Internal worker and session lifecycle

The internal worker exists only because the Agy process needs to run in the new terminal while the original terminal remains safe.

Each run must have its own unique session directory under the user's WORK CLI cache directory. Example:

```text
work-cli/
  sessions/
    <unique-session-id>/
      request.json
      stdout.log
      stderr.log
      combined.log
      status.json
```

Requirements:

- Never overwrite another session.
- Write files using safe, atomic operations where appropriate.
- Keep prompts and outputs local to the machine.
- Do not log secrets, tokens, full process environments, or unrelated user data.
- Record the exact Agy exit code and a clear final state (`completed`, `failed`, or `interrupted`).
- Stream process output to the worker terminal while capturing it to the log files.
- Preserve partial output on failure or interruption.
- Handle Ctrl+C and terminal closure cleanly. Do not intentionally leave orphan child processes.
- Do not add an arbitrary short timeout that kills a legitimate Agy run. If a timeout option is offered, it must be optional and clearly user-configured.
- Retain a small configurable number of recent sessions. Do not grow cache storage without limit.
- Never claim a session completed based only on a success-sounding sentence in Agy's output; use the process exit code.

## 6.7 Clipboard behavior

- Copy only the captured Agy response, not the entire session metadata or internal diagnostics.
- Preserve the meaningful text and remove terminal escape sequences if any are present.
- Do not paste into another application or terminal automatically.
- If the clipboard is unavailable, save the output and show its location.
- Do not display a false “Copied” success message if the clipboard operation failed.

## 6.8 Process safety

- Use `subprocess.Popen` with argument arrays and `shell=False`.
- Set an explicit working directory.
- Do not pass `--dangerously-skip-permissions`.
- Do not alter the user's shell or terminal settings.
- Do not call another AI agent.
- Do not store or request Agy authentication credentials. Let Agy manage its own authentication.

---

# 7. `work workspace` — Create Branch Workspaces

## Purpose

Create several named top-level workspace directories and clone the same requested list of branches into every workspace directory.

This supports workflows such as having separate copies for development, testing, review, or parallel work without manually repeating the same clones.

## Expected user experience

```text
WORK / WORKSPACE

Parent directory: ~/workspaces

How many workspace directories? 2

Workspace 1 name: fantasy-api
Workspace 2 name: fantasy-api-testing

How many branches should be cloned into each workspace? 2

Branch URL 1: https://github.com/OWNER/fantasy-api/tree/fdz-120-player-fix
Branch URL 2: https://github.com/OWNER/fantasy-api/tree/fdz-121-player-tests

Plan:
  Create: ~/workspaces/fantasy-api
  Create: ~/workspaces/fantasy-api-testing

  Clone into each workspace:
    fantasy-api--fdz-120-player-fix
    fantasy-api--fdz-121-player-tests

Total clones: 4

? Continue? Yes

✓ Workspace directories created
✓ Branch fdz-120-player-fix cloned into fantasy-api
✓ Branch fdz-121-player-tests cloned into fantasy-api
✓ Branch fdz-120-player-fix cloned into fantasy-api-testing
✓ Branch fdz-121-player-tests cloned into fantasy-api-testing

Workspace creation completed.
```

## Required interactive flow

1. Ask for the parent directory. Default to `~/workspaces`; allow the user to change it.
2. Ask how many workspace directories they want to create.
3. Ask for each workspace directory name, one at a time.
4. Ask how many branches should be cloned into **each** workspace directory.
5. Ask for each branch URL.
6. Parse recognized GitHub branch URLs automatically. For normal Git clone URLs that do not include a branch, ask for the branch name.
7. Generate a destination folder name from repository and branch, for example `fantasy-api--fdz-120-player-fix`.
8. Let the user change a generated destination folder name if desired.
9. Calculate the total number of clones: `workspace_count × branch_count`.
10. Show all directories, branch names, repository URLs, target paths, and the total clone count.
11. Validate the entire plan before creating anything or starting network operations.
12. Ask for one confirmation.
13. Create the requested directories and clone the selected branches.
14. Report each success and any partial failure with its exact destination.

## URL support

Support these inputs:

### GitHub branch URL

```text
https://github.com/OWNER/REPO/tree/BRANCH
```

Parse it into:

- Repository clone URL: `https://github.com/OWNER/REPO.git`
- Branch name: the entire path after `/tree/`, preserving slashes in branch names.

Remove URL query strings and fragments from the parsed branch URL. Do not accidentally truncate a branch name containing `/`.

### Ordinary Git clone URL

Support standard HTTPS and SSH clone URLs, such as:

```text
https://github.com/OWNER/REPO.git
git@github.com:OWNER/REPO.git
```

Ask the user for the branch name if it is not present in the URL.

### Other Git providers

Accept a normal Git clone URL plus an explicit branch name. Do not guess unsupported hosting-provider URL structures.

## Cloning behavior

Use Git directly:

```bash
git clone --branch <branch> --single-branch <repository-url> <destination>
```

Use `subprocess` argument arrays and `shell=False`. Do not use shallow cloning by default. Do not ask for, store, or print repository credentials. Respect the Git credential helper and SSH keys already configured by the user.

## Safety rules

- Expand `~` and normalize every path before checking it.
- Workspace names must be single path segments. Reject `..`, absolute paths, path separators, null bytes, and platform-reserved names when applicable.
- Preflight every workspace path and every clone destination before doing any work.
- If a workspace or destination already exists, never overwrite or delete it. Ask whether to abort or skip the conflicting destination; make the consequence clear.
- Detect duplicate destination names before starting.
- Do not start cloning until all inputs and destinations are valid.
- If a clone fails, preserve successful clones and report the failed destination. Do not automatically delete completed work as a rollback.
- Never use `git clean`, `git reset`, or destructive cleanup as a recovery action.
- Do not run tests, builds, linters, formatters, or project commands after cloning.

---

# 8. `work rebase` — Rebase and Update PR

## Purpose

Make the current feature branch up to date with its PR base branch by asking Agy to rebase, resolve conflicts, and push the updated branch.

**This is not a second AI integration.** `work rebase` builds a predefined prompt and sends it through the exact same Agy Runner used by `work agent`.

## Expected workflow

1. Confirm the current directory is inside a Git repository.
2. Detect the repository root and current branch.
3. Refuse to run on the base branch or in detached HEAD.
4. Inspect the working tree. If there are uncommitted or staged changes, stop and ask the user to handle them manually. Never stash or discard changes automatically.
5. Detect the base branch from the existing PR when possible. Use GitHub CLI (`gh`) only for read-only PR information, such as `gh pr view`. If `gh` is unavailable or not authenticated, use the configured base branch and ask the user to confirm it.
6. Show the current branch, base branch, remote, PR URL if found, and planned actions.
7. Ask for confirmation before launching Agy.
8. Load the built-in `prompts/rebase.md` resource and fill it with the actual repository path, current branch, base branch, remote, and PR URL.
9. Send the prompt through the shared Agy Runner.
10. Capture the output and copy it to the clipboard using the same implementation as `work agent`.
11. After Agy exits, perform only lightweight, read-only Git state inspection needed to report the branch and working-tree state. Do not run project checks.
12. Report the real Agy exit status and the repository state. Do not trust the final natural-language message alone.

## Required rebase prompt behavior

The packaged prompt must instruct Agy to:

1. Read applicable repository instructions such as `AGENTS.md`, `CONTRIBUTING.md`, and relevant Git workflow documentation.
2. Confirm the repository path, current feature branch, base branch, and remote supplied by WORK CLI.
3. Inspect the current Git state before making changes.
4. Fetch the latest remote branch information.
5. Rebase the current feature branch onto the correct PR base branch.
6. Resolve conflicts carefully, preserving the intent of both the feature changes and upstream changes. Never resolve conflicts by blindly selecting all `ours` or all `theirs`.
7. Review the resulting Git diff for obvious conflict markers and unrelated changes. This is a focused code review, not a test run.
8. If the rebase cannot be completed safely, stop and explain the issue. Leave the repository in a recoverable state.
9. Push the rebased branch to its existing remote. If rewritten history requires a force update, use `--force-with-lease` only. Never use plain `--force`.
10. Verify the push using Git's result and read-only branch/upstream inspection.
11. Do not create a new PR. Updating the existing source branch should update its existing PR automatically.

## Mandatory no-test/no-check rule for Agy rebase runs

The Agy prompt used by `work rebase` must explicitly say:

**Do not run tests or any project execution/validation commands.**

In particular, Agy must not run:

- Unit or integration tests.
- Build commands.
- Linters or formatters.
- Type checks or static analysis.
- Benchmarks or coverage commands.
- Application servers, development servers, migrations, or database commands.
- Package installation or dependency updates.
- General project scripts unrelated to the Git rebase.

Agy may run only the Git commands required to inspect the repository, fetch, rebase, resolve conflicts, and push the updated feature branch, plus read-only PR metadata lookup if required. Do not ask Agy to run tests or say that tests passed.

## Permanent no-PR-comments rule

**Agy must never publish PR comments, review comments, review submissions, issue comments, discussion messages, or other GitHub messages.**

The only intended GitHub change is pushing the updated feature branch so the existing PR reflects the new commits.

- Do not ask Agy to post a PR summary comment.
- Do not ask Agy to submit a review.
- Do not ask Agy to change the PR description, title, labels, assignees, or milestone.
- The application must not call GitHub comment or review write endpoints.
- `gh` may be used only for read-only PR discovery and metadata in this workflow.
- The terminal output and clipboard are the only place where Agy's final summary should be returned.

A prompt is not a technical permissions boundary. If Agy has tools or credentials that allow comments, it may technically be capable of ignoring the instruction. Document this honestly. For a strict enforcement boundary, the user must use an Agy permission/tool setup or GitHub identity that lacks comment/review permissions. Never claim that the prompt alone makes comments impossible.

## Rebase safety rules

- Do not start when the working tree is dirty.
- Never run `git reset --hard`, `git clean -fd`, `git checkout -- .`, or any equivalent destructive recovery command.
- Do not overwrite another developer's remote changes blindly.
- Use `--force-with-lease`, never plain `--force`, if a force update is required.
- Stop if the current branch, PR, remote, or base branch cannot be identified confidently.
- Do not create a new PR.
- Do not run tests, builds, linters, formatters, type checks, migrations, or validation scripts.
- Do not post comments, reviews, or messages.
- If Agy exits unsuccessfully, do not claim that the rebase completed.

---

# 9. Setup and user configuration

Provide one small `work setup` command. It is part of the main CLI and must not create another feature script.

Its purpose is to configure only the settings needed for the four workflows.

Ask for:

1. **Agy executable path:** default to `agy` found on `PATH`; allow a full path to the same Agy binary if needed. Never offer other agents.
2. **Terminal preference:** `new`, `current`, or `auto`. Default to `new`.
3. **Clipboard behavior:** default to copying Agy's final output when possible.
4. **Default Git remote:** default to `origin`.
5. **Base branch:** detect the current repository's base branch when possible; default to `main` only when no better value is available.
6. **Workspace parent directory:** default to `~/workspaces`.
7. **Session retention:** keep a small number of recent Agy sessions, with a sensible default.

Do not ask for Agy API keys, Google credentials, GitHub tokens, or passwords. Agy and Git should use their own existing authentication mechanisms.

Configuration rules:

- Use a small, human-readable JSON file.
- Validate configuration before using it.
- Use safe defaults when optional values are missing.
- If configuration is malformed, preserve a copy before asking whether to recreate it. Never silently erase settings.
- Write configuration atomically.
- Do not store secrets.
- Do not run Agy merely to validate the setting. Check whether its executable exists using filesystem/PATH lookup.

Example structure:

```json
{
  "version": 1,
  "agy": {
    "executable": "agy",
    "terminal_mode": "new",
    "copy_output": true
  },
  "git": {
    "default_remote": "origin",
    "base_branch": "main"
  },
  "workspace": {
    "base_directory": "~/workspaces"
  },
  "sessions": {
    "retain": 10
  }
}
```

The configuration must not include an `agent_provider`, a list of supported AI agents, arbitrary agent commands, provider API keys, or unrelated extension settings.

---

# 10. Cross-platform paths and session storage

Use `platformdirs` rather than hardcoding user paths.

Suggested locations:

- Configuration: `platformdirs.user_config_dir("work-cli")`
- Cache and Agy sessions: `platformdirs.user_cache_dir("work-cli")`
- Logs: `platformdirs.user_log_dir("work-cli")`

Requirements:

- Support Windows and Linux paths correctly.
- Create directories only when required.
- Keep all prompts, session metadata, and captured output local.
- Do not write logs into the user's Git repositories by default.
- Do not modify shell profiles, terminal configuration, or system files.
- Use atomic writes for configuration and final session status.
- Keep only a small configurable number of recent sessions.
- Do not delete user files outside WORK CLI's own managed cache directory.

---

# 11. Installation and global command setup

The user should clone the public GitHub repository, install WORK CLI once, and then use `work` from any terminal and any directory.

## 11.1 Installation model

Use **pipx** to install WORK CLI in an isolated Python environment and expose its command globally.

Use setuptools packaging in `pyproject.toml` and define the main console entry point:

```toml
[project.scripts]
work = "workcli.cli:app"
```

Use the actual callable type and import path matching the final Typer implementation.

The normal user needs:

- Python 3.11 or newer.
- Git for `ship`, `workspace`, and `rebase`.
- pipx for the recommended installation method.
- Google Antigravity CLI (`agy`) installed separately for `agent` and `rebase`.
- GitHub CLI (`gh`) only as an optional convenience for read-only PR discovery in `rebase`.

WORK CLI must not install or update Agy. Agy remains a separately installed and authenticated program.

## 11.2 Windows installation script

Create only this Windows installer:

```text
scripts/install.ps1
```

Expected user flow in PowerShell:

```powershell
git clone https://github.com/OWNER/work-cli.git
cd work-cli
.\scripts\install.ps1
```

Installer responsibilities:

1. Fail safely and show a readable error.
2. Check that Git is available.
3. Check that Python 3.11+ is available (`py` launcher first, then `python`).
4. Check whether pipx is available.
5. If pipx is missing, show a safe user-level installation instruction. Do not require administrator privileges and do not silently install system-wide software.
6. Run `pipx ensurepath` only when needed and explain if a new terminal is required for PATH changes.
7. Install the current repository checkout using pipx.
8. Print the next command to verify installation (`work --help`) without running it automatically.
9. Explain that Agy is installed separately and must be available as `agy` for the two Agy workflows.

Do not download and execute remote installer scripts. Do not change the PowerShell execution policy. Do not edit user profiles manually. Do not use administrator privileges.

## 11.3 Linux installation script

Create only this Linux installer:

```text
scripts/install.sh
```

Expected user flow:

```bash
git clone https://github.com/OWNER/work-cli.git
cd work-cli
chmod +x scripts/install.sh
./scripts/install.sh
```

Installer responsibilities:

1. Use `set -euo pipefail` and readable error messages.
2. Check for Git and Python 3.11+.
3. Check whether pipx is available.
4. If pipx is missing, show distro-appropriate user-level guidance. Do not assume apt exists and do not run `sudo` automatically.
5. Run `pipx ensurepath` only when needed and explain if a new terminal is required.
6. Install the current repository checkout through pipx.
7. Print the next command to verify installation (`work --help`) without running it automatically.
8. Explain that Agy is installed separately and must be available as `agy` for the two Agy workflows.

Do not modify system Python packages, bypass externally managed environments, install packages with sudo, or edit shell configuration files manually.

## 11.4 Important installer restrictions

- Do not run tests, builds, or lint commands during installation.
- Do not launch `work setup` automatically.
- Do not install Agy, GitHub CLI, Git, Python, or a terminal emulator automatically.
- Do not require root or administrator permissions.
- Do not overwrite user configuration.
- Do not claim that `work` is available until the installation path is actually added to PATH; if a terminal restart is needed, say so.

## 11.5 Updating and uninstalling

For an installation from a local Git checkout, document this update flow:

```bash
git pull --ff-only
pipx install --force .
```

The user runs these commands manually from the cloned repository. Do not execute them during implementation.

Document uninstalling with:

```bash
pipx uninstall <verified-distribution-name>
```

Use the actual distribution name configured in `pyproject.toml`. Do not invent a PyPI package name or claim it is published.

---

# 12. Terminal interface and output style

The terminal is the entire interface. Keep it clean, fast, and practical.

Use Rich only for:

- A small heading such as `WORK / SHIP`.
- Concise success, warning, and error messages.
- A short summary of changed files or planned clone destinations.
- Simple progress for multiple clones.
- Confirmation prompts when the action matters.

Avoid:

- Full-screen terminal applications.
- Large ASCII logos on every command.
- Excessive animations and spinners.
- Long explanations during normal use.
- Decorative tables that contain little information.
- Multiple redundant confirmations.
- Hidden operations or generic “something went wrong” errors.
- Color-only status information; text must remain understandable without color.

Respect `NO_COLOR` and terminals that do not support ANSI colors. Keep standard output useful for piping where practical. Send diagnostic details to stderr.

Example style:

```text
WORK / SHIP

Repository: fantasy-api
Branch: fdz-120-fix-player-data

✓ Commit created
✓ Pushed to origin

Done.
```

---

# 13. Shared safety and subprocess rules

All subprocess and filesystem operations must follow the same conservative rules.

## 13.1 Subprocesses

- Use argument arrays with `shell=False` by default.
- Never interpolate user text into a shell command string.
- Set an explicit working directory for every process.
- Preserve the actual exit code and useful stdout/stderr.
- Do not swallow process errors.
- Do not dump all environment variables to logs.
- Do not log tokens, passwords, or authentication material.
- Do not run unrelated project commands.
- Do not run tests, builds, linters, formatters, or type checks automatically.

## 13.2 Filesystem

- Normalize and validate paths before writing.
- Never overwrite existing workspace or clone destinations.
- Reject path traversal and unsafe directory names.
- Use atomic writes for configuration and session state.
- Do not delete user-created files as part of automated recovery.
- Clean up only WORK CLI's own expired session directories, according to the configured retention policy.

## 13.3 Git

- Inspect repository and branch state before changing anything.
- Never discard local changes automatically.
- Never use plain `git push --force`.
- Never use reset/clean commands as a generic recovery technique.
- `ship` must not force-push.
- `rebase` may use `--force-with-lease` only when the rebase changed history and a push update is necessary.
- Do not commit or push the WORK CLI repository while implementing this specification.

## 13.4 Agy

- Agy is the only AI process.
- Use the documented `agy --print` invocation.
- Do not use `--dangerously-skip-permissions`.
- Do not simulate terminal input.
- Do not alter the user's terminal state.
- Do not post PR comments or reviews in the rebase workflow.
- Do not run project tests or checks in the rebase workflow.

---

# 14. README and open-source repository requirements

Create a useful public GitHub README that explains the tool without marketing filler.

The README must include:

1. Project name: WORK CLI.
2. One-sentence purpose.
3. Supported operating systems: Windows and Linux.
4. Prerequisites: Python, Git, pipx, and separately installed Agy for Agy commands.
5. Windows clone/install instructions.
6. Linux clone/install instructions.
7. First-run setup using `work setup`.
8. The four commands, each with its name, description, and example.
9. Explanation that Agy is the only supported AI agent.
10. Explanation of Agy's non-interactive print-mode integration and separate terminal behavior.
11. Explanation of how output is captured and copied.
12. The no-tests/no-validation behavior of the built-in rebase prompt.
13. The permanent no-PR-comments rule and its permissions limitation.
14. Configuration and session-storage locations.
15. Update and uninstall instructions.
16. Troubleshooting for Python, pipx, PATH, Git, Agy availability/authentication, terminal detection, clipboard, GitHub CLI, and repository permissions.
17. License and contribution guidance.

Also create:

- `LICENSE`: use MIT unless the repository owner specifies a different license.
- `CONTRIBUTING.md`: explain the four-script rule, the requirement that every new script has a distinct purpose, shared-service reuse, cross-platform expectations, and the no-execution rule for this implementation task.
- `CHANGELOG.md`: a minimal initial structure; do not invent released versions or release dates.
- `.gitignore`: Python caches, virtual environments, build output, local config, session logs, editor files, and generated files.

Do not add fake badges, fake release information, fake coverage claims, or a homepage URL that does not exist.

Do not add a CI workflow that automatically runs tests or builds as part of this task. The user explicitly prohibited running tests and wants to avoid unnecessary execution. CI can be considered later only if the repository owner asks for it.

---

# 15. Implementation order

Implement in the order below. The sequence is an implementation plan, not permission to execute commands or tests.

## Phase 1 — Inspect and establish the project

- Read the existing repository before making changes.
- Preserve useful existing work.
- Create the minimal Python package and `pyproject.toml`.
- Create the central CLI dispatcher.
- Create exactly the four feature script modules with their own names, descriptions, `main()` functions, and standalone module entry points.
- Add small shared service modules only where they avoid real duplication.
- Add configuration and cross-platform paths.

## Phase 2 — Implement `work ship`

- Implement safe Git inspection and subprocess handling.
- Implement base-branch detection, feature-branch creation, staging, commit, and push.
- Add clear cancellation and failure paths.
- Do not run Git commands that change the real repository while implementing.

## Phase 3 — Implement the Agy Runner and `work agent`

- Implement the single Agy adapter using `agy --print`.
- Implement local session files and worker lifecycle.
- Implement Windows and Linux new-terminal launching.
- Implement current-terminal fallback.
- Implement output capture and clipboard copy.
- Ensure the parent terminal is never placed into raw mode or replaced.
- Do not run Agy or launch a worker while implementing.

## Phase 4 — Implement `work workspace`

- Implement branch URL parsing.
- Implement workspace and clone destination validation.
- Implement plan preview and one confirmation.
- Implement cloning through the shared Git service.
- Do not clone repositories while implementing.

## Phase 5 — Implement `work rebase`

- Create the packaged rebase prompt.
- Implement safe preflight checks and optional read-only PR discovery.
- Call the same Agy Runner used by `work agent`.
- Include the no-tests/no-checks rule and permanent no-PR-comments rule in the prompt.
- Do not run Agy, perform a rebase, push any branch, or modify any PR while implementing.

## Phase 6 — Installation and documentation

- Create the Windows installer and Linux installer.
- Complete README, contributing guide, license, changelog, and ignore rules.
- Review the source files and installation scripts by reading them.
- Do not execute installers, package commands, or the installed application.

---

# 16. Definition of done

The implementation is considered complete at the source-code/documentation level when the following items have been implemented and reviewed by reading the files. Do not execute them to check them.

## Project structure

- [ ] Four distinct feature scripts exist: `ship.py`, `agent.py`, `workspace.py`, and `rebase.py`.
- [ ] Each has a distinct purpose, module name, description, `main()` function, and standalone module entry point.
- [ ] The central `work` CLI delegates to those same implementations.
- [ ] Shared functionality is placed in small shared services.
- [ ] No unnecessary scripts or features have been added.

## Ship

- [ ] Finds the current Git repository and branch.
- [ ] Asks for a new feature branch when on the base branch.
- [ ] Previews changes and the complete action plan.
- [ ] Accepts a commit message.
- [ ] Stages all repository changes, commits, and automatically pushes after confirmation.
- [ ] Handles missing remotes, detached HEAD, branch conflicts, and failed pushes safely.
- [ ] Never force-pushes or discards user work.
- [ ] Never runs tests or other project commands.

## Agy runner and agent

- [ ] Agy is the only supported AI agent.
- [ ] Uses documented `agy --print` invocation.
- [ ] Does not use `--dangerously-skip-permissions`.
- [ ] Opens a separate terminal where supported.
- [ ] Leaves the original terminal unchanged.
- [ ] Captures output and exit status.
- [ ] Copies the final response when clipboard support exists.
- [ ] Preserves partial output on failure.
- [ ] Provides a clear fallback when a new terminal cannot be opened.

## Workspace

- [ ] Asks for the number and names of workspace directories.
- [ ] Asks how many branches to clone into every workspace.
- [ ] Accepts supported branch URLs and ordinary clone URLs with explicit branches.
- [ ] Preserves slashes in branch names parsed from GitHub URLs.
- [ ] Previews all target paths and total clone count.
- [ ] Never overwrites existing directories.
- [ ] Reports partial failures accurately.

## Rebase

- [ ] Uses the same Agy Runner as `work agent`.
- [ ] Loads the packaged prompt from `prompts/rebase.md`.
- [ ] Checks branch, base branch, remote, PR information where available, and working-tree cleanliness before launching.
- [ ] Instructs Agy to fetch, rebase, resolve conflicts carefully, and push safely.
- [ ] Explicitly prohibits tests, builds, linters, formatters, type checks, and unrelated commands.
- [ ] Explicitly prohibits PR comments, reviews, issue comments, discussions, and messages.
- [ ] Uses `--force-with-lease` only when necessary; never plain `--force`.
- [ ] Does not trust Agy's final wording without checking the process status and lightweight Git state.

## Install and documentation

- [ ] Windows installer exists and does not require administrator rights.
- [ ] Linux installer exists and does not run sudo automatically.
- [ ] Both installers install only WORK CLI, not Agy or other prerequisites.
- [ ] The `work` command is defined as the package's console entry point.
- [ ] Packaged prompt resources are included in the distribution configuration.
- [ ] README contains accurate Windows and Linux instructions.
- [ ] Contributing documentation enforces the four-script/distinct-purpose rule.
- [ ] No tests, builds, lint, install commands, or runtime commands were executed by the coding agent.
- [ ] No commits, pushes, releases, or publication actions were performed by the coding agent.

**Verification status must be reported honestly:** because execution is prohibited for this task, do not claim runtime or installation verification. State that the source was implemented and statically reviewed by reading it, and that tests/runtime commands were not run by instruction.

---

# 17. Final instructions to the coding agent

Treat this file as the product contract. Do not silently change its scope.

Before implementation:

1. Read this whole specification.
2. Inspect the existing repository using read-only methods only.
3. Preserve valuable existing code and conventions.
4. Confirm that the project has only the four required user-facing feature scripts.
5. Keep the Agy integration fixed to Google Antigravity CLI (`agy`).

While implementing:

1. Follow the phases in Section 15.
2. Keep each feature script independently runnable and clearly named/described.
3. Use shared service modules to avoid duplicated logic.
4. Do not add scripts without a strong, explicit reason.
5. Do not add GUI, server, database, telemetry, plugin system, agent-provider abstraction, or unnecessary dependencies.
6. Do not run tests, builds, linters, formatters, type checks, benchmarks, installs, the application, Agy, Git mutations, or any other executable validation command.
7. Do not run commands simply to verify that an implementation works.
8. Do not commit, push, publish, create a release, or modify remote repository settings.
9. Do not change user shell profiles, system configuration, environment variables, or terminal settings.

At completion, provide a concise report with:

- What was implemented.
- The four scripts and their names/descriptions.
- The shared Agy Runner architecture.
- The Windows and Linux installation commands for the repository owner to run later.
- Any Agy invocation or platform limitation that remains unresolved.
- Any incomplete feature or known limitation.
- An explicit statement: **“Tests, builds, installers, Agy, and runtime commands were not run, as instructed.”**

Do not say that the project is fully tested, verified, or production-ready. Do not claim success for anything that was not executed.

---

# 18. Product and technical references

The Agy integration is specifically for Google's Antigravity CLI, not another tool that happens to use the `agy` command name.

Google's Codelab documents the Antigravity CLI and lists its print-mode option:

- **Google Codelab — Spec-Driven Development with Antigravity CLI:** https://codelabs.developers.google.com/sdd-agy-cli

The Codelab describes `agy --print` as running a single prompt non-interactively and printing the response. It also lists `-p` as the short alias. Use the documented `--print` form in WORK CLI.

Do not rely on third-party agent wrappers, undocumented command flags, or another agent's CLI syntax.

---

# Product summary

**WORK CLI is one lightweight open-source Python command-line tool for Windows and Linux. It has exactly four main feature scripts: `ship.py` for Git commit/push, `agent.py` for sending custom prompts to Agy and capturing the response, `workspace.py` for creating directories and cloning branches, and `rebase.py` for an Agy-powered rebase/PR update. Every feature script has its own clear name, description, and runnable Python entry point. `agent` and `rebase` share one Agy Runner. Agy is the only supported agent. The product stays local, avoids GUI and background services, protects the user's original terminal, and must not grow extra scripts without a strong reason. During implementation of this specification, the coding agent must not run tests, builds, installs, Agy, the application, or any executable validation commands.**
