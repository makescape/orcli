#!/usr/bin/env bash
# Installs or updates termorcli and its harness from a published release, without Rust or the
# sources. Linux x86_64 for the beta; other systems build from the sources (scripts/install.sh).
#
#   curl -fsSL https://github.com/makescape/termorcli-releases/releases/latest/download/install.sh | bash
#   bash install.sh [--version <tag>] [--home <dir>] [--no-link]
#
# Downloads termorcli-<target>.tar.gz, termorcharness-<target>.tar.gz and SHA256SUMS, checks both
# archives against SHA256SUMS and every file of the harness against its harness.json, has the new
# termorcli check the package's RPC protocol, then puts both in place. Any refusal keeps the
# previous installation. Run it again to update.
#
# Installs, under the termorcli folder (TERMORCLI_HOME, else $XDG_DATA_HOME/termorcli or
# ~/.local/share/termorcli), bin/termorcli, harness/<build>/ and harness/current, and links
# ~/.local/bin/termorcli. TERMORCLI_RELEASE_URL replaces the download address (tests, mirrors).
set -euo pipefail

t() { if [ "${TERMORCLI_LANG:-}" = fr ]; then printf '%s' "$2"; else printf '%s' "$1"; fi; }
step() { printf '\033[33m==> %s\033[0m\n' "$1"; }
fail() { printf '%s%s\n' "$(t 'error: ' 'erreur : ')" "$1" >&2; exit 1; }

repo="https://github.com/makescape/termorcli-releases/releases"
tag="" home="${TERMORCLI_HOME:-}" link=1
while [ $# -gt 0 ]; do
    case "$1" in
        --version) [ $# -ge 2 ] || fail "$(t "--version expects a tag" "--version attend un tag")"; tag="$2"; shift 2 ;;
        --home) [ $# -ge 2 ] || fail "$(t "--home expects a folder" "--home attend un dossier")"; home="$2"; shift 2 ;;
        --no-link) link=0; shift ;;
        -h|--help) sed -n '2,16p' "${BASH_SOURCE[0]:-$0}" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) fail "$(t "unknown option: $1 (see --help)" "option inconnue : $1 (voir --help)")" ;;
    esac
done
if [ -n "${TERMORCLI_RELEASE_URL:-}" ]; then
    base="$TERMORCLI_RELEASE_URL"
elif [ -n "$tag" ]; then
    base="$repo/download/$tag"
else
    base="$repo/latest/download"
fi

case "$(uname -s)-$(uname -m)" in
    Linux-x86_64) target=x86_64-unknown-linux-gnu ;;
    *) fail "$(t "no published build for $(uname -s) $(uname -m) yet: build from the sources (scripts/install.sh of the termorcli repository)" \
        "pas encore de version publiée pour $(uname -s) $(uname -m) : compile depuis les sources (scripts/install.sh du dépôt termorcli)")" ;;
esac
[ -n "$home" ] || {
    [ -n "${HOME:-}" ] || fail "$(t "HOME is not set: give --home <folder>" "HOME n'est pas défini : donne --home <dossier>")"
    home="${XDG_DATA_HOME:-$HOME/.local/share}/termorcli"
}
command -v curl >/dev/null 2>&1 || fail "$(t "curl not found" "curl est introuvable")"
command -v tar >/dev/null 2>&1 || fail "$(t "tar not found" "tar est introuvable")"
sum() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }

work="$(mktemp -d)"
staging=""
trap 'rm -rf "$work" ${staging:+"$staging"} "$home/bin/termorcli.new.$$" "$home/harness/current.new.$$"' EXIT

step "$(t "Downloading from $base" "Téléchargement depuis $base")"
for file in SHA256SUMS "termorcli-$target.tar.gz" "termorcharness-$target.tar.gz"; do
    curl -fsSL --retry 2 -o "$work/$file" "$base/$file" || fail "$(t "cannot download $base/$file" "impossible de télécharger $base/$file")"
done

step "$(t "Checking the downloads" "Vérification des téléchargements")"
for file in "termorcli-$target.tar.gz" "termorcharness-$target.tar.gz"; do
    expected="$(awk -v name="$file" '$2 == name || $2 == "*" name { print $1 }' "$work/SHA256SUMS")"
    [ -n "$expected" ] || fail "$(t "$file is not in SHA256SUMS" "$file n'est pas dans SHA256SUMS")"
    [ "$(sum "$work/$file")" = "$expected" ] || fail "$(t "$file does not match its SHA-256: nothing was changed" "$file ne correspond pas à son SHA-256 : rien n'a été changé")"
done
mkdir -p "$work/app" "$work/harness"
tar -xzf "$work/termorcli-$target.tar.gz" -C "$work/app"
tar -xzf "$work/termorcharness-$target.tar.gz" -C "$work/harness"
cli="$(find "$work/app" -type f -name termorcli | head -n 1)"
# The package's files sit at the archive's root (scripts-package.ts).
package="$work/harness"
[ -x "$cli" ] && [ -f "$package/harness.json" ] || fail "$(t "unexpected archive layout" "contenu d'archive inattendu")"

# Every file the manifest pins, by its sha256 (harness.json as scripts-package.ts writes it:
# `"path": {` then `"sha256": "…"` on the next line, under "files").
pinned="$(awk '
    /"files"[[:space:]]*:/ { files = 1; next }
    files && /^[[:space:]]*"[^"]+"[[:space:]]*:[[:space:]]*\{/ { match($0, /"[^"]+"/); path = substr($0, RSTART + 1, RLENGTH - 2); next }
    files && path != "" && /"sha256"/ { match($0, /[0-9a-f]{64}/); print substr($0, RSTART, RLENGTH) "  " path; path = "" }
' "$package/harness.json")"
[ -n "$pinned" ] || fail "$(t "the harness package pins no file" "le paquet harness n'épingle aucun fichier")"
while read -r digest path; do
    [ -f "$package/$path" ] && [ "$(sum "$package/$path")" = "$digest" ] \
        || fail "$(t "harness file $path does not match its harness.json: nothing was changed" "le fichier $path du harness ne correspond pas à son harness.json : rien n'a été changé")"
done <<EOF
$pinned
EOF

step "$(t "Checking the RPC protocol of the harness" "Vérification du protocole RPC du harness")"
"$cli" check-package "$package" || fail "$(t "harness refused by this termorcli: the previous installation stays in place" "harness refusé par ce termorcli : l'installation précédente reste en place")"
build="$(sed -n 's/.*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$package/harness.json" | head -n 1)"
case "$build" in ""|*/*|.*) fail "$(t "invalid harness version: $build" "version du harness invalide : $build")" ;; esac

step "$(t "Installing termorcli and harness $build" "Installation de termorcli et du harness $build")"
mkdir -p "$home/bin" "$home/harness"
staging="$home/harness/.staging.$$"
rm -rf "$staging"
cp -R "$package" "$staging"
cp "$cli" "$home/bin/termorcli.new.$$"
chmod 755 "$home/bin/termorcli.new.$$"
# The same build again (a repair) replaces its folder by two renames, never a half-written one.
if [ -d "$home/harness/$build" ]; then
    mv "$home/harness/$build" "$home/harness/.replaced.$$"
fi
mv "$staging" "$home/harness/$build"
staging=""
rm -rf "$home/harness/.replaced.$$"
printf '%s\n' "$build" > "$home/harness/current.new.$$"
mv -f "$home/harness/current.new.$$" "$home/harness/current"
mv -f "$home/bin/termorcli.new.$$" "$home/bin/termorcli"
# Only the package just installed stays: the others are no longer reachable from `current`.
for old in "$home/harness"/*/; do
    old="${old%/}"
    [ "$(basename "$old")" = "$build" ] || [ ! -f "$old/harness.json" ] || rm -rf "$old"
done

if [ "$link" = 1 ]; then
    links="$HOME/.local/bin"
    mkdir -p "$links"
    ln -sf "$home/bin/termorcli" "$links/termorcli"
    case ":$PATH:" in
        *":$links:"*) ;;
        *) printf "$(t '    %s is not in PATH: add to your shell profile' '    %s n’est pas dans PATH : ajoute à ton profil de shell')\n      export PATH=\"%s:\$PATH\"\n" "$links" "$links" ;;
    esac
fi
printf "\n\033[32m$(t '%s installed in %s' '%s installé dans %s')\033[0m\n" "$("$home/bin/termorcli" --version)" "$home/bin"
echo "$(t 'Run it with:' 'Lance-le avec :') termorcli"
