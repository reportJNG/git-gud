# Changelog

All notable changes to WORK CLI are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). No version has been released yet.

## [Unreleased]

> Linux x86-64 builds, passes `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (189 tests), and `cargo build --release --locked`, and installs from source. Windows verification, live end-to-end checks, and a published release remain pending. See [`docs/plan/16-owner-checklist.md`](docs/plan/16-owner-checklist.md).

### Added

- `work ship`: branch if needed, stage exactly what was previewed, show the staged result with warnings for secret-looking and generated files, ask for the commit message, one confirmation, commit (hooks run, message kept verbatim), push to an explicitly named branch, verify the push. Stops on a missing repository, detached HEAD, no commits, no remote, missing Git identity, a merge/rebase in progress, conflicts and an ambiguous base branch. Never force-pushes.
- `work agent`: send a task (flag, file, pipe or interactive) to Agy in a separate terminal window, capture the structured result, copy it to the clipboard.
- `work workspace`: create named workspaces and clone the selected branches into each; GitHub `/tree/<branch>` URLs (slashes preserved), HTTPS, `ssh://` and `user@host:path` sources; conflict detection that never overwrites; local-copy reuse by default with `--no-reuse`; partial-failure reporting.
- `work rebase`: read-only preflight, base discovery from the pull request (`gh pr view`, read-only) with confirmation when it is not PR-confirmed, a built-in rebase task through the shared Agy runner, and an independent post-run check of the real Git state.
- `work setup` (`--show`, `--reset`): WORK's own configuration with atomic writes and a backup of a malformed file. WORK never reads or edits Agy's settings.
- One shared Agy runner: stream-json over stdin as the only transport (no `--print` fallback), a hidden session worker, session folders with raw logs and the response, outcome decided from the exit code, `result.status` and refused actions (`completed`, `incomplete`, `failed`, `interrupted`).
- A fixed global pre-prompt prepended to every Agy task, with the user's task marked untrusted between random-token markers. It is an instruction, not a sandbox.
- Clipboard support: Windows clipboard; Linux `wl-copy`, `xclip` or `xsel`. Never reports a copy that did not happen.
- Windows (`scripts/install.ps1`) and Linux (`scripts/install.sh`) installers for prebuilt release binaries with SHA-256 verification, user-level install, and uninstall.
- Tag-triggered release workflow that builds Windows and Linux binaries and creates a **draft** GitHub Release (never published automatically).
- Planning and design documents in `docs/plan/`; the original Python specification is kept as a historical document.

### Documentation

- README rewritten as a short overview and a one-page landing site added at [`docs/index.html`](docs/index.html); the full command reference, configuration keys, exit codes and troubleshooting moved to [`docs/USAGE.md`](docs/USAGE.md).
- `AGENTS.md` (rules, code map, invariants and tripwire tests for AI agents; `CLAUDE.md` imports it), [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) and a [`docs/README.md`](docs/README.md) index.
- Module headers extended and item-level `///` documentation added across `src/` and the test helpers (comments only; no behaviour change).

### Fixed in the static review (2026-12-04, not executed — see [`docs/plan/17-static-review.md`](docs/plan/17-static-review.md))

- `work rebase` now refuses a branch that is behind or diverged from its remote branch, because the pinned `--force-with-lease` push would otherwise silently drop the remote's newer commits.
- Windows worker window writes UTF-8 correctly (console code page set to 65001).
- Windows installer edits the user PATH in the registry without expanding or reordering existing entries.
- Both installers refuse to overwrite or remove a `work` file that does not look like WORK CLI (override with `-Force` / `--force`), and download over HTTPS only.
- Release workflow actions are pinned to full commit SHAs.
- Agy output handling: bounded line, text and diagnostic buffers; terminal escape sequences stripped from everything shown or logged; session folders and files are owner-only on Unix.
- `work ship` keeps pushing to the remote a branch already tracks, warns when `--branch` is ignored, and refuses non-UTF-8 file names instead of mangling them.
- Task markers use a nonce that cannot occur in the task; the start-up handshake waits 25 s and no longer implies failure while a slow window may still open.
- Source-level consistency tests for release asset names, the draft-only workflow, the four-module rule and the shared runner.

### Known limitations

- Windows builds, live end-to-end checks against real repositories/PRs, and a published release are still pending (see [`docs/plan/16-owner-checklist.md`](docs/plan/16-owner-checklist.md)).
- Agy runs headless, so anything the user's own Agy permissions do not allow is refused. `work rebase` needs Agy to be allowed to run `git`.
- On Windows closing the worker window relies on the console delivering the close signal to Agy; no Job Object is used. Orphan cleanup is unverified.
- Windows and Linux on x86-64 only.

### Fixed during Linux bring-up (2026-12-07)

- `clipboard::strip_ansi` now strips ECMA-48 nF escape sequences (such as `ESC ( B`), fixing the failing unit test.
- Resolved 5 Clippy warnings (`unused_assignments`, `derivable_impls`, `if_same_then_else`, `while_let_loop`, `bool_assert_comparison`) and formatted the Rust sources with `cargo fmt`.
- Generated and committed `Cargo.lock` so `cargo install --path . --locked` and the release workflow can run without generating a lockfile first.
