#!/usr/bin/env bash
# Installs or updates termorcli and its harness from a published release, without Rust or the
# sources. Linux x86_64 for the beta; other systems build from the sources (scripts/install.sh).
#
#   curl -fsSL https://github.com/makescape/termorcli/releases/latest/download/install.sh | bash
#   bash install.sh [--version <tag>] [--home <dir>] [--no-link]
#
# Downloads termorcli-<target>.tar.gz and SHA256SUMS and checks the archive, then has the new
# termorcli install its harness (`termorcli harness update`: the newest package of its RPC protocol
# published on the releases of makescape/termorch, checked against its SHA256SUMS and harness.json)
# before termorcli itself is put in place. Any refusal keeps the previous installation. Run it
# again to update.
#
# Installs, under the termorcli folder (TERMORCLI_HOME, else $XDG_DATA_HOME/termorcli or
# ~/.local/share/termorcli), bin/termorcli, harness/<build>/ and harness/current, and links
# ~/.local/bin/termorcli. TERMORCLI_RELEASE_URL replaces the download address (tests, mirrors);
# TERMORCLI_HARNESS_RELEASES, the harness release list `harness update` reads.
set -euo pipefail

t() { if [ "${TERMORCLI_LANG:-}" = fr ]; then printf '%s' "$2"; else printf '%s' "$1"; fi; }
step() { printf '\033[33m==> %s\033[0m\n' "$1"; }
fail() { printf '%s%s\n' "$(t 'error: ' 'erreur : ')" "$1" >&2; exit 1; }

repo="https://github.com/makescape/termorcli/releases"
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
trap 'rm -rf "$work" "$home/bin/termorcli.new.$$"' EXIT

step "$(t "Downloading from $base" "Téléchargement depuis $base")"
for file in SHA256SUMS "termorcli-$target.tar.gz"; do
    curl -fsSL --retry 2 -o "$work/$file" "$base/$file" || fail "$(t "cannot download $base/$file" "impossible de télécharger $base/$file")"
done

step "$(t "Checking the downloads" "Vérification des téléchargements")"
for file in "termorcli-$target.tar.gz"; do
    expected="$(awk -v name="$file" '$2 == name || $2 == "*" name { print $1 }' "$work/SHA256SUMS")"
    [ -n "$expected" ] || fail "$(t "$file is not in SHA256SUMS" "$file n'est pas dans SHA256SUMS")"
    [ "$(sum "$work/$file")" = "$expected" ] || fail "$(t "$file does not match its SHA-256: nothing was changed" "$file ne correspond pas à son SHA-256 : rien n'a été changé")"
done
mkdir -p "$work/app"
tar -xzf "$work/termorcli-$target.tar.gz" -C "$work/app"
cli="$(find "$work/app" -type f -name termorcli | head -n 1)"
[ -x "$cli" ] || fail "$(t "unexpected archive layout" "contenu d'archive inattendu")"

step "$(t "Installing the harness of this termorcli" "Installation du harness de ce termorcli")"
mkdir -p "$home/bin" "$home/harness"
TERMORCLI_HOME="$home" "$cli" harness update \
    || fail "$(t "no harness installed: the previous installation stays in place" "aucun harness installé : l'installation précédente reste en place")"

step "$(t "Installing termorcli" "Installation de termorcli")"
cp "$cli" "$home/bin/termorcli.new.$$"
chmod 755 "$home/bin/termorcli.new.$$"
mv -f "$home/bin/termorcli.new.$$" "$home/bin/termorcli"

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
