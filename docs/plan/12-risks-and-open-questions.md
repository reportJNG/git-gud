# 12 — Risks and Open Questions

> **Revised 2026-12-03** after the Agy research (13) and the owner's corrections (14).

## Corrected assumptions

| Earlier assumption | Correction | Source |
|---|---|---|
| Inheriting stdin lets a human approve Agy permissions in print mode | Headless mode has **no** interactive approval. Anything not allowed is soft-denied: the run continues, exits 0, and prints a notice on stderr | 13 §1 [DOC] |
| Exit code alone tells success | Exit 0 also covers soft-denied runs, so WORK also uses `result.status` and the denial notices | 13 §1–2 |
| The prompt must be an argv element (size limits, `.cmd` quoting) | The prompt goes over stdin as one stream-json event. No argv limits | 13 §2 |
| Agy output may be block-buffered | stream-json emits one event per line as the run progresses | 13 §2 |
| The no-comments rule can only be a prompt instruction | Agy deny rules apply in every mode. WORK defines rule sets and installs them with consent | 13 §3 |
| `--print-timeout` might be 5 min | The current default is `0s` (no limit). WORK passes no timeout flag | 13 §4 |

## Risks

| ID | Risk | Impact | Mitigation | Verify |
|---|---|---|---|---|
| R1 | Installed Agy predates stream-json flags | `work agent`/`rebase` can't start | Detect exit before `init`, then show stderr and suggest `agy update`; the README states the minimum version | P0-1 |
| R2 | Soft-denials make a run "succeed" but do nothing useful | False sense of success | Denial detection and a warning (05 §5); the rebase post-check reads real Git state | P0-3 |
| R3 | `CREATE_NEW_CONSOLE` + null stdio behaves differently under the Windows Terminal default-terminal handoff | Output lands in the wrong window or nowhere | Worker uses `CONOUT$`/`CONIN$` explicitly | P0-7 |
| R4 | Denial notice wording changes between Agy versions | Missed denial warnings | Generic matching (`denied`, `denied_actions`, tool errors), with lines shown verbatim. The rebase post-check is the backstop | P0-3 |
| R5 | Linux terminal emulators differ; new defaults (GNOME Console `kgx`, Ptyxis) aren't in the list | No window opens | The handshake reports it honestly; `auto`/`current` fallback. Add emulators only after checking their documented exec flags | P0-8 |
| R6 | Git LFS repos: a local-reuse clone may need the network/LFS store | A local copy fails or lacks LFS files | Automatic retry as a network clone; `--no-reuse` | Phase 4 owner |
| R7 | Repo pre-commit hooks run checks during `work ship` | Feels like "ship ran tests" | Documented: hooks are the repo's config. WORK never adds `--no-verify` silently | — |
| R8 | Deny rules are patterns, not a sandbox (other tool names, unmatched command shapes) | A comment could still be posted in edge cases | Several layers (08 §7); the README recommends a GitHub identity without comment/review rights for hard guarantees | P0-5 |
| R9 | Agy silently ignores rules it can't parse | A rule set looks "present" but does nothing | Owner validates every rule in P0-5. WORK says "present", never "enforced" | P0-5 |
| R10 | Headless mode ignored `permissions.allow` `command(...)` rules in some versions (#548; maintainer says fixed) | `rebase-git-allow` has no effect, so git gets soft-denied | Documented minimum version; the denial is reported, never hidden | P0-6 |
| R11 | Global Agy rules affect all the user's Agy sessions | Surprising denials elsewhere | Each set asked separately with that warning; the allow set defaults to No; backup kept | — |
| R12 | Agy rewrites `settings.json` while `work setup` merges into it | Lost edit | Atomic write and a backup. The README says to run setup while Agy isn't open | — |
| R13 | Project/Shared rule-scope files are undocumented | WORK can only check the global file | Rules elsewhere show as "not found in global settings (may exist in another scope)" | — |
| R14 | Windows MSVC linker missing for a source install | Install fails | The installer explains; prebuilt-binary path once the owner publishes a release | Phase 6 |
| R15 | Linux clipboard without helpers dies with the window | Copied text is lost | Prefer `wl-copy`/`xclip`/`xsel`, with an honest message | Phase 3 owner |

## Questions

### Resolved by the owner (2026-12-03)

| ID | Decision |
|---|---|
| Q1 | Rust approved. |
| Q2 | Local-reuse cloning is on by default; `--no-reuse` stays. |
| Q3 | Tag-triggered release builds for Windows and Linux, as **draft** releases. Publishing is owner-only. |
| Q5 | The no-execution rule is absolute for the implementation agent. |
| — | stream-json transport approved (D10). Permission-based enforcement approved (D11). |

### Still open (plan default applies if unanswered)

| ID | Question | Default |
|---|---|---|
| Q4 | Command name stays `work` while the repo/package is `git-gud`? | Yes |
| Q6 | Should a globally configured `base_branch` beat a repo's own `origin/HEAD`? | Config wins only if that branch exists in the repo |
| Q7 | Should `work ship` in a repo with no commits create the first commit? | Stop with guidance |
| Q8 | Add `ship --no-verify`? | Not in v1 |
| Q9 | macOS later? | Out of scope (design doesn't block it) |
| Q10 | Allow `http://` clone URLs? | Rejected |
| Q11 | Should `work agent` also pin a mode (e.g. `accept-edits`) for predictability? | No: the user's Agy settings apply |
| Q12 | Should WORK offer to write rule sets into the Agy **Project** scope (via `--project`) instead of Global, once its file format is documented? | Not in v1 (undocumented) |

## Phase 0 results

_To be filled in by the owner after running the checks in 11, Phase 0 (P0-1 … P0-11)._
