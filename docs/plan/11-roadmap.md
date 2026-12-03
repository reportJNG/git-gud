# 11 — Implementation Roadmap (one step = one commit)

Each step is small enough to review in one sitting, leaves the tree compiling (by reading — see 10 §1), and has a ready commit message. Commits carry **no AI co-author/attribution trailer** (owner's rule). Tick boxes as steps land.

Legend: 🔍 = needs owner verification before moving on (commands listed at phase end).

---

## Phase 0 — De-risk spikes (owner runs, ~1 hour) 🔍

Throwaway; not committed to `main` (or committed under `spikes/` and deleted in Phase 7).

- [ ] **0.1** Confirm `agy --print "<multi-line prompt>"` behaviour: exit codes, stdout vs stderr, whether it asks for permissions in print mode and how, whether output is buffered when piped. → R1, R2, R4
- [ ] **0.2** On Windows: where does `agy` resolve (`where agy`) — `.exe` or `.cmd` shim? → R1
- [ ] **0.3** Windows: 20-line Rust program spawning itself with `CREATE_NEW_CONSOLE` + null stdio, writing via `CONOUT$`, reading Enter via `CONIN$`; check in PowerShell, cmd and Windows Terminal (default-terminal = WT). → R3
- [ ] **0.4** Linux: `gnome-terminal -- sleep 5` / `konsole -e …` return behaviour on your distro. → R5

Record findings at the bottom of `12-risks-and-open-questions.md` (commit: `docs(plan): record phase 0 spike results`).

## Phase 1 — Skeleton

- [ ] **1.1** `chore: scaffold cargo package with work binary` — `Cargo.toml` (09 §1), `src/main.rs` printing help, `Cargo.lock`, MIT `LICENSE`.
- [ ] **1.2** `feat(cli): add clap command tree with hidden worker` — `cli.rs`: ship/agent/workspace/rebase/setup + hidden `__worker`; all flags from 03 §2; `work` alone → help.
- [ ] **1.3** `feat(core): add errors, exit codes and ui helpers` — `errors.rs` (02 §6), `ui.rs` (heading/ok/warn/fail, glyph fallback, NO_COLOR, `Prompter` trait + dialoguer impl).
- [ ] **1.4** `feat(core): add paths and atomic file writes` — `paths.rs`, `safety::atomic_write`.
- [ ] **1.5** `feat(config): add config load/validate/save` — 03 §4 incl. malformed-file backup.
- [ ] **1.6** `feat(setup): add work setup flow` — 03 §3, `--show`, `--reset`.
- [ ] **1.7** `feat(scripts): add four feature modules with identity docs` — `scripts/{ship,agent,workspace,rebase}.rs` with module docs (02 §3) and `main()` stubs returning "not implemented yet"; dispatch wired in `main.rs`.

🔍 Owner: `cargo build && cargo run -- --help && cargo run -- setup --show`

## Phase 2 — Git service + `work ship`

- [ ] **2.1** `feat(git): add git runner and porcelain v2 parser` — single `git()` choke point, `parse_status_v2` + unit tests.
- [ ] **2.2** `feat(git): add repo inspection, base detection, branch checks` — 04 §2 preflight, `detect_base`, check-ref-format, local/remote existence.
- [ ] **2.3** `feat(git): add stage, commit and push primitives` — pathspec-from-file staging, `--cleanup=whitespace -F -`, push-command table + tests.
- [ ] **2.4** `feat(ship): implement work ship workflow` — full 04 flow, plan, single confirmation, failure matrix.
- [ ] **2.5** `test(ship): add integration tests with temp repo and bare remote`.

🔍 Owner: `cargo test ship` then the manual ship checklist item in 10 §4 on a scratch repo.

## Phase 3 — Agy runner + `work agent`

- [ ] **3.1** `feat(agy): add agy locator, argv builder and prompt size caps` — 05 §2 + tests.
- [ ] **3.2** `feat(sessions): add session store, status states and retention` — 05 §3 + tests.
- [ ] **3.3** `feat(clipboard): add honest clipboard copy per platform` — 05 §6.
- [ ] **3.4** `feat(worker): add hidden worker with tee, signals and child cleanup` — 05 §5 (Job Object / PDEATHSIG, CONOUT$/CONIN$).
- [ ] **3.5** `feat(terminal): open one new terminal on Windows and Linux` — 05 §4 tables.
- [ ] **3.6** `feat(runner): add shared runner with modes and handshake` — 05 §1, new/current/auto.
- [ ] **3.7** `feat(agent): implement work agent workflow` — 06.
- [ ] **3.8** `test(runner): add fake agy binary and current-mode integration tests`.

🔍 Owner: `cargo test runner agent` + manual agent items in 10 §4 on Windows **and** Linux.

## Phase 4 — `work workspace`

- [ ] **4.1** `feat(workspace): add source URL parser` — 07 §2 table as tests.
- [ ] **4.2** `feat(workspace): add name validation, destinations and plan builder` — 07 §3–4.
- [ ] **4.3** `feat(git): add clone and local-reuse clone primitives` — 07 §6.
- [ ] **4.4** `feat(workspace): implement work workspace workflow` — dialogue, conflicts, execution, summary.
- [ ] **4.5** `test(workspace): add plan execution integration tests`.

🔍 Owner: `cargo test workspace` + 2×2 manual run.

## Phase 5 — `work rebase`

- [ ] **5.1** `feat(rebase): add embedded rebase prompt and template fill` — `src/prompts/rebase.md` from 08 §6 + tests.
- [ ] **5.2** `feat(rebase): add preflight and read-only gh PR discovery` — 08 §2–3.
- [ ] **5.3** `feat(git): add rebase post-run report` — 08 §5; worker calls it when `post_check` is set.
- [ ] **5.4** `feat(rebase): implement work rebase workflow via shared runner`.
- [ ] **5.5** `test(rebase): add preflight, gh parsing and post-check tests`.

🔍 Owner: scratch PR with a conflict; confirm no comments posted and the report is right.

## Phase 6 — Installers

- [ ] **6.1** `feat(install): add Windows installer (source + binary)` — 09 §2.
- [ ] **6.2** `feat(install): add Linux installer (source + binary)` — 09 §2.

🔍 Owner: run each installer once on a clean user account.

## Phase 7 — Documentation & polish

- [ ] **7.1** `docs: write full README` — all 17 items of spec §14 (adapted to Rust install), honest limitations (08 §7).
- [ ] **7.2** `docs: add CONTRIBUTING and CHANGELOG` — four-script rule, distinct-purpose rule, shared services, cross-platform, no-execution rule; changelog with `Unreleased` only.
- [ ] **7.3** `chore: remove spikes and finalize plan status` — mark plan docs "Implemented", link code.

🔍 Owner: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test && cargo build --release`

## Phase 8 — Release (only on owner's go)

- [ ] **8.1** `ci: add tag-triggered release workflow` — 09 §5.
- [ ] **8.2** Owner tags `v0.1.0`; installers' `-Binary`/`--binary` paths go live.

---

## Definition of done (v0.1.0)

Spec §16 checklist, with "pipx" items read as "cargo install / release binary", plus:
- [ ] Performance budget in 01 §5 measured by the owner.
- [ ] Every open question in 12 is answered or explicitly deferred.
- [ ] Final report states plainly what was and wasn't run.
