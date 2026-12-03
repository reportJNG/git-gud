# 03 — CLI Surface, Setup and Configuration

## 1. Command tree

```text
work
├── ship        Ship Git Changes
├── agent       Run Agy Prompt
├── workspace   Create Branch Workspaces
├── rebase      Rebase and Update PR
├── setup       First-run configuration (not a feature script)
└── __worker    (hidden) internal Agy worker — not shown in help
```

`work` with no subcommand prints compact help and exits 0. It never starts a workflow.

## 2. Flags (v1)

Global: `--help`, `--version`, `--no-color` (same as `NO_COLOR=1`).

| Command | Flags | Notes |
|---|---|---|
| `ship` | `-b, --branch <name>` · `-m, --message <msg>` · `-y, --yes` | Flags pre-answer prompts. `--yes` skips only the final confirmation, never safety stops. |
| `agent` | `-p, --prompt <text>` (WORK flag; the prompt still reaches Agy over stdin, never argv) · `-f, --prompt-file <path>` · `--terminal <new\|current\|auto>` · `--no-copy` · `--cwd <dir>` | Piped stdin is accepted as the prompt when no flag is given and stdin is not a TTY. |
| `workspace` | `--parent <dir>` · `--no-reuse` · `-y, --yes` | Everything else is interactive (spec flow). `--no-reuse` = literal network clone per destination. |
| `rebase` | `--base <branch>` · `--remote <name>` · `--terminal <...>` · `--no-copy` · `-y, --yes` | `--base` skips PR/config detection. |
| `setup` | `--show` · `--reset` | `--show` prints the config path, values, and which Agy rule sets are present. `--reset` backs up then recreates WORK's config (never Agy's). |

Keep the flag list this small. New flags need a concrete user story.

## 3. `work setup` flow

```text
WORK / SETUP

Config file: C:\Users\me\AppData\Roaming\work-cli\config\config.json

? Agy executable [agy → C:\...\agy.exe]:          (Enter = keep PATH lookup)
? Terminal for Agy runs (new / current / auto) [new]:
? Copy Agy output to clipboard? [Y/n]:
? Default Git remote [origin]:
? Base branch [main]:                               (detected from current repo when possible)
? Workspace parent directory [~/workspaces]:
? Keep how many recent Agy sessions? [10]:

✓ Saved.

Agy permission rules  (Agy settings: C:\Users\me\.gemini\antigravity-cli\settings.json)
Global Agy rules apply to ALL your Agy sessions, not only WORK.
  no-github-writes    missing   blocks gh comment/review/edit, gh api, api.github.com, github MCP
  no-destructive-git  missing   blocks push --force, reset --hard, clean, stash, ...
  rebase-git-allow    missing   allows git commands (needed by `work rebase` in headless mode)
? Add no-github-writes deny rules? (Y/n)          ← rules printed in full before asking
? Add no-destructive-git deny rules? (Y/n)
? Add rebase-git-allow allow rule? (y/N)
✓ Backed up settings.json → settings.json.work-backup-1764790215123
✓ Added 13 rules (existing rules untouched)
```

Agy rule-set step (05 §3.2): each set asked separately; deny sets default Yes, the allow set defaults **No**; nothing is written without a Yes; backup + merge-only + atomic write; a malformed Agy settings file is never touched. Re-running setup only offers sets that are missing.

Rules (spec §9):
- Agy path: accept empty (use `PATH` lookup at runtime) or an absolute path that exists and is a file. Never run it. Never offer another agent.
- Base branch: if run inside a repo, prefill from `refs/remotes/<remote>/HEAD`; else `main`.
- No secrets asked, none stored.
- `setup` is never auto-launched. Commands work with defaults when no config exists.

## 4. Config file

Location: `ProjectDirs::from("", "", "work-cli").config_dir()/config.json`

| OS | Path |
|---|---|
| Windows | `%APPDATA%\work-cli\config\config.json` |
| Linux | `$XDG_CONFIG_HOME/work-cli/config.json` (default `~/.config/work-cli/config.json`) |

Schema v1 (identical to spec §9):

```json
{
  "version": 1,
  "agy": { "executable": "agy", "terminal_mode": "new", "copy_output": true },
  "git": { "default_remote": "origin", "base_branch": "main" },
  "workspace": { "base_directory": "~/workspaces" },
  "sessions": { "retain": 10 }
}
```

Rust:

```rust
#[derive(Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config { version: u32, agy: AgyCfg, git: GitCfg, workspace: WsCfg, sessions: SessCfg }
```

- `#[serde(default)]` → missing optional keys get safe defaults.
- `deny_unknown_fields` → typos are surfaced, not ignored. No `agent_provider` key can ever exist.
- Validation after parse: `terminal_mode ∈ {new,current,auto}`, `retain ∈ 1..=100`, remote name passes `git check-ref-format`-style rules, executable is `agy`/empty or an absolute path.
- `git.base_branch` is `Option<String>` in Rust: `None` = "not configured, detect". When set, it is preferred (spec 5.5) **only if that branch exists in the current repo** (local or `<remote>/<name>`); otherwise detection runs and a one-line warning is shown. This stops one global setting from being wrong in repos that use `develop`/`master`. (See Q6 in 12.)

### Malformed config

1. Copy it to `config.json.bad-<unix-ms>` (never delete).
2. Print the parse error with line/column.
3. Interactive: ask "Recreate with defaults? [y/N]". Non-interactive: fail with exit 3 and the backup path.

### Atomic write (shared helper `safety::atomic_write`)

Write `config.json.tmp-<pid>` in the same directory → `flush` + `sync_all` → `rename` over the target (on Windows Rust's `fs::rename` uses `MoveFileExW(REPLACE_EXISTING)`). Used for config and session `status.json`.

## 5. Other paths

| Purpose | Source | Example (Linux) |
|---|---|---|
| Sessions | `cache_dir()/sessions/` | `~/.cache/work-cli/sessions/` |
| Log (opt-in) | `data_local_dir()/work.log` | `~/.local/share/work-cli/work.log` |
| Windows cache | `%LOCALAPPDATA%\work-cli\cache\sessions\` | |

Directories are created only when first needed. Nothing is ever written into the user's repositories.
