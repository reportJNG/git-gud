# 16 — Owner Checklist (everything here is PENDING)

The implementation agent has **not** run any of these. Nothing below may be treated as passed until the owner ticks it and notes the evidence (date, OS, Agy version, output).

## A. Environment checks (originally "Phase 0"; source work does not wait for them)

Run on **Windows and Linux**. Quote the exact commands from the README/Agy docs; examples use bash and PowerShell pipes.

| ID | Check | Proves / code path | Result |
|---|---|---|---|
| P0-1 | `agy --version`; pipe one line `{"event":"user","message":{"content":"Reply with: ok"}}` into `agy --input-format stream-json --output-format stream-json --disable-slash-commands --add-dir .`. Expect `init` → `step_update` → `result` with `status":"SUCCESS"`, exit 0 | stream-json works; minimum Agy version | ☑ (Linux: `agy 1.5.25`, exit 0, `SUCCESS`) |
| P0-2 | Same on Windows when `agy` resolves to `agy.cmd` (`where agy`): does Rust-spawned execution work with the `--add-dir` path? If refused, note the error | `.cmd` shim handling (R6) | ☐ |
| P0-3 | Ask Agy (default settings) to run a command your Agy does not allow. Record exit code, the exact stderr notice, whether `denied_actions` appears on stdout | `agy_events` denial detection fixtures (R2) | ☐ |
| P0-4 | `init.cwd` equals the repo root when launched with working dir + `--add-dir <root>` | cwd handling | ☑ (Linux: `init.cwd` = `/home/sky/Work/git-gud`) |
| P0-5 | Ctrl+C in the console while Agy runs with piped stdio: Agy stops; note exit code and `result.status` | interrupt mapping | ☐ |
| P0-6 | In Agy `/permissions` allow `command(regex:git( .*)?)`; with `agy -p`/stream-json does `git status` run headless? (issue #548) | rebase prerequisite (R3) | ☐ |
| P0-7 | Windows: new console via `work agent`: output appears in the **new** window only, Enter closes it. Test PowerShell, cmd, Windows Terminal | `terminal.rs` + `worker.rs` console I/O (R4) | ☐ |
| P0-8 | Linux: which of gnome-terminal/konsole/xfce4-terminal/kitty/alacritty/xterm you have; does `work agent` open exactly one window and return the prompt immediately | terminal table (R5) | ☐ |
| P0-9 | A task starting with `/model x` reaches Agy as plain text (no exit 2) | `--disable-slash-commands` | ☐ |
| P0-10 | Close the worker window mid-run (and, on Linux, `kill` the worker): no `agy` process remains (Task Manager / `ps`) | orphan cleanup (R7) | ☐ |
| P0-11 | Large prompt (~500 KB) is accepted over stdin | 1 MiB cap | ☐ |
| P0-12 | Clipboard: Windows paste works; Linux with `wl-copy`/`xclip`: text survives after the window closes | clipboard (R11) | ☐ (Linux Wayland `wl-copy`/`wl-paste` verified; Windows & `xclip` pending) |

## B. Build and test (verified on Linux x86-64; Windows pending)

```bash
cargo generate-lockfile            # done and committed
cargo fmt --check                  # passed on Linux (2026-12-07)
cargo clippy --all-targets -- -D warnings   # passed on Linux (2026-12-07)
cargo test                         # 189 passed, 0 failed on Linux (2026-12-07)
cargo build --release --locked     # passed on Linux (2026-12-07)
```
**Expect compile errors and test failures on the first run**: no code was compiled by its author. Fix them with ordinary commits.

Notes for the first run:
- `tests/runner.rs` and `tests/rebase.rs` need the test-only `fake_agy` example. Plain `cargo test` builds examples; with `cargo test --test runner` run `cargo build --example fake_agy` first (the tests say so if it is missing).
- The tests use temporary directories and `WORK_HOME`, so they never touch your real WORK config, Agy settings, repositories or clipboard.
- Several tests start real `git` processes; Git must be on `PATH`.
- Add `Cargo.lock` to the repository after generating it (the release workflow refuses to run without it).

## C. Behaviour checks by command (scratch repositories only)

| ID | Check |
|---|---|
| S-1 | `work ship` on `main`: asks a branch name, stages, shows staged summary, asks message, confirms, creates branch, commits, pushes; `#123 msg` kept verbatim |
| S-2 | `work ship` on a feature branch with an upstream pointing at `origin/main`: pushes to `origin/<branch>`, upstream corrected |
| S-3 | `work ship` with no changes, detached HEAD, no remote, no commits: stop with the explanations |
| A-1 | `work agent` end-to-end (stream, response copied, `incomplete` when Agy refuses something) |
| A-2 | Agy failure / protocol error / interruption → not shown as success; partial output saved |
| W-1 | `work workspace` 2×2 against a real repo, with and without `--no-reuse`; each destination has the right `origin` and branch; an existing destination is never touched |
| R-1 | `work rebase` on a scratch PR with a conflict: rebased, pushed with `--force-with-lease`, **no PR comment/review appears**, post-check report correct |
| R-2 | `work rebase` when Agy's permissions block git: reported `incomplete`/`failed`, not success |
| I-1 | `install.ps1` / `install.sh` against a **draft** release's assets (checksum mismatch must fail; reinstall keeps `.old`) |

## D. Release

1. `cargo generate-lockfile` committed; versions and `CHANGELOG.md` updated.
2. Pin the three first-party actions in `.github/workflows/release.yml` to commit SHAs.
3. `git tag v0.1.0 && git push origin v0.1.0`; review the **draft** release; download and try both binaries; then click **Publish**.

## C2. Added by the 2026-12-04 static review (all pending)

| ID | Check |
|---|---|
| X-1 | Windows, Windows Terminal **and** a legacy console window: run `work agent`; the ✓ ! ✗ › symbols and accented letters render correctly in the Agy window (checks the UTF-8 console fix). |
| X-2 | Windows: put a `%USERPROFILE%\bin`-style entry in your user PATH first (Settings → Environment Variables). Run `install.ps1`; confirm the entry is still `%USERPROFILE%\bin` (not expanded) and `work` is added once; run it again (no duplicate); run `-Uninstall` (only the WORK entry goes). |
| X-3 | Both installers: put an unrelated file called `work` / `work.exe` in the target folder; the installer refuses; `-Force` / `--force` replaces it and leaves `work.old`. |
| X-4 | `work rebase` on a scratch PR branch after a second clone pushed a commit to it: WORK refuses with the "behind or has diverged" message, and the collaborator's commit is still the remote tip. |
| X-5 | `work ship` on a branch that tracks a second remote (a fork): the push goes to that remote, not to `origin`. |
| X-6 | Linux: after a `work agent` run, `ls -ld ~/.cache/work-cli/sessions ~/.cache/work-cli/sessions/*` shows mode `drwx------`. |
| X-7 | Have Agy print text containing a terminal escape (for example ask it to echo `printf '\e]0;x\a'` output): the window title must not change and no raw `^[` appears. |
| X-8 | The release workflow, run by pushing a tag **only when you decide to publish**: the three pinned actions resolve (an invalid SHA fails the run immediately), and the result is a **draft** release. |

## E. Evidence log

- **2026-12-07 · Linux x86-64 (`rustc 1.98.1`, `agy 1.5.25`):** Generated `Cargo.lock`, fixed `strip_ansi` nF escape handling (`ESC ( B`) and 5 clippy lints, formatted with `cargo fmt`. Passed `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (144 lib unit + 8 consistency + 10 rebase + 9 runner + 12 ship + 6 workspace = 189 passed, 0 failed), and `cargo build --release --locked`. Installed `work 0.1.0` to `~/.local/bin/work`. Verified `P0-1` / `P0-4` (`agy` stream-json `init`/`step_update`/`result` `SUCCESS`, exit 0, `init.cwd` matching repo root) and `wl-copy` / `wl-paste` on Wayland. Windows checks, remaining `P0` / `C` / `C2` items, and release remain pending.
