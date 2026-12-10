> **Historical.** Parts of this document describe the Agy integration, which was removed. Where it differs from the code, [ADR-003 (18-claude-tui-upgrade.md)](18-claude-tui-upgrade.md) and [docs/ARCHITECTURE.md](../ARCHITECTURE.md) govern.

# 14 — Planning Corrections (owner review, 2026-12-03)

> **Superseded in part by ADR-002 (15):** correction 5 (Agy rule sets and rebase `accept-edits`) was replaced by the always-prepended global pre-prompt, honest enforcement layers, and post-run Git verification. The other corrections stand.

The owner approved Rust and the overall architecture and asked for nine corrections before implementation starts. Each one is listed below with its resolution and where it lives in the plan. **Implementation must not start until these are reflected; they are.**

| # | Owner correction | Resolution | Where |
|---|---|---|---|
| 1 | Exactly four feature command modules, each with its own purpose, description and independent handler. No extra feature scripts without a clear reason | Restated as a hard rule. `setup` and `__worker` are explicitly not feature modules, and a fifth module needs a written reason first. `agy_policy.rs` and `fake_agy` are a service and a test-only target, with their justifications written down | 02 §3, 10 §7 |
| 2 | One shared Agy Runner; Agy is the only agent | Unchanged and reinforced: `agent.rs`/`rebase.rs` only build a `RunRequest`. The only executable is `agy`, with a filename allow-list | 05 header, §2 |
| 3 | Review headless permission behaviour; don't assume stdin enables approval; define an explicit, safe strategy | Researched (13 §1): headless mode never prompts and soft-denies with exit 0. The stdin-approval idea is **withdrawn**. New strategy: no runtime approval path, permissions only from Agy rules, consent-based rule-set install, preflight status, post-run denial detection | 05 §3, §5; 13 §1 |
| 4 | Prefer documented stream-json stdin/stdout if compatible and reliable | Adopted as the only transport (D10): `--input-format stream-json --output-format stream-json --disable-slash-commands --add-dir <cwd>`, one `user` event on stdin, then stdin closed. Results come from `result.status`. Reliability on Windows and Linux is gated by P0-1/P0-2, with no runtime fallback | 05 §2; 01 D10; 11 Phase 0 |
| 5 | Enforce no-PR-comments/reviews through Agy permissions where technically possible; WORK never calls GitHub write APIs | `no-github-writes` deny rule set (gh write subcommands, `gh api`, `api.github.com`, browser on github.com, `mcp(github/*)`) and `no-destructive-git`. `rebase` pins `--mode accept-edits` and is shown rule status before launch, with the default answer No when rules are missing. WORK's only `gh` argv is `pr view`. The limits are documented honestly | 05 §3; 08 §2, §7; 03 §3 |
| 6 | No-execution rule absolute for the implementation agent | Absolute: no tests, builds, `cargo check`, lockfile generation, linters, formatters, installers, Agy, `gh` or the app. The owner generates `Cargo.lock` | 10 §1; 11 ground rules, 1.1 |
| 7 | Approve local workspace clone reuse by default, keep `--no-reuse` | Recorded as approved | 01 D7 status; 07 §6; 12 Q2 |
| 8 | Tag-triggered GitHub Actions release builds for Windows and Linux; no publishing without owner approval | Workflow creates a **draft** release only. The owner tags, reviews and publishes. Actions are pinned by SHA, with no test jobs | 09 §5; 11 Phase 8; 01 D12 |
| 9 | Phase 0 owner-only; correct outdated Agy permission/terminal assumptions | Phase 0 rewritten as P0-1…P0-11, all owner-run. Corrected-assumptions table added | 11 Phase 0; 12 "Corrected assumptions" |

Unchanged: the phased roadmap, one commit per step (now also pushed each time), and no unnecessary features, scripts, dependencies, background processes or GUI.
