> **Historical.** Parts of this document describe the Agy integration, which was removed. Where it differs from the code, [ADR-003 (18-claude-tui-upgrade.md)](18-claude-tui-upgrade.md) and [docs/ARCHITECTURE.md](../ARCHITECTURE.md) govern.

# 00 — Plan Overview

> **Project:** git-gud (ships the `work` command — "WORK CLI")
> **Source contract:** [`docs/spec/WORK_CLI_SPEC.md`](../spec/WORK_CLI_SPEC.md)
> **Status:** **Code-complete, owner-unverified** (branch `impl/work-cli`). Every roadmap step is written and committed; nothing has been compiled, tested, installed or run. Final decisions: [15](15-final-decisions.md). Owner checks, all pending: [16](16-owner-checklist.md).
>
> **Which documents govern:** 15 (final decisions), 02, 03, 05, 08, 09, 11, 12, 16 and the README describe the implementation. 04 §6 supersedes the older flow in 04 §1–§5. 01 is the original technology decision (its crate list is superseded by 15 §2). 13 is background research and 14 is the record of the earlier review; both are partly superseded by 15. `docs/spec/` is the original Python specification, kept as history only.

## What we are building

One tiny, native, cross-platform (Windows + Linux) command-line tool named `work` with exactly four workflows:

| Command | Name | One line |
|---|---|---|
| `work ship` | Ship Git Changes | Branch if needed → stage all → commit → push. One confirmation. |
| `work agent` | Run Agy Prompt | Send a prompt to Agy (headless stream-json) in a separate terminal, capture the result, copy it to the clipboard. |
| `work workspace` | Create Branch Workspaces | Create N named directories and clone M branches into each. |
| `work rebase` | Rebase and Update PR | Built-in prompt sent through the **same** Agy Runner: rebase, resolve, push with lease. No comments, no tests. |

Plus `work setup` (first-run config, not a feature script).

## The one big change versus the spec

The spec says Python 3.11 + Typer + Rich + pipx. The owner's #1 requirement is **speed** ("fast, super fast — Python could be slow"). We therefore implement the **same product contract in Rust**, compiled to a single static binary:

- ~1–3 ms startup instead of ~150–400 ms for a Typer/Rich Python CLI.
- No Python, no pipx, no virtualenv on the user's machine — just one `work` / `work.exe` file.
- Everything else in the spec (four scripts, Agy-only, terminal safety, no GUI/server/DB/telemetry, safety rules) is kept **unchanged**, except the deviations D1–D10 and D12 in 01 and the final decisions in 15 (stream-json transport, always-prepended global pre-prompt, draft-only release builds).

Full reasoning and every spec mapping is in [01-tech-decision.md](01-tech-decision.md).

## How to read this plan

| # | File | What it answers |
|---|---|---|
| 00 | this file | What, why, reading order |
| 01 | [tech-decision](01-tech-decision.md) | Language choice, crates, performance budget, spec deviations |
| 02 | [architecture](02-architecture.md) | Repository layout, module responsibilities, error model, exit codes |
| 03 | [cli-and-config](03-cli-and-config.md) | Command surface, flags, `work setup`, config file, paths |
| 04 | [ship](04-ship.md) | `work ship` step-by-step design |
| 05 | [agy-runner](05-agy-runner.md) | Shared runner: worker, sessions, new terminal, capture, clipboard |
| 06 | [agent](06-agent.md) | `work agent` design |
| 07 | [workspace](07-workspace.md) | `work workspace` design, URL parsing, fast local-reuse cloning |
| 08 | [rebase](08-rebase.md) | `work rebase` design + full draft of the built-in prompt |
| 09 | [install-and-release](09-install-and-release.md) | Installers, build profile, updating, uninstalling, release binaries |
| 10 | [quality-and-testing](10-quality-and-testing.md) | What gets tested, how, and the no-execution rule |
| 11 | [roadmap](11-roadmap.md) | **Ordered implementation steps — one commit each** |
| 12 | [risks-and-open-questions](12-risks-and-open-questions.md) | Corrected assumptions, risks, open questions, Phase 0 results |
| 13 | [agy-facts](13-agy-facts.md) | Researched, sourced Agy facts every Agy decision must trace to |
| 14 | [planning-corrections](14-planning-corrections.md) | Owner corrections of 2026-12-03 (partly superseded by 15) |
| 15 | [final-decisions](15-final-decisions.md) | **ADR-002: the decisions that now govern implementation** |
| 16 | [owner-checklist](16-owner-checklist.md) | Every check that only the owner can run (all pending) |

If you only read one implementation document, read **11-roadmap.md** — it is the executable checklist.

## Product goals (ranked)

1. **Fast** — instant startup, minimum process spawns, no background anything.
2. **Safe** — preview, one confirmation, never destroy user work, never force-push in `ship`, lease-only in `rebase`.
3. **Terminal-safe** — the parent terminal is never put in raw mode, never taken over by Agy.
4. **Simple** — four commands, short prompts, readable errors.
5. **Cross-platform** — Windows (PowerShell, cmd, Windows Terminal) and Linux (X11/Wayland desktop terminals).
6. **Small & open source** — MIT, clear README, few dependencies.

## Non-goals (forever, unless the owner changes the spec)

GUI · web app · server · database · telemetry · accounts · plugins · multiple AI providers · auto-running tests/builds/linters · keystroke automation · shell-profile edits.
