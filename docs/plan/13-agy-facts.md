> **Historical.** Parts of this document describe the Agy integration, which was removed. Where it differs from the code, [ADR-003 (18-claude-tui-upgrade.md)](18-claude-tui-upgrade.md) and [docs/ARCHITECTURE.md](../ARCHITECTURE.md) govern.

# 13 — Agy Integration Facts (researched 2026-12-03)

> **Status 2026-12-03:** still the factual basis for the runner. Note that the *permissions* facts (§3) are now only background: ADR-002 (15 F3) decided that WORK does **not** edit Agy settings or install rules.

Every Agy design decision in this plan must trace back to a line in this file. **[DOC]** = official Antigravity documentation. **[ISSUE]** = user reports on GitHub (not authoritative). **[UNCLEAR]** = not documented; must be confirmed by the owner in Phase 0.

Sources:
- Headless mode — https://antigravity.google/docs/cli/headless/
- CLI reference — https://antigravity.google/docs/cli/reference/
- Permissions (CLI tab) — https://antigravity.google/docs/permissions?tab=cli
- Settings (CLI tab) — https://antigravity.google/docs/settings?tab=cli
- `/permissions` scopes — https://antigravity.google/docs/cli/commands/permissions/
- Issue #548 — https://github.com/google-antigravity/antigravity-cli/issues/548
- Codelab (older build's `--help`) — https://codelabs.developers.google.com/sdd-agy-cli

## 1. Headless permissions — corrects the earlier plan

- [DOC] "There is no interactive prompt in headless mode, so tools that would normally ask for confirmation are handled by policy."
- [DOC] "Any tool action that requires approval it can't obtain in headless mode is **soft-denied**: the run continues, **exits `0`**, and prints a notice to `stderr` naming the tool and how to allow it."
- [DOC] Diagnostics (errors, auth prompts, progress, permission notices) go to `stderr`. An unauthenticated run exits with `authentication required` instead of hanging.
- [DOC] Since v1.5.7, `agy -p` without `agentMode` runs in `auto` mode where available, else `default`. "Pass `--mode` or set `agentMode` to pin a mode in CI pipelines."
- [ISSUE] Older builds (1.1.x Windows) hung forever on an un-approvable tool; reported fixed in 1.1.27 (stderr: `... headless mode cannot prompt for, so it was auto-denied. Add an allow-rule under permissions.allow ...`).

**Consequences:**
- Inheriting stdin does **not** enable approvals. The earlier "inherit the worker's stdin" idea is withdrawn.
- **Exit code 0 does not mean every action was allowed.** WORK must also read the structured result and the stderr notices.

## 2. stream-json transport

- [DOC] `agy --input-format stream-json --output-format stream-json`. "`--input-format stream-json` requires `--output-format stream-json`." "Streaming mode exclusively listens for prompts on `stdin`. Any prompt passed through a command-line flag is dropped."
- [DOC] stdin, one JSON object per line: `{"event":"user","message":{"content":"<text>"}}`. `content` may also be `[{"type":"text","text":"..."}]`; `text` is the only block type.
- [DOC] stdout, NDJSON: one `init`, then `step_update`s, then one `result` per turn. Each line has an `event` field; the payload sits under a key of the same name.
  - `init`: `conversation_id`, `init.cwd`, `init.tools`, `init.permission_mode` (+ optional `model`, `agent`, `json_schema`).
  - `step_update`: `conversation_id`, `step_index`, `state` (`ACTIVE`/`DONE`), `step_type` (`user_input`, `agent_response`, `tool`, `checkpoint`), `tool_name`, `text_delta`, `duration_seconds`, `usage`, `tool_info` (`name`, `parameters`, `output`, optional `error{type,message}`), `subagent_info`.
  - `result`: `conversation_id`, `status`, `response`, `error` (only on failure), `duration_seconds`, `num_turns`, `usage`.
  - `status` ∈ `SUCCESS, ERROR, CANCELED, INTERRUPTED, INVALID, WAITING, RUNNING`.
- [DOC] "To close a session gracefully, close `stdin`. The process exits after the input pipe is closed and the current turn completes." A prompt written just before closing stdin still gets its `result`. Clean sessions exit `0`.
- [DOC] Bad input: invalid JSON / missing `event` / non-text block → `ERROR`, exit `1`; `control_request`/`control_response` or a CLI-handled slash command (e.g. `/model`) → `ERROR`, exit `2`; unknown event → skipped with a stderr warning.
- [DOC] `--disable-slash-commands`: "Disable slash command and skill expansion in print mode."
- [UNCLEAR] No documented "permission denied" stdout event. [ISSUE] one report saw `{"denied_actions":[{"action":"command","display_name":"RunCommand"}]}` somewhere in the output (agy 1.2.11).
- [DOC] The codelab's older `agy --help` has **no** `--output-format`/`--input-format`/`--mode` → a minimum Agy version is required (exact number: Phase 0).

## 3. Permissions model

- [DOC] Global rules: `~/.gemini/antigravity-cli/settings.json` → `{"permissions":{"allow":[…],"ask":[…],"deny":[…]}}`. Written by the CLI with mode `0600`. **"The CLI ignores rules it can't parse."**
- [DOC] Scopes: Global (that file), Project ("rules applying only to the active project"), Shared ("across all Antigravity products"). [UNCLEAR] file paths for Project/Shared. [ISSUE] reported as `~/.gemini/config/projects/<id>.json` and `~/.gemini/config/config.json`.
- [DOC] Precedence: **Deny > Ask > Allow**; explicit rules beat mode defaults. "Deny rules apply in every mode." "Deny read implies deny write."
- [DOC] Rule forms: `read_file(path)`, `write_file(path)`, `read_url(domain)`, `execute_url(domain)` (browser subagent), `command(prefix)`, `command(regex:pattern)`, `command(*)`, `mcp(server/tool)`, `mcp(server/*)`, `mcp(*)`. No space before `(`.
- [DOC] Windows: "all commands require a full-line exact match by default (v1.5.8+)"; suggested form `command(regex:git( .*)?)`. Windows paths: drive letter removed, `\` → `/`.
- [DOC] Per-run flags: `--mode` (`accept-edits` | `auto` | `plan`), `--sandbox`, `--project`, `--add-dir`, `--dangerously-skip-permissions`. **No** documented `--settings`, `--allowed-tools`, `--disallowed-tools` or `--permission-mode`. "Flag overrides apply only to the current session and aren't saved."
- [ISSUE] #548 (open, maintainer says fixed in latest, Nov 2026): some versions ignored `permissions.allow` `command(...)` rules in print mode; **deny rules were reported as honored** in headless mode.

## 4. Other documented facts used by the plan

- No `--cwd` flag; `init.cwd` reports the working directory. `--add-dir <dir>` (repeatable) adds a workspace folder. [ISSUE] 1.1.27 did not adopt the current dir as workspace without `--add-dir`.
- `--print-timeout` default `0s` = no limit in current docs (the older codelab build showed `5m0s`).
- Exit codes: `0` success / soft-denied / clean stream end; non-zero when no response is produced (reason on stderr); `1`/`2` for stream input errors.
- Env vars documented: only `GEMINI_API_KEY` and `$EDITOR`.
