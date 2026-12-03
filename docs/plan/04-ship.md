# 04 — `work ship` (Ship Git Changes)

> **Responsibility:** safely commit the current repository changes and push the working branch. Nothing else.
> **Module:** `src/commands/ship.rs` · **Uses:** `services::git`, `ui`, `config`

> **Implemented in `src/commands/ship.rs`; the step order in §6 is authoritative.** The flow diagram and some details in §1–§5 come from the first design (for example the order "branch → stage → commit") and were superseded by ADR-002 F11: stage first, show what is staged, ask for the message, one confirmation, then branch/commit/push.

Minimum Git: **2.25** (`switch`, `--pathspec-from-file`, porcelain v2).

## 1. Flow

```text
 ┌─ PREFLIGHT (read-only, ≤ 3 git spawns) ─────────────────────────────┐
 │ 1 rev-parse --show-toplevel --absolute-git-dir  → root, gitdir      │
 │ 2 status --porcelain=v2 --branch -z --untracked-files=all           │
 │      → head, oid, upstream, ahead/behind, entries                   │
 │ 3 remote                                                             │
 │ + filesystem checks in gitdir: MERGE_HEAD, rebase-merge/,           │
 │   rebase-apply/, CHERRY_PICK_HEAD, REVERT_HEAD                       │
 └──────────────────────────────────────────────────────────────────────┘
            │ stop conditions (exit 3): not a repo · detached HEAD · unborn
            │ branch · operation in progress · unmerged entries · no remote
            │ · no changes (hint if ahead>0: "N unpushed commits")
            ▼
 ┌─ COLLECT INPUTS ────────────────────────────────────────────────────┐
 │ show changes (already-staged ones marked)                           │
 │ base = detect_base()                                                │
 │ if head == base → ask/validate NEW branch name                      │
 │ ask commit message (non-empty)                                      │
 └──────────────────────────────────────────────────────────────────────┘
            ▼
 ┌─ ONE CONFIRMATION showing the full plan ────────────────────────────┐
            ▼
 ┌─ EXECUTE (stop at first failure; report exactly what happened) ─────┐
 │ a switch -c <new>                       (only if needed)            │
 │ b add -A of the previewed paths                                     │
 │ c verify staged set                                                 │
 │ d commit --cleanup=whitespace -F -      (message via stdin)         │
 │ e push                                                              │
 │ f verify remote-tracking ref == HEAD                                │
 └──────────────────────────────────────────────────────────────────────┘
```

## 2. Step details

### Preflight

- Parse porcelain v2 with a pure function `parse_status_v2(&[u8]) -> Status` (unit-tested with fixture bytes):
  - `# branch.head (detached)` → `DetachedHead`.
  - `# branch.oid (initial)` → unborn branch → stop: "make the first commit manually" (open question Q7).
  - Entry kinds `1` (ordinary), `2` (rename/copy, NUL-separated orig path), `u` (unmerged → stop), `?` (untracked).
  - Staged = `X != '.'`; unstaged = `Y != '.'`.
- Remote: `config.git.default_remote` if it exists in `git remote`, else the only remote if there is exactly one, else stop and list remotes.

### Base branch detection (`git::detect_base`)

1. Configured `git.base_branch` (if set **and** it exists as `refs/heads/<b>` or `refs/remotes/<remote>/<b>`).
2. `git symbolic-ref --quiet --short refs/remotes/<remote>/HEAD` → strip `<remote>/`.
3. First of `main`, `master` that exists locally or on the remote-tracking side.
4. None found → stop: "cannot determine base branch; run `work setup` or pass `--base`" (ship also accepts the setup value).

### New branch name (only when `head == base`)

- Pre-reject: empty, starts with `-`, contains `@{`, whitespace-only.
- `git check-ref-format --branch <name>` must succeed.
- Local conflict: `git show-ref --verify --quiet refs/heads/<name>` → exists → re-ask (interactive) / fail (flag).
- Remote conflict: `git ls-remote --exit-code --heads <remote> refs/heads/<name>`; exit 2 = free; exit 0 = exists → re-ask; other exit (network/auth) → stop with git's stderr (push would fail anyway).
- Never switch to or reuse an existing branch.

### Commit message

- Asked before the confirmation (matches the spec's UX sample). `-m` pre-answers.
- Non-empty after trimming. Stored exactly.
- Committed with `git commit --cleanup=whitespace -F -` and the message on stdin.
  **Why:** the default cleanup mode (`strip`) deletes lines starting with `#`, which would silently eat a message like `#123 fix login`. `whitespace` only trims leading/trailing blank lines and trailing spaces.
- Commit hooks run normally (no `--no-verify`); their output is shown live (stdio inherited). Documented: a repo's own pre-commit hook may run checks — that is the repo's config, not WORK CLI's (spec 5 "don't run tests" refers to WORK CLI itself; see Q8).

### Plan + confirmation

```text
Plan:
  1. Create branch fdz-120-fix-player-data (from main)
  2. Stage 3 paths (2 modified, 1 added)
  3. Commit: "Fix player data synchronization"
  4. Push to origin and set upstream
? Continue? (y/N)
```

`--yes` skips this prompt only. Default answer is **No**.

### Staging exactly what was previewed

```text
git --literal-pathspecs add -A --pathspec-from-file=- --pathspec-file-nul
stdin: <every previewed path, NUL-separated; both sides of renames>
```

- `-A` includes deletions (spec 5.10); `.gitignore` is respected (ignored files were never in the preview).
- `--literal-pathspecs` stops paths like `*.ts` or `:(glob)` from being interpreted as patterns.
- Files that appear **after** the preview are not swept in.

### Verify staged set

`git diff --cached --name-only --no-renames -z` → set S. Expected set E = previewed paths (+ rename origins).
- `S == E` → continue.
- Otherwise → show the difference and ask again ("Include anyway?"). On No: stop, state that the index now contains staged changes and nothing was committed. **Never auto-unstage/reset** (spec 5 safety).

### Push

| Situation | Command |
|---|---|
| No upstream | `git push --set-upstream <remote> <branch>` |
| Upstream is exactly `<remote>/<branch>` | `git push <remote> <branch>` |
| Upstream points elsewhere (e.g. `origin/main` because the branch was created from it) | `git push --set-upstream <remote> <branch>` + note "upstream changed from origin/main" |

Why the third row: a plain `git push` with `push.default=upstream` would push a feature branch **into main**. We always name the destination explicitly.

Never `--force` / `--force-with-lease`. If the target branch is the base branch for any reason → refuse (defence in depth).

### Verify

`git rev-parse HEAD <remote>/<branch>` — both SHAs equal → `Done: origin/<branch> (abc1234)`.

## 3. Failure matrix

| Failure | Behaviour | Exit |
|---|---|---|
| Cancel at any prompt | Nothing changed; say so | 130 |
| `switch -c` fails | Stop; nothing staged | 1 |
| `add` fails | Stop; report git stderr | 1 |
| Commit fails (e.g. hook rejected) | Stop; changes remain staged; do not push | 1 |
| Push fails | "Commit abc1234 exists locally on <branch> but was **not pushed**: <reason>. Retry: `git push -u origin <branch>`" | 4 |
| Verify mismatch | Warn with both SHAs | 4 |

## 4. Never

stash · reset · clean · amend · squash · rebase · `--force` · push to base · empty commit · run project commands.

## 5. Tests to write (see 10)

Pure: porcelain v2 parser (all entry kinds, renames, unicode paths, `(initial)`, `(detached)`), push-command selection table, branch-name pre-checks.
Integration (temp repo + bare remote): base→new branch happy path; feature branch with upstream; upstream pointing at base; `#`-prefixed message preserved; no-changes stop; detached stop; push failure leaves commit.

## 6. Final step order (ADR-002 F11, supersedes the flow diagram's order)

1. Preflight and show the changes (status preview).
2. If on the base branch: ask for a feature branch name; validate with `git check-ref-format --branch`, local conflict, and best-effort remote conflict (`ls-remote`, `GIT_TERMINAL_PROMPT=0`; if it cannot be checked, warn and continue — the push will report the truth). **Not created yet.**
3. **Stage** exactly the previewed paths (`add -A --pathspec-from-file`, literal pathspecs).
4. **Show the staged result:** `diff --cached --name-status` plus `--stat`, warnings for paths that look like secrets or generated files (`.env*`, `*.pem`, `*.key`, `id_rsa*`, `credentials*`, `node_modules/`, `target/`, `dist/`, `*.log`), offer the full `git diff --cached`. If the staged set contains paths that were not previewed, ask again.
5. Ask for the commit message (`-m` pre-answers).
6. **One confirmation** showing the whole plan. Cancel → "Nothing was committed. N paths remain staged (undo: `git restore --staged .`)."
7. Create the branch if needed, commit (`--cleanup=whitespace -F -`, hooks run, never `--no-verify`), push (explicit remote and branch; `--set-upstream` unless the upstream is already exactly `<remote>/<branch>`), then verify that `HEAD` equals `<remote>/<branch>`.

Extra preflight (ADR-002): `git var GIT_AUTHOR_IDENT` must succeed (missing identity → explain `git config user.name/user.email`); an unborn branch (no commits) stops with an explanation; ambiguous base (both `main` and `master`, no remote HEAD) stops instead of guessing.
