# 10 — Quality and Testing

## 1. The no-execution rule (spec §0.1) and how it fits

The spec forbids the **implementing agent** from running tests, builds, linters, installers, Agy or the app. This plan keeps that rule:

- The implementing agent **writes** code and tests and reviews them by reading.
- The **owner** decides when to run anything. Every phase in 11-roadmap ends with an "Owner verification" block listing the exact commands to run by hand.
- No commit message or report may claim something passed unless the owner ran it.

The owner can lift this rule at any time by saying so; then each phase's verification block becomes a mandatory gate.

## 2. Design for testability

- **Services return data, scripts talk to humans** (02 §2). All decision logic (parsers, validators, plan builders, command selection) is pure and unit-testable with no git, no terminal, no network.
- One `git()` choke point and one `agy::command()` builder → tests assert on argv instead of running anything.
- Prompts go through a small `Prompter` trait in `ui.rs` (`input`, `confirm`, `select`); tests use a scripted fake.

## 3. Test inventory

| Layer | Where | What |
|---|---|---|
| Unit | `#[cfg(test)]` beside code | porcelain v2 parser · base detection order · push-command table · branch-name pre-checks · commit cleanup flag · URL parser table · name validator · destination generator · duplicate detection · `~` expansion · prompt size caps · Agy argv (exactly `--print <prompt>`, never forbidden flags) · Agy filename allow-list · session ID + retention · exit-code → state mapping · ANSI strip · terminal argv table · rebase template fill · `gh` JSON parsing · post-check evaluation · config defaults/validation/unknown-field rejection |
| Integration | `tests/*.rs` | Temp repo + local bare "remote": ship happy paths and stops; workspace execution with/without reuse; runner in `current` mode with a **fake agy** test binary (`tests/bin/fake_agy.rs` — echoes, fails, sleeps, floods output) |
| Binary | `tests/cli.rs` (`assert_cmd`) | `work --help`, `--version`, no-subcommand help, `__worker` hidden, bad flags exit 2 |
| Manual (owner) | checklist below | Real terminals, real clipboard, real Agy, real GitHub |

## 4. Manual verification checklist (owner)

Windows (PowerShell, cmd, Windows Terminal) and one Linux desktop (GNOME or KDE), each:

- [ ] `work agent` opens exactly one new window; original terminal prompt returns immediately and still echoes/edits normally.
- [ ] Output streams live; clipboard contains only the response; `stdout.log` matches.
- [ ] Agy failure: window says failed + exit code; clipboard unchanged; partial output saved.
- [ ] Ctrl+C in the Agy window → `interrupted`; no `agy` process left (Task Manager / `ps`).
- [ ] Closing the Agy window with X mid-run → no `agy` process left; next run reports that session as interrupted.
- [ ] SSH session on Linux (no display) → clear message, no hang; `--terminal current` works.
- [ ] Multi-line prompt with quotes, `%`, `!`, `$`, backticks, unicode arrives at Agy byte-exact.
- [ ] `work ship` on main in a scratch repo → new branch, commit, pushed; `#123 msg` preserved.
- [ ] `work workspace` 2×2 against a real GitHub repo; local copies have correct `origin`.
- [ ] `work rebase` on a scratch PR with a deliberate conflict → no comment appears on the PR; post-check report is accurate.

## 5. Static quality (owner-run when allowed)

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release && ls -lh target/release/work*      # size check vs 01 §5
hyperfine 'work --version'                                 # startup check vs 01 §5 (optional)
```

`#![forbid(unsafe_code)]` everywhere except the two tiny OS shims (Job Object, `prctl`), which carry `// SAFETY:` comments.

## 6. Review checklist for every PR/commit

- [ ] Still exactly four feature scripts; no new executable/entry point.
- [ ] No `shell`, no string-built commands, every `Command` has `current_dir`.
- [ ] No new dependency without a line in 01 §3 explaining it.
- [ ] No `--force`, `reset`, `clean`, `stash` anywhere in `src/` (except the prompt's own prohibitions and `--force-with-lease` text in `rebase.md`).
- [ ] No GitHub write call; the only `gh` argv is `pr view --json …`.
- [ ] Errors say what, where, and what next.
