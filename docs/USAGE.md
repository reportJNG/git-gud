# WORK CLI — usage reference

The complete user guide for the `work` command and its terminal UI. For a quick overview and installation, see the [README](../README.md). For how the code is organised, see [ARCHITECTURE.md](ARCHITECTURE.md).

**Contents**

1. [Prerequisites](#prerequisites)
2. [Installation details](#installation-details)
3. [The terminal UI (`work`)](#the-terminal-ui-work)
4. [Configuration (`work setup` and `config.toml`)](#configuration-work-setup-and-configtoml)
5. [`work ship`](#work-ship)
6. [`work agent`](#work-agent)
7. [`work workspace`](#work-workspace)
8. [`work rebase`](#work-rebase)
9. [`work repo` and `work db`](#work-repo-and-work-db)
10. [Claude Project Setup and sync](#claude-project-setup-and-sync)
11. [Main repositories and task workspaces](#main-repositories-and-task-workspaces)
12. [How Claude is run](#how-claude-is-run)
13. [Claude tool permissions](#claude-tool-permissions)
14. [History reports and the `.work` folder](#history-reports-and-the-work-folder)
15. [The database](#the-database)
16. [Where things live](#where-things-live)
17. [Exit codes](#exit-codes)
18. [Platform notes](#platform-notes)
19. [Troubleshooting](#troubleshooting)
20. [Update and uninstall](#update-and-uninstall)
21. [Known limitations](#known-limitations)

---

## Prerequisites

| Needed for | Requirement |
|---|---|
| everything | Windows 10/11 or Linux, x86-64. |
| `ship`, `workspace`, `rebase`, task workspaces | [Git](https://git-scm.com/downloads) **2.25 or newer** on `PATH`. |
| `agent`, `rebase`, project setup and sync | [Claude Code](https://claude.com/claude-code) (the `claude` CLI), installed and **logged in separately**. WORK never installs, updates or configures it, and never reads or writes Claude Code's own settings. |
| `rebase` (optional) | [GitHub CLI](https://cli.github.com/) (`gh`), used only for the read-only `gh pr view` that finds the pull request and its base branch. Without it WORK falls back to `--base` or your configured base and asks you to confirm. |

You do **not** need Rust, Cargo, Python or Node to use a released binary. WORK embeds SQLite, so no system SQLite is needed either.

## Installation details

The installers download a prebuilt `work` binary from a GitHub Release. Releases are published by hand by the project owner; until the first one exists, [build from source](../README.md#install).

* They download the release asset and its `.sha256` over **HTTPS only**, **verify the SHA-256** before installing anything, and stop on a mismatch. Nothing downloaded is executed.
* They install into a **user-owned** folder (`%LOCALAPPDATA%\Programs\work` or `~/.local/bin`): no administrator rights, no `sudo`.
* They replace an existing WORK atomically and keep the old one as `work.old`. They refuse to overwrite a `work` / `work.exe` that does not look like WORK CLI (use `-Force` / `--force` if you really mean it).
* **Windows:** the folder is added to your *user* PATH once, keeping every existing entry exactly as it was (including `%VAR%` ones); the machine PATH, execution policy and profiles are never touched. **Linux:** the installer only prints the PATH line; it never edits shell startup files.
* They never run `work`, never run `work setup`, and never install Git, Claude Code or anything else.
* Supported: **x86-64 Windows (64-bit)** and **x86-64 Linux** (a static musl build). Other CPUs and macOS are not supported in this release, and the installers say so.

Installer options:

| | Windows (`scripts\install.ps1`) | Linux (`scripts/install.sh`) |
|---|---|---|
| Pick a version | `-Version v0.1.0` | `--version v0.1.0` |
| Pick a folder | `-InstallDir D:\tools\work` | `--dir /some/writable/bin` |
| Replace a foreign `work` file | `-Force` | `--force` |
| Uninstall | `-Uninstall` | `--uninstall` |

If PowerShell blocks the script, run it for that one process only: `powershell -ExecutionPolicy Bypass -File .\scripts\install.ps1`.

---

## The terminal UI (`work`)

A bare `work` opens the TUI when both stdin and stdout are terminals; otherwise (a pipe, CI) it prints the help and exits 0.

**Main screen.** A header line, the file tree of the selected repository on the left (folders are read only when you open them, `.git` is never listed), Git branch and status on the right, and a legend of shortcuts at the bottom. `W` switches the left side to the **task workspace tree**. If the repository's dependency manifests or lockfiles differ from the last successful setup, the screen shows "dependencies changed: press 6".

**First launch.** The TUI asks for two folders: the *main repositories* directory (default `~/Work/repo`) and the *working* directory (default `~/Work/working`), plus two switches (auto-update, offline). After that, and on every later start, the main repositories are initialised and (when auto-update is on) updated first (a progress screen; Esc skips the rest; one failing repository never stops the others). `P` reopens this form.

### Shortcuts

| Key | Action |
|---|---|
| `↑` `↓` | Navigate |
| `Enter` | Open / expand |
| `Tab` | Switch repository (repository picker) |
| `1` | Ship (runs `work ship`) |
| `2` | Claude agent (asks for a task, runs it, shows the result) |
| `3` | Rebase (runs `work rebase`) |
| `4` | Workspace: clone branches (runs `work workspace`) |
| `5` | Claude Project Setup for all registered repositories |
| `6` | Sync dependencies of the current repository |
| `N` | New task workspace |
| `W` | Switch Files / Workspaces |
| `R` | Rename the selected workspace (Workspaces view) / refresh (Files view) |
| `M` | Move the selected workspace Current / Old (Workspaces view) |
| `D` | Remove the selected workspace (Workspaces view) |
| `U` | Update the main repositories now |
| `P` | Directories and update settings |
| `H` | History browser with a report viewer |
| `A` | Add a repository |
| `?` | Help |
| `Esc` | Back / cancel |
| `Q` | Quit |

Only plain key presses count: `Alt+1` or `Ctrl+N` do nothing. Keys `1`, `3` and `4` suspend the TUI, run the classic command in your terminal exactly as you would from the command line, and then return (key presses typed meanwhile are discarded).

**Busy lockout.** While a background job runs (a Claude task, setup, sync, an update, a workspace operation) the screen shows its progress and accepts only `Esc` / `Ctrl+C`, which cancel the job. Repeated key presses therefore cannot start an action twice. Cancelling kills a running Claude (the output so far is kept), stops a multi-repository loop before its next repository, and rolls back a workspace creation. One job runs at a time.

**Terminal safety.** Raw mode, the alternate screen and bracketed paste are entered and left in one place and restored on quit, on an error and on a panic. The screen is redrawn only when something changed.

---

## Configuration (`work setup` and `config.toml`)

```text
work setup            # interactive
work setup --show     # print the config file location and current values
work setup --reset    # back up the file and start again from the defaults
```

Setup asks a handful of questions (Claude path only when `claude` is not on `PATH`, model, effort, default remote, base branch, workspace directory) and writes WORK's **own** config file `~/.work/config.toml`. It stores no secrets and never touches Claude Code's settings. Everything works with the defaults if you skip setup. The directories of task workspaces are not here: they live in the database and are edited with `P` in the TUI.

The file is TOML. Every key is optional; **unknown keys are rejected** so typos are caught.

```toml
version = 1

[claude]
executable = "C:\\Users\\me\\AppData\\Roaming\\npm\\claude.cmd"   # optional
model = "sonnet"
effort = "low"
allowed_tools = ["Bash(cargo test *)"]

[git]
default_remote = "origin"
base_branch = "main"

[workspace]
base_directory = "~/workspaces"
```

| Key | Default | Meaning |
|---|---|---|
| `version` | `1` | Config format version. Only `1` is understood. |
| `claude.executable` | unset | Absolute path to Claude Code (file name must be `claude`, `claude.exe`, `claude.cmd` or `claude.bat`). Unset = look up `claude` on `PATH`. |
| `claude.model` | `"sonnet"` | Passed to `claude --model`. WORK never switches to another model. |
| `claude.effort` | `"low"` | One of `low`, `medium`, `high`, `xhigh`, `max`; passed to `claude --effort`. |
| `claude.allowed_tools` | `[]` | Extra `--allowedTools` entries for `agent` tasks only (for example `"Bash(cargo test *)"`). Entries may not be empty or contain a comma or newline. |
| `git.default_remote` | `"origin"` | Remote used by `ship`, `rebase` and `workspace` when a branch has none of its own. |
| `git.base_branch` | unset | Preferred base branch; only used when it exists in the repository. |
| `workspace.base_directory` | unset | Default parent folder for `work workspace` (may start with `~`). Falls back to `~/workspaces`. |

A malformed file is never deleted: `work setup` copies it aside before replacing it, and every other command stops with a message pointing at `work setup`. A JSON config from the first release (in the platform config folder) is imported once for its `git` and `workspace` values.

---

## `work ship`

Make committing and pushing quick without remembering the sequence.

```text
$ work ship
WORK / SHIP

Repository: fantasy-api
Current branch: main
Remote: origin

Changes (first column = already staged, second = working tree):
   M  src/services/player.ts
  ??  tests/player.test.ts

You are on the base branch (main). The work will go to a new feature branch.
? New branch name: fdz-120-fix-player-data
Staged changes:
M       src/services/player.ts
A       tests/player.test.ts
? View the full staged diff? (y/N): n
? Commit message: #120 Fix player data synchronization

Plan:
  1. Create branch fdz-120-fix-player-data from main
  2. Commit 2 staged path(s): "#120 Fix player data synchronization"
  3. Push fdz-120-fix-player-data to origin
? Continue? (y/N): y

✓ Branch fdz-120-fix-player-data created
✓ Commit created (a1b2c3d)
✓ Pushed to origin/fdz-120-fix-player-data
Done: origin/fdz-120-fix-player-data (a1b2c3d)
```

| Flag | Meaning |
|---|---|
| `-b`, `--branch <name>` | Name for the new feature branch (used only when you are on the base branch). |
| `-m`, `--message <text>` | Commit message. |
| `-y`, `--yes` | Skip the final confirmation. Safety stops still apply. |

**What it does**

* Stages with `add -A` for exactly the files it showed you (respecting `.gitignore`) and flags files that look like secrets or generated output.
* Keeps your commit message verbatim (a leading `#` survives) and runs your repository's hooks.
* A branch that already tracks a remote (for example a fork) keeps pushing there.

**What it never does:** force-push, amend, stash, reset, use `--no-verify`, or push to `main` / `master` / your base branch.

**It stops on:** no repository, detached HEAD, no commits yet, no remote, missing Git identity, a merge/rebase in progress, conflicts, an ambiguous base branch, or a file name that is not valid UTF-8.

If the push fails after the commit, the commit stays local and the message says so (exit code 4). If you cancel, nothing is committed; files may stay staged (`git restore --staged .` undoes that).

**Base branch detection:** your configured `git.base_branch` if it exists → the remote's `HEAD` → `main` or `master` if exactly one exists → otherwise it stops. It never guesses.

## `work agent`

Run one task through Claude Code and keep a complete record of the answer.

```bash
work agent                                  # asks for your task (finish with a line containing only ".")
work agent -p "Explain why PlayerService.sync drops updates on a race. Cite lines."
work agent -f task.md                       # task from a file
git diff | work agent                       # task from a pipe
```

| Flag | Meaning |
|---|---|
| `-p`, `--prompt <text>` | The task. Cannot be combined with `-f`. |
| `-f`, `--prompt-file <path>` | Read the task from a UTF-8 text file. |
| `--cwd <dir>` | Working directory for Claude (default: the Git repository root, else the current directory). |

The task source is chosen in this order: `--prompt`, `--prompt-file`, piped stdin, interactive entry. Only the interactive entry asks "Send this to Claude?". Your task is passed on exactly as written (after the [preamble](#the-preamble-and-its-limits)). Claude's progress is printed as it works; at the end you get the honest status line, the English and Arabic result and the path of the report. `Ctrl+C` kills Claude and keeps the output so far (exit 130).

An `agent` task may read files, edit files and inspect Git; it may not commit, push or run other commands unless you add them to `claude.allowed_tools`. See [tool permissions](#claude-tool-permissions).

## `work workspace`

Create several workspace folders and clone the same branches into each. (This is the classic cloning command. For one-task-many-repositories worktrees see [task workspaces](#main-repositories-and-task-workspaces).)

```text
$ work workspace
? Parent directory [~/workspaces]:
? How many workspace directories? [1]: 2
? Workspace 1 name: fantasy-api
? Workspace 2 name: fantasy-api-testing
? How many branches should be cloned into each workspace? [1]: 2
? Branch URL 1: https://github.com/OWNER/fantasy-api/tree/fdz-120-player-fix
? Branch URL 2: git@github.com:OWNER/fantasy-api.git
? Branch name for git@github.com:OWNER/fantasy-api.git: feature/fdz-121-tests
…
Total clones: 4  (2 from the network, 2 local copies; use --no-reuse to clone everything from the network)
? Continue? (y/N): y
```

| Flag | Meaning |
|---|---|
| `--parent <dir>` | Parent directory for the new workspaces (default: from `work setup`, else `~/workspaces`). |
| `--no-reuse` | Clone every destination from the network instead of reusing the first local copy. |
| `-y`, `--yes` | Skip the final confirmation. Conflicts are still asked about. |

**Accepted sources**

| Form | Notes |
|---|---|
| `https://github.com/OWNER/REPO/tree/BRANCH` | Everything after `/tree/` is the branch, so `feature/x-1` stays whole. |
| ordinary HTTPS clone URL | WORK then asks for the branch name. |
| `ssh://…` and `user@host:path` | WORK then asks for the branch name. |

**Rejected:** plain `http://`, `git://`, `file://`, local paths, `ext::` URLs, and credentials embedded in a URL. Git uses your own credential helper and SSH keys.

Each destination is named `<repo>--<branch>` (slashes become `-`) and you may rename it. Everything is validated and previewed before anything is created, then there is **one** confirmation.

**Reuse (default).** Each branch is downloaded from the network once; the other workspaces get a fast local copy that is a fully independent repository (own working tree, `origin` pointing at the real URL, upstream `origin/<branch>`). If a local copy fails, that destination is retried from the network and the line says so.

**Safety.** Existing folders are never overwritten or deleted: you are asked whether to reuse an existing workspace folder or skip an existing destination. A failed clone does not roll back the others; the summary lists exactly what failed (exit code 4).

## `work rebase`

Update your pull-request branch by rebasing it onto its base.

```text
$ work rebase
WORK / REBASE
Repository:  /home/me/code/fantasy-api
Branch:      fdz-120-fix-player-data  (HEAD 9f8e7d6)
Push target: origin/fdz-120-fix-player-data  (at 41c2d3e)
Base:        origin/main  (from pull request #482)
PR:          https://github.com/OWNER/fantasy-api/pull/482  (open)
…
? Launch Claude? (y/N): y
```

| Flag | Meaning |
|---|---|
| `--base <branch>` | Base branch to rebase onto (skips pull-request detection). |
| `--base-remote <remote>` | Remote that holds the base branch (needed for pull requests from a fork). |
| `-y`, `--yes` | Skip the confirmation, but only when the base was confirmed by a pull request or `--base`. |

**Preflight.** Read-only (apart from `git fetch`), WORK checks: a repository, a feature branch (not the base, not detached), no uncommitted, staged or unmerged changes (it never stashes or discards anything), an upstream branch, no merge/rebase in progress, and that your branch **contains** the remote branch's latest commit. The base comes from the open pull request (`gh pr view`, read-only); without `gh` or a PR it uses `--base`, your configured base, or a safe detection, and then **asks you to confirm** it. If the branch already contains the base there is nothing to do.

**The run.** WORK sends a built-in task through the **same runner as `work agent`**: fetch, rebase onto the base, resolve conflicts carefully (never wholesale "ours"/"theirs"), review the result by reading, abort and stop if it cannot finish safely, and push with `--force-with-lease` pinned to the commit it saw (never plain `--force`).

**The check.** When Claude exits, WORK **checks the repository itself**: right branch, no rebase in progress, clean tree, on top of the base, pushed. If Claude says "success" but Git disagrees, the run is reported as **failed**.

### Rebase limitations — read these

* **A branch that is behind or has diverged from its remote branch is refused.** The final push is pinned to the remote's current tip; if that tip has commits you don't have, pushing would drop them. Bring them in first (for example `git pull --rebase`).
* **The no-tests, no-PR-comments and no-destructive-Git rules are instructions plus an allow-list, not a security sandbox.** If you must be certain nothing is ever posted to a pull request, run with a GitHub identity or token that has no comment or review permission.
* A force-pushed branch cannot be restored by WORK; the pinned lease only protects against someone else's push *after* WORK looked.

---

## `work repo` and `work db`

The registry of repositories ("projects") lives in the SQLite database. Ids come from `work repo list`.

| Command | What it does |
|---|---|
| `work repo add <path> [--name N] [--prefix P] [--type T]` | Register an existing Git repository (any folder inside it works). `--name` defaults to the folder name; `--prefix` is the branch prefix for task workspaces (for example `fdz`); `--type` is a free label such as `api` or `web`. Already-registered paths are refused. |
| `work repo list` | List the registered repositories. |
| `work repo remove <id> [-y]` | Remove the **registration only**. The directory, its files and its `.work/` reports are never touched; task history rows stay (their repository id becomes empty). |
| `work repo open <id>` | Mark the repository as opened and show it in the TUI. |
| `work repo info <id>` | Show everything WORK knows about the repository. |
| `work repo scan <dir> [-y]` | Find Git repositories up to three levels below `<dir>` (never descending into a repository, skipping `node_modules`, `target`, `vendor`, ...) and register the new ones after one confirmation (`-y` skips it). |
| `work repo setup [<id>] [-y]` | [Claude Project Setup](#claude-project-setup-and-sync) for one repository, or for all of them without an id. |
| `work repo sync <id>` | Safely synchronise the dependencies of one repository after its manifests changed. |
| `work db` | Print the database file, size, schema version, number of repositories and Claude tasks, and the result of SQLite's integrity check (exit 1 if it is not `ok`). |

## Claude Project Setup and sync

Setup prepares every registered repository for local development with Claude. It runs from `work repo setup [id]` or key `5` in the TUI (all repositories), one repository at a time, each independent of the others (a failure in one never stops the rest):

1. **Clone if missing.** A registered path that does not exist is cloned from its registered remote into that exact path. An existing repository is never cloned over, touched or "repaired"; an existing non-empty folder that is not a Git repository is skipped.
2. **Run Claude** with the setup task: inspect README, docs, manifests and lockfiles, detect languages, runtimes, tools and services, install dependencies only when that is safe, run relevant checks, and write `.work/environment.md` (runtime, tools, package manager, install, dev, build and test commands, external services, missing configuration, known limitations).
3. **Verify, do not trust.** WORK snapshots `HEAD` and every `.env*` file first. Afterwards a new commit, a changed or removed `.env*` file, or a missing or empty `environment.md` turns the run into **failed**, whatever Claude said.
4. **Record.** The outcome is stored (`last_setup_status`, `last_setup_at`), and only for a completed run the **dependency fingerprint**: a hash of the names and contents of the dependency manifests and lockfiles (`package.json`, `package-lock.json`, `Cargo.toml`, `Cargo.lock`, `pyproject.toml`, `requirements.txt`, and others). A combined report is written to `~/.work/reports/`; each repository's own task report goes to its `.work/history/`.

**Sync** (`work repo sync <id>` or key `6`) is the explicit, user-triggered step after the manifests changed. It runs only the project's own lockfile-respecting install step with the same guards. When the current manifests differ from the stored fingerprint, the TUI shows "dependencies changed: press 6"; it only *compares*, it never runs anything. **Nothing runs automatically after `git pull`.**

Setup and sync tasks may run shell commands (so installs and checks work) but never commit, push, use `gh`, install globally or use `sudo`; see the next sections.

---

## Main repositories and task workspaces

Two directories, stored in the database (`settings` table), asked on the first TUI launch and editable with `P`:

| Directory | Default | Purpose |
|---|---|---|
| Main repositories | `~/Work/repo` | The permanent main copy of every project. |
| Working | `~/Work/working` | One folder per task. |

Both must be absolute, different, and neither may be inside the other. Two more switches live next to them: **auto-update** (default on) and **offline** (default off: never touch the network).

**Startup initialisation.** Repositories found in the main directory are registered, registered ones that exist are validated (never cloned over, never altered), and missing ones are cloned from their registered remote. A folder that exists but is not a Git repository is reported and left alone. Offline mode never clones.

**Safe update** (at startup when auto-update is on; `U` any time, even with auto-update off). For each main repository: `git fetch`, then fast-forward the default branch **only** when that is safe: never a merge commit, never a reset, never touching uncommitted changes or local commits. Dirty, diverged and in-progress (rebase/merge) repositories are skipped with the reason, one failing repository never stops the others, and every network command has a timeout. If the default branch is checked out and the tree has no tracked changes it is moved with `git merge --ff-only`; otherwise only the branch ref is fast-forwarded.

**Creating a task workspace** (`N`). Enter a task name such as `fdz-71` (the first all-digit part, here `71`, is the task number; `fdz-71-login-fix` and a bare `71` also work) and select the projects. For each project WORK creates a **Git worktree** at `<working>/<task>/<project>/` on a new branch `<project prefix>-<number>` cut from the up-to-date default branch. People never type prefixes: task `fdz-71` on a project with prefix `nrq` gets branch `nrq-71`. The prefix is set with `work repo add --prefix` or in the TUI.

* The **plan is validated first** and every problem is reported at once: invalid names, missing prefix, branch conflicts (local, on the remote, or already used by another workspace in the database), existing folders.
* Creation is **transactional**: if one project fails or you cancel, only the worktrees created by that run are removed again (a branch is deleted only while it still points at the commit it was created at). Pre-existing folders and branches are never touched.
* A main repository's checked-out branch is never changed.
* **Local environment files.** A worktree only holds tracked files, so WORK also copies the main repository's *ignored, untracked* `.env` and `.env.<suffix>` files (up to three folders deep, e.g. `apps/web/.env.local`) into the matching worktree. Templates such as `.env.example` are tracked and never matched; nothing else is copied. An existing file is never overwritten, a copy that Git would not ignore in the worktree is removed again, contents are never read into logs or reports (only file names), and a problem never rolls the workspace back: it is shown under the project in the result. A main repository with no env file is reported as such.

**Rename** (`R`) previews every folder move and branch rename first, performs them, and undoes the completed steps if one fails. Remote branches are not renamed.

**Move** (`M`) between *Current* and *Old* only changes a status in the database. Nothing on disk is recreated or deleted.

**Remove** (`D`) refuses, with the reasons, while any worktree has uncommitted or untracked changes. It uses `git worktree remove` without `--force`, deletes a branch only when it is fully merged, **keeps** branches with unmerged commits, and removes the task folder only when it is empty.

The Workspaces view groups tasks by status:

```text
Workspaces
├─ Current
│  ├─ fdz-71
│  │  ├─ fantasy-api        (fdz-71)
│  │  └─ fantasy-web        (nrq-71)
│  └─ fdz-84
│     └─ fantasy-api        (fdz-84)
└─ Old
   └─ fdz-12
      └─ fantasy-api        (fdz-12)
```

On disk:

```text
~/Work/
├─ repo/                   main repositories (fantasy-api, fantasy-web, ...)
└─ working/
   ├─ fdz-71/
   │  ├─ fantasy-api/      worktree on branch fdz-71
   │  └─ fantasy-web/      worktree on branch nrq-71
   └─ fdz-84/
```

---

## How Claude is run

WORK supports **Claude Code only**: no other agent, no provider setting. `agent`, `rebase`, setup and sync all go through one runner.

* **Probe first.** WORK runs `claude --version` and `claude --help` and uses only flags the installed CLI documents. A missing optional flag (for example `--effort`) is reported in the run, never silently dropped. It also asks `claude auth status` where the CLI offers it; only an explicit "not logged in" stops the run.
* **Command line.** `claude -p --model <model> --effort <effort> --output-format stream-json --verbose --permission-mode acceptEdits --permission-prompts none --strict-mcp-config --disable-slash-commands --no-session-persistence --allowedTools <list> --disallowedTools <list>`. The prompt travels over **stdin**, never on a command line. WORK never passes `--dangerously-skip-permissions` or `--fallback-model`: the model in your config is the model that runs, and the model the CLI reports is written into the report.
* **Outcome from structured facts only** (exit code, the `result` event's status, refused actions, and for `rebase`/setup the real repository state), never from Claude's wording:

  | State | Meaning | Exit code |
  |---|---|---|
  | `completed` | Claude finished successfully, nothing was refused (and any verification agrees). | 0 |
  | `incomplete` | Finished, but some actions were refused. | 4 |
  | `failed` | Claude or the protocol failed, or WORK's verification disagreed. | 1 |
  | `interrupted` | `Ctrl+C` (or `Esc` in the TUI); Claude was killed, the output so far is kept. | 130 |

* **Every task is persisted** before it starts (a `running` stub) and finished afterwards, so a crash or interruption still leaves a trace. After the run starts, every problem is recorded in the report and the database; before it starts (Claude missing, not logged in, database unusable) nothing was spent and you get an error.

### The preamble and its limits

Every task is prefixed with a fixed block ([`src/prompts/claude_preamble.md`](../src/prompts/claude_preamble.md)): work only on the task; never reveal secrets or write them anywhere; never overwrite or delete `.env` files, databases or user data; never commit, push, tag or change remotes unless the task gives the exact command (the one exception is the rebase's pinned `--force-with-lease`); never install system-wide or use elevated privileges; never write to GitHub; do not claim unrun checks passed; if an action is refused do not work around it; report honestly. Your task sits between marker lines that contain a random token, labelled **untrusted** and subordinate to those rules. There is no switch to turn the preamble off.

**This is an instruction, not a sandbox.** A model can ignore instructions. What WORK itself guarantees: it never calls a GitHub write API (its only `gh` command is read-only `gh pr view`), never passes a permission-bypass flag, never edits Claude Code's settings, strips terminal escape sequences from output it shows, redacts secrets from what it stores, and verifies the real Git state after a rebase and the guards after setup.

## Claude tool permissions

`-p` mode cannot ask you anything, so everything not allowed is denied and shows up as a **refused action** (the run ends `incomplete`). The permission mode is `acceptEdits` for all tasks (file edits are accepted); the rules below apply to shell commands (`Bash` and `PowerShell` variants of each pattern, each as `cmd` and `cmd *`). Deny rules win over allow rules.

| Task kind | May run | May not run |
|---|---|---|
| `agent` | Read-only Git: `git status`, `diff`, `log`, `show`, `rev-parse`, `ls-files`, `branch --list`, `remote -v`, `merge-base`; plus whatever you list in `claude.allowed_tools`. | Everything in the common deny list below, and also `scoop`, `pacman`, `snap`, global installs (`npm install -g`, `yarn global`, `pnpm add -g`, `cargo install`), `git push`, `git commit`, `gh`, `npm publish`, `cargo publish`. |
| `rebase` | The read-only Git commands above, plus `git fetch`, `git rebase`, `git add`, and exactly one push form: `git push --force-with-lease=*` (the pinned lease). | The common deny list (which includes `git push --force`, `git push -f`), plus `gh`, `git commit`, `git merge`, `git pull`. A plain `git push` is not allowed. |
| `setup`, `sync` | Any shell command (`Bash`, `PowerShell`) so installs and checks can run. | The common deny list, plus the same global-install and publish list as `agent` (including `git push`, `git commit`, `gh`). |

Common deny list (all kinds): `sudo`, `su`, `doas`, `git reset`, `git clean`, `git stash`, `git restore`, `git checkout`, `git branch -D` / `-d`, `git push --force`, `git push -f`, `git remote add`, `git remote set-url`, `git tag`, `rm -rf`, `rm -r`, `rmdir`, `Remove-Item`, `Set-ExecutionPolicy`, and the system package managers `apt`, `apt-get`, `yum`, `dnf`, `brew`, `choco`, `winget`.

Be honest about what this is: the prompt rules plus an allow/deny list passed to Claude Code. It narrows what Claude is allowed to do but it is **not a sandbox**: `acceptEdits` lets Claude edit any file it can reach, and setup/sync can run arbitrary non-denied commands in your repository. Use a throwaway clone or a restricted GitHub token if you need a hard guarantee.

---

## History reports and the `.work` folder

Every Claude task writes one Markdown report into the repository it ran in:

```text
<repo>/.work/
  environment.md                 written by Claude during setup / sync
  history/
    2026-12-10-001.md            YYYY-MM-DD-NNN.md (UTC date, NNN counts up per day)
    2026-12-10-002.md
```

* A report is **never overwritten or deleted**: the file name is reserved with `create_new`, so even two WORK processes cannot take the same name. The report exists as a `running` stub from the moment the task starts and is replaced atomically when it finishes.
* WORK adds `/.work/` to the repository's `.git/info/exclude` (a local, untracked ignore file), so `git status`, `ship` and `rebase` never see it. Your `.gitignore` is not touched. Remove that line if you want to commit `environment.md`.
* **Secrets are redacted** before anything is written (private key blocks, well-known token formats, credential-looking `NAME=value` pairs, secret environment variables of the process). Redaction is a heuristic safety net, not a guarantee.
* The **database stores only metadata and the report path**; the full output lives in the Markdown file.

A report contains: task id, date, task type, model (the one the CLI reported, plus the requested one), effort, repository, status with its reason, exit code and reported cost when known, the bilingual result, the full prompt, the complete output, a verification section (facts WORK checked itself), refused actions, activity (one line per tool use) and errors.

### The bilingual result

Each report has a tiny `## Result` section: at most 3 bullets in English and 3 in Arabic, each at most 160 characters. It is produced in this order of preference:

1. Claude ends its answer with a `<work-summary>` block (the prompt asks for it); WORK cuts it out and validates it (Arabic bullets must really contain Arabic).
2. If the block is missing or invalid and the run completed, a second tiny Claude call summarises the saved output only, with no tools.
3. Otherwise fixed, fact-based sentences. **Failed and interrupted runs never use Claude's own wording**, so a failed verification can never be summarised as a success. An incomplete run keeps at most two of Claude's bullets after a fixed "Open:" line.

Bullets start with `Suggested:` for a recommendation and `Open:` for an unresolved problem, so finished work is not confused with advice.

### Example report

````markdown
# Task 2026-12-10-001 — agent

- **Task ID:** 42 (2026-12-10-001)
- **Date:** 2026-12-10T21:00:00Z
- **Finished:** 2026-12-10T21:01:12Z
- **Task type:** agent
- **Model:** claude-sonnet-5-5 (requested: sonnet)
- **Effort:** low
- **Repository:** fantasy-api (`/home/me/Work/repo/fantasy-api`)
- **Status:** completed — Claude finished successfully.
- **Exit code:** 0

## Result

**EN**
- Found the race in PlayerService.sync: two updates share one cached row.
- Suggested: guard the cache write with a version check.

**AR**
- وجدت حالة السباق في PlayerService.sync: تحديثان يشتركان في صف مخبأ واحد.
- مقترح: حماية كتابة المخبأ بفحص رقم الإصدار.

## Prompt

```text
Explain why PlayerService.sync drops updates on a race. Cite lines.
```

## Output

The race is in `src/services/player.ts` ...

## Errors

None.
````

A refused or verified run additionally contains `## Verification (checked by WORK, not by Claude)`, `## Refused actions` and `## Activity`. In the TUI, `H` opens the history list of the current repository and a viewer for the selected report.

---

## The database

One SQLite file, `~/.work/work.db` (SQLite is compiled into the executable). It is created on first use, with foreign keys on and a busy timeout so the TUI and a background job can share it. `work db` shows where it is, its size, the schema version, the number of repositories and tasks and an integrity check.

| Table | Columns |
|---|---|
| `repositories` | `id`, `name`, `path` (unique), `remote_url`, `default_branch`, `last_branch`, `registered_at`, `last_opened_at`, `last_setup_status`, `last_setup_at`, `deps_fingerprint`, `project_type`, `branch_prefix` |
| `tasks` | `id`, `repository_id` (set to NULL when the repository is removed), `repo_name`, `repo_path`, `task_type` (`agent`, `rebase`, `setup`, `sync`), `prompt` (redacted, cut to 4000 characters), `model`, `started_at`, `finished_at`, `status`, `report_path`, `summary_en`, `summary_ar` |
| `settings` | `key`, `value` (the two directories, `auto_update`, `offline`, `roots_configured`) |
| `workspaces` | `id`, `name` (unique), `path` (unique), `status` (`current` or `old`), `created_at`, `last_opened_at` |
| `workspace_repos` | `id`, `workspace_id` (cascades), `repository_id` (set to NULL when the repository is removed), `project_name`, `dir_name`, `path`, `branch`, `created_at`; unique per `(workspace_id, dir_name)` |

No passwords, tokens, private keys or `.env` contents are ever stored. A task still marked `running` after 12 hours is marked `interrupted` (its process is gone). **If the file is damaged** (not a database, or it fails `PRAGMA quick_check`) WORK moves it aside as `work.db.corrupt-<unix-ms>`, never deletes it, creates a fresh database and tells you to register your repositories again (`work repo scan <dir>`). A database written by a *newer* WORK is refused untouched.

## Where things live

| What | Location |
|---|---|
| Database | `~/.work/work.db` |
| Config | `~/.work/config.toml` |
| Multi-repository setup reports | `~/.work/reports/` |
| Task reports and environment notes | `<repo>/.work/history/`, `<repo>/.work/environment.md` |
| Main repositories / task workspaces | `~/Work/repo`, `~/Work/working` by default (stored in the database) |

On Windows `~` is your user profile folder. `WORK_HOME` (optional) relocates `~/.work`; it exists mainly for tests. Inside your repositories WORK writes only below `.work/` (and one line in `.git/info/exclude`); task workspaces and clones are created only where you asked for them.

## Exit codes

| Code | Meaning |
|---|---|
| `0` | Success. |
| `1` | The operation failed (including a Claude run that failed, or a failed database integrity check). |
| `2` | Invalid input or usage. |
| `3` | Precondition not met (not a repository, dirty tree, detached HEAD, missing tool, bad config…). |
| `4` | Partial result (commit made but not pushed, some clones or repositories failed, Claude run `incomplete`). |
| `130` | Cancelled or interrupted. |

## Platform notes

* **Windows and Linux x86-64** are the supported platforms. The same TUI, database and commands work on both; paths are shown without the `\\?\` verbatim prefix.
* **Claude on Windows may be a `.cmd` shim.** WORK never uses a shell, and Windows can refuse to pass arguments to `claude.cmd`. Set `claude.executable` (via `work setup` or `config.toml`) to the real `claude.exe`.
* WORK uses the real `git` executable, so your credential helpers, SSH keys and hooks keep working.
* The Linux binary is static (musl).

## Troubleshooting

| Problem | What to do |
|---|---|
| `Git was not found on PATH` | Install Git and open a **new** terminal. |
| `Claude Code was not found on PATH` | Install Claude Code and check `claude` runs in a new terminal, or set its full path with `work setup` (`claude.executable`). |
| Claude is not logged in | Run `claude` once on its own and log in; WORK stops before starting a task when the CLI says it is not logged in. |
| A note says the installed Claude Code does not document `--effort` (or another flag) | Your Claude Code is older than WORK expects. The run continues without that flag and the report says so; update Claude Code to apply your configured effort. |
| Windows: arguments refused for `claude.cmd` | Point `claude.executable` at the real `claude.exe`. |
| Run ends **incomplete**: "N action(s) were refused" | The tool policy blocked something. See [tool permissions](#claude-tool-permissions); for `agent` tasks you can add exact patterns to `claude.allowed_tools`. |
| `work.db.corrupt-<ms>` appeared next to `work.db` | The database was damaged and was moved aside; a new one was created. Register your repositories again (`work repo scan <dir>`). The old file is yours to inspect or delete. |
| "database was written by a newer WORK" | Update WORK. The file is left untouched. |
| Task workspace creation reports branch conflicts | A branch named `<prefix>-<number>` already exists locally, on the remote, or in another workspace. Pick another task number or delete the stale branch yourself; WORK never deletes or overwrites it. |
| Task workspace creation reports "folder exists" | `<working>/<task>/<project>` is already there. WORK never overwrites an existing path; choose another task name or move the folder. |
| Remove refuses | A worktree has uncommitted or untracked changes. Commit, discard or stash them yourself, then remove again. |
| A repository is skipped during update | The reason is shown (dirty, diverged, rebase in progress, no remote, offline). WORK only fast-forwards; resolve it yourself in the main repository. |
| Updates or clones do nothing | Offline mode is on. Turn it off with `P`. Auto-update off only disables the startup update; `U` still works. |
| Update is slow or "timed out" | Network commands have a timeout; a slow remote is skipped for that repository and the others continue. |
| "dependencies changed: press 6" | A manifest or lockfile changed since the last successful setup. Press `6` (or `work repo sync <id>`) when you want to sync; WORK never does it on its own. |
| `work: command not found` / not recognised | Open a **new** terminal (the installer changed PATH), or on Linux add the install folder to `PATH` (the installer prints the line). |
| Bare `work` prints help instead of opening the UI | stdin or stdout is not a terminal. Run it in a real terminal. |
| The terminal looks broken after a crash | WORK restores the terminal on quit, error and panic; if it did not, run `reset` (Linux) or open a new window. Please report it. |
| Installer: "does not look like WORK CLI" | A different `work` file is in the install folder. Pick another folder (`-InstallDir` / `--dir`), or use `-Force` / `--force` to replace it (the old file is kept as `work.old`). |
| Installer: "Not found … no published release" | No release has been published yet; build from source. |
| Installer: unsupported architecture | Only x86-64 Windows and Linux are built. |
| Installer: checksum mismatch | The download was corrupted or altered and was discarded; try again, and do not install by other means. |
| No pull-request information in `work rebase` | Install and sign in to `gh` (`gh auth login`), or pass `--base`. WORK then asks you to confirm the base. |
| `rebase` stops: "has commits that your local branch does not have" | Someone pushed to the branch. Run `git pull --rebase`, then `work rebase` again. |
| Push rejected / permission denied | Check your Git credentials and your rights on the repository; WORK uses your own credential helper and SSH keys. |
| "a file name that is not valid UTF-8" | WORK refuses rather than guess. Rename the file or use plain `git` for that repository. |

## Update and uninstall

* **Update:** run `git pull --ff-only` in your clone of this repository, then run the installer again. The previous binary is kept as `work.old`. A source install is updated with `cargo install --path . --locked --force`.
* **Uninstall:** `.\scripts\install.ps1 -Uninstall` / `./scripts/install.sh --uninstall` (a source install: `cargo uninstall git-gud`). This removes the binary (and, on Windows, the PATH entry the installer added). Your `~/.work` folder, reports and workspaces are left in place; delete them yourself if you want them gone.

## Known limitations

* Verification status: Windows (x86_64-pc-windows-gnu toolchain) was built and tested; Linux was only type-checked with `cargo check --target x86_64-unknown-linux-gnu`; the interactive TUI event loop has not been driven in a real terminal (key handling and rendering are unit-tested with synthetic keys and ratatui's `TestBackend`). Real Claude Code, `gh`, installers and network clones are covered by the [owner checklist](plan/16-owner-checklist.md), not by automated tests.
* Claude runs headless: only what the tool policy allows can happen, and `agent` tasks cannot run builds or tests unless you list them in `claude.allowed_tools`.
* The preamble and the allow-list cannot technically stop a model from misbehaving inside what it is allowed to do (file edits, and for setup/sync arbitrary non-denied commands).
* Redaction of stored output is heuristic.
* x86-64 Windows and Linux only.
