# Changelog

All notable changes to WORK CLI are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). No version has been released yet.

## [Unreleased] — 0.2.0: Claude, TUI, SQLite, task workspaces

Built and tested on Windows; Linux was type-checked only; the TUI event loop was not driven in a real terminal (see [`AGENTS.md`](AGENTS.md) §7). Design record: [`docs/plan/18-claude-tui-upgrade.md`](docs/plan/18-claude-tui-upgrade.md).

### Changed

- **TUI redesign** (no change to keys or behaviour): one design system (src/tui/theme.rs: opaque RGB palette, panels, size classes, footer packing) used by every screen; the whole frame is painted with a solid background so panels are no longer transparent; header with repository, branch and workspace counts; Git status and recent Claude tasks as separate panels; footer hints packed as whole key chips so none is clipped; dialogs clamped inside the terminal; first-launch setup reworked as onboarding with the focused field, validation error and key hints always visible. Verified with `TestBackend` renders at many sizes only; not yet looked at in a real terminal.

### Added

- **Environment files in task worktrees**: new worktrees receive the main repository's ignored `.env` / `.env.<suffix>` files (names only in reports, never overwritten, verified ignored by Git), reported per project. New `services/env_files.rs`.


- **TUI** (bare `work`): file tree of the current repository, branch and Git status, shortcut legend, repository switcher (`Tab`), Claude task history with a report viewer (`H`), add repository (`A`), help (`?`), and the actions `1` ship, `2` Claude agent, `3` rebase, `4` workspace, `5` Claude Project Setup, `6` dependency sync. Safe terminal restoration, resize handling, redraw on change only, input locked while a job runs.
- **SQLite** (`~/.work/work.db`, migrations, foreign keys, indexes) as the registry of repositories and the Claude task metadata; `~/.work/config.toml`; `~/.work/reports/`.
- `work repo add | list | remove | open | info | scan | setup | sync` and `work db`. Removing a repository removes only its registration.
- **Claude runner**: probes the installed CLI, uses only documented flags, Sonnet at low effort by default, no fallback model, per-task tool allow-list, outcome from structured facts plus read-only verification, interruption handling.
- **Persistent task records**: `<repo>/.work/history/YYYY-MM-DD-NNN.md` (never overwritten) with a tiny bilingual (English / Arabic) result, plus a metadata row in SQLite. Secrets are redacted; `/.work/` is added to `.git/info/exclude`.
- **Claude Project Setup**: clones missing repositories, inspects each one, installs dependencies only when safe, runs checks, writes `.work/environment.md`, verifies that nothing was committed and no `.env` changed, and records the result; dependency drift is detected from manifests/lockfiles and offered as an explicit sync.
- **Main repositories and task workspaces**: two configurable roots (`~/Work/repo`, `~/Work/working`), startup initialisation and fast-forward-only updates (offline and auto-update switches), and `N` to create a task such as `fdz-71` across selected projects as Git worktrees with generated `<prefix>-71` branches, plus rename, move between Current and Old, inspect and safe removal.

### Changed

- `work agent` and `work rebase` run through Claude Code in the current terminal (no separate window, no clipboard). Existing safety guarantees are unchanged: `ship` never force-pushes or pushes the base branch; `rebase` pushes only with `--force-with-lease` pinned to a known commit and its result is verified against the real Git state.
- Configuration moved from a JSON file in the platform config directory to `~/.work/config.toml` (git and workspace values are imported once). `sessions.*` and `agy.*` keys are gone; `claude.*` keys were added.
- Dependencies: added `rusqlite` (bundled), `toml`, `ratatui`; removed `arboard` and `libc`.

### Removed

- All Google Antigravity (`agy`) integration: the session worker, terminal windows, clipboard copy, session folders, `--terminal`, `--no-copy`, the hidden `__worker` command and the Agy configuration.

### Fixed

- Two clippy findings in `ship.rs` (duplicate branches) and `workspace.rs` (dead assignment) that the first compile revealed; `cargo fmt` applied repository-wide.

## Before this release: the first implementation

The first implementation (ship, agent, workspace, rebase, setup, installers, release workflow) was written and statically reviewed without compiling; its details are in git history and in [`docs/plan/`](docs/plan/).

> Note: the earlier Agy-based implementation was also built, linted and tested on Linux x86-64 (`rustc 1.98.1`, 189 tests, 2026-12-07) in a separate bring-up (PR #4). That work touched code this release removes; its `Cargo.lock` and formatting are kept. The Claude/TUI code itself has been type-checked, not run, on Linux.
