#!/bin/sh
# WORK CLI installer for Linux.
#
# Downloads the prebuilt `work` binary from a published GitHub release, verifies its SHA-256
# checksum, and installs it into a user-owned directory (default: ~/.local/bin).
#
#   ./scripts/install.sh                   install the latest published release
#   ./scripts/install.sh --version v0.1.0  install a specific release
#   ./scripts/install.sh --dir DIR         install into DIR (it must be writable by you)
#   ./scripts/install.sh --uninstall       remove the installed binary
#   ./scripts/install.sh --force           replace/remove a 'work' file that does not look like WORK CLI
#
# It never uses sudo, never edits shell startup files, never runs `work`, never runs `work setup`,
# and never installs Claude Code, Git or anything else. Nothing that is downloaded is executed.

set -eu
# `pipefail` is not available in every POSIX shell; use it where it exists.
(set -o pipefail) 2>/dev/null && set -o pipefail

REPO="reportJNG/git-gud"
ASSET="work-x86_64-unknown-linux-musl.tar.gz"
BIN="work"
VERSION="latest"
DEST_DIR=""
UNINSTALL=0
FORCE=0
# Text that is part of every WORK CLI binary (its --help description); used to recognise our own file.
MARKER="WORK CLI"

say() { printf '[install] %s\n' "$*"; }
warn() { printf '[install] WARNING: %s\n' "$*" >&2; }
die() { printf '[install] ERROR: %s\n' "$*" >&2; exit 1; }

usage() {
    sed -n '2,14p' "$0" | sed 's/^# \{0,1\}//'
}

# True when the file at $1 looks like a WORK CLI binary.
is_work_binary() {
    grep -aq "$MARKER" "$1" 2>/dev/null
}

while [ $# -gt 0 ]; do
    case "$1" in
        --version)
            [ $# -ge 2 ] || die "--version needs a value (for example v0.1.0 or latest)"
            VERSION="$2"; shift 2 ;;
        --dir)
            [ $# -ge 2 ] || die "--dir needs a directory"
            DEST_DIR="$2"; shift 2 ;;
        --uninstall) UNINSTALL=1; shift ;;
        --force) FORCE=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) die "unknown option: $1 (try --help)" ;;
    esac
done

if [ -z "$DEST_DIR" ]; then
    [ -n "${HOME:-}" ] || die "HOME is not set; pass --dir DIR"
    DEST_DIR="$HOME/.local/bin"
fi
case "$DEST_DIR" in
    /*) ;;
    *) DEST_DIR="$(pwd)/$DEST_DIR" ;;
esac
DEST_DIR="${DEST_DIR%/}"
[ -n "$DEST_DIR" ] || die "refusing to install into the root directory"
DEST="$DEST_DIR/$BIN"

on_path() {
    case ":${PATH:-}:" in
        *":$DEST_DIR:"*) return 0 ;;
        *) return 1 ;;
    esac
}

# ───────────────────────────── uninstall ─────────────────────────────

if [ "$UNINSTALL" -eq 1 ]; then
    if [ -f "$DEST" ] && [ "$FORCE" -ne 1 ] && ! is_work_binary "$DEST"; then
        die "$DEST does not look like WORK CLI, so it was not removed. Use --force to remove it anyway."
    fi
    removed=0
    for f in "$DEST" "$DEST.old"; do
        if [ -e "$f" ] || [ -L "$f" ]; then
            rm -f "$f" || die "cannot remove $f"
            say "Removed $f"
            removed=1
        fi
    done
    [ "$removed" -eq 1 ] || say "Nothing to remove at $DEST"
    say "Your WORK configuration and session history were left in place:"
    say "  ${XDG_CONFIG_HOME:-${HOME:-~}/.config}/work-cli   and   ${XDG_CACHE_HOME:-${HOME:-~}/.cache}/work-cli"
    say "Delete those folders yourself if you want them gone."
    exit 0
fi

# ───────────────────────────── checks ─────────────────────────────

[ "$(uname -s)" = "Linux" ] || die "this installer is for Linux; use scripts/install.ps1 on Windows"
case "$(uname -m)" in
    x86_64|amd64) ;;
    *) die "unsupported architecture $(uname -m): WORK CLI releases are built for x86-64 Linux only" ;;
esac

case "$VERSION" in
    latest) ;;
    *)
        printf '%s' "$VERSION" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+([-.][0-9A-Za-z.]+)?$' \
            || die "invalid --version '$VERSION'; use a release tag like v0.1.0, or 'latest'" ;;
esac

command -v tar >/dev/null 2>&1 || die "tar is required"
if command -v curl >/dev/null 2>&1; then
    DOWNLOADER=curl
elif command -v wget >/dev/null 2>&1; then
    DOWNLOADER=wget
else
    die "curl or wget is required to download the release"
fi
if command -v sha256sum >/dev/null 2>&1; then
    SHA=sha256sum
elif command -v shasum >/dev/null 2>&1; then
    SHA="shasum -a 256"
else
    die "sha256sum or shasum is required to verify the download"
fi

if [ -d "$DEST" ]; then
    die "$DEST is a directory; refusing to overwrite it"
fi
if [ -f "$DEST" ] && [ "$FORCE" -ne 1 ] && ! is_work_binary "$DEST"; then
    die "$DEST exists but does not look like WORK CLI, so it was not replaced. Choose another folder with --dir, or use --force to replace it (the old file is kept as $BIN.old)."
fi

if [ "$VERSION" = "latest" ]; then
    BASE_URL="https://github.com/$REPO/releases/latest/download"
else
    BASE_URL="https://github.com/$REPO/releases/download/$VERSION"
fi

TMP=""
cleanup() {
    if [ -n "$TMP" ] && [ -d "$TMP" ]; then rm -rf "$TMP"; fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

TMP="$(mktemp -d "${TMPDIR:-/tmp}/work-install.XXXXXX")" || die "cannot create a temporary directory"

fetch() {
    url="$1"; out="$2"
    if [ "$DOWNLOADER" = curl ]; then
        code="$(curl -sSL --proto '=https' --proto-redir '=https' --connect-timeout 20 -o "$out" -w '%{http_code}' "$url")" \
            || die "download failed for $url (network error)"
        case "$code" in
            200) return 0 ;;
            404) die "not found: $url
        No published release matches. Releases are published manually by the project owner; until one exists, build from source (see the README)." ;;
            *) die "download failed for $url (HTTP $code)" ;;
        esac
    else
        wget -q --https-only -O "$out" "$url" \
            || die "download failed for $url (if it does not exist: releases are published manually by the project owner; see the README for building from source)"
    fi
}

sha256_of() {
    # shellcheck disable=SC2086
    $SHA "$1" | cut -d' ' -f1
}

# ───────────────────────────── download and verify ─────────────────────────────

say "Downloading $ASSET ($VERSION)..."
fetch "$BASE_URL/$ASSET" "$TMP/$ASSET"
fetch "$BASE_URL/$ASSET.sha256" "$TMP/$ASSET.sha256"

expected="$(awk 'NR==1 {print $1; exit}' "$TMP/$ASSET.sha256" | tr 'A-F' 'a-f')"
printf '%s' "$expected" | grep -Eq '^[0-9a-f]{64}$' \
    || die "the published checksum file is not a valid SHA-256 line; refusing to install"
actual="$(sha256_of "$TMP/$ASSET" | tr 'A-F' 'a-f')"
if [ "$actual" != "$expected" ]; then
    die "checksum mismatch
        expected $expected
        actual   $actual
    The download was discarded; nothing was installed."
fi
say "Checksum verified."

mkdir "$TMP/extract"
tar -xzf "$TMP/$ASSET" -C "$TMP/extract" || die "could not unpack $ASSET"
[ -f "$TMP/extract/$BIN" ] || die "the release archive does not contain '$BIN'"

# ───────────────────────────── install ─────────────────────────────

mkdir -p "$DEST_DIR" || die "cannot create $DEST_DIR"
[ -w "$DEST_DIR" ] || die "$DEST_DIR is not writable by you. Choose another folder with --dir, or arrange access yourself: this script never uses sudo."

if [ -e "$DEST" ]; then
    say "Replacing the existing $DEST (the old one is kept as $BIN.old)."
    cp -p "$DEST" "$DEST.old" || die "cannot back up $DEST"
fi

STAGED="$DEST_DIR/.$BIN.new.$$"
cp "$TMP/extract/$BIN" "$STAGED" || die "cannot copy the new binary into $DEST_DIR"
chmod 755 "$STAGED" || { rm -f "$STAGED"; die "cannot make $STAGED executable"; }
# Same directory, so the rename is atomic: an interrupted install never leaves a half-written file.
mv -f "$STAGED" "$DEST" || { rm -f "$STAGED"; die "cannot move the new binary into place at $DEST"; }
say "Installed $DEST"

other="$(command -v "$BIN" 2>/dev/null || true)"
if [ -n "$other" ] && [ "$other" != "$DEST" ]; then
    warn "another command named '$BIN' exists at $other. Whichever directory comes first on PATH wins."
fi

echo
if on_path; then
    say "$DEST_DIR is on your PATH. Next, run:"
else
    say "$DEST_DIR is not on your PATH. Add it yourself (this script does not edit shell files), for example:"
    say "  export PATH=\"$DEST_DIR:\$PATH\""
    say "Put that line in your shell's startup file, open a NEW terminal, then run:"
fi
say "  work --help"
say "  work setup"
say "WORK needs Git and Claude Code (logged in) for the Claude workflows; both are installed separately."
say "For the clipboard on Linux install wl-clipboard (Wayland) or xclip / xsel (X11)."
