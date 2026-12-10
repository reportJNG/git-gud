> **Historical.** Parts of this document describe the Agy integration, which was removed. Where it differs from the code, [ADR-003 (18-claude-tui-upgrade.md)](18-claude-tui-upgrade.md) and [docs/ARCHITECTURE.md](../ARCHITECTURE.md) govern.

# 15 — Final Decisions (ADR-002)

> **Status:** Accepted 2026-12-03 by the lead engineer under the owner's "autonomous implementation" brief. **Supersedes** every earlier plan item that conflicts with it, in particular the Agy permission **rule-set / policy-service** design (D11) from 05 §3, 08 §7 and 03 §3.

## 1. Decisions

| # | Decision | Rationale |
|---|---|---|
| F1 | Rust, binary `work`, Windows + Linux only (v1). No macOS work. | Owner-approved. |
| F2 | Agy (`agy`) is the only agent. **stream-json is the only transport**: prompt as one JSON `user` event on stdin, never on argv. No `--print`, no protocol fallback, ever. | 13 §2. |
| F3 | **WORK never edits Agy settings** (global, project, shared). The `agy_policy` service, rule sets (`no-github-writes`, `no-destructive-git`, `rebase-git-allow`) and the setup step that installed them are **removed from the plan**. WORK respects whatever permissions the user already configured in Agy. | Owner brief §3: "Respect the user's existing Agy configuration." Less code, no surprise global side effects. |
| F4 | A fixed `GLOBAL_PRE_PROMPT` is prepended to **every** Agy task, for `agent` and `rebase`, with no toggle. The user task is wrapped between nonce-marked delimiters, labelled untrusted and subordinate, and a short reminder follows it. | Owner brief §4. The nonce stops a task from forging the end delimiter. |
| F5 | The pre-prompt is an **instruction, not a sandbox**. Docs say so. WORK's own technical guarantees are: it never calls a GitHub write API, never passes `--dangerously-skip-permissions`, and verifies Git state itself after a rebase. | Honesty. |
| F6 | `agent` and `rebase` use **identical Agy argv** (`--input-format stream-json --output-format stream-json --disable-slash-commands --add-dir <cwd>`). No `--mode` pin for `rebase`. The only difference between the two is the task text (and the rebase post-check). | Owner brief §2.3: "The only difference is the task content." |
| F7 | Because Agy runs headless, anything the user's own Agy permissions do not allow is **soft-denied** (exit 0). So `rebase` needs the user's Agy to allow `git` commands. WORK detects denials from the event/stderr stream and, for `rebase`, from the real Git state afterwards, and then reports "incomplete", never "success". README documents how the user can allow `git` in Agy's own `/permissions`. | 13 §1. Honest failure beats hidden config edits. |
| F8 | Run states: `completed`, `incomplete` (finished but Agy reported refusals), `failed`, `interrupted`. Success = exit 0 **and** `result.status == SUCCESS` **and** no denials **and** (rebase) post-check passes. | Owner brief §4. |
| F9 | Clipboard copy happens for `completed` and `incomplete` when a response exists; never for `failed`/`interrupted`. | A partial-but-useful answer is still worth copying; the state is shown next to it. |
| F10 | Plain `http://`, `git://`, `file://`, `ext::` and local-path clone URLs are rejected. HTTPS, `ssh://` and scp-like `user@host:path` are accepted. Credentials embedded in a URL are rejected. | Safety, owner brief §5.3. |
| F11 | `ship` stages **first**, then shows the staged summary, then asks for the commit message, then one confirmation, then creates the branch (if needed), commits and pushes. Cancelling leaves only staged files and says how to undo (`git restore --staged .`). | Matches owner brief §5.1 step order and keeps the cancel path to the least invasive state. |
| F12 | Local-reuse workspace cloning is the default; `--no-reuse` restores one network clone per destination. If a local copy fails it retries once from the network and says so. | Owner brief §5.3. |
| F13 | Never `--no-verify`. Commit hooks run. | Owner brief §3. |
| F14 | Repo with no commits: `ship` stops with an explanation. | Owner brief §3. |
| F15 | Base branch: configured value if it exists in the repo → remote `HEAD` → `main`/`master` if **exactly one** exists → otherwise stop (ambiguous or none). Never guess. | Owner brief §3. |
| F16 | Windows: no Job Object and no console-title call (keeps dependencies to zero Windows-API crates). Closing the worker's console sends CTRL_CLOSE to every process attached to it, which includes Agy. Linux: `PR_SET_PDEATHSIG` ties Agy to the worker. Both are **pending owner verification** (P0-10). | Fewer dependencies. **Amended 2026-12-04:** the worker also makes one `SetConsoleOutputCP(65001)` call (hand-declared FFI, no crate) so its UTF-8 output renders in a console that still uses an OEM code page (17). |
| F17 | `work` is a library crate (`git_gud`) plus a thin binary, so integration tests can call the same handlers the binary calls. | Testability without a second code path. |
| F18 | Own prompts (stdin line reader) and plain text output; **no colour, no `dialoguer`/`console`**. NO_COLOR is trivially satisfied. | Fewer dependencies; no ANSI problems in legacy Windows consoles. |
| F19 | Release workflow actions are first-party (`actions/checkout`, `upload-artifact`, `download-artifact`) referenced by **major version tag**. I cannot look up commit SHAs offline, and inventing them would be worse. Pinning to SHAs is an owner task, listed in the release checklist. | Honest; avoids fabricated hashes. |
| F20 | `Cargo.lock` is **not** created by the implementation agent (generating it resolves dependencies). Owner step: `cargo generate-lockfile`. The release workflow fails fast with a clear message if the lockfile is missing. | No-execution rule. |

## 2. Dependencies (final)

`clap` (derive), `serde`, `serde_json`, `directories`, `which`, `thiserror`, `ctrlc` (termination), `percent-encoding`; Windows only: `arboard` (default features off); Unix only: `libc`. Dev: `tempfile`. Nothing else.

| Dropped from the earlier plan | Why |
|---|---|
| `dialoguer`, `console` | F18. |
| `strip-ansi-escapes` | ~30-line own implementation with tests. |
| `windows-sys` | F16. |
| `arboard` on Linux | Helper tools (`wl-copy`/`xclip`/`xsel`) are the supported route there. |
| `serde_json` `preserve_order` | WORK no longer edits Agy's settings (F3). |

## 3. Module layout (final)

```text
src/
  main.rs lib.rs cli.rs errors.rs ui.rs paths.rs config.rs setup.rs worker.rs
  commands/ {mod, ship, agent, workspace, rebase}.rs        ← the four feature modules, nothing else
  services/ {mod, git, github, agy_events, agy_runner, sessions, terminal, clipboard, workspace_plan}.rs
  prompts/  {global_pre_prompt.md, rebase.md}
```

Why each non-obvious file exists:
- `setup.rs`: a configuration utility, deliberately **outside** `commands/` so that directory contains exactly the four feature modules.
- `worker.rs`: the hidden `work __worker <id>` process body; it runs the session. Needed because the new terminal window must run a separate process while the original terminal stays untouched.
- `services/agy_events.rs`: pure protocol parsing and outcome evaluation, separate from process handling so it can be tested without spawning anything.
- `services/workspace_plan.rs`: pure URL parsing, name validation and plan building for `workspace`, separate from the interactive/IO code so it can be tested without a terminal or network.
- `services/github.rs`: the single read-only `gh pr view` call.

## 4. What is explicitly out of scope

Agy settings editing, Agy rule sets, other agents, `--print`, GUI, daemons, telemetry, macOS, `ship --no-verify`, aarch64 builds, and any GitHub write call.

## 5. Phase 0 under the no-execution rule

The implementation agent cannot run the owner checks. They are **pending owner verification** and are listed with exact commands in 11 §Phase 0 and 16 (owner checklist). Source implementation does not wait for them; each check names the code path it validates and the graceful error that exists if it fails.
