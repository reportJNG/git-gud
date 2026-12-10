> **Historical.** Parts of this document describe the Agy integration, which was removed. Where it differs from the code, [ADR-003 (18-claude-tui-upgrade.md)](18-claude-tui-upgrade.md) and [docs/ARCHITECTURE.md](../ARCHITECTURE.md) govern.

# 08 — `work rebase` (Rebase and Update PR)

> **Rewritten 2026-12-03 per ADR-002 (15).** No Agy rule sets, no `--mode` pin. `rebase` and `agent` run the **same** runner with the **same** argv; only the task text and the post-check differ.
> **Module:** `src/commands/rebase.rs` · **Prompt:** `src/prompts/rebase.md` (embedded) · **Uses:** `services::git`, `services::github`, `services::agy_runner`, `ui`.

## 1. Flow

```text
WORK / REBASE

Repository:  C:\code\fantasy-api
Branch:      fdz-120-fix-player-data  (HEAD 9f8e7d6)
Push target: origin/fdz-120-fix-player-data  (at 41c2d3e)
Base:        origin/main            (from PR #482)
PR:          https://github.com/OWNER/fantasy-api/pull/482 (open)

Agy will fetch, rebase onto origin/main, resolve conflicts and push with
--force-with-lease pinned to 41c2d3e. It is told not to run tests/builds and
not to post any PR comment or review.
Agy uses YOUR Agy permissions: if git commands are not allowed there, Agy will
be refused and WORK will report the run as incomplete.

? Launch Agy? (y/N)
✓ Agy started in a new window (session 20261203T210501Z-7c2e)
```

## 2. Preflight (read-only except `git fetch`; any stop = exit 3)

| Check | How | On failure |
|---|---|---|
| Inside a repo | `rev-parse --show-toplevel --absolute-git-dir` | stop |
| Branch, upstream, tree | `status --porcelain=v2 --branch -z` | — |
| Detached HEAD | `branch.head (detached)` | stop |
| Operation in progress | `MERGE_HEAD`, `rebase-merge/`, `rebase-apply/`, `CHERRY_PICK_HEAD`, `REVERT_HEAD` | stop |
| Uncommitted work | any staged/unstaged/unmerged entry | stop: "commit or stash it yourself; WORK never stashes or discards" |
| Untracked files | `?` entries | warning + first 10 listed, shown in the confirmation |
| Upstream | `branch.<b>.remote` + `branch.<b>.merge` | none → stop: "push the branch first (`work ship`)" |
| Fetch | `git fetch <push_remote>` (+ base remote if different), inherited stdio | failure → stop with git's output |
| PR + base | §3 | unresolved/ambiguous → stop |
| On the base branch | `branch == base` | stop |
| Base ref exists after fetch | `refs/remotes/<base_remote>/<base>` | stop |

## 3. Base / PR discovery (read-only)

1. `gh pr view --json number,url,state,baseRefName,headRefName,isCrossRepository` in the repo root, `GH_PROMPT_DISABLED=1`, stdin null, 15 s cap. This is the **only** `gh` invocation in the codebase (constant + unit test over the argv).
   - `state != OPEN` → stop. `headRefName` ≠ the upstream branch name → stop (mismatch = not confident).
   - Base remote: the push remote; for `isCrossRepository` PRs the remote named `upstream` if it exists, else `--base-remote`, else stop.
2. No `gh` / not authenticated / no PR for this branch: `--base <branch>` if given, else the configured/detected base (`git::detect_base`, which refuses to guess when ambiguous). A base that is **not** PR-confirmed forces the confirmation prompt even with `--yes`.

WORK has **no** code path that writes to GitHub.

## 4. Prompt

`rebase.md` placeholders: `{{REPO_PATH}} {{BRANCH}} {{HEAD_SHA}} {{PUSH_REMOTE}} {{UPSTREAM_BRANCH}} {{UPSTREAM_SHA}} {{BASE_REMOTE}} {{BASE_BRANCH}} {{PR_URL}}`. Filled in a single pass (values are never re-scanned). A unit test asserts no `{{` remains after filling and that the prohibitions are present. The result is the **task**; the runner prepends `GLOBAL_PRE_PROMPT` (05 §2).

The template asks Agy to: confirm the facts; verify a clean tree; fetch; rebase onto `<base_remote>/<base>`; resolve conflicts by reading both sides (never wholesale ours/theirs); read-review the diff for conflict markers and unrelated changes; `git rebase --abort` and stop if it cannot finish safely; push with `git push --force-with-lease=<UPSTREAM_BRANCH>:<UPSTREAM_SHA> <PUSH_REMOTE> <BRANCH>:<UPSTREAM_BRANCH>` only if history was rewritten (plain `--force`/`-f` never); verify with read-only Git; not use `gh`/GitHub APIs; not post anything; if an action is refused, stop and report it instead of working around it.

## 5. Post-run check (worker, read-only Git — do not trust Agy's wording)

`rebase_report(root, expect)` after Agy exits:

```text
git rev-parse --abbrev-ref HEAD                  → still on the expected branch?
operation_in_progress(git_dir)                   → rebase/merge still in progress?
git status --porcelain=v2 --branch -z            → tracked changes / unmerged paths?
git merge-base --is-ancestor <base_ref> HEAD     → actually on top of the base?
git fetch --quiet <push_remote> <upstream_branch> (GIT_TERMINAL_PROMPT=0, best effort)
git rev-parse HEAD <push_remote>/<upstream_branch>  → pushed? (equal)
```

```text
Agy:                   exit 0, result SUCCESS, 0 refused actions
Branch:                fdz-120-fix-player-data   HEAD 1a2b3c4 (was 9f8e7d6)
Rebase in progress:    no
Working tree:          clean
On top of origin/main: yes
Pushed:                yes (origin/fdz-120-fix-player-data == HEAD)
```

Any problem when Agy said SUCCESS → `failed: Agy reported success but the repository state does not support it (<problems>)`. Agy failure/refusals/interruption → never "rebase completed". If the best-effort fetch failed, the push check uses the existing remote-tracking ref and says so.

## 6. Enforcement layers — honest summary (goes into the README)

| Layer | What it does | Strength |
|---|---|---|
| WORK code | No GitHub write API anywhere; only `gh pr view --json …` | Hard |
| `GLOBAL_PRE_PROMPT` + `rebase.md` | Tells Agy: no tests/builds, no PR comments/reviews, no destructive git, no `gh` | Instruction only |
| The user's own Agy permissions | Whatever they configured (WORK neither reads nor edits it) | Agy's permission system |
| Post-run Git check | Verifies the real result | Hard (our code) |

A prompt cannot make Agy obey. For a hard guarantee that nothing is posted to a PR, run Agy with a GitHub identity/token that lacks comment and review permission, and/or add your own deny rules in Agy's `/permissions`.

## 7. Tests (source only; owner runs)

Preflight table (detached, dirty, untracked-only, in-progress, no upstream, on base); `gh` JSON parsing (open/merged/fork/mismatched head); base fallback; template fill; `evaluate_report` from synthetic states; argv constant for `gh`.
