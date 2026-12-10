> **Historical.** Parts of this document describe the Agy integration, which was removed. Where it differs from the code, [ADR-003 (18-claude-tui-upgrade.md)](18-claude-tui-upgrade.md) and [docs/ARCHITECTURE.md](../ARCHITECTURE.md) govern.

# 12 — Risks and Decisions

> **Rewritten 2026-12-03 per ADR-002 (15).** Every earlier open question is resolved in 15; none is waiting on the owner. What remains is **risk that only the owner's machines can confirm**, tracked as pending owner checks (16).

## Corrected assumptions (kept for the record)

| Earlier assumption | Correction | Source |
|---|---|---|
| Inheriting stdin lets a human approve Agy permissions in print mode | Headless mode has **no** interactive approval; un-allowed actions are soft-denied and the run exits 0 | 13 §1 |
| Exit code alone tells success | Exit 0 also covers soft-denied runs; WORK uses `result.status` + denial detection (+ Git post-check for rebase) | 05 §5 |
| The prompt must be an argv element | One stream-json `user` event on stdin; no argv limits | 13 §2 |
| WORK should install Agy deny/allow rule sets | **Dropped.** WORK never edits Agy settings (15 F3) | 15 |

## Risks

| ID | Risk | Mitigation in the design | Pending owner check |
|---|---|---|---|
| R1 | Installed Agy predates stream-json flags | Agy exiting before `init` → show stderr + "run `agy update`"; README states the need for a stream-json-capable Agy. **No fallback to `--print`.** | P0-1 |
| R2 | Soft-denied actions make a run "succeed" without doing the work | Denial detection → state `incomplete`; rebase post-check reads real Git state | P0-3 |
| R3 | Agy ignores `permissions.allow` in headless mode on some versions (issue #548) | Reported as refusals; README tells the user to allow `git` in Agy's own `/permissions` and to `agy update` | P0-6 |
| R4 | `CREATE_NEW_CONSOLE` + `CONOUT$`/`CONIN$` behaviour under Windows Terminal | Worker falls back to std streams if the console devices cannot be opened | P0-7 |
| R5 | Linux terminal emulators differ (new defaults not in the list) | Config override; honest "no terminal found"; `--terminal current` | P0-8 |
| R6 | Windows `.cmd` Agy shim refuses an argument | Error explains: set the real `agy.exe` via `work setup`; no shell is ever used | P0-2 |
| R7 | Orphaned Agy after a force-killed worker on Windows (no Job Object) | Console close/Ctrl+C reach Agy too; documented limitation | P0-10 |
| R8 | Repo commit hooks run checks during `work ship` | Documented: hooks are the repo's config; WORK never uses `--no-verify` | — |
| R9 | The pre-prompt is an instruction, not a guarantee | Honest docs; WORK never calls GitHub write APIs; post-run Git verification; recommend a no-comment GitHub token and own Agy deny rules | — |
| R10 | Git LFS repos: local-reuse clone may need the network | One automatic retry as a network clone; `--no-reuse` | P4-1 |
| R11 | Linux clipboard helper missing | Honest "Not copied" + saved path | P0-12 |
| R12 | Release workflow actions not SHA-pinned | Owner step in the release checklist | — |
| R13 | `Cargo.lock` absent until the owner generates it | Release workflow fails fast with a clear message; docs list the step | — |
| R14 | Nothing in this repository has been compiled or run | Everything is "unverified"; README states it; 16 lists the owner steps. **Expect a first `cargo build` to surface compile errors** | all |

## Decisions that replaced the open questions

Q4 command name `work` → yes. Q6 configured base branch → preference, used only if it exists. Q7 no commits → stop. Q8 `--no-verify` → no. Q9 macOS → out of scope. Q10 `http://` → rejected. Q11 agent mode pin → none. Q12 Agy project-scope rules → dropped with the whole rule-set idea. See 15.

## Owner Phase 0 results

_Fill in as checks are run (16)._
