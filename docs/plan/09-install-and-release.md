> **Historical.** Parts of this document describe the Agy integration, which was removed. Where it differs from the code, [ADR-003 (18-claude-tui-upgrade.md)](18-claude-tui-upgrade.md) and [docs/ARCHITECTURE.md](../ARCHITECTURE.md) govern.

# 09 — Installation, Updating, Uninstalling, Releases

> **Rewritten 2026-12-03 per ADR-002 (15).** Normal users install a **prebuilt binary** (no Rust, no Python, no pipx). Building from source is a separate, documented path. Nothing here has been executed by the implementation agent: it is **unverified until the owner runs it**.

## 1. Manifest (what `Cargo.toml` contains)

```toml
[package]
name = "git-gud"
version = "0.1.0"
edition = "2021"
rust-version = "1.80"
license = "MIT"

[lib]
name = "git_gud"
path = "src/lib.rs"

[[bin]]
name = "work"
path = "src/main.rs"

[[example]]            # test-only helper, never installed or released
name = "fake_agy"
path = "tests/support/fake_agy.rs"

[dependencies]   clap, serde, serde_json, directories, which, thiserror, ctrlc, percent-encoding
[target.'cfg(windows)'.dependencies]  arboard (default-features = false)
[target.'cfg(unix)'.dependencies]     libc
[dev-dependencies]                    tempfile
[profile.release]  opt-level = 3, lto = "fat", codegen-units = 1, panic = "abort", strip = true
```

`Cargo.lock` is **owner-generated** (`cargo generate-lockfile`, then commit). The prompts are embedded with `include_str!`, so there is no resource-packaging step.

## 2. Release assets

| Platform | Asset | Contains |
|---|---|---|
| Windows x86_64 | `work-x86_64-pc-windows-msvc.zip` + `.zip.sha256` | `work.exe`, `README.md`, `LICENSE` |
| Linux x86_64 (static musl) | `work-x86_64-unknown-linux-musl.tar.gz` + `.tar.gz.sha256` | `work`, `README.md`, `LICENSE` |

Each `.sha256` is one line `<hex>  <asset file name>`. Other architectures (ARM64, aarch64) are unsupported in v1 and the installers say so.

## 3. Windows installer — `scripts/install.ps1`

```powershell
.\scripts\install.ps1                      # latest published release
.\scripts\install.ps1 -Version v0.1.0      # a specific release
.\scripts\install.ps1 -InstallDir D:\tools\work
.\scripts\install.ps1 -Uninstall
```

- `$ErrorActionPreference = 'Stop'`; any failure prints `[install] ERROR: …` plus what to do.
- Requires 64-bit Windows (`PROCESSOR_ARCHITECTURE` = `AMD64`); otherwise explains it is unsupported.
- Downloads the zip and its `.sha256` into a fresh temp directory and **verifies SHA-256 (`Get-FileHash`)**; mismatch → delete and stop. Nothing downloaded is executed during install.
- Installs to `%LOCALAPPDATA%\Programs\work\work.exe` by default (no admin). An existing `work.exe` is kept as `work.exe.old`; the script refuses to write over a destination that is a directory or not named `work.exe`.
- PATH: adds the install directory to the **user** PATH only if absent (exact-entry comparison, no duplicates) and says a **new terminal** is required. Never touches the machine PATH, profiles, or execution policy.
- Does not run `work` or `work setup`. Prints `work --help`, then `work setup`; Agy is a separate prerequisite.
- Uninstall: removes `work.exe` and the PATH entry it manages; leaves config and cache and prints where they are.
- If script execution is blocked, the README shows `powershell -ExecutionPolicy Bypass -File .\scripts\install.ps1` (per process only).

## 4. Linux installer — `scripts/install.sh`

```bash
./scripts/install.sh                    # latest published release → ~/.local/bin/work
./scripts/install.sh --version v0.1.0
./scripts/install.sh --dir /some/writable/bin
./scripts/install.sh --uninstall
```

- POSIX `sh`, `set -eu`, readable `[install] ERROR:` messages.
- `uname -m` must be `x86_64`/`amd64`; else unsupported. Needs `curl` or `wget`, `tar`, and `sha256sum` (or `shasum -a 256`).
- Downloads into `mktemp -d` (removed by `trap`), verifies the checksum, then installs to a temp name inside the destination and `mv`s it into place (atomic; an interrupted run never leaves a half-written `work`). An existing `work` is kept as `work.old`.
- **Never runs `sudo`.** A system-wide install happens only if the user chooses `--dir` to a directory they can write.
- PATH: if the target directory is not on `PATH`, prints the exact `export PATH=…` line; **does not edit shell files**.
- Notes the optional clipboard helpers (`wl-clipboard`, `xclip`/`xsel`).

## 5. Build from source (separate path, needs Rust ≥ 1.80)

```bash
git clone https://github.com/reportJNG/git-gud.git && cd git-gud
cargo generate-lockfile          # first time only (owner), then commit Cargo.lock
cargo install --path . --locked  # installs `work` into ~/.cargo/bin
```
Update: `git pull --ff-only`, then `cargo install --path . --locked --force`. Uninstall: `cargo uninstall git-gud`. On Windows this needs the MSVC C++ build tools. Documented but **unverified**.

## 6. Release workflow (`.github/workflows/release.yml`)

- Trigger: `push` of tags `v*` only. No PR/push/schedule triggers. No test/lint jobs (owner decision).
- Default token permission `contents: read`; only the final job has `contents: write`.
- Guards (fail fast, clear message): tag equals `v` + `Cargo.toml` version; `Cargo.lock` exists.
- Jobs: build matrix (`windows-latest` → msvc zip; `ubuntu-latest` + `musl-tools` → musl tar.gz) → upload artifacts → one job creates a **draft** release with `gh release create --draft --verify-tag`. **CI never publishes.**
- First-party actions only (`actions/checkout`, `upload-artifact`, `download-artifact`), referenced by major version tag. **Owner task: pin them to commit SHAs** (not looked up here to avoid inventing hashes).

Owner release procedure:
1. Bump `version` in `Cargo.toml`, move the `CHANGELOG.md` Unreleased entries under the new version, commit.
2. `git tag v0.1.0 && git push origin v0.1.0` (owner only).
3. Wait for the workflow; open the draft release; download both binaries, try them, and run both installers against the draft's assets.
4. Click **Publish**. Until then `/releases/latest/…` (used by the installers) does not exist, and the installers say so.
