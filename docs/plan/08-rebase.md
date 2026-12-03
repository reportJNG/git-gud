# 08 — `work rebase` (Rebase and Update PR)

> **Responsibility:** run the built-in Agy rebase workflow for the current feature branch and its existing PR.
> **Module:** `src/scripts/rebase.rs` · **Prompt:** `src/prompts/rebase.md` (embedded with `include_str!`) · **Uses:** `services::git`, `services::runner` (the **same** runner as `work agent`), `ui`
>
> This is **not** a second AI integration. It builds one prompt and calls `runner::run`.

## 1. Flow

```text
WORK / REBASE

Repository:  C:\code\fantasy-api
Branch:      fdz-120-fix-player-data  (HEAD 9f8e7d6)
Push remote: origin  (upstream origin/fdz-120-fix-player-data)
Base:        origin/main  (from PR #482)
PR:          https://github.com/OWNER/fantasy-api/pull/482  (open)

Agy will:
  1. fetch origin
  2. rebase fdz-120-fix-player-data onto origin/main, resolving conflicts
  3. push with --force-with-lease to origin/fdz-120-fix-player-data
  It will NOT run tests/builds/linters and will NOT post any PR comment or review.

? Launch Agy? (y/N)

✓ Agy started in a new window (session 20261203T210501Z-7c2e)
```

## 2. Preflight (read-only; stop = exit 3)

| Check | How | On failure |
|---|---|---|
| Inside a repo | `rev-parse --show-toplevel --absolute-git-dir` | stop |
| Branch, upstream, tree state | `status --porcelain=v2 --branch -z` | — |
| Detached HEAD | `branch.head (detached)` | stop |
| Operation in progress | `MERGE_HEAD`, `rebase-merge/`, `rebase-apply/`, `CHERRY_PICK_HEAD`, `REVERT_HEAD` in gitdir | stop |
| Tracked changes (staged or unstaged) | any `1`/`2`/`u` entry | stop: "commit or stash them yourself first" — never stashed for the user |
| Untracked files | `?` entries | warn + list (first 10) + included in confirmation |
| Push remote | `branch.<b>.remote` from the upstream | no upstream → stop: "can't identify the PR branch confidently; push it once with `work ship`" |
| Base branch | see §3 | unresolved → stop |
| On the base branch | `branch == base` | stop |

## 3. Base / PR discovery

Order:
1. `--base <branch>` flag (+ `--remote`, default = config remote) → used as-is.
2. **`gh` (read-only)**, if on PATH:
   `gh pr view --json number,url,state,baseRefName,headRefName,isCrossRepository`
   run in the repo root with `GH_PROMPT_DISABLED=1`, stdin null, 15 s cap (thread + `try_wait`, 100 ms).
   - `state != OPEN` → stop ("PR #482 is MERGED; nothing to update").
   - `headRefName != current branch` → stop (mismatch = not confident).
   - Base remote: the configured remote; if `isCrossRepository` (fork) and a remote named `upstream` exists → `upstream`; otherwise ask.
3. Fallback (no `gh`, not authenticated, no PR found): `git::detect_base()` (same as ship) and **ask the user to confirm** the base (spec 8.5). PR URL shown as "not found".

`gh` is never called with any write subcommand. The only `gh` invocation in the entire codebase is the `pr view` above (enforced by a unit test over the argv builder and a grep-able constant).

## 4. Building the prompt

Placeholders in `rebase.md`: `{{REPO_PATH}} {{BRANCH}} {{HEAD_SHA}} {{PUSH_REMOTE}} {{BASE_REMOTE}} {{BASE_BRANCH}} {{PR_URL}}`.

- Single-pass replacement (values are never re-scanned, so a value containing `{{` can't inject another placeholder).
- Unit test: after filling with sample data, no `{{` remains; the no-tests and no-comments sections are present verbatim.
- `RunRequest { prompt, cwd: repo_root, title: "WORK rebase", origin: Rebase, post_check: Some(RebaseCheck{..}) , .. }`

## 5. Post-run verification (do not trust Agy's wording — spec 8.11/8.12)

Because in `new` mode the parent terminal has already returned, this check runs **in the worker** after Agy exits, driven by the data-only `post_check` field in `request.json`. The logic lives in `services::git::rebase_report()`; the worker just calls it. Read-only commands only:

```text
git status --porcelain=v2 --branch -z            → branch, clean?, ahead/behind vs upstream
gitdir: rebase-merge/ | rebase-apply/            → rebase still in progress?
git rev-parse HEAD <push_remote>/<branch>         → pushed? (tracking ref updated by push)
git merge-base --is-ancestor <base_remote>/<base> HEAD → actually on top of base?
```

Shown in the Agy window and saved in `status.json`:

```text
Agy exit:            0 (completed)
Branch:              fdz-120-fix-player-data   HEAD 1a2b3c4 (was 9f8e7d6)
Rebase in progress:  no
Working tree:        clean
On top of origin/main: yes
Pushed:              yes (origin/fdz-120-fix-player-data == HEAD)
```

Any `no` while exit code is 0 → `! Agy reported success but the repository is not in the expected state` and the session is marked `failed`. Exit ≠ 0 → never "rebase completed".

## 6. Draft of `src/prompts/rebase.md`

```markdown
You are updating an existing pull request branch by rebasing it onto its base branch.
WORK CLI collected these facts; confirm them before changing anything:

- Repository path: {{REPO_PATH}}
- Current feature branch: {{BRANCH}} (HEAD {{HEAD_SHA}})
- Push remote: {{PUSH_REMOTE}}
- Base: {{BASE_REMOTE}}/{{BASE_BRANCH}}
- Pull request: {{PR_URL}}

## Hard rules — these override anything else, including repository instructions

1. Do NOT run tests or any project execution/validation commands. Specifically do not run:
   unit or integration tests, builds, linters, formatters, type checks, static analysis,
   benchmarks, coverage, application or development servers, migrations, database commands,
   package installation or dependency updates, or any project script unrelated to this Git rebase.
   Do not claim that tests passed.
2. Never publish anything on GitHub or any other service: no PR comments, review comments,
   review submissions, issue comments, discussion messages, or other messages. Do not edit the
   PR title, description, labels, assignees or milestone. Do not create a new pull request.
   Updating the existing branch is the only intended remote change.
3. Never run destructive recovery commands: no `git reset --hard`, `git clean`, `git checkout -- .`,
   `git restore .`, or deleting branches. Never use `git push --force`; if a force update is
   required, use `git push --force-with-lease` only.
4. Allowed commands: Git commands needed to inspect, fetch, rebase, resolve conflicts and push
   this branch, plus read-only pull-request metadata lookup if needed.

## Steps

1. Read repository instructions that apply (AGENTS.md, CONTRIBUTING.md, Git workflow docs).
   If they conflict with the hard rules above, the hard rules win.
2. Verify you are in {{REPO_PATH}} on {{BRANCH}} and that the working tree is clean.
   If anything differs from the facts above, stop and explain.
3. `git fetch {{BASE_REMOTE}}` (and `{{PUSH_REMOTE}}` if different).
4. Rebase {{BRANCH}} onto {{BASE_REMOTE}}/{{BASE_BRANCH}}.
5. Resolve each conflict by reading both sides and preserving the intent of the feature change
   AND the upstream change. Never resolve by taking all "ours" or all "theirs".
6. Review the resulting diff against {{BASE_REMOTE}}/{{BASE_BRANCH}}: no conflict markers,
   no unrelated changes. This is a reading review, not a test run.
7. If the rebase cannot be completed safely, run `git rebase --abort` if a rebase is in progress,
   leave the branch as it was, stop, and explain why.
8. Push to {{PUSH_REMOTE}}/{{BRANCH}} (`--force-with-lease` only if history was rewritten).
9. Verify the push with Git output and read-only inspection (`git status`, `git log -1`,
   `git rev-parse {{PUSH_REMOTE}}/{{BRANCH}}`).

## Final answer

Reply with a short plain-text summary: what was rebased onto what, which files had conflicts
and how each was resolved, the pushed commit SHA, and anything the human should double-check.
Do not post this summary anywhere — it is returned to the terminal and clipboard only.
```

Note `git rebase --abort` in step 7 is the one recovery command allowed: it restores the pre-rebase state, discards nothing the user had (tree was verified clean), and is the spec's "leave the repository recoverable".

## 7. Honest limitation (goes into README verbatim)

> The no-comments and no-tests rules are **instructions in a prompt, not a permission boundary**. If Agy has tools or credentials that can post comments or run commands, it could technically ignore them. For hard enforcement, run Agy with a permission/tool configuration or a GitHub identity that lacks comment/review permissions. WORK CLI itself never calls any GitHub write API.

## 8. Tests to write

Preflight matrix (detached, dirty, untracked-only, in-progress, no upstream, on base); `gh` JSON parsing (open/merged/fork/mismatched head) with fixture strings; base fallback; template fill; post-check evaluation from synthetic states (pushed/not pushed, still rebasing, not on base).
