#!/usr/bin/env bash
# Builds what a termorcli release publishes for this system, into <out> (default dist/release):
#   termorcli-<target>.tar.gz        the app, in a folder termorcli-<version>-<target>/
#   termorcharness-<target>.tar.gz   the harness package (scripts-package.ts of termorcharness)
#   SHA256SUMS                       the sums of both archives
#   install.sh                       the online installer (scripts/install-release.sh)
# The harness checkout must be clean at its release tag: a `.dirty` build is refused.
#
#   scripts/package-release.sh [--harness <dir>] [--out <dir>]
set -euo pipefail

step() { printf '\033[33m==> %s\033[0m\n' "$1"; }
fail() { printf 'error: %s\n' "$1" >&2; exit 1; }

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
harness="$root/../termorcharness" out="$root/dist/release"
while [ $# -gt 0 ]; do
    case "$1" in
        --harness) [ $# -ge 2 ] || fail "--harness expects a folder"; harness="$2"; shift 2 ;;
        --out) [ $# -ge 2 ] || fail "--out expects a folder"; out="$2"; shift 2 ;;
        -h|--help) sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) fail "unknown option: $1 (see --help)" ;;
    esac
done
[ -f "$harness/scripts-package.ts" ] || fail "termorcharness checkout not found in $harness: give --harness <folder>"
harness="$(cd "$harness" && pwd)"
command -v bun >/dev/null 2>&1 || fail "bun not found: the harness package is built with Bun"
target="$(rustc -vV | sed -n 's/^host: //p')"
version="$(sed -n 's/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$root/Cargo.toml" | head -n 1)"
sums() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }

# Published binaries name no folder of the machine that built them (the builder's home, in the
# paths of the sources and of Cargo's registry, would name its user).
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/build"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
rm -rf "$out"
mkdir -p "$out"

step "Building termorcli $version ($target)"
(cd "$root" && cargo build --release --locked)
app="termorcli-$version-$target"
mkdir -p "$work/$app"
cp "$root/target/release/termorcli" "$work/$app/termorcli"
cp "$root/README.md" "$work/$app/README.md"
cp "$root/LICENSE" "$work/$app/LICENSE"
tar -czf "$out/termorcli-$target.tar.gz" -C "$work" "$app"

step "Building the harness package from $harness"
(cd "$harness/claude-sdk" && bun install --frozen-lockfile && bun run build) >&2
archive="$(cd "$harness" && bun scripts-package.ts --archive --out "$work/harness")"
case "$archive" in *.dirty.*) fail "the harness build $archive is dirty: commit or stash its changes" ;; esac
cp "$archive" "$out/termorcharness-$target.tar.gz"

step "Checking that this termorcli runs that package"
mkdir -p "$work/check"
tar -xzf "$out/termorcharness-$target.tar.gz" -C "$work/check"
"$root/target/release/termorcli" check-package "$work/check"

for binary in "$root/target/release/termorcli" "$work/check/bin/termorcharnessd"; do
    ! grep -q -a "$HOME" "$binary" || fail "$binary still names $HOME"
done
(cd "$out" && sums "termorcli-$target.tar.gz" "termorcharness-$target.tar.gz" > SHA256SUMS)
cp "$root/scripts/install-release.sh" "$out/install.sh"
step "Release files in $out"
ls -l "$out"
