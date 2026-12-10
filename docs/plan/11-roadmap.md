> **Historical.** Parts of this document describe the Agy integration, which was removed. Where it differs from the code, [ADR-003 (18-claude-tui-upgrade.md)](18-claude-tui-upgrade.md) and [docs/ARCHITECTURE.md](../ARCHITECTURE.md) govern.

# 11 — Implementation Roadmap (one step = one commit, pushed)

> **Rewritten 2026-12-03 per ADR-002 (15).** Progress legend: `[x]` = written and committed by the implementation agent, **not compiled, not run, not verified**. `[ ]` = not done. Owner checks are listed in [16](16-owner-checklist.md) and are all **pending**.

Ground rules (every step):
- Work on branch `impl/work-cli`; commit each step; push after each commit; never force-push, amend, or reset.
- No AI attribution or co-author trailer on any commit.
- The implementation agent never runs `cargo` (build/check/test/fmt/clippy/generate-lockfile), installers, Agy, `gh`, or the application. It reads and writes files and uses Git only to inspect, commit and push.
- While the commands were being built, intermediate commits had temporary "not available in this build yet" dispatch arms. Each was removed in the step that wired its command; the final tree has none.

---

## Phase 0 — Finalize decisions (docs only)

- [x] **0.1** `docs(plan): add ADR-002 final decisions superseding the Agy rule-set design` — 15
- [x] **0.2** Runner, rebase, architecture, setup/config, ship/agent/ADR, install/release and risk docs rewritten to match — 05, 08, 02, 03, 01, 04, 06, 09, 12
- [x] **0.3** Roadmap + owner checklist, historical banners on the original spec and superseded plan notes, README/overview alignment — 11, 16, 13, 14, spec banner, 00, README

Owner-only environment checks are **pending** (16 §A); source work does not wait for them.

## Phase 1 — Foundation

- [x] **1.1** `chore: scaffold the git-gud crate with lib and work binary` — `Cargo.toml` (no lockfile), `LICENSE`, `.gitignore` entries
- [x] **1.2** `feat(core): add typed errors, exit codes and terminal ui helpers` — `errors.rs`, `ui.rs`
- [x] **1.3** `feat(core): add paths and atomic file writes` — `paths.rs`
- [x] **1.4** `feat(config): add validated atomic config with malformed-file backup` — `config.rs`
- [x] **1.5** `feat(cli): add clap command tree with hidden worker` — `cli.rs` (after config, which defines `TerminalMode`)
- [x] **1.6** `feat(setup): add work setup, --show and --reset` — `setup.rs`
- [x] **1.7** `feat: add main dispatch skeleton` — `main.rs` (temporary "not available in this build yet" arms for the four commands and the worker, each removed when its phase wired it; `commands/mod.rs` and `services/mod.rs` were created together with their first real member)

## Phase 2 — Git service and `work ship`

- [x] **2.1** `feat(git): add git process boundary and porcelain v2 parser`
- [x] **2.2** `feat(git): add repo inspection, base detection and branch checks`
- [x] **2.3** `feat(git): add stage, commit, push and verification primitives`
- [x] **2.4** `feat(ship): implement work ship and wire its dispatch` — `commands/ship.rs`
- [x] **2.5** `test(ship): add integration tests with temporary repositories` — `tests/ship.rs`

## Phase 3 — Agy runner and `work agent`

- [x] **3.1** `feat(agy): add stream-json event parsing, denial detection and outcome evaluation` — `services/agy_events.rs`
- [x] **3.2** `feat(agy): add global pre-prompt, prompt composition, argv and user event` — `prompts/global_pre_prompt.md`, `services/agy_runner.rs` (pure part)
- [x] **3.3** `feat(sessions): add session store, status, retention and UTC time` — `services/sessions.rs`
- [x] **3.4** `feat(clipboard): add honest clipboard copy for Windows and Linux` — `services/clipboard.rs`
- [x] **3.5** `feat(terminal): open one new terminal on Windows and Linux` — `services/terminal.rs`
- [x] **3.6** `feat(worker): add the session worker with rendering, signals and cleanup` — `worker.rs`
- [x] **3.7** `feat(runner): add shared run orchestration with terminal modes and handshake` — `services/agy_runner.rs` (run)
- [x] **3.8** `feat(agent): implement work agent and wire agent and worker dispatch` — `commands/agent.rs`
- [x] **3.9** `test(runner): add fake agy and current-mode runner tests` — `tests/support/fake_agy.rs`, `tests/runner.rs`

## Phase 4 — `work workspace`

- [x] **4.1** `feat(workspace): add safe source URL parser` — `services/workspace_plan.rs`
- [x] **4.2** `feat(workspace): add name validation, destination naming and plan model`
- [x] **4.3** `feat(git): add clone and local-reuse clone primitives`
- [x] **4.4** `feat(workspace): implement work workspace and wire its dispatch` — `commands/workspace.rs`
- [x] **4.5** `test(workspace): add clone execution tests with local repositories` — `tests/workspace.rs`

## Phase 5 — `work rebase`

- [x] **5.1** `feat(rebase): add embedded rebase prompt and template filling` — `prompts/rebase.md`
- [x] **5.2** `feat(github): add read-only PR discovery via gh pr view` — `services/github.rs`
- [x] **5.3** (worker hook included) `feat(git): add rebase post-run report and evaluation`
- [x] **5.4** `feat(rebase): implement work rebase on the shared runner and wire its dispatch` — `commands/rebase.rs`
- [x] **5.5** `test(rebase): add preflight, gh parsing and post-check tests`

## Phase 6 — Installers

- [x] **6.1** `feat(install): add Windows installer with checksum verification` — `scripts/install.ps1`
- [x] **6.2** `feat(install): add Linux installer with checksum verification` — `scripts/install.sh`

## Phase 7 — Documentation

- [x] **7.1** `docs: write the full README`
- [x] **7.2** `docs: add CONTRIBUTING and CHANGELOG`
- [x] **7.3** `docs(plan): mark implementation status and remove stale references`

## Phase 8 — Release automation

- [x] **8.1** `ci: add tag-triggered draft release workflow` — `.github/workflows/release.yml`

---

## Static review pass (2026-12-04)

After all steps above were ticked, a read-only review corrected the issues recorded in [17](17-static-review.md) (one data-loss risk in rebase, a Windows console encoding defect, a Windows PATH defect, and a set of hardening items), added `tests/consistency.rs`, pinned the release workflow's actions, and rewrote the README. These were committed as separate fixes on the same branch. Nothing was executed; the checks in [16](16-owner-checklist.md) (including section C2) are still the owner's.

## Definition of done: "code-complete, owner-unverified"

All steps above `[x]`; four real command modules; one shared runner; stream-json only; pre-prompt always prepended; no stubs left; every owner check in 16 listed as pending. **Not** "builds", "tested" or "verified" until the owner records evidence in 16.
