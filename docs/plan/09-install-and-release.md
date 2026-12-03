# 09 — Installation, Updating, Uninstalling, Releases

Replaces spec §11 (pipx) — deviation D3. Same principles: user-level only, no admin/sudo, never install prerequisites for the user, never run `work setup`, never claim `work` is on PATH until it is.

## 1. `Cargo.toml` sketch

```toml
[package]
name = "git-gud"
version = "0.1.0"
edition = "2021"
rust-version = "1.80"          # ≥ 1.77.2 required for safe .bat/.cmd argument handling
license = "MIT"
description = "WORK CLI: ship, agent, workspace, rebase — a tiny fast developer CLI"
repository = "https://github.com/reportJNG/git-gud"

[[bin]]
name = "work"
path = "src/main.rs"

[dependencies]
clap = { version = "4", features = ["derive"] }
console = "0.15"
dialoguer = { version = "0.11", default-features = false }
directories = "5"
serde = { version = "1", features = ["derive"] }
serde_json = { version = "1", features = ["preserve_order"] }
which = "6"
arboard = { version = "3", default-features = false, features = ["wayland-data-control"] }
strip-ansi-escapes = "0.2"
ctrlc = { version = "3", features = ["termination"] }
thiserror = "1"
percent-encoding = "2"

[target.'cfg(windows)'.dependencies]
windows-sys = { version = "0.59", features = ["Win32_System_JobObjects", "Win32_System_Threading", "Win32_Foundation", "Win32_System_Console"] }

[target.'cfg(unix)'.dependencies]
libc = "0.2"

[dev-dependencies]
tempfile = "3"
assert_cmd = "2"

[profile.release]
opt-level = 3
lto = "fat"
codegen-units = 1
panic = "abort"
strip = true
```

Exact versions are pinned by `Cargo.lock` at Phase 1; the major versions above are the intent. `src/prompts/rebase.md` is embedded with `include_str!`, so there is no resource-packaging step (spec 4/16 "prompt packaged" is satisfied by construction).

## 2. Two install paths

| | **A. Build from source** (always available) | **B. Prebuilt binary** (after the owner publishes the first GitHub Release) |
|---|---|---|
| Needs | Git, Rust toolchain (rustup), on Windows the MSVC linker | Git (for the workflows), nothing else |
| Time | ~1 min first build | seconds |
| Command | `scripts/install.ps1` / `scripts/install.sh` | same scripts with `-Binary` / `--binary` |

### Windows — `scripts/install.ps1`

```powershell
git clone https://github.com/reportJNG/git-gud.git
cd git-gud
.\scripts\install.ps1            # build from source
.\scripts\install.ps1 -Binary    # download release binary
```

If scripts are blocked by policy, the README tells the user they can run it for this one process only: `powershell -ExecutionPolicy Bypass -File .\scripts\install.ps1`. The installer itself never changes execution policy.

Steps (source path):
1. `$ErrorActionPreference = 'Stop'`; every failure prints a readable `[install] ERROR: ... ` with the fix.
2. `Get-Command git` → missing: "Install Git for Windows: https://git-scm.com/download/win".
3. `Get-Command cargo` → missing: "Install Rust (user-level, no admin): https://rustup.rs — or use -Binary".
4. `rustc --version` ≥ 1.80 → else "run `rustup update`".
5. `cargo install --path <repo root> --locked`. If it fails with a missing `link.exe`, explain the Visual Studio Build Tools (C++) requirement **or** `-Binary`.
6. Check whether `%USERPROFILE%\.cargo\bin` is in the user PATH (rustup normally adds it). If not: print the exact path and say a new terminal is needed after adding it. No profile edits.
7. Print: `Next: open a new terminal and run:  work --help` (not executed). Print: "`work agent` and `work rebase` need Google Antigravity CLI (`agy`) installed separately."

Binary path (`-Binary`):
1. Download `work-x86_64-pc-windows-msvc.zip` and its `.sha256` from `https://github.com/reportJNG/git-gud/releases/latest/download/` with `Invoke-WebRequest` (a binary, not a remote script — nothing downloaded is executed during install).
2. Verify SHA-256 (`Get-FileHash`); mismatch → delete the download, stop.
3. Extract to `%LOCALAPPDATA%\Programs\work\work.exe` (refuse to overwrite a non-WORK file there).
4. If that folder isn't on the user PATH: ask `Add it to your user PATH? [y/N]` (user scope only, via `[Environment]::SetEnvironmentVariable(..., 'User')`); on No, print the manual command. Either way say a new terminal is required. (Equivalent of the spec's `pipx ensurepath` — explicit and asked.)

### Linux — `scripts/install.sh`

```bash
git clone https://github.com/reportJNG/git-gud.git
cd git-gud
chmod +x scripts/install.sh
./scripts/install.sh            # build from source
./scripts/install.sh --binary   # download release binary
```

Source path: `set -euo pipefail`; check `git`, `cargo`, `rustc` ≥ 1.80 (missing → rustup.rs link, never `sudo`/`apt`); `cargo install --path "$repo_root" --locked`; check `~/.cargo/bin` on `PATH`; print next steps.

Binary path: download `work-x86_64-unknown-linux-musl.tar.gz` + `.sha256` with `curl -fsSL` (or `wget -q`), verify with `sha256sum -c`, install to `~/.local/bin/work`. If `~/.local/bin` is not on `PATH`, print the line to add to the user's shell rc — **don't edit it** (spec 11.3). The musl build is fully static (arboard's X11/Wayland backends are pure Rust), so it runs on any x86_64 distro.

Optional runtime helpers mentioned at the end: `wl-clipboard` (Wayland) or `xclip`/`xsel` (X11) for clipboard that survives the window closing (05 §6).

## 3. Updating

```bash
git pull --ff-only
cargo install --path . --locked --force      # source install
./scripts/install.sh --binary                 # or re-run binary install (replaces work only)
```

## 4. Uninstalling

```bash
cargo uninstall git-gud          # source install
# binary install: delete %LOCALAPPDATA%\Programs\work\work.exe  or  ~/.local/bin/work
```

Optional data removal (listed, never automatic): config dir and cache dir from 03 §4–5.

## 5. Release builds (owner-approved 2026-12-03 — draft only)

The workflow file is written in roadmap Phase 8. **Only the owner** pushes a tag and publishes a release.

Rules:
- Trigger: `push` of a tag matching `v*`, and nothing else (no PR/push/schedule triggers).
- No test, lint or format jobs: the owner asked only for release builds.
- Output: a **draft** GitHub Release with binaries and checksums. It stays invisible to users until the owner reviews it and clicks **Publish**. The workflow never publishes.
- Third-party actions pinned to full commit SHAs. `permissions: contents: write` only for the release job.
- A guard step fails the run if the tag (`v0.1.0`) doesn't match `version` in `Cargo.toml`.

`.github/workflows/release.yml` (plan draft):

```yaml
name: release
on:
  push:
    tags: ["v*"]

permissions:
  contents: read

jobs:
  build:
    strategy:
      fail-fast: true
      matrix:
        include:
          - { os: windows-latest, target: x86_64-pc-windows-msvc,    exe: work.exe, pkg: zip }
          - { os: ubuntu-latest,  target: x86_64-unknown-linux-musl, exe: work,     pkg: tar.gz }
    runs-on: ${{ matrix.os }}
    steps:
      - uses: actions/checkout@<pinned-sha>
      - name: Check tag matches Cargo.toml version
        shell: bash
        run: |
          v=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
          test "v$v" = "$GITHUB_REF_NAME" || { echo "tag $GITHUB_REF_NAME != v$v"; exit 1; }
      - run: rustup target add ${{ matrix.target }}
      - if: runner.os == 'Linux'
        run: sudo apt-get update && sudo apt-get install -y musl-tools
      - run: cargo build --release --locked --target ${{ matrix.target }}
      - name: Package + checksum
        shell: bash
        run: |
          name=work-${{ matrix.target }}
          mkdir dist
          cp target/${{ matrix.target }}/release/${{ matrix.exe }} README.md LICENSE dist/
          if [ "${{ matrix.pkg }}" = zip ]; then (cd dist && 7z a ../$name.zip .); else tar -czf $name.tar.gz -C dist .; fi
          sha256sum $name.${{ matrix.pkg }} > $name.${{ matrix.pkg }}.sha256
      - uses: actions/upload-artifact@<pinned-sha>
        with: { name: ${{ matrix.target }}, path: "work-${{ matrix.target }}.*" }

  draft-release:
    needs: build
    runs-on: ubuntu-latest
    permissions:
      contents: write
    steps:
      - uses: actions/download-artifact@<pinned-sha>
        with: { path: out, merge-multiple: true }
      - name: Create DRAFT release (never published by CI)
        env: { GH_TOKEN: "${{ github.token }}" }
        run: |
          gh release create "$GITHUB_REF_NAME" out/* \
            --repo "$GITHUB_REPOSITORY" --draft --verify-tag \
            --title "$GITHUB_REF_NAME" --notes "See CHANGELOG.md. Draft: review before publishing."
```

Owner release checklist (manual):
1. Update `version` in `Cargo.toml` and the `CHANGELOG.md` entry; commit.
2. `git tag v0.1.0 && git push origin v0.1.0` (owner only).
3. Wait for the workflow, then download the draft's assets and try them on Windows and Linux.
4. Click **Publish**. Only then does `/releases/latest/download/...` used by the `-Binary`/`--binary` installers work. Those installers do nothing useful before the first published release, and they say so.

Optional later: `aarch64-unknown-linux-musl`, if the owner asks.
