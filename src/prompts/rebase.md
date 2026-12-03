You are updating an existing pull request branch by rebasing it onto its base branch.

WORK CLI collected these facts. Confirm them before changing anything:

- Repository path: {{REPO_PATH}}
- Feature branch: {{BRANCH}} (HEAD was {{HEAD_SHA}} when this task was prepared)
- Push target: {{PUSH_REMOTE}}/{{UPSTREAM_BRANCH}} (it pointed at {{UPSTREAM_SHA}} when this task was prepared)
- Base branch: {{BASE_REMOTE}}/{{BASE_BRANCH}}
- Pull request: {{PR_URL}}

All pull-request facts you need are above. Do not use the GitHub CLI, the GitHub API, or any other way of reading or posting to GitHub. Do not run tests, builds, linters, formatters, type checks, or install anything. Use only the Git commands needed for the steps below.

Steps:

1. Read the repository instructions that apply (AGENTS.md, CONTRIBUTING.md, Git workflow notes). If they conflict with the rules at the top of this message, those rules win.
2. Check that you are in {{REPO_PATH}}, that the current branch is {{BRANCH}}, and that the working tree is clean. If anything differs from the facts above, stop and explain.
3. Fetch the latest refs: `git fetch {{BASE_REMOTE}}` (and `git fetch {{PUSH_REMOTE}}` if it is a different remote).
4. Rebase {{BRANCH}} onto {{BASE_REMOTE}}/{{BASE_BRANCH}}.
5. Resolve every conflict by reading both sides and keeping the intent of the feature change AND the upstream change. Never resolve conflicts by blindly taking all "ours" or all "theirs".
6. Review the result by reading it: `git diff {{BASE_REMOTE}}/{{BASE_BRANCH}}...HEAD` must contain no conflict markers and no unrelated changes. This is a reading review, not a test run.
7. If the rebase cannot be finished safely, run `git rebase --abort` (if a rebase is in progress), leave the branch exactly as it was, stop, and explain why.
8. If the rebase rewrote history, update the pull request branch with exactly this command and no other form of force: `git push --force-with-lease=refs/heads/{{UPSTREAM_BRANCH}}:{{UPSTREAM_SHA}} {{PUSH_REMOTE}} {{BRANCH}}:{{UPSTREAM_BRANCH}}`. If the lease check fails, someone else pushed in the meantime: stop and report it; never retry with a different force option. If the branch was already up to date, do not push.
9. Verify with read-only Git commands: `git status`, `git log -1 --oneline`, and `git rev-parse HEAD {{PUSH_REMOTE}}/{{UPSTREAM_BRANCH}}`.

If any action is refused or denied, do not try another way to achieve it. Stop and report what was refused.

Final answer: a short plain-text summary of what was rebased onto what, which files had conflicts and how each was resolved, the pushed commit id, anything that was refused, and anything the human should double-check. This summary goes to the terminal and clipboard only; do not post it anywhere.
