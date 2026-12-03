# 05 — Shared Agy Runner (used by `agent` and `rebase`)

> **Revised 2026-12-03** per owner corrections (14) and researched facts (13). Changes: prompt goes over **stdin with stream-json**, not argv; **no interactive approval exists in headless mode**; explicit permission strategy; result taken from structured events.
>
> **Modules:** `services/runner.rs` (orchestration), `services/agy.rs` (the one adapter + stream-json protocol), `services/agy_policy.rs` (read/install WORK's Agy permission rules), `services/terminal.rs`, `services/sessions.rs`, `services/clipboard.rs`, `worker.rs` (hidden `work __worker <id>`).
> `scripts/agent.rs` and `scripts/rebase.rs` **only** build a `RunRequest` and call `runner::run`. Agy remains the only supported AI agent.

## 1. End-to-end sequence (terminal mode `new`)

```text
ORIGINAL TERMINAL (work agent / work rebase)          NEW TERMINAL WINDOW
─────────────────────────────────────────────         ─────────────────────────────────────
runner::run(req)
 1 agy::locate()            → exe path (never executed here)
 2 sessions::prune(retain)
 3 sessions::create()       → <cache>/sessions/<id>/
      request.json (atomic) status.json {pending}
 4 terminal::open(current_exe, ["__worker", id]) ──►  work __worker <id>
                                                       a set title; Windows: CONOUT$/CONIN$, Job Object
                                                       b read + validate request.json
                                                       c status.json {running, worker_pid}
 5 wait for state != pending  ◄──────────────────────── (handshake)
   (poll every 150 ms, max 8 s)                         d spawn agy (argv §2), stdin/stdout/stderr piped
 6 "✓ Agy started in a new window"                      e write ONE user event to stdin, close stdin
   + session dir; RETURN (exit 0)                       f read NDJSON events → render + log
                                                       g wait → exit code; evaluate (§5.6)
                                                       h status.json {completed|failed|interrupted}
                                                       i rebase only: post-check (08 §5)
                                                       j copy result.response (if completed)
                                                       k "Press Enter to close this window"
```

Handshake timeout → "Could not confirm that the worker started", session path printed, exit 1. Never a false "opened".

## 2. `agy.rs` — the single adapter

```rust
pub fn locate(cfg: &Config) -> Result<PathBuf, WorkError>   // which("agy") or configured absolute path; never run
pub fn command(exe: &Path, cwd: &Path, profile: RunProfile) -> std::process::Command
pub fn user_event(prompt: &str) -> String   // serde_json: {"event":"user","message":{"content":<prompt>}} + "\n"
```

### argv (fixed, documented flags only — 13 §2–§4)

| Run | argv after `agy` |
|---|---|
| `agent` | `--input-format stream-json --output-format stream-json --disable-slash-commands --add-dir <cwd>` |
| `rebase` | same + `--mode accept-edits` |

- `current_dir(cwd)` is always set; `--add-dir <cwd>` makes the repo the Agy workspace explicitly (13 §4).
- `--disable-slash-commands` keeps the prompt literal: a prompt that starts with `/model` is text, not a CLI command (which would otherwise end the session with exit 2). This is how "preserve the prompt exactly" is guaranteed.
- `rebase` pins `--mode accept-edits` (documented value, available on all account types) so behaviour doesn't depend on the user's `agentMode` or on whether `auto` exists for their account: conflict-file edits in the workspace are accepted; **commands are governed only by explicit permission rules** (§3). Verified in Phase 0 (P0-4).
- `agent` pins no mode: it's the user's free-form request, so their own Agy settings apply.
- **Never** `--dangerously-skip-permissions`, `--sandbox` changes, `--project`, `--model`, or any undocumented flag. Unit test asserts the exact argv.

### Why stream-json instead of `--print "<prompt>"` (deviation D10, owner-approved)

| | `--print <prompt>` (argv) | **stream-json over stdin** |
|---|---|---|
| Prompt size | Windows 32 767-char command line, Linux 128 KiB per arg | No OS limit (WORK caps at 1 MiB as a sanity limit) |
| Windows `.cmd` shim | Rust may refuse some multi-line args | Prompt never on a command line |
| Quoting/encoding | OS-specific | `serde_json` escaping, UTF-8 |
| Result | Free text on stdout; exit code only | Structured `result.status`, `response`, `error` |
| Live progress | Possibly block-buffered | One event per line as it happens |
| Tool visibility | None | `step_update` per tool, incl. errors |

One transport only. There is **no runtime fallback** to `--print` (no silent fallbacks, spec 0.5). If Phase 0 finds stream-json unreliable on a platform, the plan is revised before Phase 3, not patched at runtime.

**Old Agy versions** (e.g. the codelab build) don't have these flags. WORK never runs `agy --version` to probe (spec 6.4.1). If Agy exits non-zero **before** emitting `init`, the worker shows stderr verbatim plus: "This Agy build may not support stream-json headless mode. Update with `agy update` (minimum version: see README)."

## 3. Permission strategy (explicit, safe)

Facts (13 §1, §3): headless mode never asks; anything not pre-allowed is **soft-denied** (exit 0, notice on stderr). Rules live in Agy settings; there is no per-run rules flag; **Deny > Ask > Allow** and deny applies in every mode.

Strategy:

1. **No approval path at runtime.** Agy's stdin is a pipe that carries only the one user event and is then closed. WORK never answers permission prompts and never passes `--dangerously-skip-permissions`.
2. **Permissions come from Agy's own rules**, which WORK can help install as named **rule sets**, only through `work setup`, only with explicit consent (§3.2).
3. **Before launch**, `rebase` reads (read-only) Agy's global settings and shows whether the required rule sets are present. Missing → the confirmation defaults to **No** and states the consequence (08 §2).
4. **After the run**, denials are detected and reported (§5.5), so "exit 0" never hides blocked work.

### 3.1 Rule sets (draft; exact regex semantics verified in Phase 0, P0-5)

Written in the `regex:` form because Windows requires full-line matches (13 §3) and the same string must work on both OSes.

**`no-github-writes`** (deny — the technical enforcement for "no PR comments / reviews"):
```text
command(regex:gh\s+(pr|issue)\s+(comment|review|edit|create|close|reopen|merge|ready|lock|unlock|delete|transfer|pin|unpin)(\s.*)?)
command(regex:gh\s+api(\s.*)?)
command(regex:.*api\.github\.com.*)
execute_url(github.com)
mcp(github/*)
```
- Blocks the `gh` write subcommands, all `gh api` calls (WORK supplies PR metadata itself, so Agy needs none), any command line that targets the GitHub REST/GraphQL host (curl, `Invoke-RestMethod`, scripts…), the browser subagent on github.com, and a GitHub MCP server registered as `github`. Users with an MCP server under another name are told to add `mcp(<name>/*)`.
- `git push` is unaffected: it talks to the Git transport, not the API, so updating the PR branch still works.

**`no-destructive-git`** (deny):
```text
command(regex:git\s+(.*\s)?push\s+(.*\s)?(--force|-f)(\s.*)?)
command(regex:git\s+(.*\s)?push\s+(.*\s)?\+\S+(\s.*)?)
command(regex:git\s+(.*\s)?reset\s+(.*\s)?--hard(\s.*)?)
command(regex:git\s+(.*\s)?clean(\s.*)?)
command(regex:git\s+(.*\s)?checkout\s+(.*\s)?--\s+\.(\s.*)?)
command(regex:git\s+(.*\s)?restore\s+(.*\s)?\.(\s.*)?)
command(regex:git\s+(.*\s)?branch\s+(.*\s)?-D(\s.*)?)
command(regex:git\s+(.*\s)?stash(\s.*)?)
```
`--force-with-lease` is intentionally **not** matched (`--force` must be followed by whitespace or end of line).

**`rebase-git-allow`** (allow — needed, otherwise every git command is soft-denied in headless mode):
```text
command(regex:git(\s.*)?)
```
Because deny beats allow, the two deny sets above still win.

Side effect on testing: with `--mode accept-edits` and only git allowed, test/build/lint commands are **soft-denied by Agy's permission system** during `work rebase` (unless the user separately allowed them), so the no-tests rule is enforced technically too, not only by the prompt.

### 3.2 Installing rule sets — `services/agy_policy.rs`

- Target: the **documented** global file `~/.gemini/antigravity-cli/settings.json` (Windows path `%USERPROFILE%\.gemini\antigravity-cli\settings.json` — confirm in Phase 0, P0-6). Project/Shared scope files are undocumented, so WORK never writes them.
- Only from `work setup`, each set asked separately, default **No** for `rebase-git-allow`, with the exact rules printed and the warning: "Global Agy rules apply to **all** your Agy sessions, not only WORK."
- Algorithm: read → parse as `serde_json::Value` (feature `preserve_order`, so other keys/order survive) → if unparsable: **refuse**, change nothing → back up to `settings.json.work-backup-<unix-ms>` → append only the missing rule strings to `permissions.deny` / `permissions.allow` (never remove or edit existing rules, never touch `ask`) → atomic write → Unix mode `0600`.
- `work setup --show` lists which rule sets are present.
- Honest wording everywhere: "deny rules **present** in Agy settings", never "enforced/impossible". Agy silently ignores rules it can't parse (13 §3), so the owner confirms them in Phase 0.

## 4. `sessions.rs`

```text
<cache>/sessions/<id>/
  request.json   { id, created_at, origin, cwd, title, copy_output, agy_exe, argv, prompt, post_check? }
  status.json    { state, worker_pid, agy_pid, exit_code, signal, agy_status, agy_error,
                   conversation_id, permission_mode, denials[], copied, clipboard_note,
                   started_at, ended_at, post_check_report? }
  stdout.log     raw NDJSON from Agy, byte-exact
  stderr.log     Agy stderr, byte-exact
  combined.log   human-readable transcript as shown in the window
  response.txt   result.response (what gets copied)
```

ID format, `create_dir` never-overwrite, atomic `status.json`, lazy reconciliation of dead `running` sessions, and retention (`prune` only inside `sessions/`, no symlinks, final/dead states only) are unchanged from the original design.

## 5. `worker.rs` — the internal child process

Single responsibility: read a prepared session, run Agy, render + save output, record status, copy the result. Hidden, not a feature.

1. **Startup:** title (OSC 0 / `SetConsoleTitleW`); Windows: open `CONOUT$` for output and `CONIN$` only for the final "Press Enter"; Windows Job Object `KILL_ON_JOB_CLOSE` on itself (descendants die with it); Linux: Agy gets `prctl(PR_SET_PDEATHSIG, SIGTERM)` in `pre_exec`.
2. **Validate** `request.json`; failure → `failed` + message, window stays open.
3. **Spawn** `agy::command()`, all three stdio piped.
4. **Send** `agy::user_event(prompt)` to stdin, flush, **drop stdin** (documented: the process ends after the current turn once stdin is closed).
5. **Read** stdout line by line (each line = one event) on one thread; stderr on another.
   - every stdout line → `stdout.log` (raw) first, then parse.
   - `init` → record `conversation_id`, `permission_mode`; if `init.cwd` ≠ request cwd → warn line.
   - `step_update` `agent_response` → print `text_delta` live.
   - `step_update` `tool`, first `ACTIVE` per `step_index` → `  › <tool_name>`; `DONE` with `tool_info.error` → `  ✗ <tool_name>: <message>`.
   - `result` → keep `status`, `response`, `error`.
   - unknown event / unknown fields → ignored (forward compatible); unparsable line → shown and logged, never fatal.
   - **Denial detection:** stderr lines containing `denied` (case-insensitive), any stdout object with a `denied_actions` key, and tool errors mentioning permission/denied → collected into `denials[]` and printed verbatim (wording isn't stable, so WORK reports what Agy said instead of interpreting it).
   - If no `text_delta` was printed but `result.response` exists → print the response at the end.
6. **Evaluate** (status from structure + exit code, never from prose):

   | Condition | State |
   |---|---|
   | our interrupt flag, killed by signal, or `result.status` ∈ {`INTERRUPTED`,`CANCELED`} | `interrupted` |
   | exit 0 **and** `result.status == SUCCESS` | `completed` (with `denials` warning if any) |
   | exit 0 but no `result` event | `failed` ("Agy ended without a result") |
   | anything else (non-zero exit, `ERROR`, `INVALID`, …) | `failed` (show `result.error` / stderr) |

   `completed` + denials → `! Agy finished, but N actions were not permitted — the result may be incomplete.` plus a pointer to `work setup` / Agy `/permissions`.
7. **Signals:** Ctrl+C reaches Agy through the shared console / foreground group; the handler only sets a flag; second Ctrl+C or 10 s grace → `child.kill()`. SIGHUP/SIGTERM (window closed) → kill child, write `interrupted`.
8. **Rebase post-check** if `post_check` is set (08 §5).
9. **Clipboard** only when `completed` and `copy_output`: `response.txt` content (ANSI-stripped, trailing whitespace trimmed). Never stderr, events or metadata.
10. **Report** and, in `new` mode, "Press Enter to close this window."

## 6. `terminal.rs` — open exactly one window (unchanged design, corrected notes)

- Windows: `CREATE_NEW_CONSOLE`, stdio `null`, not awaited; Windows 11's default-terminal setting may host it in Windows Terminal. The worker uses `CONOUT$`/`CONIN$` explicitly (P0-7). Agy's stdin is **never** the console — it is our pipe.
- Linux: requires `WAYLAND_DISPLAY` or `DISPLAY`; fixed probe order `gnome-terminal --`, `konsole -e`, `xfce4-terminal -x`, `kitty`, `alacritty -e`, `xterm -e`; spawned in its own process group; title set by the worker via OSC 0. Launchers that return immediately (gnome-terminal) are confirmed by the handshake (P0-8).
- Only our exe path, `__worker`, and the session ID are ever on a terminal command line.
- Modes `new` (default) / `auto` (ask before using current) / `current` (same worker code in-process). No silent fallback.

## 7. `clipboard.rs` (unchanged)

Windows `arboard`; Linux prefers `wl-copy` → `xclip -selection clipboard -in` → `xsel --clipboard --input`, else `arboard` held until the window closes with an honest message; failures say "Not copied" + the `response.txt` path.

## 8. Never

Raw mode · alternate screen · keystroke injection · prompt on any command line · answering permission prompts · `--dangerously-skip-permissions` · silent transport/mode fallback · more than one window · arbitrary kill timeouts · any other AI executable · storing credentials · writing Agy settings without explicit consent.

## 9. Tests to write (implementation agent writes; owner runs)

Pure: exact argv per profile; `user_event` JSON for quotes, newlines, `/model`, unicode, 1 MiB cap; NDJSON event parsing from fixture lines (`init`, `step_update` variants, `result` SUCCESS/ERROR/INTERRUPTED, unknown events, garbage lines); state-evaluation table; denial detection fixtures; rule-set installation (merge, no duplicates, preserves unknown keys/order, refuses malformed JSON, backup created); rule-set presence check.
Integration: fake `agy` test binary that reads one stdin line and emits scripted NDJSON/stderr/exit codes (success, ERROR, no result, denial notice, flood of deltas, early exit before `init`) — exercised in `current` mode.
