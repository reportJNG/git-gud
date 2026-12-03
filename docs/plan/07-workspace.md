# 07 — `work workspace` (Create Branch Workspaces)

> **Responsibility:** create named workspaces and clone the selected branches into each one.
> **Module:** `src/commands/workspace.rs` (dialogue + execution) · `services/workspace_plan.rs` (pure: parsing, naming, validation, plan) · `services/git.rs` (clone)

## 1. Flow

```text
WORK / WORKSPACE

? Parent directory [~/workspaces]:
? How many workspace directories? 2
? Workspace 1 name: fantasy-api
? Workspace 2 name: fantasy-api-testing
? How many branches should be cloned into each workspace? 2
? Branch URL 1: https://github.com/OWNER/fantasy-api/tree/fdz-120-player-fix
? Branch URL 2: git@github.com:OWNER/fantasy-api.git
? Branch name for git@github.com:OWNER/fantasy-api.git: feature/fdz-121-tests

Destinations:
  fantasy-api--fdz-120-player-fix
  fantasy-api--feature-fdz-121-tests
? Edit any destination name? (y/N)

Plan:
  Parent:  /home/me/workspaces            (exists)
  Create:  /home/me/workspaces/fantasy-api
  Create:  /home/me/workspaces/fantasy-api-testing

  Clone into each workspace:
    fdz-120-player-fix        https://github.com/OWNER/fantasy-api.git → fantasy-api--fdz-120-player-fix
    feature/fdz-121-tests     git@github.com:OWNER/fantasy-api.git     → fantasy-api--feature-fdz-121-tests

  Total clones: 4  (2 from network, 2 local copies — use --no-reuse to clone all from network)
? Continue? (y/N)

✓ Created 2 workspace directories
✓ fdz-120-player-fix      → fantasy-api/fantasy-api--fdz-120-player-fix        (network)
✓ feature/fdz-121-tests   → fantasy-api/fantasy-api--feature-fdz-121-tests     (network)
✓ fdz-120-player-fix      → fantasy-api-testing/fantasy-api--fdz-120-player-fix (local copy)
✓ feature/fdz-121-tests   → fantasy-api-testing/fantasy-api--feature-fdz-121-tests (local copy)

Workspace creation completed.
```

Counts are bounded `1..=50` each; if total clones > 25 the plan shows an extra "This is a large plan" line (still one confirmation).

## 2. URL parsing (`parse_source(&str) -> Source`, pure)

```rust
pub struct Source { pub clone_url: String, pub branch: Option<String>, pub repo_name: String }
```

| Input | clone_url | branch |
|---|---|---|
| `https://github.com/O/R/tree/feat/x?tab=1#readme` | `https://github.com/O/R.git` | `feat/x` (everything after `/tree/`, query + fragment removed, percent-decoded, slashes kept) |
| `https://github.com/O/R` or `.../R/` | `https://github.com/O/R.git` | ask |
| `https://github.com/O/R.git` | same | ask |
| `git@github.com:O/R.git` (scp-like SSH) | same | ask |
| `ssh://git@host/O/R.git` | same | ask |
| `https://gitlab.example.com/g/R.git` (other providers) | same | ask — no provider-specific guessing (spec 7) |
| `https://github.com/O/R/pull/12`, `/blob/...`, `/commit/...` | — | reject: "use a /tree/<branch> URL or a clone URL" |
| `file://`, `ext::...`, `fd::`, local paths, anything else | — | reject |

- Only `https://`, `ssh://` and scp-like `user@host:path` are accepted. This allow-list also blocks git's dangerous `ext::` transport.
- `www.github.com` is normalised to `github.com`. `http://` is rejected (credentials over plaintext).
- Asked/parsed branch names must pass `git check-ref-format --branch`.
- `repo_name` = last path segment without `.git`.

## 3. Names and validation (pure)

**Workspace names and destination folder names** must be a single portable path segment, validated identically on every OS (workspaces get synced/shared across machines):

- non-empty, ≤ 255 bytes, not `.` or `..`
- none of `/ \ : * ? " < > |`, no control characters (incl. NUL)
- no trailing `.` or space; not absolute
- not a Windows reserved device name, case-insensitive, with or without extension: `CON PRN AUX NUL COM1-9 LPT1-9`

**Generated destination:** `<repo_name>--<branch>` with `/` → `-`, any disallowed char → `-`, runs of `-` collapsed (except the `--` separator), trailing `.`/space trimmed; then validated with the rules above. The user may edit any generated name (spec 7.8).

**Parent directory:** expand a leading `~` (`~`, `~/`, `~\`) using the home dir, make absolute against the current dir, normalise `.`/`..` lexically (it may not exist yet). Must not be an existing file.

## 4. Preflight — all before any directory or network operation

1. Duplicate workspace names (case-insensitive — Windows/macOS file systems) → re-ask.
2. Duplicate `(clone_url, branch)` pairs → re-ask. Duplicate destination names → re-ask that name.
3. For every workspace path and every destination path:
   - does not exist → OK
   - exists as a **file** → error
   - existing **workspace directory** → ask: "use it?" (only missing clone folders are added; nothing inside is touched). No = abort; nothing was created or cloned.
   - existing **destination** → ask: "skip this clone?" (it is never overwritten or deleted). No = abort.
4. Recompute totals after skips; if zero clones remain → nothing to do, exit 0.
5. Only now show the plan and the single confirmation.

## 5. Execution

1. `create_dir_all(parent)`, then `create_dir(workspace)` for each new workspace (`create_dir` fails if something appeared since preflight — reported, not overwritten).
2. Clones run **sequentially** (credential prompts and progress output stay readable). Network clones inherit stdin/stderr so Git's own progress and credential/SSH prompts work as the user expects; WORK CLI never asks for, stores or prints credentials.
3. Each result is printed as it happens with its exact destination.
4. A failed clone does **not** stop the others and is **never** rolled back; Git itself removes the directory of a clone it failed to create. Summary at the end lists failures. Exit 4 if any failed.

## 6. Speed: local-reuse cloning (deviation D7 — owner-approved default, 2026-12-03)

Naïve plan: W workspaces × B branches network clones. Ours: **B network clones**.

```text
for each branch b:
  first workspace  : git clone --branch b --single-branch -- <url> <ws1/dest>          (network)
  other workspaces : git clone --quiet --branch b --single-branch -- <ws1/dest> <wsN/dest>  (local, hard-links objects)
                     git -C <wsN/dest> remote set-url origin <url>
```

Result is identical to a direct clone for the user: same branch, same commit, `origin` = the real URL, upstream `origin/b`, independent repo (no `--shared`/alternates, so deleting `ws1` never breaks `wsN`). Objects are hard-linked where the file system allows (same volume) — near-instant and almost no extra disk; Git copies when it can't link.

Resilience: if the network clone for `b` failed in ws1, the next workspace tries a network clone instead. If a local clone fails (e.g. Git LFS repos whose smudge step needs the network — R6), that destination automatically retries as a normal network clone and the line says so.

`--no-reuse` = exactly the spec's command for every destination.

## 7. Never

Overwrite or delete an existing path · `git clean`/`reset` · shallow clone by default · run project commands after cloning · guess unsupported provider URL shapes.

## 8. Tests to write

Pure: the URL table above (incl. branches with `/`, `%2F`, unicode, trailing slashes, query/fragment), every name rule (reserved names with extensions, trailing dot), destination generation, duplicate detection, totals with skips, `~` expansion.
Integration (calls the plan-execution function directly with a hand-built `Plan`, so the URL allow-list stays strict and no test-only escape hatch ships): local bare repo as the "remote" with two branches → 2×2 plan with reuse and with `--no-reuse`; verify `origin` URL and upstream in local copies; pre-existing destination → skip path; failing branch → partial result exit 4.
