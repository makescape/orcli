#!/usr/bin/env bash
# Removes what scripts/install.sh installed. Linux and macOS.
#
#   scripts/uninstall.sh [--home <dir>] [--purge]
#
#   --home <dir>   the termorcli folder (default: the one install.sh uses)
#   --purge        also delete the data: sessions, journal, accounts, history (kept by default,
#                  so that a later install finds them)
set -euo pipefail

step() { printf '\033[33m==> %s\033[0m\n' "$1"; }
fail() { printf 'erreur : %s\n' "$1" >&2; exit 1; }
usage() { sed -n '2,9p' "$0" | sed 's/^# \{0,1\}//'; }

home="${TERMORCLI_HOME:-}" purge=0
while [ $# -gt 0 ]; do
    case "$1" in
        --home) [ $# -ge 2 ] || fail "--home attend un dossier"; home="$2"; shift 2 ;;
        --purge) purge=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) fail "option inconnue : $1 (voir --help)" ;;
    esac
done

# The folder install.sh and termorcli (src/install.rs) use.
if [ -z "$home" ]; then
    [ -n "${HOME:-}" ] || fail "HOME n'est pas défini : donne --home <dossier>"
    if [ "$(uname -s)" = Darwin ]; then
        home="$HOME/Library/Application Support/termorcli"
    else
        home="${XDG_DATA_HOME:-$HOME/.local/share}/termorcli"
    fi
fi
[ -d "$home" ] || fail "aucune installation dans $home"

# The link install.sh made, only if it still points at this installation.
link="${HOME:-}/.local/bin/termorcli"
if [ -L "$link" ] && [ "$(readlink "$link")" = "$home/bin/termorcli" ]; then
    step "Suppression du lien $link"
    rm -f "$link"
fi

# The shared daemon outlives termorcli: stopped before its program goes.
if pkill -f "^$home/harness/[^/]*/bin/termorcharnessd --data " 2>/dev/null; then
    step "Arrêt du harness lancé en arrière-plan"
fi

step "Suppression de termorcli et du harness dans $home"
rm -rf "${home:?}/bin" "${home:?}/harness" "${home:?}/debug.log"

if [ "$purge" = 1 ]; then
    step "Suppression des données dans $home"
    rm -rf "$home"
else
    # An empty folder goes; data stays where a later install finds it.
    rmdir "$home" 2>/dev/null || printf '    données conservées dans %s (--purge pour les supprimer)\n' "$home"
fi
printf '\n\033[32mtermorcli désinstallé\033[0m\n'
