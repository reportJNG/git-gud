<div align="center">

# git-gud · `work`

**A small terminal workspace for your repositories: ship, rebase, task workspaces and Claude tasks.**

One executable · Windows and Linux · no runtime to install

![License: MIT](https://img.shields.io/badge/license-MIT-blue)
![Rust 1.80+](https://img.shields.io/badge/rust-1.80%2B-orange)
![Windows | Linux](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-lightgrey)

</div>

`work` is one native executable. Type `work` and you get a terminal UI for the repository you are in: its file tree, branch and Git status, the shortcuts, a switcher for your other repositories, a history of every Claude task, and a tree of task workspaces. The classic commands (`ship`, `rebase`, `workspace`, `agent`) still work on their own, so you can script them.

> [!WARNING]
> **Status:** no release is published yet. The code builds and its tests pass on Windows (x86_64-pc-windows-gnu toolchain). On Linux it has only been type-checked (`cargo check --target x86_64-unknown-linux-gnu`). The interactive TUI event loop has not been driven in a real terminal: key handling and rendering are unit-tested with synthetic keys and ratatui's `TestBackend`. See the [owner checklist](docs/plan/16-owner-checklist.md).

## Install

You need **Git**, and [Claude Code](https://claude.com/claude-code) (logged in) for the Claude features. No Rust, Python or Node.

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
```

## Daily flow

```bash
cd my-project
work            # opens the TUI
```

On the first launch the TUI asks for two folders (default `~/Work/repo` for the main copies of your projects and `~/Work/working` for task workspaces). After that it keeps the main copies up to date (fetch and fast-forward only) and shows what needs your attention. Without a terminal (a pipe, CI) a bare `work` just prints the help.

### TUI shortcuts

| Key | Action | Key | Action |
|---|---|---|---|
| `↑` `↓` | Navigate | `N` | New task workspace |
| `Enter` | Open / expand | `W` | Switch Files / Workspaces |
| `Tab` | Switch repository | `R` | Rename (workspaces) / refresh (files) |
| `1` | Ship | `M` | Move workspace Current / Old |
| `2` | Claude agent | `D` | Remove workspace |
| `3` | Rebase | `U` | Update main repositories |
| `4` | Workspace (clone branches) | `P` | Directories and update settings |
| `5` | Claude Project Setup | `H` | History |
| `6` | Sync dependencies | `A` | Add repository |
| `?` | Help | `Esc` / `Q` | Back or cancel / quit |

`M` and `D` work in the Workspaces view. Ship, rebase and workspace run with the TUI suspended and bring it back when they finish.

## Commands

| Command | What it does |
|---|---|
| `work` | Open the TUI. |
| `work ship` | Branch if needed, stage, commit and push. One confirmation; never force-pushes. |
| `work agent` | Send a task to Claude Code and keep a complete record of the answer. |
| `work workspace` | Create named folders and clone the same branches into each. |
| `work rebase` | Have Claude rebase your pull-request branch onto its base and push it; WORK then verifies the result with Git. |
| `work repo add\|list\|remove\|open\|info\|scan\|setup\|sync` | Manage the registered repositories, prepare them with Claude (`setup`) and re-sync dependencies (`sync`). |
| `work db` | Show the local database: location, schema version, counts, integrity. |
| `work setup` | Configure the Claude model and effort, Git defaults and directories. |

Every flag, exit code and example is in the [usage reference](docs/USAGE.md).

## Claude and safety

Claude Code (`claude -p`, stream-json) is the only AI agent WORK uses. Each task kind gets its own tool allow-list; WORK never uses `--dangerously-skip-permissions` or a fallback model, and it decides the outcome from structured facts (exit code, result status, refused actions, and for `rebase` the real Git state), never from Claude's wording.

* `ship` never force-pushes, amends, stashes, resets, uses `--no-verify` or pushes the base branch.
* `rebase` may only push with `--force-with-lease` pinned to a commit WORK checked. The runner's tool policy permits no other push.
* WORK never writes to GitHub (the only call is the read-only `gh pr view`, which is optional).
* Existing folders are never overwritten or deleted. Removing a task workspace refuses when anything is uncommitted and never uses `--force`.
* Nothing runs automatically after `git pull`; syncing dependencies is an explicit key press.

The prompt rules and the allow-list are instructions plus a permission filter, **not a sandbox**. Details: [tool permissions](docs/USAGE.md#claude-tool-permissions).

## Where your data lives

| Where | What |
|---|---|
| `~/.work/work.db` | One SQLite database: repository registry, task metadata, settings, task workspaces. |
| `~/.work/config.toml` | WORK's own settings (Claude model, effort, Git defaults). |
| `~/.work/reports/` | Combined reports of multi-repository setup runs. |
| `<repo>/.work/history/` | One Markdown report per Claude task, with a short English and Arabic result. Secrets are redacted. |

`<repo>/.work/` is hidden from Git through `.git/info/exclude`, not your `.gitignore`. `WORK_HOME` relocates `~/.work`.

## Prerequisites

* **Git** 2.25 or newer.
* **Claude Code** installed and logged in, for `agent`, `rebase` and project setup.
* **GitHub CLI** (`gh`) is optional: `rebase` uses it only to read the pull request and its base branch.

## Learn more

[Usage reference](docs/USAGE.md) (config, exit codes, troubleshooting) · [Architecture](docs/ARCHITECTURE.md) · [Contributing](CONTRIBUTING.md) · [Changelog](CHANGELOG.md) · [For AI agents](AGENTS.md) · [Design docs](docs/plan/00-overview.md)

## License

[MIT](LICENSE)
