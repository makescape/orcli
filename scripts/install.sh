#!/usr/bin/env bash
# Builds termorcli and the termorcharness daemon from local checkouts and installs both, so that
# `termorcli` starts the app from any terminal. Linux and macOS; on Windows, scripts/install.cmd.
#
# Installs, under the termorcli folder (TERMORCLI_HOME, else ~/Library/Application Support/termorcli
# on macOS, $XDG_DATA_HOME/termorcli or ~/.local/share/termorcli on Linux):
#   bin/termorcli                           the app
#   harness/<version>+<commit>-local/       a harness package: harness.json and bin/termorcharnessd
#   harness/current                         the name of that package
# and links ~/.local/bin/termorcli to the app. Run it again after a change to rebuild and replace.
#
#   scripts/install.sh [--harness <dir>] [--home <dir>] [--debug] [--skip-harness] [--no-link]
#
#   --harness <dir>   the termorcharness checkout to build the daemon from (default: ../termorcharness)
#   --home <dir>      the termorcli folder (default: see above)
#   --debug           build both in the dev profile: faster to compile, slower to run
#   --skip-harness    only rebuild and install termorcli; keep the installed harness (refused if its RPC protocol differs)
#   --no-link         do not link ~/.local/bin/termorcli
set -euo pipefail

step() { printf '\033[33m==> %s\033[0m\n' "$1"; }
fail() { printf 'erreur : %s\n' "$1" >&2; exit 1; }
usage() { sed -n '2,19p' "$0" | sed 's/^# \{0,1\}//'; }

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
harness="" home="${TERMORCLI_HOME:-}" flavor=release skip_harness=0 link=1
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
# The folder termorcli itself looks for (src/install.rs): both must agree.
if [ -z "$home" ]; then
    [ -n "${HOME:-}" ] || fail "HOME n'est pas défini : donne --home <dossier>"
    if [ "$system" = Darwin ]; then
        home="$HOME/Library/Application Support/termorcli"
    else
        home="${XDG_DATA_HOME:-$HOME/.local/share}/termorcli"
    fi
fi
command -v cargo >/dev/null 2>&1 || fail "cargo est introuvable : installe Rust (https://rustup.rs) puis relance ce script"

build_args=(build --locked)
[ "$flavor" = release ] && build_args+=(--release)

# A file put in place by a rename: a running program keeps the file it started from.
stage() {
    local from="$1" to="$2" mode="$3"
    [ -f "$from" ] || fail "$from introuvable après la compilation"
    mkdir -p "$(dirname "$to")"
    cp "$from" "$to.new.$$"
    chmod "$mode" "$to.new.$$"
}

put() {
    stage "$@"
    mv -f "$2.new.$$" "$2"
}

# The value of a "key": "text" pair of a small JSON file, without a JSON tool.
json_text() {
    sed -n "s/.*\"$2\"[[:space:]]*:[[:space:]]*\"\\([^\"]*\\)\".*/\\1/p" "$1" | head -n 1
}

step "Compilation de termorcli ($flavor)"
(cd "$root" && cargo "${build_args[@]}")
# Put in place last: the new termorcli first checks the harness it will run, and a refusal
# keeps the installed pair as it was. So does a copy that fails: with a new harness, what can
# fail is written first, each file beside its place, and two renames then switch the pair.
cli="$root/target/$flavor/termorcli"
[ -f "$cli" ] || fail "$cli introuvable après la compilation"

if [ "$skip_harness" = 0 ]; then
    [ -n "$harness" ] || harness="$root/../termorcharness"
    [ -f "$harness/Cargo.toml" ] || fail "dépôt termorcharness introuvable dans $harness : donne --harness <dossier>"
    harness="$(cd "$harness" && pwd)"

    # The package says what it is: the workspace version, the commit, and the RPC protocol of the source.
    version="$(sed -n 's/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$harness/Cargo.toml" | head -n 1)"
    [ -n "$version" ] || fail "version du workspace termorcharness illisible"
    protocol="$(sed -n 's/.*PROTOCOL_VERSION:[[:space:]]*u32[[:space:]]*=[[:space:]]*\([0-9][0-9]*\).*/\1/p' \
        "$harness/host/termorcharness-rpc/src/lib.rs" | head -n 1)"
    [ -n "$protocol" ] || fail "protocole RPC de termorcharness illisible"
    commit="$(git -C "$harness" rev-parse --short=7 HEAD 2>/dev/null || true)"
    build="$version+${commit:-inconnu}"
    name="$build-local"

    step "Compilation de termorcharnessd ($flavor) depuis $harness"
    # Baked into the daemon, so that it reports the build its manifest names.
    (cd "$harness" && TERMORCHARNESS_BUILD_ID="$build" cargo "${build_args[@]}" -p termorcharness-host --bin termorcharnessd)

    # Staged beside the packages, checked by the new termorcli, then put in place.
    package="$home/harness/$name"
    staging="$home/harness/.staging.$$"
    rm -rf "$staging"
    trap 'rm -rf "$staging"' EXIT
    put "$harness/target/$flavor/termorcharnessd" "$staging/bin/termorcharnessd" 755

    # The Claude engine needs its bridge beside the daemon; it is built apart, with Bun, per system.
    sdk_manifest="$harness/claude-sdk/dist/manifest.json"
    host="$(rustc -vV 2>/dev/null | sed -n 's/^host: //p')"
    if [ -f "$sdk_manifest" ] && [ "$(json_text "$sdk_manifest" target)" = "$host" ]; then
        put "$harness/claude-sdk/dist/$(json_text "$sdk_manifest" executable)" \
            "$staging/bin/termorcharness-claude-sdk" 755
        # The daemon takes a bridge only with its bridge.json beside it, naming it and its sha256.
        put "$harness/claude-sdk/dist/bridge.json" "$staging/bin/bridge.json" 644
        if command -v sha256sum >/dev/null 2>&1; then
            digest="$(sha256sum "$staging/bin/termorcharness-claude-sdk" | cut -d' ' -f1)"
        else
            digest="$(shasum -a 256 "$staging/bin/termorcharness-claude-sdk" | cut -d' ' -f1)"
        fi
        [ "$(json_text "$staging/bin/bridge.json" executable)" = termorcharness-claude-sdk ] \
            && [ "$(json_text "$staging/bin/bridge.json" sha256)" = "$digest" ] \
            || fail "le bridge.json de $harness/claude-sdk/dist ne correspond pas au pont : relance bun run build dans claude-sdk"
    else
        printf '    pont Claude SDK absent pour %s : le moteur Claude ne démarrera pas. Pour l’ajouter : cd %s/claude-sdk && bun install && bun run build, puis relance ce script\n' \
            "${host:-ce système}" "$harness"
    fi

    cat > "$staging/harness.json" <<EOF
{
  "format": 1,
  "id": "termorcharness",
  "name": "Termorcharness",
  "version": "$build",
  "launch": { "protocol": 1, "program": "bin/termorcharnessd", "args": ["--stdio"] },
  "rpcProtocol": $protocol
}
EOF

    step "Vérification du protocole RPC du harness $build"
    "$cli" check-package "$staging" || fail "harness refusé par ce termorcli : l'installation précédente reste en place"

    step "Installation du harness $build"
    trap 'rm -rf "$staging" "$home/bin/termorcli.new.$$" "$home/harness/current.new.$$"' EXIT
    stage "$cli" "$home/bin/termorcli" 755
    for file in bin/termorcharnessd bin/termorcharness-claude-sdk; do
        if [ -f "$staging/$file" ]; then put "$staging/$file" "$package/$file" 755; fi
    done
    if [ -f "$staging/bin/bridge.json" ]; then put "$staging/bin/bridge.json" "$package/bin/bridge.json" 644; fi
    put "$staging/harness.json" "$package/harness.json" 644
    printf '%s\n' "$name" > "$home/harness/current.new.$$"
    mv -f "$home/harness/current.new.$$" "$home/harness/current"
    mv -f "$home/bin/termorcli.new.$$" "$home/bin/termorcli"
    rm -rf "$staging"
    # Only the package just installed stays: the others are no longer reachable from `current`.
    for old in "$home/harness"/*/; do
        old="${old%/}"
        [ "$(basename "$old")" = "$name" ] || [ ! -f "$old/harness.json" ] || rm -rf "$old"
    done
else
    if [ -f "$home/harness/current" ]; then
        # The harness stays: the new termorcli must speak its protocol.
        step "Vérification du protocole RPC du harness installé"
        active="$home/harness/$(head -n 1 "$home/harness/current")"
        "$cli" check-package "$active" || fail "harness installé refusé par ce termorcli : l'installation précédente reste en place"
    fi
    put "$cli" "$home/bin/termorcli" 755
fi

if [ "$link" = 1 ]; then
    links="$HOME/.local/bin"
    mkdir -p "$links"
    ln -sf "$home/bin/termorcli" "$links/termorcli"
    case ":$PATH:" in
        *":$links:"*) ;;
        *) printf '    %s n’est pas dans PATH : ajoute à ton profil de shell\n      export PATH="%s:$PATH"\n' "$links" "$links" ;;
    esac
fi

installed="$("$home/bin/termorcli" --version)"
printf '\n\033[32m%s installé dans %s\033[0m\n' "$installed" "$home/bin"
if [ "$link" = 1 ]; then
    echo 'Lance-le avec : termorcli'
else
    echo "Lance-le avec : \"$home/bin/termorcli\""
fi
