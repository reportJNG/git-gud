> **Historical.** Parts of this document describe the Agy integration, which was removed. Where it differs from the code, [ADR-003 (18-claude-tui-upgrade.md)](18-claude-tui-upgrade.md) and [docs/ARCHITECTURE.md](../ARCHITECTURE.md) govern.

# 06 — `work agent` (Run Agy Prompt)

> **Responsibility:** run one custom prompt through Agy and capture/copy its response.
> **Module:** `src/commands/agent.rs` · **Uses:** `services::agy_runner` (and nothing else Agy-related), `services::git` (repo root only), `ui`

## 1. Flow

```text
WORK / AGENT

Agy: C:\Users\me\AppData\Local\agy\agy.exe
Working directory: C:\code\fantasy-api  (repository root)

Enter your prompt. Finish with a line containing only "." (or Ctrl+Z then Enter on Windows / Ctrl+D on Linux).
> Explain why PlayerService.sync drops updates when two requests race.
> Point to the exact lines.
> .

Prompt: 2 lines, 104 chars — "Explain why PlayerService.sync drops updates when two requ…"
? Send to Agy in a new terminal? (Y/n)

✓ Agy started in a new window (session 20261203T203015Z-1f3a)
  Output will be copied to the clipboard when it finishes.
```

## 2. Steps

1. `agy::locate()` — existence only, never executed (spec 6.4.1). Missing → exit 3 with install hint.
2. Get the prompt, first match wins:
   1. `--prompt <text>`
   2. `--prompt-file <path>` (read as UTF-8; invalid UTF-8 → error, never lossy)
   3. stdin when it is **not** a TTY (`git diff | work agent`)
   4. interactive multi-line entry (terminator `.` line or EOF)
3. Empty/whitespace-only prompt → error; over 1 MiB → error (sanity cap). Otherwise the prompt is kept **byte-for-byte**: no hidden instructions are added (spec 6.4.3). It reaches Agy as the `content` of one stream-json `user` event on stdin, never on a command line, and `--disable-slash-commands` keeps a leading `/` literal (05 §2).
4. Working directory: `--cwd` if given; else `git rev-parse --show-toplevel` if inside a repo; else the current directory.
5. Preview: line count, char count, first ~60 chars (never echo a long prompt back).
6. Confirm (default Yes — sending a prompt is non-destructive). Skipped when the prompt came from `--prompt`, `--prompt-file` or a pipe, because the user already stated intent and a pipe has no TTY to answer on.
7. `runner::run(RunRequest { prompt, cwd, title: "WORK agent", copy_output: cfg && !--no-copy, origin: Agent, mode })`.
8. Print the outcome from `RunHandle`:
   - `Launched` → started line + session dir; exit 0.
   - `Finished` (current mode) → the worker already printed everything; exit code mirrors Agy's (0 / 1 / 130).

## 3. Not this module's job

Spawning Agy, opening terminals, session files, clipboard, polling — all in the runner. If `agent.rs` ever imports `std::process` for Agy, it is a review failure.

## 4. Tests to write

Prompt source precedence; 1 MiB cap; terminator parsing (`.` vs `..` vs ` .`); exactness (trailing newline handling is documented: the final newline before `.` is not part of the prompt; inner newlines are); cwd selection; preview truncation on char boundaries (no panics on multi-byte UTF-8).

## 5. Permissions (revised 2026-12-03)

`work agent` uses the same Agy argv as `work rebase` and pins no mode; the user's own Agy settings decide what Agy may do. Headless mode cannot ask for approval (13 §1), so anything not allowed is soft-denied; the worker lists each refusal and the run ends `incomplete`, never `completed`. WORK never edits Agy settings and never passes `--dangerously-skip-permissions`. `GLOBAL_PRE_PROMPT` is prepended automatically (05 §2).
