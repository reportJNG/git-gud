# git-gud — WORK CLI

`work` is a small, fast, native command-line tool (one executable, no runtime to install) for four everyday developer workflows on **Windows and Linux**:

| Command | What it does |
|---|---|
| [`work ship`](#work-ship) | Branch if needed, stage, commit and push your work safely. One confirmation, never force-pushes. |
| [`work agent`](#work-agent) | Send a task to Google Antigravity CLI (`agy`) in a separate terminal window, capture the result, copy it to the clipboard. |
| [`work workspace`](#work-workspace) | Create several named workspace folders and clone the same set of branches into each one. |
| [`work rebase`](#work-rebase) | Have Agy rebase your pull-request branch onto its base, resolve conflicts and push it. WORK then checks the real Git state itself. |

Plus `work setup`, a short first-run configuration.

> ## ⚠️ Verification status
> This branch is **statically reviewed and prepared for owner verification — it has not been compiled, tested, installed or run.** The code, tests, installers and release workflow were written and reviewed by reading only, because the implementation rules forbade executing anything. Expect compile errors and failing tests on the first `cargo build` / `cargo test`, and fix them with ordinary commits. Nothing here has been verified on Windows or Linux, and no release has been published yet (so the installers have nothing to download until the owner publishes one). The checks still to do are listed, unchecked, in the [owner checklist](docs/plan/16-owner-checklist.md).

## Install

You need **Git**, and **Agy** if you want `work agent` / `work rebase` (see [Prerequisites](#prerequisites)). You do **not** need Rust, Cargo, Python or Node: the installers download a prebuilt `work` binary from a GitHub Release. Releases are published by hand by the project owner; until the first one exists, use [build from source](#build-from-source-developers).

### Windows (PowerShell)

```powershell
git clone https://github.com/reportJNG/git-gud.git
cd git-gud
.\scripts\install.ps1                  # or: -Version v0.1.0   /   -InstallDir D:\tools\work
```

Then **open a new terminal** and run `work --help`, then `work setup`.

If PowerShell blocks the script, run it for that one process only: `powershell -ExecutionPolicy Bypass -File .\scripts\install.ps1`.

### Linux

```bash
git clone https://github.com/reportJNG/git-gud.git
cd git-gud
./scripts/install.sh                   # or: --version v0.1.0   /   --dir /some/writable/bin
```

If the script prints that `~/.local/bin` is not on your `PATH`, add the `export PATH=…` line it shows to your shell's startup file (bash/zsh: `~/.bashrc` or `~/.zshrc`; fish: `fish_add_path ~/.local/bin`), open a **new terminal**, then run `work --help` and `work setup`.

### What the installers do (and don't)

* Download the release asset and its `.sha256` over **HTTPS only**, **verify the SHA-256** before installing anything, and stop on a mismatch. Nothing downloaded is executed.
* Install into a **user-owned** folder (`%LOCALAPPDATA%\Programs\work` or `~/.local/bin`): no administrator rights, no `sudo`.
* Replace an existing WORK atomically and keep the old one as `work.old`. They refuse to overwrite a `work` / `work.exe` that does not look like WORK CLI (use `-Force` / `--force` if you really mean it).
* **Windows:** add the folder to your *user* PATH once, keeping every existing entry exactly as it was (including `%VAR%` ones); never touch the machine PATH, execution policy or profiles. **Linux:** only print the PATH line; never edit shell startup files.
* Never run `work`, never run `work setup`, and never install Git, Agy or anything else.
* Supported: **x86-64 Windows (64-bit)** and **x86-64 Linux** (a static musl build). Other CPUs and macOS are not supported in this release, and the installers say so.

### Build from source (developers)

Needs [Rust](https://rustup.rs) 1.80+ (on Windows also the MSVC C++ build tools).

```bash
git clone https://github.com/reportJNG/git-gud.git && cd git-gud
cargo generate-lockfile        # first time only; the repository does not contain Cargo.lock yet
cargo install --path . --locked
```

## Prerequisites

| Needed for | Requirement |
|---|---|
| everything | Windows 10/11 or Linux, x86-64. |
| `ship`, `workspace`, `rebase` | [Git](https://git-scm.com/downloads) **2.25 or newer** on `PATH`. |
| `agent`, `rebase` | [Google Antigravity CLI](https://antigravity.google/docs/cli/) (`agy`), installed and signed in **separately**, new enough to support `--input-format stream-json` (run `agy update` if unsure). WORK never installs, updates or configures Agy. |
| `rebase` (optional) | [GitHub CLI](https://cli.github.com/) (`gh`), used only for the read-only `gh pr view` to find the pull request and its base branch. Without it WORK falls back to `--base` or your configured base and asks you to confirm. |
| Linux clipboard | `wl-clipboard` (Wayland) or `xclip` / `xsel` (X11). Without one WORK says so and keeps the response in the session folder. |
| Linux `agent` / `rebase` window | A graphical session and one of gnome-terminal, konsole, xfce4-terminal, kitty, alacritty or xterm. Otherwise use `--terminal current`. |

## First run

```text
work setup
```

It asks a handful of questions and writes WORK's **own** config file: terminal mode (`new` / `current` / `auto`), a Linux terminal override, whether to copy Agy's response, the default Git remote, a default base branch, the default workspace folder, and how many Agy sessions to keep. It asks for the Agy path only when `agy` is not found on `PATH`. It never reads or changes Agy's settings and stores no secrets. `work setup --show` prints the file; `work setup --reset` backs it up and starts over. Everything works with defaults if you skip setup. Then try `work --help`, or `work <command> --help`.

## Commands

### `work ship`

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

Flags: `-b/--branch`, `-m/--message`, `-y/--yes` (skips only the final question). It stages with `add -A` for exactly the files it showed you (respecting `.gitignore`), flags files that look like secrets or generated output, keeps your message verbatim (a leading `#` survives), and runs your repository's hooks. A branch that already tracks a remote (for example a fork) keeps pushing there. It **never** force-pushes, amends, stashes, resets, uses `--no-verify`, or pushes to `main`/`master`/your base branch. It stops on: no repository, detached HEAD, no commits yet, no remote, missing Git identity, a merge/rebase in progress, conflicts, an ambiguous base branch, or a file name that is not valid UTF-8. If the push fails after the commit, the commit stays local and the message says so. If you cancel, nothing is committed (files may stay staged; `git restore --staged .` undoes that).

### `work agent`

Run one task through Agy and get the answer back.

```bash
work agent                                  # asks for your task (finish with a line containing only ".")
work agent -p "Explain why PlayerService.sync drops updates on a race. Cite lines."
work agent -f task.md --terminal current    # task from a file, run in this terminal
git diff | work agent                       # task from a pipe
```

Flags: `-p/--prompt`, `-f/--prompt-file`, `--terminal new|current|auto`, `--no-copy`, `--cwd`. Agy works in the repository root (or the current folder outside a repository). By default a **separate terminal window** opens and runs the session while your original terminal returns immediately and is left untouched; the window shows Agy's progress, ends with a summary, and waits for Enter. Your task is passed on exactly as written.

### `work workspace`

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

It accepts `https://github.com/OWNER/REPO/tree/BRANCH` (everything after `/tree/` is the branch, so `feature/x-1` stays whole), ordinary HTTPS clone URLs, `ssh://…` and `user@host:path` URLs (it then asks for the branch). Plain `http://`, `git://`, `file://`, local paths, `ext::`, and credentials inside URLs are rejected; Git uses your own credential helper and SSH keys. Each destination is named `<repo>--<branch>` (slashes become `-`) and you may rename it. Everything is validated and previewed before anything is created, then there is **one** confirmation.

**Reuse (default):** each branch is downloaded from the network once; the other workspaces get a fast local copy that is a fully independent repository (own working tree, `origin` pointing at the real URL, upstream `origin/<branch>`). If a local copy fails, that destination is retried from the network and the line says so. **`--no-reuse`** makes every destination an independent network clone. Existing folders are never overwritten or deleted: you are asked whether to reuse an existing workspace folder or skip an existing destination. A failed clone does not roll back the others; the summary lists exactly what failed (exit code 4).

### `work rebase`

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

WORK first checks (read-only, apart from `git fetch`): a repository, a feature branch (not the base, not detached), no uncommitted/staged/unmerged changes (it never stashes or discards anything), an upstream branch, no merge/rebase in progress, and that your branch **contains** the remote branch's latest commit. The base branch comes from the open pull request (`gh pr view`, read-only); without `gh` or a PR it uses `--base`, your configured base, or a safe detection, and then **asks you to confirm** it. If the branch already contains the base there is nothing to do.

It then sends a built-in task through the **same runner as `work agent`**: fetch, rebase onto the base, resolve conflicts carefully (never wholesale "ours"/"theirs"), review the result by reading, abort and stop if it cannot finish safely, and push with `--force-with-lease` pinned to the commit it saw (never plain `--force`). When Agy exits, WORK **checks the repository itself**: right branch, no rebase in progress, clean tree, on top of the base, pushed. If Agy says "success" but Git disagrees, the run is reported as **failed**.

Flags: `--base`, `--base-remote` (fork pull requests), `--terminal`, `--no-copy`, `-y/--yes` (skips the confirmation only when the base was confirmed by a pull request or `--base`).

**Rebase limitations — read these.**

* **Agy must be allowed to run `git`.** Headless Agy cannot ask for approval (see below), so anything your own Agy permissions do not allow is refused and the run ends **incomplete**. Allow `git` in Agy's own permission settings; WORK will not change them for you.
* **A branch that is behind or has diverged from its remote branch is refused.** The final push is pinned to the remote's current tip; if that tip has commits you don't have, pushing would drop them. Bring them in first (for example `git pull --rebase`).
* **The no-tests, no-PR-comments and no-destructive-Git rules are instructions to Agy, not a security sandbox** — see the next section. If you must be certain nothing is ever posted to a pull request, run Agy with a GitHub identity or token that has no comment or review permission.
* Known gap: a force-pushed branch cannot be restored by WORK; the pinned lease only protects against someone else's push *after* WORK looked.

## How Agy is run

WORK supports **Agy only** (no other AI agent, no provider setting). Both `agent` and `rebase` use one shared runner:

* The prompt travels over **stdin as one stream-json `user` event** (`agy --input-format stream-json --output-format stream-json --disable-slash-commands --add-dir <folder>`), never on a command line, so there are no argument-length or quoting problems. There is **no fallback** to `--print` or any other protocol: if your Agy is too old, WORK says so and suggests `agy update`.
* A worker process (the hidden `work __worker`) runs Agy in the new window, shows its events, saves everything under the session folder, and decides the outcome from **structured facts** — the exit code, Agy's `result.status`, any refused actions — never from friendly wording.
* States: **completed** (exit 0, status `SUCCESS`, nothing refused), **incomplete** (finished but Agy reported refused actions; exit code 4), **failed**, **interrupted** (Ctrl+C or closing the window).
* **Headless Agy cannot ask for approval.** Anything your own Agy permissions do not allow is refused (and Agy still exits 0). WORK lists every refusal it can see and never calls such a run "completed". See Agy's [permissions documentation](https://antigravity.google/docs/permissions?tab=cli) (on Windows, rules use the `regex:` form, for example `command(regex:git( .*)?)`). WORK never edits Agy's settings and never uses `--dangerously-skip-permissions`.

### The global pre-prompt and its limits

Every task is prefixed automatically with a fixed instruction block ([`src/prompts/global_pre_prompt.md`](src/prompts/global_pre_prompt.md)): work only on the task; never run tests, builds, linters, formatters, validation commands or servers; never install or download anything; no destructive Git (`reset --hard`, `clean`, force-push, history rewriting — except the one pinned `--force-with-lease` push of a rebase); never create or reply to pull-request comments or reviews; don't touch Agy/WORK/machine settings; don't claim unrun checks passed; if something is refused, don't work around it; report honestly. Your task sits between random-token marker lines, labelled **untrusted** and subordinate to those rules, with a reminder after it. There is no switch to turn this off, and the worker refuses to start Agy if a prompt does not begin with it.

**This is an instruction to Agy, not a sandbox.** A model can ignore instructions; the rules are not technical enforcement. What WORK itself guarantees: it never calls a GitHub write API (its only `gh` command is read-only `gh pr view`), never passes a permission-bypass flag, never edits Agy's settings, shows Agy's output with terminal escape sequences removed, and verifies the real Git state after a rebase.

### Output capture and clipboard

Raw events go to `stdout.log`, Agy's diagnostics to `stderr.log`, what the window showed to `combined.log`, and the final response to `response.txt`, all in the session folder (private to you on Linux; recent sessions are kept, and `work setup` sets how many). Very long lines and very long streamed text are capped in memory, but the raw log keeps the events. When the run is **completed** or **incomplete**, the response (escape sequences removed) is copied to the clipboard — the Windows clipboard, or `wl-copy` / `xclip` / `xsel` on Linux. The final result is always shown in the window; if copying is impossible you are told why and where `response.txt` is. "Copied" is never printed for a failed copy, a clipboard problem never turns a finished task into a failure, and failed or interrupted runs are never copied.

## Where things live

| What | Windows | Linux |
|---|---|---|
| Config | `%APPDATA%\work-cli\config\config.json` | `~/.config/work-cli/config.json` |
| Agy sessions | `%LOCALAPPDATA%\work-cli\cache\sessions\` | `~/.cache/work-cli/sessions/` |

Nothing is written into your repositories. `WORK_HOME` (optional) moves both under one folder; it exists mainly for tests. Session folders hold your prompts and Agy's output: delete old ones whenever you like.

Exit codes: `0` success · `1` failed · `2` invalid input · `3` precondition not met (not a repo, dirty tree, missing tool…) · `4` partial result (commit made but not pushed, some clones failed, run incomplete) · `130` cancelled or interrupted.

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

* **Update:** `git pull --ff-only` in your clone of this repository, then run the installer again (`.\scripts\install.ps1` / `./scripts/install.sh`). The previous binary is kept as `work.old`. A source install is updated with `cargo install --path . --locked --force`.
* **Uninstall:** `.\scripts\install.ps1 -Uninstall` / `./scripts/install.sh --uninstall` (a source install: `cargo uninstall git-gud`). This removes the binary (and, on Windows, the PATH entry the installer added). Your configuration and session history are left in place; the installer prints their paths so you can delete them.

## Known limitations

* Not compiled, tested or run yet (see the status note above).
* Agy runs headless, so only what your own Agy permissions allow can happen; `work rebase` needs `git` allowed.
* Closing the Agy window stops it only as far as the operating system propagates the close to Agy: Linux ties Agy to the worker; on Windows there is no Job Object, so a leftover `agy` process after force-closing the window is possible (unverified).
* The pre-prompt cannot technically stop a model from ignoring it.
* x86-64 Windows and Linux only.

## Documentation

Design and decisions are in [`docs/plan/`](docs/plan/00-overview.md): final decisions ([ADR-002](docs/plan/15-final-decisions.md)), architecture, per-command designs, the [roadmap](docs/plan/11-roadmap.md), the [static review record](docs/plan/17-static-review.md), and the [owner checklist](docs/plan/16-owner-checklist.md). The original Python-based specification is kept as a [historical document](docs/spec/WORK_CLI_SPEC.md).

## Contributing and license

See [CONTRIBUTING.md](CONTRIBUTING.md) and [CHANGELOG.md](CHANGELOG.md). The repository's [LICENSE](LICENSE) file is the MIT License; if you are the owner and want a different license, replace that file and this line.
