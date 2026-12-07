<div align="center">

# git-gud · `work`

**Ship, delegate, clone and rebase — four everyday developer workflows in one small, fast CLI.**

One executable · Windows and Linux · no runtime to install

![License: MIT](https://img.shields.io/badge/license-MIT-blue)
![Rust 1.80+](https://img.shields.io/badge/rust-1.80%2B-orange)
![Windows | Linux](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-lightgrey)

</div>

| Command | What it does |
|---|---|
| [`work ship`](#work-ship) | Branch if needed, stage, commit and push your work. One confirmation, never force-pushes. |
| [`work agent`](#work-agent) | Send a task to [Google Antigravity CLI](https://antigravity.google/docs/cli/) (`agy`) in its own terminal window and copy the answer to the clipboard. |
| [`work workspace`](#work-workspace) | Create named workspace folders and clone the same branches into each. |
| [`work rebase`](#work-rebase) | Have Agy rebase your pull-request branch onto its base and push it, then verify the result with Git. |

> [!WARNING]
> **Status:** Linux x86-64 builds, passes `cargo test` and installs from source; **no release is published yet**, and Windows and full live workflow checks are still pending in the [owner checklist](docs/plan/16-owner-checklist.md).

## Install

You need **Git**, and [Agy](https://antigravity.google/docs/cli/) for `agent` / `rebase`. No Rust, Python or Node.

**Windows (PowerShell)**

```powershell
git clone https://github.com/reportJNG/git-gud.git
cd git-gud
.\scripts\install.ps1
```

**Linux**

```bash
git clone https://github.com/reportJNG/git-gud.git
cd git-gud
./scripts/install.sh
```

Open a **new terminal**, run `work --help`, then `work setup` (optional). The installers download a prebuilt release over HTTPS, verify its SHA-256 and install into a user folder — no admin rights. Details: [installation](docs/USAGE.md#installation-details) · [prerequisites](docs/USAGE.md#prerequisites).

**From source** (until the first release is published; needs [Rust](https://rustup.rs) 1.80+):

```bash
cargo install --path . --locked
# On Linux, if ~/.cargo/bin is not on PATH, install into ~/.local/bin instead:
cargo install --path . --locked --root ~/.local
```

## Commands

### `work ship`

Commit and push without remembering the sequence.

```text
$ work ship
You are on the base branch (main). The work will go to a new feature branch.
? New branch name: fdz-120-fix-player-data
? Commit message: #120 Fix player data synchronization

Plan:
  1. Create branch fdz-120-fix-player-data from main
  2. Commit 2 staged path(s)
  3. Push fdz-120-fix-player-data to origin
? Continue? (y/N): y
✓ Pushed to origin/fdz-120-fix-player-data
```

- Flags: `-b/--branch`, `-m/--message`, `-y/--yes`.
- Stages exactly what it showed you, warns about secret-looking files, runs your hooks.
- **Never** force-pushes, amends, stashes, resets, uses `--no-verify`, or pushes to `main`.

### `work agent`

Run one task through Agy and get the answer back.

```bash
work agent -p "Explain why PlayerService.sync drops updates on a race."
work agent -f task.md --terminal current
git diff | work agent
```

- Flags: `-p`, `-f`, `--terminal new|current|auto`, `--no-copy`, `--cwd`.
- Runs in a **separate window**; your terminal returns immediately.
- The response is saved and copied to the clipboard. Failed runs are never copied.

### `work workspace`

Clone the same branches into several named folders.

```text
$ work workspace
? How many workspace directories? [1]: 2
? Branch URL 1: https://github.com/OWNER/fantasy-api/tree/fdz-120-player-fix
Total clones: 4  (2 from the network, 2 local copies)
? Continue? (y/N): y
```

- Accepts GitHub `/tree/<branch>` URLs, HTTPS, `ssh://` and `user@host:path`.
- Downloads each branch once, then makes fast independent local copies (`--no-reuse` to disable).
- Previews everything first; never overwrites or deletes existing folders.

### `work rebase`

Update your pull-request branch onto its base.

```text
$ work rebase
Branch:  fdz-120-fix-player-data  (HEAD 9f8e7d6)
Base:    origin/main  (from pull request #482)
? Launch Agy? (y/N): y
✓ Agy started in a new window
```

- Flags: `--base`, `--base-remote`, `--terminal`, `--no-copy`, `-y/--yes`.
- Read-only preflight, then Agy rebases, resolves conflicts and pushes with a pinned `--force-with-lease`.
- **WORK then checks the repository itself.** If Agy says "success" but Git disagrees, the run is reported as failed.
- Your own Agy permissions must allow `git` — see [limitations](docs/USAGE.md#rebase-limitations--read-these).

## Safe by design

| WORK guarantees | Agy is *asked* to (an instruction, not a sandbox) |
|---|---|
| Previews, then asks **once**. | Work only on the task; never run tests or builds. |
| Never force-pushes in `ship`; `rebase` uses only a pinned lease. | Avoid destructive Git. |
| Never overwrites your files or writes to GitHub. | Never post pull-request comments. |
| Never edits Agy's settings. | Report honestly. |

Details: [the global pre-prompt and its limits](docs/USAGE.md#the-global-pre-prompt-and-its-limits).

## Learn more

[Usage reference](docs/USAGE.md) (config, exit codes, troubleshooting) · [Architecture](docs/ARCHITECTURE.md) · [Contributing](CONTRIBUTING.md) · [Changelog](CHANGELOG.md) · [For AI agents](AGENTS.md) · [Design docs](docs/plan/00-overview.md)

## License

[MIT](LICENSE)
