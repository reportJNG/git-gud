# git-gud — WORK CLI

A tiny, fast, native command-line tool (`work`) for four everyday developer workflows on Windows and Linux.

> **Status: under implementation on branch `impl/work-cli`. Nothing has been compiled, tested or run yet** — see [owner checklist](docs/plan/16-owner-checklist.md). Final design decisions: [ADR-002](docs/plan/15-final-decisions.md). The original Python spec is kept as a [historical document](docs/spec/WORK_CLI_SPEC.md).

## Commands (planned)

| Command | What it does |
|---|---|
| `work ship` | Create a feature branch if you're on the base branch, stage everything, commit, push. One confirmation, never force-pushes. |
| `work agent` | Send a prompt to Google Antigravity CLI (`agy`, headless stream-json mode) in a separate terminal window, capture the result, copy it to your clipboard. |
| `work workspace` | Create several named workspace folders and clone the same set of branches into each one. |
| `work rebase` | Ask Agy to rebase your PR branch onto its base, resolve conflicts and push with `--force-with-lease`. No tests, no PR comments or reviews. Agy gets a fixed safety pre-prompt; WORK itself never writes to GitHub and verifies the Git result. |
| `work setup` | First-run configuration. |

## Why Rust

The spec started as a Python tool. Speed is the top requirement, so WORK CLI will be a single Rust binary: ~1–3 ms startup, no Python/pipx/virtualenv needed, one file to install. Rationale and every deviation from the spec: [ADR-001](docs/plan/01-tech-decision.md).

## Plan

| # | Document |
|---|---|
| 00 | [Overview](docs/plan/00-overview.md) |
| 01 | [Technology decision (Rust)](docs/plan/01-tech-decision.md) |
| 02 | [Architecture](docs/plan/02-architecture.md) |
| 03 | [CLI surface & configuration](docs/plan/03-cli-and-config.md) |
| 04 | [`work ship`](docs/plan/04-ship.md) |
| 05 | [Shared Agy runner](docs/plan/05-agy-runner.md) |
| 06 | [`work agent`](docs/plan/06-agent.md) |
| 07 | [`work workspace`](docs/plan/07-workspace.md) |
| 08 | [`work rebase`](docs/plan/08-rebase.md) |
| 09 | [Install & release](docs/plan/09-install-and-release.md) |
| 10 | [Quality & testing](docs/plan/10-quality-and-testing.md) |
| 11 | [**Roadmap — step-by-step build order**](docs/plan/11-roadmap.md) |
| 12 | [Risks & open questions](docs/plan/12-risks-and-open-questions.md) |
| 13 | [Agy facts (sourced)](docs/plan/13-agy-facts.md) |
| 14 | [Owner planning corrections](docs/plan/14-planning-corrections.md) |
| 15 | [**Final decisions (ADR-002)**](docs/plan/15-final-decisions.md) |
| 16 | [Owner checklist (all pending)](docs/plan/16-owner-checklist.md) |

## License

MIT (to be added in roadmap step 1.1).
