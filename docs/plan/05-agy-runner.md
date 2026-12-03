# 05 — Shared Agy Runner (used by `agent` and `rebase`)

> **Modules:** `services/runner.rs` (orchestration), `services/agy.rs` (the one adapter), `services/terminal.rs`, `services/sessions.rs`, `services/clipboard.rs`, `worker.rs` (hidden `work __worker <id>`).
> `scripts/agent.rs` and `scripts/rebase.rs` **only** build a `RunRequest` and call `runner::run`. Neither spawns Agy, opens terminals, touches session files or the clipboard.

## 1. End-to-end sequence (terminal mode `new`)

```text
ORIGINAL TERMINAL (work agent / work rebase)          NEW TERMINAL WINDOW
─────────────────────────────────────────────         ─────────────────────────────────────
runner::run(req)
 1 agy::locate()            → exe path (no exec)
 2 agy::check_prompt_size() → fits OS arg limit
 3 sessions::prune(retain)
 4 sessions::create()       → <cache>/sessions/<id>/
      request.json (atomic) status.json {pending}
 5 terminal::open(current_exe, ["__worker", id]) ──►  work __worker <id>
                                                       a set window title (OSC 0 / SetConsoleTitleW)
                                                       b read + validate request.json
                                                       c status.json {running, worker_pid}
 6 wait for state != pending  ◄──────────────────────── (handshake)
   (poll every 150 ms, max 8 s)                         d spawn: <agy> --print <prompt>
 7 print "✓ Agy started in a new window"                   cwd = request.cwd, shell = never
   + session dir; RETURN to user (exit 0)               e tee stdout/stderr → window + logs
                                                       f wait → exit code
   (parent never waits for Agy)                        g status.json {completed|failed|interrupted}
                                                       h copy stdout to clipboard (if completed)
                                                       i "Press Enter to close this window"
```

If step 6 times out, the parent says **"Could not confirm that the worker started"**, prints the session path, and exits 1. It never claims a window opened when it didn't (spec 0.5).

## 2. `agy.rs` — the single adapter

```rust
pub fn locate(cfg: &Config) -> Result<PathBuf, WorkError>
//  cfg.agy.executable is "agy"/empty → which::which("agy")
//  else absolute path → must exist and be a file. Never executed here.
//  Not found → MissingTool("agy") with: "Install Google Antigravity CLI and make sure `agy` is on PATH,
//  or run `work setup` to point at the agy executable."

pub fn command(exe: &Path, prompt: &str, cwd: &Path) -> std::process::Command
//  Command::new(exe).arg("--print").arg(prompt).current_dir(cwd)
```

Hard rules (unit-tested by inspecting `Command::get_args()`):
- argv is exactly `["--print", <prompt>]`. No other flags, ever. **Never** `--dangerously-skip-permissions`.
- No `shell=true` equivalent; no string concatenation of the prompt.
- Executable file name must be `agy`/`agy.exe`/`agy.cmd`/`agy.bat` — a configured path to something else is rejected (Agy-only, spec 0.2).

### Prompt size limits (prompt is a single argv element)

| OS | Hard limit | Our cap |
|---|---|---|
| Windows | whole command line ≤ 32 767 UTF-16 units | 30 000 units for the prompt |
| Linux | one argument ≤ 128 KiB (`MAX_ARG_STRLEN`) | 120 KiB |

Over the cap → clear error before anything is created: "Prompt is N KB; Agy's print mode receives it as one argument and the OS limit is …. Put large context in a file in the repo and reference it in the prompt."

### Windows `.cmd` shim caveat

If `agy` resolves to a `.cmd`/`.bat` file, Rust's std applies batch-file argument escaping and **returns an error for arguments it cannot pass safely** (e.g. some multi-line text). We surface that error verbatim with an explanation instead of falling back to a shell. Verification task: Phase 0 spike (R1 in 12).

## 3. `sessions.rs`

```text
<cache>/sessions/<id>/
  request.json   { id, created_at, origin: "agent"|"rebase", cwd, title, copy_output, agy_exe, prompt, post_check? }
  status.json    { state, worker_pid, agy_pid, exit_code, signal, started_at, ended_at,
                   copied, clipboard_note, output_path }
  stdout.log  stderr.log  combined.log
```

- **ID:** `YYYYMMDDTHHMMSSZ-<4 hex>` (UTC from `SystemTime`, ~15-line civil-date function; hex from nanos ^ pid). Created with `fs::create_dir` (fails if it exists → new suffix), so a session is **never overwritten**.
- **States:** `pending → running → completed | failed | interrupted`; also `launch_failed` (written by parent on handshake failure).
- `status.json` always written with `safety::atomic_write`.
- **Lazy reconciliation:** a session still `running` whose `worker_pid` is no longer alive is reported/treated as `interrupted` (covers a window closed with the X button).
- **Retention (`prune`)**, run by the parent before creating a new session: sort by ID (time-ordered), keep the newest `retain - 1` + the new one; delete only directories that (a) are direct children of `sessions/`, (b) are not symlinks, (c) are in a final state or reconciled as dead. Nothing outside the cache dir is ever deleted (spec 13.2).
- No env vars, tokens or credentials are written. The prompt and output are stored locally by design (spec 6.6).

## 4. `terminal.rs` — open exactly one window

```rust
pub enum Opened { Spawned }                        // window launch call succeeded
pub enum Unavailable { NoDisplay, NoTerminalFound(Vec<&'static str>), SpawnFailed(io::Error) }
pub fn open(exe: &Path, args: &[&str]) -> Result<Opened, Unavailable>
```

Only our own exe path + `__worker` + session ID are ever put on a terminal command line. **The prompt never is** (spec 6.5).

### Windows

- `Command::new(exe).args(["__worker", id]).creation_flags(CREATE_NEW_CONSOLE)`, stdio = `null`, not waited on.
- On Windows 11 with Windows Terminal set as the default terminal, Windows itself hosts the new console in WT — no `wt.exe` handling needed in v1.
- **Worker console I/O:** because stdio was nulled, the worker opens `CONOUT$` and `CONIN$` itself for all window I/O (avoids accidentally writing into the parent's console through inherited handles). Verify in Phase 0 spike (R3).
- Nothing touches registry, profiles, execution policy, PATH.

### Linux

Precondition: `WAYLAND_DISPLAY` or `DISPLAY` set; otherwise `NoDisplay` (e.g. SSH session).

Probe in this fixed order with `which` and use the first found:

| Terminal | argv |
|---|---|
| `gnome-terminal` | `gnome-terminal -- <exe> __worker <id>` |
| `konsole` | `konsole -e <exe> __worker <id>` |
| `xfce4-terminal` | `xfce4-terminal -x <exe> __worker <id>` |
| `kitty` | `kitty <exe> __worker <id>` |
| `alacritty` | `alacritty -e <exe> __worker <id>` |
| `xterm` | `xterm -e <exe> __worker <id>` |

- Spawned with stdio `null` and `process_group(0)` so closing the original terminal later doesn't SIGHUP the new window.
- Window title is set by the worker via OSC `\e]0;<title>\a`, so we don't depend on each emulator's (changing) title flags.
- `gnome-terminal` returns immediately (its server owns the window) — the handshake in §1 is what confirms the worker actually started.

### Mode handling (`runner.rs`)

| Mode | New terminal available | Unavailable |
|---|---|---|
| `new` (default) | open it | stop, explain the reason, suggest `--terminal current` or `work setup` |
| `auto` | open it | ask "Run Agy in this terminal instead? [y/N]"; non-interactive → stop |
| `current` | — | run the **same** `worker::run_session()` in-process |

Never a silent fallback (spec 6.5).

## 5. `worker.rs` — the internal child process

Single responsibility: *read a prepared session, run `agy --print`, stream + save output, update status, copy result.* Not a public workflow; hidden from help.

1. **Startup:** set title; on Windows open `CONOUT$`/`CONIN$`; on Windows put itself in a **Job Object** with `KILL_ON_JOB_CLOSE` (every descendant dies with the worker → no orphans).
2. **Validate** `request.json` (schema, cwd exists, agy_exe exists). Errors → `failed` + message, keep window open.
3. **Spawn Agy** via `agy::command()`:
   - stdout/stderr `piped`; stdin **inherited from the worker's console** so that if Agy asks for a permission in print mode the human can answer in that window. WORK CLI never answers for them (spec 0.2). If Agy refuses because it cannot ask, that refusal is reported as-is.
   - Linux: `pre_exec` → `prctl(PR_SET_PDEATHSIG, SIGTERM)` so Agy dies if the worker is killed.
4. **Tee:** two threads, 8 KiB chunk reads (not line reads → output appears immediately):
   - stdout → window + `stdout.log` + `combined.log`
   - stderr → window + `stderr.log` + `combined.log`
   - `combined.log` behind one `Mutex<File>`; logs flushed per chunk so partial output survives crashes.
5. **Signals:** `ctrlc` (feature `termination`) handler only sets `INTERRUPTED`. Ctrl+C already reaches Agy (same console / foreground process group). Worker keeps waiting; second Ctrl+C or 10 s grace → `child.kill()`. SIGHUP/SIGTERM (window closed) → kill child, write `interrupted`, exit.
6. **Finish:** exit code 0 → `completed`; non-zero → `failed`; interrupted flag or killed by signal → `interrupted`. **Status comes only from the exit code**, never from Agy's wording (spec 6.6).
7. **Clipboard** (only if `completed` and `copy_output`): text = `strip_ansi_escapes(stdout.log)` with trailing whitespace trimmed. stderr and metadata are never copied.
8. **Report** in the window:
   ```text
   ✓ Agy finished (exit 0)
   ✓ Response copied to clipboard
   Output: ~/.cache/work-cli/sessions/20261203T203015Z-1f3a/stdout.log
   Press Enter to close this window.
   ```
   or `✗ Agy failed (exit 2) — partial output saved: <path>`; clipboard untouched.
9. In `current` mode steps 1 (title/job) still apply; step 8 does not wait for Enter.

## 6. `clipboard.rs`

```rust
pub enum CopyResult { Copied, CopiedWhileOpen, Unavailable(String) }
pub fn copy(text: &str) -> CopyResult
```

| Platform | Strategy | Message |
|---|---|---|
| Windows | `arboard::Clipboard::set_text` | `✓ Response copied to clipboard` |
| Linux, Wayland + `wl-copy` | pipe text to `wl-copy` (stdio otherwise null) | `✓ Response copied` |
| Linux, X11 + `xclip` | pipe to `xclip -selection clipboard -in` (stdout/stderr null, else it blocks) | `✓ Response copied` |
| Linux, X11 + `xsel` | pipe to `xsel --clipboard --input` | `✓ Response copied` |
| Linux, none of the above | `arboard` and keep the handle alive until the window closes | `✓ Copied — available until this window closes (install wl-clipboard or xclip to keep it after)` |
| Anything fails | — | `! Not copied: <reason>. Output saved at <path>` |

Why helpers first on Linux: X11/Wayland clipboards are owned by a live process; when the owner exits, the content disappears. `wl-copy`/`xclip`/`xsel` keep serving it (this is also how pyperclip works). These are the user's existing tools, not a WORK CLI daemon. Never a false "Copied" (spec 6.7).

## 7. Things the runner must never do

Raw mode · alternate screen · keystroke injection · clipboard paste into Agy · fixed sleeps to "wait for Agy" · more than one window per command · an arbitrary kill timeout on a healthy Agy run · any other AI executable · storing credentials.

## 8. Tests to write

Pure: argv builder (exactly `--print`, prompt as one element, no forbidden flag), prompt size caps, session ID format/ordering, retention selection, state mapping from exit codes, ANSI stripping, terminal argv table, Agy filename allow-list.
Integration with a **fake `agy`** (tiny test binary that echoes args / exits with chosen code / sleeps) in `current` mode: completed, failed with partial output, interrupted, large output, unicode output. Real-terminal and real-Agy checks are manual (see 10).
