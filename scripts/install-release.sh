#!/usr/bin/env bash
# Installs or updates orcli and its harness from a published release, without Rust or the
# sources. Linux x86_64 for the beta; other systems build from the sources (scripts/install.sh).
#
#   curl -fsSL https://github.com/makescape/orcli/releases/latest/download/install.sh | bash
#   bash install.sh [--version <tag>] [--home <dir>] [--no-link]
#
# Downloads orcli-<target>.tar.gz and SHA256SUMS and checks the archive, then has the new
# orcli install its harness (`orcli harness update`: the newest package of its RPC protocol
# published on the releases of makescape/orcharness, checked against its SHA256SUMS and harness.json)
# before orcli itself is put in place. Any refusal keeps the previous installation. Run it
# again to update.
#
# Installs, under the orcli folder (ORCLI_HOME, else $XDG_DATA_HOME/orcli or
# ~/.local/share/orcli), bin/orcli, harness/<build>/ and harness/current, and links
# ~/.local/bin/orcli. ORCLI_RELEASE_URL replaces the download address (tests, mirrors);
# ORCLI_HARNESS_RELEASES, the harness release list `harness update` reads.
set -euo pipefail

t() { if [ "${ORCLI_LANG:-}" = fr ]; then printf '%s' "$2"; else printf '%s' "$1"; fi; }
step() { printf '\033[33m==> %s\033[0m\n' "$1"; }
fail() { printf '%s%s\n' "$(t 'error: ' 'erreur : ')" "$1" >&2; exit 1; }

repo="https://github.com/makescape/orcli/releases"
tag="" home="${ORCLI_HOME:-}" link=1
while [ $# -gt 0 ]; do
    case "$1" in
        --version) [ $# -ge 2 ] || fail "$(t "--version expects a tag" "--version attend un tag")"; tag="$2"; shift 2 ;;
        --home) [ $# -ge 2 ] || fail "$(t "--home expects a folder" "--home attend un dossier")"; home="$2"; shift 2 ;;
        --no-link) link=0; shift ;;
        -h|--help) sed -n '2,16p' "${BASH_SOURCE[0]:-$0}" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) fail "$(t "unknown option: $1 (see --help)" "option inconnue : $1 (voir --help)")" ;;
    esac
done
if [ -n "${ORCLI_RELEASE_URL:-}" ]; then
    base="$ORCLI_RELEASE_URL"
elif [ -n "$tag" ]; then
    base="$repo/download/$tag"
else
    base="$repo/latest/download"
fi

case "$(uname -s)-$(uname -m)" in
    Linux-x86_64) target=x86_64-unknown-linux-gnu ;;
    *) fail "$(t "no published build for $(uname -s) $(uname -m) yet: build from the sources (scripts/install.sh of the orcli repository)" \
        "pas encore de version publiée pour $(uname -s) $(uname -m) : compile depuis les sources (scripts/install.sh du dépôt orcli)")" ;;
esac
[ -n "$home" ] || {
    [ -n "${HOME:-}" ] || fail "$(t "HOME is not set: give --home <folder>" "HOME n'est pas défini : donne --home <dossier>")"
    home="${XDG_DATA_HOME:-$HOME/.local/share}/orcli"
}
command -v curl >/dev/null 2>&1 || fail "$(t "curl not found" "curl est introuvable")"
command -v tar >/dev/null 2>&1 || fail "$(t "tar not found" "tar est introuvable")"
sum() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }

work="$(mktemp -d)"
trap 'rm -rf "$work" "$home/bin/orcli.new.$$"' EXIT

step "$(t "Downloading from $base" "Téléchargement depuis $base")"
for file in SHA256SUMS "orcli-$target.tar.gz"; do
    curl -fsSL --retry 2 -o "$work/$file" "$base/$file" || fail "$(t "cannot download $base/$file" "impossible de télécharger $base/$file")"
done

step "$(t "Checking the downloads" "Vérification des téléchargements")"
for file in "orcli-$target.tar.gz"; do
    expected="$(awk -v name="$file" '$2 == name || $2 == "*" name { print $1 }' "$work/SHA256SUMS")"
    [ -n "$expected" ] || fail "$(t "$file is not in SHA256SUMS" "$file n'est pas dans SHA256SUMS")"
    [ "$(sum "$work/$file")" = "$expected" ] || fail "$(t "$file does not match its SHA-256: nothing was changed" "$file ne correspond pas à son SHA-256 : rien n'a été changé")"
done
mkdir -p "$work/app"
tar -xzf "$work/orcli-$target.tar.gz" -C "$work/app"
cli="$(find "$work/app" -type f -name orcli | head -n 1)"
[ -x "$cli" ] || fail "$(t "unexpected archive layout" "contenu d'archive inattendu")"

step "$(t "Installing the harness of this orcli" "Installation du harness de ce orcli")"
mkdir -p "$home/bin" "$home/harness"
ORCLI_HOME="$home" "$cli" harness update \
    || fail "$(t "no harness installed: the previous installation stays in place" "aucun harness installé : l'installation précédente reste en place")"

step "$(t "Installing orcli" "Installation de orcli")"
cp "$cli" "$home/bin/orcli.new.$$"
chmod 755 "$home/bin/orcli.new.$$"
mv -f "$home/bin/orcli.new.$$" "$home/bin/orcli"

if [ "$link" = 1 ]; then
    links="$HOME/.local/bin"
    mkdir -p "$links"
    ln -sf "$home/bin/orcli" "$links/orcli"
    case ":$PATH:" in
        *":$links:"*) ;;
        *) printf "$(t '    %s is not in PATH: add to your shell profile' '    %s n’est pas dans PATH : ajoute à ton profil de shell')\n      export PATH=\"%s:\$PATH\"\n" "$links" "$links" ;;
    esac
fi
printf "\n\033[32m$(t '%s installed in %s' '%s installé dans %s')\033[0m\n" "$("$home/bin/orcli" --version)" "$home/bin"
echo "$(t 'Run it with:' 'Lance-le avec :') orcli"
