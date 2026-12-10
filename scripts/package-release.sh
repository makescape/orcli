#!/usr/bin/env bash
# Builds what a orcli release publishes for this system, into <out> (default dist/release):
#   orcli-<target>.tar.gz        the app, in a folder orcli-<version>-<target>/
#   SHA256SUMS                       its sum
#   install.sh                       the online installer (scripts/install-release.sh)
# The harness is not part of it: each version is published on the releases of makescape/orcharness,
# where `orcli harness update` takes it.
#
#   scripts/package-release.sh [--out <dir>]
set -euo pipefail

step() { printf '\033[33m==> %s\033[0m\n' "$1"; }
fail() { printf 'error: %s\n' "$1" >&2; exit 1; }

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
out="$root/dist/release"
while [ $# -gt 0 ]; do
    case "$1" in
        --out) [ $# -ge 2 ] || fail "--out expects a folder"; out="$2"; shift 2 ;;
        -h|--help) sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) fail "unknown option: $1 (see --help)" ;;
    esac
done
target="$(rustc -vV | sed -n 's/^host: //p')"
version="$(sed -n 's/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$root/Cargo.toml" | head -n 1)"
sums() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }

# Published binaries name no folder of the machine that built them (the builder's home, in the
# paths of the sources and of Cargo's registry, would name its user).
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/build"
# A release build: `orcli upgrade` may replace it (a source build is never replaced).
export ORCLI_RELEASE_BUILD=1

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
rm -rf "$out"
mkdir -p "$out"

step "Building orcli $version ($target)"
(cd "$root" && cargo build --release --locked)
app="orcli-$version-$target"
mkdir -p "$work/$app"
cp "$root/target/release/orcli" "$work/$app/orcli"
cp "$root/README.md" "$work/$app/README.md"
cp "$root/LICENSE" "$work/$app/LICENSE"
tar -czf "$out/orcli-$target.tar.gz" -C "$work" "$app"

! grep -q -a "$HOME" "$root/target/release/orcli" || fail "orcli still names $HOME"
(cd "$out" && sums "orcli-$target.tar.gz" > SHA256SUMS)
cp "$root/scripts/install-release.sh" "$out/install.sh"
step "Release files in $out"
ls -l "$out"
