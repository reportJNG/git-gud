> **Historical.** Parts of this document describe the Agy integration, which was removed. Where it differs from the code, [ADR-003 (18-claude-tui-upgrade.md)](18-claude-tui-upgrade.md) and [docs/ARCHITECTURE.md](../ARCHITECTURE.md) govern.

# 17 — Static Review Record (2026-12-04)

A senior-level **read-only** review of the implementation on `impl/work-cli`: every source file, test, installer, workflow and document was read, and the Agy protocol was compared with the current official documentation. **Nothing was compiled, tested, linted, formatted, installed or run** (no Cargo command, no `agy`, no `work`, no installer, no workflow). Wording used throughout: *statically reviewed*, *corrected by inspection*, *not executed*, *requires owner verification*.

## Agy protocol — checked against the docs read on 2026-12-04

Sources: <https://antigravity.google/docs/cli/headless/> and <https://antigravity.google/docs/cli/reference/>.

| Point | Documentation says | Implementation |
|---|---|---|
| Flags | `--input-format stream-json` requires `--output-format stream-json`; `--disable-slash-commands`; `--add-dir` (repeatable) | exactly `--input-format stream-json --output-format stream-json --disable-slash-commands --add-dir <cwd>` (`agy_runner::agy_args`, asserted in a unit test) |
| Prompt | one JSON line `{"event":"user","message":{"content":"…"}}` on stdin; "Any prompt passed through a command-line flag is dropped" | `agy_runner::user_event` (serde_json), written then stdin closed |
| End of input | close stdin; the process exits after the current turn; clean exit `0` | worker drops stdin after the single event |
| Events | `init`, `step_update` (`ACTIVE`/`DONE`, `step_type`, `tool_name`, `text_delta`, `tool_info`), one `result` (`status`, `response`, `error`) | `agy_events::parse_line`; unknown events and fields ignored |
| `text_delta` | incremental fragments; join them; `result.response` is authoritative | joined as a fallback only; `result.response` preferred |
| Refusals | **no structured field** in `result` or `init`; "soft-denied: the run continues, exits `0`, and prints a notice to `stderr`" | detected from stderr text, `denied_actions` objects (reported by users), and denied-looking tool errors; **never** treated as `completed` |
| Exit codes | `0` success/soft-deny; non-zero when no response is produced; `1`/`2` for stream input errors | exit code is one input to `evaluate`, never sufficient on its own |
| Working directory | no flag; `init.cwd` reports it | process `current_dir` + `--add-dir`; mismatch in `init.cwd` is warned |

Not documented, therefore **unverified and left to the owner** (checklist P0-1…P0-3): whether `-p` must accompany `--input-format stream-json` (the documented examples omit it, and WORK omits it); the exact stderr text of a refusal; whether a refused tool call appears as `tool_info.error`; exit codes for `CANCELED`/`INTERRUPTED`; how `agy` is installed on Windows (`.exe` vs `.cmd`).

## Findings and fixes

Severity: **P0** data loss / unsafe push / protocol broken; **P1** core command likely fails or output unusable; **P2** edge-case, weak handling, doc mismatch; **P3** minor.

| Sev | Finding | Fix |
|---|---|---|
| **P0** | `work rebase` pins `--force-with-lease` to the remote tip it just fetched. If that tip had commits the local branch lacked (collaborator pushed, or diverged), the push would succeed and **silently drop them**. | Preflight now requires the remote tip to be an ancestor of local `HEAD`; otherwise stop with an explanation. Integration test added (`a_branch_behind_its_upstream_is_refused…`). |
| **P1** | Windows worker window: output is raw UTF-8 written to `CONOUT$`, which an OEM-code-page console shows as garbage (`✓`, accents). | `SetConsoleOutputCP(65001)` once in the worker's own console (a single, documented `unsafe` FFI call). |
| **P1** | `install.ps1` rewrote the user PATH from the *expanded* value (`GetEnvironmentVariable` expands `%VAR%`), flattening existing entries. | PATH is read and written raw in the registry as `REG_EXPAND_SZ`, with a `WM_SETTINGCHANGE` broadcast; removal preserves other entries untouched. |
| P2 | Unbounded memory: a single huge output line, unlimited streamed text, unlimited stderr and refusal lists. | Bounded line reader (8 MiB/line), 4 MiB streamed fallback, 64 KiB stderr, 100 refusals; the raw event log on disk is unaffected. Unit tests added. |
| P2 | Model output (text, tool errors, stderr) reached the terminal and logs with escape sequences intact (retitle/hide text). | `Tee::text` strips escape sequences from everything shown or logged. Test added. |
| P2 | Prompts and output were stored with default permissions. | Session folders `0700` and written files `0600` on Unix (Windows inherits the user-profile ACL). Unix test added. |
| P2 | Installers overwrote (or uninstall deleted) any `work` file in the target folder. | Both refuse unless the file contains WORK's marker text (or `-Force` / `--force`); the replaced file is kept as `work.old`. |
| P2 | Installers did not force HTTPS. | `curl --proto '=https' --proto-redir '=https'`, `wget --https-only`, and an `https://` check in PowerShell. |
| P2 | Release workflow actions were referenced by moving major tags. | Pinned to full commit SHAs read from the GitHub API (checkout v4.3.1, upload-artifact v4.6.2, download-artifact v4.3.0), each with a version comment. |
| P2 | Non-UTF-8 file names were converted lossily, so WORK could stage or compare a different name. | Strict UTF-8 for Git's `-z` output; a clear precondition error instead. Test added. |
| P2 | `ship` pushed to the configured remote even when the branch tracked another (e.g. a fork). | A branch tracking `<remote>/<same name>` keeps pushing to that remote. Unit + integration tests added. |
| P2 | The 8 s start-up handshake could report failure while a slow terminal still opened and ran Agy. | 25 s, and the message says the window may still start. |
| P2 | The task-marker nonce was not checked against the task text. | `fresh_nonce` guarantees it does not occur in the task. Test added. |
| P2 | `--branch` was silently ignored on a feature branch; commit failure after creating a branch did not say where you were; the agent promised a clipboard copy. | Warnings/messages added; wording made honest. |
| P2 | Bare repositories produced a raw Git error. | Clear precondition message. |
| P3 | Runner/rebase integration tests shared one sessions folder and could race session pruning. | Test configs keep 100 sessions. |
| P3 | Cross-file contracts (asset names, draft-only workflow, four-module rule, no settings edits, shared runner) were only prose. | `tests/consistency.rs` asserts them from the source files. |
| P3 | README ordering and several instructions did not match the installers. | README rewritten (install first, prerequisites, limits, update/uninstall). |

Counts: **P0 ×1, P1 ×2, P2 ×12, P3 ×3.** Areas reviewed with **no change needed**: application entry point and exit codes, config/paths/atomic writes, status parsing, branch-name validation, workspace URL parser and plan builder, the rebase prompt template, the shared-runner/worker split, and the clipboard helper selection.

## Still unverified (owner)

Everything runtime. In particular: that the code compiles; every test; stream-json against a real Agy on both systems; terminal windows, Ctrl+C and orphan cleanup; clipboard on Wayland/X11/Windows; the installers against a draft release; `ship`/`rebase`/`workspace` against real remotes. See [16-owner-checklist.md](16-owner-checklist.md).
