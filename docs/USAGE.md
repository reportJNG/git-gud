# WORK CLI — usage reference

The complete user guide for the `work` command. For a quick overview and installation, see the [README](../README.md). For how the code is organised, see [ARCHITECTURE.md](ARCHITECTURE.md).

**Contents**

1. [Prerequisites](#prerequisites)
2. [Installation details](#installation-details)
3. [Configuration (`work setup`)](#configuration-work-setup)
4. [`work ship`](#work-ship)
5. [`work agent`](#work-agent)
6. [`work workspace`](#work-workspace)
7. [`work rebase`](#work-rebase)
8. [How Agy is run](#how-agy-is-run)
9. [Where things live](#where-things-live)
10. [Exit codes](#exit-codes)
11. [Troubleshooting](#troubleshooting)
12. [Update and uninstall](#update-and-uninstall)
13. [Known limitations](#known-limitations)

---

## Prerequisites

| Needed for | Requirement |
|---|---|
| everything | Windows 10/11 or Linux, x86-64. |
| `ship`, `workspace`, `rebase` | [Git](https://git-scm.com/downloads) **2.25 or newer** on `PATH`. |
| `agent`, `rebase` | [Google Antigravity CLI](https://antigravity.google/docs/cli/) (`agy`), installed and signed in **separately**, new enough to support `--input-format stream-json` (run `agy update` if unsure). WORK never installs, updates or configures Agy. |
| `rebase` (optional) | [GitHub CLI](https://cli.github.com/) (`gh`), used only for the read-only `gh pr view` that finds the pull request and its base branch. Without it WORK falls back to `--base` or your configured base and asks you to confirm. |
| Linux clipboard | `wl-clipboard` (Wayland) or `xclip` / `xsel` (X11). Without one, WORK says so and keeps the response in the session folder. |
| Linux `agent` / `rebase` window | A graphical session and one of gnome-terminal, konsole, xfce4-terminal, kitty, alacritty or xterm. Otherwise use `--terminal current`. |

You do **not** need Rust, Cargo, Python or Node to use a released binary.

## Installation details

The installers download a prebuilt `work` binary from a GitHub Release. Releases are published by hand by the project owner; until the first one exists, [build from source](../README.md#install).

* They download the release asset and its `.sha256` over **HTTPS only**, **verify the SHA-256** before installing anything, and stop on a mismatch. Nothing downloaded is executed.
* They install into a **user-owned** folder (`%LOCALAPPDATA%\Programs\work` or `~/.local/bin`): no administrator rights, no `sudo`.
* They replace an existing WORK atomically and keep the old one as `work.old`. They refuse to overwrite a `work` / `work.exe` that does not look like WORK CLI (use `-Force` / `--force` if you really mean it).
* **Windows:** the folder is added to your *user* PATH once, keeping every existing entry exactly as it was (including `%VAR%` ones); the machine PATH, execution policy and profiles are never touched. **Linux:** the installer only prints the PATH line; it never edits shell startup files.
* They never run `work`, never run `work setup`, and never install Git, Agy or anything else.
* Supported: **x86-64 Windows (64-bit)** and **x86-64 Linux** (a static musl build). Other CPUs and macOS are not supported in this release, and the installers say so.

Installer options:

| | Windows (`scripts\install.ps1`) | Linux (`scripts/install.sh`) |
|---|---|---|
| Pick a version | `-Version v0.1.0` | `--version v0.1.0` |
| Pick a folder | `-InstallDir D:\tools\work` | `--dir /some/writable/bin` |
| Replace a foreign `work` file | `-Force` | `--force` |
| Uninstall | `-Uninstall` | `--uninstall` |

If PowerShell blocks the script, run it for that one process only: `powershell -ExecutionPolicy Bypass -File .\scripts\install.ps1`.

## Configuration (`work setup`)

```text
work setup            # interactive
work setup --show     # print the config file location and current values
work setup --reset    # back up the file and start again from the defaults
```

Setup asks a handful of questions and writes WORK's **own** config file. It asks for the Agy path only when `agy` is not found on `PATH`. It never reads or changes Agy's settings and stores no secrets. Everything works with the defaults if you skip setup.

The file is JSON. Every key is optional; **unknown keys are rejected** so typos are caught.

| Key | Default | Meaning |
|---|---|---|
| `version` | `1` | Config format version. Only `1` is understood. |
| `agy.executable` | `null` | Absolute path to Agy (`agy`, `agy.exe`, `agy.cmd` or `agy.bat`). `null` = look up `agy` on `PATH`. |
| `agy.terminal_mode` | `"new"` | `"new"` always opens a separate window (stops if impossible), `"current"` runs in this terminal, `"auto"` opens a window when possible and otherwise asks. |
| `agy.terminal_executable` | `null` | Linux only: terminal emulator to use instead of auto-detection. |
| `agy.copy_output` | `true` | Copy Agy's response to the clipboard. |
| `git.default_remote` | `"origin"` | Remote used by `ship`, `rebase` and `workspace`. |
| `git.base_branch` | `null` | Preferred base branch; only used when it exists in the repository. |
| `workspace.base_directory` | `null` | Default parent folder for `work workspace` (may start with `~`). Falls back to `~/workspaces`. |
| `sessions.retain` | `10` | How many Agy session folders to keep (1–100). |

A malformed file is never deleted: `work setup` copies it to `config.json.bad-<timestamp>` before replacing it, and every other command stops with a message pointing at `work setup`.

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

Run one task through Agy and get the answer back.

```bash
work agent                                  # asks for your task (finish with a line containing only ".")
work agent -p "Explain why PlayerService.sync drops updates on a race. Cite lines."
work agent -f task.md --terminal current    # task from a file, run in this terminal
git diff | work agent                       # task from a pipe
```

| Flag | Meaning |
|---|---|
| `-p`, `--prompt <text>` | The task. Cannot be combined with `-f`. |
| `-f`, `--prompt-file <path>` | Read the task from a UTF-8 text file. |
| `--terminal new\|current\|auto` | Where to run Agy (default: from `work setup`). |
| `--no-copy` | Do not copy Agy's response to the clipboard. |
| `--cwd <dir>` | Working directory for Agy (default: the repository root, else the current directory). |

By default a **separate terminal window** opens and runs the session while your original terminal returns immediately and is left untouched. The window shows Agy's progress, ends with a summary, and waits for Enter. Your task is passed on exactly as written (after the [global pre-prompt](#the-global-pre-prompt-and-its-limits)).

## `work workspace`

Create several workspace folders and clone the same branches into each.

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

**Reuse (default).** Each branch is downloaded from the network once; the other workspaces get a fast local copy that is a fully independent repository (own working tree, `origin` pointing at the real URL, upstream `origin/<branch>`). If a local copy fails, that destination is retried from the network and the line says so. `--no-reuse` makes every destination an independent network clone.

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
? Launch Agy? (y/N): y
✓ Agy started in a new window (session 20261203T210501Z-7c2e)
```

| Flag | Meaning |
|---|---|
| `--base <branch>` | Base branch to rebase onto (skips pull-request detection). |
| `--base-remote <remote>` | Remote that holds the base branch (needed for pull requests from a fork). |
| `--terminal new\|current\|auto` | Where to run Agy (default: from `work setup`). |
| `--no-copy` | Do not copy Agy's response to the clipboard. |
| `-y`, `--yes` | Skip the confirmation, but only when the base was confirmed by a pull request or `--base`. |

**Preflight.** Read-only (apart from `git fetch`), WORK checks: a repository, a feature branch (not the base, not detached), no uncommitted, staged or unmerged changes (it never stashes or discards anything), an upstream branch, no merge/rebase in progress, and that your branch **contains** the remote branch's latest commit. The base comes from the open pull request (`gh pr view`, read-only); without `gh` or a PR it uses `--base`, your configured base, or a safe detection, and then **asks you to confirm** it. If the branch already contains the base there is nothing to do.

**The run.** WORK sends a built-in task through the **same runner as `work agent`**: fetch, rebase onto the base, resolve conflicts carefully (never wholesale "ours"/"theirs"), review the result by reading, abort and stop if it cannot finish safely, and push with `--force-with-lease` pinned to the commit it saw (never plain `--force`).

**The check.** When Agy exits, WORK **checks the repository itself**: right branch, no rebase in progress, clean tree, on top of the base, pushed. If Agy says "success" but Git disagrees, the run is reported as **failed**.

### Rebase limitations — read these

* **Agy must be allowed to run `git`.** Headless Agy cannot ask for approval ([see below](#how-agy-is-run)), so anything your own Agy permissions do not allow is refused and the run ends **incomplete**. Allow `git` in Agy's own permission settings; WORK will not change them for you.
* **A branch that is behind or has diverged from its remote branch is refused.** The final push is pinned to the remote's current tip; if that tip has commits you don't have, pushing would drop them. Bring them in first (for example `git pull --rebase`).
* **The no-tests, no-PR-comments and no-destructive-Git rules are instructions to Agy, not a security sandbox.** If you must be certain nothing is ever posted to a pull request, run Agy with a GitHub identity or token that has no comment or review permission.
* A force-pushed branch cannot be restored by WORK; the pinned lease only protects against someone else's push *after* WORK looked.

---

## How Agy is run

WORK supports **Agy only** (no other AI agent, no provider setting). Both `agent` and `rebase` use one shared runner:

* The prompt travels over **stdin as one stream-json `user` event** (`agy --input-format stream-json --output-format stream-json --disable-slash-commands --add-dir <folder>`), never on a command line, so there are no argument-length or quoting problems. There is **no fallback** to `--print` or any other protocol: if your Agy is too old, WORK says so and suggests `agy update`.
* A worker process (the hidden `work __worker`) runs Agy in the new window, shows its events, saves everything under the session folder, and decides the outcome from **structured facts** — the exit code, Agy's `result.status`, any refused actions — never from friendly wording.
* **Run states:**

  | State | Meaning | Exit code |
  |---|---|---|
  | `completed` | Agy exited 0, status `SUCCESS`, nothing refused (and, for rebase, Git agrees). | 0 |
  | `incomplete` | Finished, but Agy reported refused actions. | 4 |
  | `failed` | Agy failed, a protocol error occurred, or the rebase post-check failed. | 1 |
  | `interrupted` | Ctrl+C or the window was closed. | 130 |

* **Headless Agy cannot ask for approval.** Anything your own Agy permissions do not allow is refused (and Agy still exits 0). WORK lists every refusal it can see and never calls such a run "completed". See Agy's [permissions documentation](https://antigravity.google/docs/permissions?tab=cli); on Windows, rules use the `regex:` form, for example `command(regex:git( .*)?)`. WORK never edits Agy's settings and never uses `--dangerously-skip-permissions`.

### The global pre-prompt and its limits

Every task is prefixed automatically with a fixed instruction block ([`src/prompts/global_pre_prompt.md`](../src/prompts/global_pre_prompt.md)):

* work only on the task; never run tests, builds, linters, formatters, validation commands or servers;
* never install or download anything;
* no destructive Git (`reset --hard`, `clean`, force-push, history rewriting — except the one pinned `--force-with-lease` push of a rebase);
* never create or reply to pull-request comments or reviews;
* don't touch Agy, WORK or machine settings;
* don't claim unrun checks passed; if something is refused, don't work around it; report honestly.

Your task sits between random-token marker lines, labelled **untrusted** and subordinate to those rules, with a reminder after it. There is no switch to turn this off, and the worker refuses to start Agy if a prompt does not begin with it.

**This is an instruction to Agy, not a sandbox.** A model can ignore instructions. What WORK itself guarantees: it never calls a GitHub write API (its only `gh` command is read-only `gh pr view`), never passes a permission-bypass flag, never edits Agy's settings, shows Agy's output with terminal escape sequences removed, and verifies the real Git state after a rebase.

### Output capture and clipboard

Each run gets a session folder containing:

| File | Contents |
|---|---|
| `stdout.log` | Raw stream-json events from Agy. |
| `stderr.log` | Agy's diagnostics. |
| `combined.log` | What the window showed. |
| `response.txt` | The final response. |

The folders are private to you on Linux, and the most recent ones are kept (`sessions.retain`). Very long lines and very long streamed text are capped in memory, but the raw log keeps the events.

When the run is **completed** or **incomplete**, the response (escape sequences removed) is copied to the clipboard — the Windows clipboard, or `wl-copy` / `xclip` / `xsel` on Linux. The final result is always shown in the window; if copying is impossible you are told why and where `response.txt` is. "Copied" is never printed for a failed copy, a clipboard problem never turns a finished task into a failure, and failed or interrupted runs are never copied.

## Where things live

| What | Windows | Linux |
|---|---|---|
| Config | `%APPDATA%\work-cli\config\config.json` | `~/.config/work-cli/config.json` |
| Agy sessions | `%LOCALAPPDATA%\work-cli\cache\sessions\` | `~/.cache/work-cli/sessions/` |

Nothing is written into your repositories. `WORK_HOME` (optional) moves both under one folder (`<WORK_HOME>/config/config.json`, `<WORK_HOME>/cache/sessions/`); it exists mainly for tests. Session folders hold your prompts and Agy's output: delete old ones whenever you like.

## Exit codes

| Code | Meaning |
|---|---|
| `0` | Success. |
| `1` | The operation failed. |
| `2` | Invalid input or usage. |
| `3` | Precondition not met (not a repository, dirty tree, detached HEAD, missing tool, bad config…). |
| `4` | Partial result (commit made but not pushed, some clones failed, run `incomplete`). |
| `130` | Cancelled or interrupted. |

## Troubleshooting

| Problem | What to do |
|---|---|
| `Git was not found on PATH` | Install Git and open a **new** terminal. |
| `Agy … was not found on PATH` | Install Google Antigravity CLI and check `agy` runs in a new terminal, or set its full path with `work setup`. |
| `Agy ended before starting a session … stream-json` | Your Agy is too old or doesn't support headless stream-json: run `agy update`. WORK will not fall back to another mode. |
| Windows: arguments refused for `agy.cmd` | WORK never uses a shell. Point `work setup` at the real `agy.exe`. |
| Run ends **incomplete**: "N action(s) were refused" | Your Agy permissions blocked something. Allow what the task needs in Agy's permission settings (for rebase: `git`), then run again. |
| `work: command not found` / not recognised | Open a **new** terminal (the installer changed PATH), or on Linux add the install folder to `PATH` (the installer prints the line). |
| Installer: "does not look like WORK CLI" | A different `work` file is in the install folder. Pick another folder (`-InstallDir` / `--dir`), or use `-Force` / `--force` to replace it (the old file is kept as `work.old`). |
| Installer: "Not found … no published release" | No release has been published yet; build from source. |
| Installer: unsupported architecture | Only x86-64 Windows and Linux are built. |
| Installer: checksum mismatch | The download was corrupted or altered and was discarded; try again, and do not install by other means. |
| No window opened / "no supported terminal emulator" | Set one in `work setup`, or use `--terminal current`. Over SSH there is no graphical session: use `--terminal current`. |
| "Could not confirm that the Agy window started" | A slow terminal can take a while; if a window appears the run continues there. Otherwise open the session folder it names. |
| "Not copied: no clipboard helper found" | Install `wl-clipboard` or `xclip` / `xsel`; the response is saved in the session folder meanwhile. |
| No pull-request information in `work rebase` | Install and sign in to `gh` (`gh auth login`), or pass `--base`. WORK then asks you to confirm the base. |
| `rebase` stops: "has commits that your local branch does not have" | Someone pushed to the branch. Run `git pull --rebase`, then `work rebase` again. |
| Push rejected / permission denied | Check your Git credentials and your rights on the repository; WORK uses your own credential helper and SSH keys. |
| "a file name that is not valid UTF-8" | WORK refuses rather than guess. Rename the file or use plain `git` for that repository. |

## Update and uninstall

* **Update:** run `git pull --ff-only` in your clone of this repository, then run the installer again. The previous binary is kept as `work.old`. A source install is updated with `cargo install --path . --locked --force`.
* **Uninstall:** `.\scripts\install.ps1 -Uninstall` / `./scripts/install.sh --uninstall` (a source install: `cargo uninstall git-gud`). This removes the binary (and, on Windows, the PATH entry the installer added). Your configuration and session history are left in place; the installer prints their paths so you can delete them.

## Known limitations

* Linux x86-64 builds and passes unit/integration tests; Windows builds and full end-to-end checks against live remotes/PRs are still pending (see the [owner checklist](plan/16-owner-checklist.md)).
* Agy runs headless, so only what your own Agy permissions allow can happen; `work rebase` needs `git` allowed.
* Closing the Agy window stops Agy only as far as the operating system propagates the close: Linux ties Agy to the worker; on Windows there is no Job Object, so a leftover `agy` process after force-closing the window is possible (unverified).
* The pre-prompt cannot technically stop a model from ignoring it.
* x86-64 Windows and Linux only.
