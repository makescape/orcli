#!/usr/bin/env bash
# Builds codecli and the codeharness daemon from local checkouts and installs both, so that
# `codecli` starts the app from any terminal. Linux and macOS; on Windows, scripts/install.cmd.
#
# Installs, under the codecli folder (CODECLI_HOME, else ~/Library/Application Support/codecli
# on macOS, $XDG_DATA_HOME/codecli or ~/.local/share/codecli on Linux):
#   bin/codecli                             the app
#   harness/<version>+<commit>-local/       a harness package: harness.json and bin/codeharnessd
#   harness/current                         the name of that package
# and links ~/.local/bin/codecli to the app. Run it again after a change to rebuild and replace.
#
#   scripts/install.sh [--harness <dir>] [--home <dir>] [--debug] [--skip-harness] [--no-link]
#
#   --harness <dir>   the codeharness checkout to build the daemon from (default: ../codeharness)
#   --home <dir>      the codecli folder (default: see above)
#   --debug           build both in the dev profile: faster to compile, slower to run
#   --skip-harness    only rebuild and install codecli; keep the installed harness
#   --no-link         do not link ~/.local/bin/codecli
set -euo pipefail

step() { printf '\033[33m==> %s\033[0m\n' "$1"; }
fail() { printf 'erreur : %s\n' "$1" >&2; exit 1; }
usage() { sed -n '2,19p' "$0" | sed 's/^# \{0,1\}//'; }

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
harness="" home="${CODECLI_HOME:-}" flavor=release skip_harness=0 link=1
while [ $# -gt 0 ]; do
    case "$1" in
        --harness) [ $# -ge 2 ] || fail "--harness attend un dossier"; harness="$2"; shift 2 ;;
        --home) [ $# -ge 2 ] || fail "--home attend un dossier"; home="$2"; shift 2 ;;
        --debug) flavor=debug; shift ;;
        --skip-harness) skip_harness=1; shift ;;
        --no-link) link=0; shift ;;
        -h|--help) usage; exit 0 ;;
        *) fail "option inconnue : $1 (voir --help)" ;;
    esac
done

system="$(uname -s)"
case "$system" in
    Darwin|Linux) ;;
    MINGW*|MSYS*|CYGWIN*) fail "sous Windows, lance scripts\\install.cmd" ;;
    *) fail "système non pris en charge : $system (Linux ou macOS)" ;;
esac
# The folder codecli itself looks for (src/install.rs): both must agree.
if [ -z "$home" ]; then
    [ -n "${HOME:-}" ] || fail "HOME n'est pas défini : donne --home <dossier>"
    if [ "$system" = Darwin ]; then
        home="$HOME/Library/Application Support/codecli"
    else
        home="${XDG_DATA_HOME:-$HOME/.local/share}/codecli"
    fi
fi
command -v cargo >/dev/null 2>&1 || fail "cargo est introuvable : installe Rust (https://rustup.rs) puis relance ce script"

build_args=(build --locked)
[ "$flavor" = release ] && build_args+=(--release)

# A file put in place by a rename: a running program keeps the file it started from.
put() {
    local from="$1" to="$2" mode="$3"
    [ -f "$from" ] || fail "$from introuvable après la compilation"
    mkdir -p "$(dirname "$to")"
    cp "$from" "$to.new.$$"
    chmod "$mode" "$to.new.$$"
    mv -f "$to.new.$$" "$to"
}

# The value of a "key": "text" pair of a small JSON file, without a JSON tool.
json_text() {
    sed -n "s/.*\"$2\"[[:space:]]*:[[:space:]]*\"\\([^\"]*\\)\".*/\\1/p" "$1" | head -n 1
}

step "Compilation de codecli ($flavor)"
(cd "$root" && cargo "${build_args[@]}")
put "$root/target/$flavor/codecli" "$home/bin/codecli" 755

if [ "$skip_harness" = 0 ]; then
    [ -n "$harness" ] || harness="$root/../codeharness"
    [ -f "$harness/Cargo.toml" ] || fail "dépôt codeharness introuvable dans $harness : donne --harness <dossier>"
    harness="$(cd "$harness" && pwd)"

    # The package says what it is: the workspace version, the commit, and the RPC protocol of the source.
    version="$(sed -n 's/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$harness/Cargo.toml" | head -n 1)"
    [ -n "$version" ] || fail "version du workspace codeharness illisible"
    protocol="$(sed -n 's/.*PROTOCOL_VERSION:[[:space:]]*u32[[:space:]]*=[[:space:]]*\([0-9][0-9]*\).*/\1/p' \
        "$harness/host/codeharness-rpc/src/lib.rs" | head -n 1)"
    [ -n "$protocol" ] || fail "protocole RPC de codeharness illisible"
    commit="$(git -C "$harness" rev-parse --short=7 HEAD 2>/dev/null || true)"
    build="$version+${commit:-inconnu}"
    name="$build-local"

    step "Compilation de codeharnessd ($flavor) depuis $harness"
    # Baked into the daemon, so that it reports the build its manifest names.
    (cd "$harness" && CODEHARNESS_BUILD_ID="$build" cargo "${build_args[@]}" -p codeharness-host --bin codeharnessd)

    step "Installation du harness $build"
    package="$home/harness/$name"
    put "$harness/target/$flavor/codeharnessd" "$package/bin/codeharnessd" 755

    # The Claude engine needs its bridge beside the daemon; it is built apart, with Bun, per system.
    sdk_manifest="$harness/claude-sdk/dist/manifest.json"
    host="$(rustc -vV 2>/dev/null | sed -n 's/^host: //p')"
    if [ -f "$sdk_manifest" ] && [ "$(json_text "$sdk_manifest" target)" = "$host" ]; then
        put "$harness/claude-sdk/dist/$(json_text "$sdk_manifest" executable)" \
            "$package/bin/codeharness-claude-sdk" 755
    else
        printf '    pont Claude SDK absent pour %s : le moteur Claude ne démarrera pas. Pour l’ajouter : cd %s/claude-sdk && bun install && bun run build, puis relance ce script\n' \
            "${host:-ce système}" "$harness"
    fi

    cat > "$package/harness.json.new.$$" <<EOF
{
  "format": 1,
  "id": "codeharness",
  "name": "Codeharness",
  "version": "$build",
  "launch": { "protocol": 1, "program": "bin/codeharnessd", "args": ["--stdio"] },
  "rpcProtocol": $protocol
}
EOF
    mv -f "$package/harness.json.new.$$" "$package/harness.json"
    printf '%s\n' "$name" > "$home/harness/current.new.$$"
    mv -f "$home/harness/current.new.$$" "$home/harness/current"
fi

if [ "$link" = 1 ]; then
    links="$HOME/.local/bin"
    mkdir -p "$links"
    ln -sf "$home/bin/codecli" "$links/codecli"
    case ":$PATH:" in
        *":$links:"*) ;;
        *) printf '    %s n’est pas dans PATH : ajoute à ton profil de shell\n      export PATH="%s:$PATH"\n' "$links" "$links" ;;
    esac
fi

installed="$("$home/bin/codecli" --version)"
printf '\n\033[32m%s installé dans %s\033[0m\n' "$installed" "$home/bin"
if [ "$link" = 1 ]; then
    echo 'Lance-le avec : codecli'
else
    echo "Lance-le avec : \"$home/bin/codecli\""
fi
