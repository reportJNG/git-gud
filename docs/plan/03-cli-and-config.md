> **Historical.** Parts of this document describe the Agy integration, which was removed. Where it differs from the code, [ADR-003 (18-claude-tui-upgrade.md)](18-claude-tui-upgrade.md) and [docs/ARCHITECTURE.md](../ARCHITECTURE.md) govern.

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
| `rebase` | `--base <branch>` · `--base-remote <name>` · `--terminal <new|current|auto>` · `--no-copy` · `-y, --yes` | `--base` skips PR detection (and then needs the confirmation prompt even with `--yes`). `--base-remote` is for fork PRs. |
| `setup` | `--show` · `--reset` | `--show` prints the config path and values. `--reset` backs up then recreates WORK's config. WORK never touches Agy's settings. |

Keep the flag list this small. New flags need a concrete user story.

## 3. `work setup` flow

```text
WORK / SETUP

Config file: C:\Users\me\AppData\Roaming\work-cli\config\config.json
Agy: found on PATH → C:\Users\me\AppData\Local\agy\agy.exe

? Terminal for Agy runs (new / current / auto) [new]:
? Linux terminal emulator override (empty = auto-detect) []:      (non-Windows only)
? Copy Agy response to the clipboard? (Y/n):
? Default Git remote [origin]:
? Default base branch (empty = auto-detect) []:
? Workspace parent directory (empty = ~/workspaces) []:
? Keep how many recent Agy sessions? [10]:

✓ Saved.
```

- **Agy executable override is asked only when auto-detection fails** (Agy not on `PATH`) or an override already exists. It must be an absolute path to an existing file named `agy`/`agy.exe`/`agy.cmd`/`agy.bat`. It is never executed by `setup`. Never offer another agent.
- WORK configures **only itself**. It never reads or writes Agy's global/project/shared settings and stores no secrets.
- Malformed existing config: copy to `config.json.bad-<unix-ms>`, show the parse error, then start from defaults (the original is never deleted).
- `setup` is never auto-launched. Commands work with defaults when no config exists.

## 4. Config file

Location: `ProjectDirs::from("", "", "work-cli").config_dir()/config.json`

| OS | Path |
|---|---|
| Windows | `%APPDATA%\work-cli\config\config.json` |
| Linux | `$XDG_CONFIG_HOME/work-cli/config.json` (default `~/.config/work-cli/config.json`) |

Schema v1:

```json
{
  "version": 1,
  "agy": { "executable": null, "terminal_mode": "new", "terminal_executable": null, "copy_output": true },
  "git": { "default_remote": "origin", "base_branch": null },
  "workspace": { "base_directory": null },
  "sessions": { "retain": 10 }
}
```

Rust: every struct is `#[serde(default, deny_unknown_fields)]`, so missing keys get safe defaults and typos are reported. No `agent_provider`-style key can exist.

- Validation: `version == 1`, `retain ∈ 1..=100`, remote name non-empty, no whitespace, not starting with `-`; `agy.executable` absolute with an Agy file name; `base_branch` not starting with `-`.
- `git.base_branch` is a **preference**: used only if the branch exists in the current repo (local or `<remote>/<name>`); otherwise detection runs and a one-line warning is shown (15 F15).
- Atomic write (`paths::atomic_write`): temp file in the same directory → `sync_all` → `rename` over the target.

## 5. Other paths

| Purpose | Source | Example (Linux) |
|---|---|---|
| Sessions | `cache_dir()/sessions/` | `~/.cache/work-cli/sessions/` |
| Windows cache | `%LOCALAPPDATA%\work-cli\cache\sessions\` | |

Directories are created only when first needed. Nothing is written into the user's repositories.
