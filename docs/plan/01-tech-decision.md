> **Historical.** Parts of this document describe the Agy integration, which was removed. Where it differs from the code, [ADR-003 (18-claude-tui-upgrade.md)](18-claude-tui-upgrade.md) and [docs/ARCHITECTURE.md](../ARCHITECTURE.md) govern.

# 01 — Technology Decision (ADR-001)

**Decision:** Implement WORK CLI in **Rust** (stable toolchain, edition 2021), shipped as one native binary named `work` (`work.exe` on Windows).

**Status:** Accepted — approved by the owner on 2026-12-03.

---

## 1. Requirement driving the decision

> "fast, super fast — Python could be slow — something like Python but compiled."

A CLI like this spends its life doing three things: **start**, **spawn `git`/`agy`**, **print**. The only part *we* control is startup and how many child processes we spawn. So the language must give near-zero startup, and the design must minimise `git` calls (see §5).

## 2. Options compared

| Criterion | Python (spec) | Go | **Rust** | Zig / C |
|---|---|---|---|---|
| Cold start of `work --help` | 150–400 ms (Typer+Rich import) | 2–5 ms | **1–3 ms** | ~1 ms |
| User needs runtime installed | Python 3.11 + pipx | No | **No** | No |
| Deliverable | venv + scripts | 1 binary | **1 binary** | 1 binary |
| Binary size (stripped) | n/a | 5–8 MB | **1.5–3 MB** | <1 MB |
| Safe arg arrays / no shell | Yes | Yes | **Yes, plus Windows batch-arg protection in std** | Manual |
| Mature crates for prompts, clipboard, dirs | Yes | Mostly (Linux clipboard needs xclip anyway) | **Yes** | No |
| Windows console / Job Object APIs | ctypes | x/sys/windows | **windows-sys** | Manual |
| Compile time (dev loop) | none | ~1 s | 1–3 s incremental, ~45 s cold release | fast |
| Memory/path/string bugs | Low | Low | **Lowest (type system)** | High |

**Why Rust over Go:** both are "instant" for this workload. Rust wins on smaller binary, stronger guarantees around path/argument handling (the spec is mostly *safety rules*), and `std::process::Command` already refuses unsafe arguments to `.bat`/`.cmd` targets on Windows (post CVE-2024-24576), which matters because `agy` may be a shim. Go remains the fallback if Rust compile times ever become a real pain — the architecture in this plan ports 1:1.

**Why not Zig/C:** no ecosystem for interactive prompts, clipboard, platform dirs; hand-rolled string/path handling is exactly where safety bugs live.

## 3. Crate selection (runtime)

> **Final list is in 15 §2.** Dropped since this table was written: `dialoguer`, `console`, `strip-ansi-escapes`, `windows-sys`, `arboard` on Linux, serde_json `preserve_order`.

Rule from the spec, kept: *do not add a library to wrap a few lines of std.* Target: **≤ 12 direct runtime dependencies.**

| Spec (Python) | Rust replacement | Why |
|---|---|---|
| `typer` | `clap` v4 (`derive`) | Subcommands, `--help`, `--version`, hidden subcommand for the worker. |
| `rich` | `console` (styling) + `dialoguer` (Input / Confirm / Select) | Small, no TUI takeover, line-based prompts, works in PowerShell/cmd. |
| `platformdirs` | `directories` (`ProjectDirs`) | Correct config/cache/data dirs on Windows + Linux. |
| `pyperclip` | `arboard` (+ `wl-copy`/`xclip`/`xsel` on Linux, see 05) | Native clipboard on Windows; X11/Wayland on Linux. |
| `json` | `serde` + `serde_json` (feature `preserve_order`) | Config, session files, stream-json events, and editing Agy settings without reordering the user's keys. |
| `shutil.which` | `which` | Honors `PATHEXT` on Windows. |
| — | `strip-ansi-escapes` | Removes any escape sequences from the copied response (spec 6.7). |
| — | `ctrlc` (feature `termination`) | Clean Ctrl+C / SIGTERM / SIGHUP handling in the worker. |
| — | `thiserror` | Typed, user-readable errors. |
| — | `percent-encoding` | Decode `%2F` etc. in GitHub branch URLs. |
| — | `windows-sys` (Windows only) | `CREATE_NEW_CONSOLE`, Job Object kill-on-close. |
| — | `libc` (Linux only) | `prctl(PR_SET_PDEATHSIG)` so `agy` never outlives the worker. |

**Explicitly not used:** `git2`/`gix` (we shell out to the user's `git` so credential helpers, SSH keys, hooks and config just work — spec §2), `tokio`/async (threads are enough), `ratatui`/`crossterm` raw mode (spec 0.5), `reqwest` (no network of our own), `chrono` (session IDs use `SystemTime`), any AI SDK.

Dev-only: `tempfile` (temp git repos in tests), `assert_cmd` (binary-level tests).

## 4. Build profile

```toml
[profile.release]
opt-level = 3
lto = "fat"
codegen-units = 1
panic = "abort"
strip = true
```

## 5. Performance budget (acceptance targets)

| Operation | Budget (excluding network / Agy time) | How |
|---|---|---|
| `work --help`, `work --version` | < 10 ms | Native binary, no config read for help. |
| `work ship` preflight | ≤ 3 `git` spawns | `git rev-parse --show-toplevel --absolute-git-dir` + `git status --porcelain=v2 --branch -z` (branch, upstream, ahead/behind **and** changes in one call) + `git remote`. |
| `work agent` until terminal opens | < 50 ms | Write `request.json`, spawn terminal, wait for worker handshake (low-frequency poll, ≤ 3 s cap). |
| `work workspace` with W workspaces × B branches | B network clones, not W×B | Local-reuse cloning (07 §6). |
| Config load | 1 file read, lazy | Only commands that need config read it. |

## 6. Deviations from the spec (all deliberate, all reversible)

| ID | Spec says | Plan does | Why |
|---|---|---|---|
| D1 | Python 3.11+ | Rust | Owner's speed requirement. |
| D2 | typer / rich / platformdirs / pyperclip | clap / console+dialoguer / directories / arboard | Direct equivalents. |
| D3 | Install with pipx | `cargo install --path . --locked` from a checkout, or a prebuilt binary from GitHub Releases | No Python on the user's machine. |
| D4 | `python -m workcli.scripts.<x>` standalone | Each feature module exposes `pub fn main(args) -> ExitCode`; dev runs `cargo run -- <x>`; both routes call the **same** function | Rust has no `-m`; "one implementation, two entry routes" is preserved. |
| D5 | `worker.py` child process | Hidden subcommand `work __worker <session-id>` of the same binary | No second executable to install or keep in sync. |
| D6 | `prompts/rebase.md` packaged resource | Same file, embedded with `include_str!` at compile time | Can never go missing after install. |
| D7 | `git clone --branch b --single-branch <url>` for every destination | Clone each branch once from the network, then clone the other workspaces from that local copy and reset `origin` to the real URL. `--no-reuse` restores literal spec behaviour | W×B → B network clones; local clones hard-link objects (near-instant, little disk). |
| D8 | Distribution name unspecified | Crate/package `git-gud`, binary `work` | Matches the GitHub repo. |
| D9 | Clipboard via pyperclip | On Linux prefer `wl-copy` / `xclip` / `xsel` when present | X11/Wayland clipboard content disappears when the owning process exits; these tools keep serving it. |
| D10 | `agy --print "<prompt>"` | `agy --input-format stream-json --output-format stream-json --disable-slash-commands --add-dir <cwd>`, with the prompt sent as one JSON event on stdin | Owner-approved 2026-12-03. Documented Agy headless mode with no argv size limits, no Windows `.cmd` quoting risk, a structured result and status, and live events (13 §2). |
| D11 | Prompt-only no-comments rule | **Superseded by ADR-002 (15 F3–F5):** no Agy rule sets and no editing of Agy settings. A fixed `GLOBAL_PRE_PROMPT` is prepended to every task; WORK itself never calls a GitHub write API and verifies Git state itself. | Owner brief of the autonomous implementation: respect the user's Agy configuration. |
| D12 | No CI | Tag-triggered GitHub Actions workflow builds Windows and Linux binaries into a **draft** release (never published by CI) | Owner-approved (09 §5). |

Status of open choices: **Rust approved** (2026-12-03). **Local-reuse cloning (D7) approved as the default**; `--no-reuse` stays.

Everything not listed here follows the spec exactly.
