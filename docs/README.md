# Documentation index

| Document | Audience | What it answers |
|---|---|---|
| [USAGE.md](USAGE.md) | Users | Every command, flag, config key, exit code and troubleshooting entry. |
| [ARCHITECTURE.md](ARCHITECTURE.md) | Contributors and agents | How the code is organised, how data flows, which invariants hold and which tests guard them. |
| [plan/](plan/00-overview.md) | Contributors | Design documents and decisions, in reading order. Start with [00-overview](plan/00-overview.md). |
| [spec/WORK_CLI_SPEC.md](spec/WORK_CLI_SPEC.md) | Historians only | The original Python-based specification. **Superseded** — it mentions Python, `agy --print`, Agy rule sets that no longer apply. |

Elsewhere in the repository: [README](../README.md) (overview and install), [AGENTS.md](../AGENTS.md) (rules for AI agents), [CONTRIBUTING.md](../CONTRIBUTING.md), [CHANGELOG.md](../CHANGELOG.md).

## Which design documents govern

The documents in [`plan/`](plan/) were written in stages, so some are partly superseded. When they disagree, this order wins:

0. [18 — Claude, TUI, SQLite and task workspaces (ADR-003)](plan/18-claude-tui-upgrade.md) (current; overrides the Agy-era documents below)
1. [15 — Final decisions (ADR-002)](plan/15-final-decisions.md)
2. [02 architecture](plan/02-architecture.md), [03 CLI and config](plan/03-cli-and-config.md), [05 Agy runner (historical)](plan/05-agy-runner.md), [08 rebase](plan/08-rebase.md), [09 install and release](plan/09-install-and-release.md), [11 roadmap](plan/11-roadmap.md), [12 risks](plan/12-risks-and-open-questions.md)
3. [04 §6](plan/04-ship.md) supersedes the older flow in 04 §1–§5
4. [01 technology decision](plan/01-tech-decision.md) (its crate list is superseded by 15 §2), [13 Agy facts](plan/13-agy-facts.md) and [14 planning corrections](plan/14-planning-corrections.md) are background

Checks that only the owner can run: [16 — owner checklist](plan/16-owner-checklist.md). Record of the static review: [17](plan/17-static-review.md).
