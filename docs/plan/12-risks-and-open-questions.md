# 12 — Risks and Open Questions

## Risks

| ID | Risk | Impact | Mitigation in plan | Verify in |
|---|---|---|---|---|
| R1 | `agy` on Windows is a `.cmd`/`.bat` shim; Rust refuses some multi-line/special-char args to batch files | `work agent` fails for some prompts on Windows | Surface the exact error, never fall back to a shell; if the shim is common, add a documented way to point `work setup` at the real `agy.exe` | Spike 0.2 |
| R2 | `agy --print` asks for tool permissions and can't get them (stdin not a TTY / stdout piped) | Agy refuses or hangs | Worker stdin inherited from its own console so a human can answer; refusals reported as-is; never `--dangerously-skip-permissions` | Spike 0.1 |
| R3 | `CREATE_NEW_CONSOLE` + inherited/null handles behave differently under Windows Terminal default-terminal handoff | Output appears in the wrong window or nowhere | Worker opens `CONOUT$`/`CONIN$` explicitly | Spike 0.3 |
| R4 | Agy block-buffers stdout when piped | Output appears in bursts, not live | Acceptable for v1 (content and capture are correct); note in README | Spike 0.1 |
| R5 | Linux terminal emulators differ in argv/return behaviour; new defaults (e.g. GNOME Console `kgx`, Ptyxis) not in the list | No window opens on some distros | Handshake detects it honestly; `auto`/`current` fallback; add emulators only after verifying their documented exec flags | Spike 0.4, user reports |
| R6 | Git LFS repos: local-reuse clone may need network/LFS store | Local copy fails or lacks LFS files | Automatic retry as network clone; `--no-reuse` | Phase 4 manual |
| R7 | Prompt exceeds OS argv limits | Launch fails | Pre-checked caps with actionable message (05 §2) | Unit tests |
| R8 | Repo pre-commit hooks run checks during `work ship` | Feels like "ship ran tests" | Documented: hooks are the repo's config; WORK CLI never adds `--no-verify` silently (Q8) | — |
| R9 | Prompt-only enforcement of no-comments / no-tests in rebase | Agy could ignore it | Honest README section; WORK CLI never calls write APIs (08 §7) | — |
| R10 | Linux clipboard without helpers dies with the window | User loses copied text | Prefer `wl-copy`/`xclip`/`xsel`; honest "available until this window closes" message | Manual |
| R11 | Windows MSVC linker missing for source install | Install fails | Installer explains; prebuilt binary path (09) | Phase 6 |

## Open questions for the owner

| ID | Question | Plan's default if unanswered |
|---|---|---|
| Q1 | Rust OK, or prefer Go (faster compiles, slightly bigger/slower binary)? | Rust |
| Q2 | Keep local-reuse cloning on by default (D7)? | On, `--no-reuse` to disable |
| Q3 | Publish prebuilt binaries via a tag-triggered GitHub Action (Phase 8)? | Planned, not created until you say go |
| Q4 | Command name stays `work` while the repo/package is `git-gud`? | Yes |
| Q5 | Keep the spec's no-execution rule for the implementing agent, or let it run `cargo check`/`cargo test` per phase? | Keep the rule; owner runs verification |
| Q6 | Base branch: should a globally configured `base_branch` beat a repo's own `origin/HEAD`? | Config wins only if the branch exists in that repo (03 §4) |
| Q7 | `work ship` in a repo with no commits yet: support creating the first commit? | Stop with guidance (v1) |
| Q8 | Add `ship --no-verify` for skipping repo hooks? | Not in v1 |
| Q9 | Support macOS later? | Out of scope (spec: Windows + Linux); design avoids blocking it |
| Q10 | Allow `http://` (non-TLS) clone URLs for internal servers? | Rejected |

## Phase 0 spike results

_To be filled in after Phase 0._
