# 11 — Implementation Roadmap (one step = one commit)

> **Revised 2026-12-03** with the owner's corrections (14): stream-json transport, explicit Agy permission strategy, an absolute no-execution rule, draft-only release builds, and a corrected owner-only Phase 0.

Ground rules:
- One step = one commit, **pushed right away**. Commits use the owner's Git identity and carry **no AI co-author or attribution trailer**.
- The implementation agent **never executes** builds, tests, linters, formatters, installers, Agy or the app (10 §1). It writes code, reviews it by reading, commits and pushes.
- 🔍 = owner verification block. The owner runs those commands by hand, whenever they choose. The agent never runs them and never claims they passed.
- No new feature modules, scripts, dependencies, background processes or GUI beyond what this plan lists.

---

## Phase 0 — Owner-only checks (before Phase 3 code is trusted) 🔍

The implementation agent does **not** run any of these. It may write the source of the two small spike programs (P0-7, P0-8) under `spikes/` for the owner to build and run. Record results in 12 §"Phase 0 results"; that is the only commit in this phase: `docs(plan): record phase 0 results`.

Corrected assumptions: headless Agy **never** prompts for approval (13 §1), so these checks verify the documented stream-json and permission behaviour, not interactive approval.

| ID | Check (Windows **and** Linux) | Decides |
|---|---|---|
| P0-1 | Pipe one `{"event":"user","message":{"content":"Reply with: ok"}}` line into `agy --input-format stream-json --output-format stream-json --disable-slash-commands --add-dir .`. Expect `init` → `step_update`s → `result` with `status: SUCCESS`, then exit 0. Note `agy --version`. | stream-json works; minimum Agy version for the README |
| P0-2 | Same, but confirm the process exits by itself after closing stdin (PowerShell pipe and bash pipe). | §5 step 4 of 05 |
| P0-3 | Prompt that needs a non-allowed shell command. Confirm exit 0, record the exact stderr notice text, and whether any `denied_actions` object appears on stdout. | denial-detection fixtures (05 §5) |
| P0-4 | `--mode accept-edits`: a file edit in the workspace is applied; a non-allowed command is soft-denied; with `rebase-git-allow` present, `git status` runs. | rebase mode pin (05 §2) |
| P0-5 | Each rule in `no-github-writes` / `no-destructive-git` denies its targets (`gh pr comment`, `gh api`, `curl https://api.github.com/...`, `git push --force`, `git reset --hard`…), while `git push --force-with-lease` and plain `git push` are **not** denied. Note Windows full-line matching. | final rule strings (05 §3.1) |
| P0-6 | Confirm the Windows settings path `%USERPROFILE%\.gemini\antigravity-cli\settings.json`; that rules added by editing the file take effect; that headless mode honours `permissions.allow` `command(...)` rules from this file (issue #548). | agy_policy target and viability of `rebase-git-allow` |
| P0-7 | Spike: process spawned with `CREATE_NEW_CONSOLE` + null stdio writes via `CONOUT$` and reads Enter via `CONIN$` in PowerShell, cmd, and Windows Terminal (default terminal). | Windows terminal design (05 §6) |
| P0-8 | `gnome-terminal --`, `konsole -e`, `xfce4-terminal -x`, `xterm -e` launch behaviour on the owner's distro (returns immediately vs. stays attached). | Linux terminal table |
| P0-9 | `init.cwd` equals the repo root when launched with `current_dir` + `--add-dir <root>`. | 05 §2 |
| P0-10 | Ctrl+C in the console while Agy runs with piped stdio: Agy stops; record the exit code and `result.status`. | interrupt mapping (05 §5) |
| P0-11 | Prompt `/model x` with `--disable-slash-commands` is treated as text (no exit 2). | prompt exactness |

**Gate:** if P0-1/P0-2 fail on either OS, stop and revise 05 before Phase 3. There is no runtime fallback.

## Phase 1 — Skeleton

- [ ] **1.1** `chore: scaffold cargo package with work binary` — `Cargo.toml` (09 §1), `src/main.rs`, MIT `LICENSE`. No `Cargo.lock`: generating it resolves dependencies, which is owner-only.
- [ ] **1.2** `feat(cli): add clap command tree with hidden worker` — ship/agent/workspace/rebase/setup + hidden `__worker`; flags from 03 §2; `work` alone → help.
- [ ] **1.3** `feat(core): add errors, exit codes and ui helpers` — `errors.rs`, `ui.rs` (heading/ok/warn/fail, glyph fallback, NO_COLOR, `Prompter` trait).
- [ ] **1.4** `feat(core): add paths and atomic file writes` — `paths.rs`, `safety::atomic_write`.
- [ ] **1.5** `feat(config): add config load/validate/save` — 03 §4 incl. malformed-file backup.
- [ ] **1.6** `feat(setup): add work setup flow` — 03 §3 core settings, `--show`, `--reset` (rule-set step lands in 3.9).
- [ ] **1.7** `feat(scripts): add the four feature modules with identity docs` — `scripts/{ship,agent,workspace,rebase}.rs`, each with module docs and its own `main()` handler stub; dispatch wired.

🔍 Owner: `cargo generate-lockfile` (commit as `chore: add Cargo.lock`) · `cargo build` · `cargo run -- --help` · `cargo run -- setup --show`

## Phase 2 — Git service + `work ship`

- [ ] **2.1** `feat(git): add git runner and porcelain v2 parser`
- [ ] **2.2** `feat(git): add repo inspection, base detection, branch checks`
- [ ] **2.3** `feat(git): add stage, commit and push primitives`
- [ ] **2.4** `feat(ship): implement work ship workflow`
- [ ] **2.5** `test(ship): add integration tests with temp repo and bare remote`

🔍 Owner: `cargo test ship` + the ship item in 10 §4 on a scratch repo.

## Phase 3 — Agy runner, permissions, `work agent`

- [ ] **3.1** `feat(agy): add agy locator, fixed argv profiles and stream-json user event` — 05 §2; exact argv for `agent`/`rebase`; 1 MiB cap.
- [ ] **3.2** `feat(agy): add stream-json event model, parser and denial detection` — 05 §5 steps 5–6; forward-compatible parsing.
- [ ] **3.3** `feat(sessions): add session store, status states and retention` — 05 §4.
- [ ] **3.4** `feat(clipboard): add honest clipboard copy per platform` — 05 §7.
- [ ] **3.5** `feat(worker): add hidden worker with event rendering, signals and child cleanup` — 05 §5.
- [ ] **3.6** `feat(terminal): open one new terminal on Windows and Linux` — 05 §6.
- [ ] **3.7** `feat(runner): add shared runner with modes and handshake` — 05 §1.
- [ ] **3.8** `feat(agy-policy): add Agy rule sets, presence check and consent-based install` — 05 §3.
- [ ] **3.9** `feat(setup): add opt-in Agy rule-set step` — 03 §3.
- [ ] **3.10** `feat(agent): implement work agent workflow` — 06.
- [ ] **3.11** `test(runner): add fake agy target and current-mode integration tests` — fixtures use the exact texts recorded in P0-3.

🔍 Owner: `cargo test` + the agent and permission items in 10 §4 on Windows **and** Linux.

## Phase 4 — `work workspace` (local reuse on by default, `--no-reuse` kept)

- [ ] **4.1** `feat(workspace): add source URL parser`
- [ ] **4.2** `feat(workspace): add name validation, destinations and plan builder`
- [ ] **4.3** `feat(git): add clone and local-reuse clone primitives`
- [ ] **4.4** `feat(workspace): implement work workspace workflow`
- [ ] **4.5** `test(workspace): add plan execution integration tests`

🔍 Owner: `cargo test workspace` + 2×2 manual run, with and without `--no-reuse`.

## Phase 5 — `work rebase`

- [ ] **5.1** `feat(rebase): add embedded rebase prompt and template fill` — 08 §6.
- [ ] **5.2** `feat(rebase): add preflight, rule-set status and read-only gh PR discovery` — 08 §2–3.
- [ ] **5.3** `feat(git): add rebase post-run report` — 08 §5.
- [ ] **5.4** `feat(rebase): implement work rebase workflow via shared runner` — `--mode accept-edits` profile.
- [ ] **5.5** `test(rebase): add preflight, gh parsing and post-check tests`

🔍 Owner: a scratch PR with a conflict. Confirm no comment is posted, denials are reported, and the post-check is accurate.

## Phase 6 — Installers

- [ ] **6.1** `feat(install): add Windows installer (source + binary)` — 09 §2.
- [ ] **6.2** `feat(install): add Linux installer (source + binary)` — 09 §2.

🔍 Owner: run each installer once on a clean user account.

## Phase 7 — Documentation & polish

- [ ] **7.1** `docs: write full README` — spec §14 items adapted to Rust, minimum Agy version from P0-1, enforcement layers (08 §7), the Agy rule sets and their global-scope side effect.
- [ ] **7.2** `docs: add CONTRIBUTING and CHANGELOG` — four-module rule, distinct-purpose rule, shared services, cross-platform, absolute no-execution rule for agents; `Unreleased` only.
- [ ] **7.3** `chore: remove spikes and mark plan implemented`

🔍 Owner: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test && cargo build --release`

## Phase 8 — Release builds (draft only)

- [ ] **8.1** `ci: add tag-triggered draft release workflow` — 09 §5, actions pinned by SHA, no test jobs.

🔍 Owner only: bump the version and changelog, push tag `v0.1.0`, review the draft's binaries on both OSes, then click **Publish**. The agent never tags, never publishes, and never edits release settings.

---

## Definition of done (v0.1.0)

Spec §16 checklist, with these readings:
- "pipx" means `cargo install` or the release binary.
- "`agy --print`" means the documented stream-json headless mode (D10).

Plus:
- [ ] All Phase 0 results recorded; the rule strings and minimum Agy version are final.
- [ ] The 01 §5 performance budget is measured by the owner.
- [ ] Every open question in 12 is answered or explicitly deferred.
- [ ] Final report: **"Tests, builds, installers, Agy, and runtime commands were not run, as instructed."**
