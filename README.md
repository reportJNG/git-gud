# git-gud · `work`

**Four everyday developer workflows in one small, fast command-line tool.** One executable, Windows and Linux, no runtime to install.

| Command | What it does |
|---|---|
| `work ship` | Branch if needed, stage, commit and push your work. One confirmation, never force-pushes. |
| `work agent` | Send a task to [Google Antigravity CLI](https://antigravity.google/docs/cli/) (`agy`) in its own terminal window and copy the answer to the clipboard. |
| `work workspace` | Create named workspace folders and clone the same branches into each. |
| `work rebase` | Have Agy rebase your pull-request branch onto its base and push it, then verify the result with Git. |

> [!WARNING]
> **Status:** code-complete but **not yet compiled, tested or run**, and no release is published. See the [owner checklist](docs/plan/16-owner-checklist.md).

## Install

You need **Git** (and [Agy](https://antigravity.google/docs/cli/) for `agent` and `rebase`). No Rust, Python or Node needed.

**Windows (PowerShell)**

```powershell
git clone https://github.com/reportJNG/git-gud.git
cd git-gud
.\scripts\install.ps1
```

**Linux**

```bash
git clone https://github.com/reportJNG/git-gud.git
cd git-gud
./scripts/install.sh
```

Then open a **new terminal** and run `work --help`.

The installers fetch a prebuilt release over HTTPS, verify its SHA-256, and install into a user folder with no admin rights. Until the first release is published, build from source instead (needs [Rust](https://rustup.rs) 1.80+):

```bash
cargo generate-lockfile        # first time only
cargo install --path . --locked
```

## Use

```text
work setup        # optional one-minute configuration
work ship         # commit and push
work agent -p "Explain why PlayerService.sync drops updates"
work workspace    # clone a set of branches into several folders
work rebase       # update your PR branch onto its base
```

Add `--help` to any command for its flags.

## Safe by design

- Every workflow previews what it will do and asks **once**.
- Never force-pushes in `ship`; `rebase` only uses a pinned `--force-with-lease`.
- Never overwrites or deletes your files, and never writes to GitHub.
- After a rebase, WORK checks the real Git state itself instead of trusting Agy's word.

## Learn more

[Usage reference](docs/USAGE.md) · [Architecture](docs/ARCHITECTURE.md) · [Contributing](CONTRIBUTING.md) · [Changelog](CHANGELOG.md) · [For AI agents](AGENTS.md) · [Design docs](docs/plan/00-overview.md)

## License

[MIT](LICENSE)
