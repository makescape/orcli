#!/usr/bin/env bash
# Removes what scripts/install.sh installed. Linux and macOS.
#
#   scripts/uninstall.sh [--home <dir>] [--purge]
#
#   --home <dir>   the termorcli folder (default: the one install.sh uses)
#   --purge        also delete the data: sessions, journal, accounts, history (kept by default,
#                  so that a later install finds them)
set -euo pipefail

# Every message exists in English and in French, as in termorcli itself (src/i18n.rs): English
# unless TERMORCLI_LANG is fr.
t() { if [ "${TERMORCLI_LANG:-}" = fr ]; then printf '%s' "$2"; else printf '%s' "$1"; fi; }
step() { printf '\033[33m==> %s\033[0m\n' "$1"; }
fail() { printf '%s%s\n' "$(t 'error: ' 'erreur : ')" "$1" >&2; exit 1; }
usage() {
    if [ "${TERMORCLI_LANG:-}" != fr ]; then
        sed -n '2,9p' "$0" | sed 's/^# \{0,1\}//'
        return
    fi
    cat <<'EOF'
Supprime ce que scripts/install.sh a installé. Linux et macOS.

  scripts/uninstall.sh [--home <dossier>] [--purge]

  --home <dossier>   le dossier de termorcli (défaut : celui qu'utilise install.sh)
  --purge            supprime aussi les données : sessions, journal, comptes, historique (gardées
                     par défaut, pour qu'une installation ultérieure les retrouve)
EOF
}

home="${TERMORCLI_HOME:-}" purge=0
while [ $# -gt 0 ]; do
    case "$1" in
        --home) [ $# -ge 2 ] || fail "$(t "--home expects a folder" "--home attend un dossier")"; home="$2"; shift 2 ;;
        --purge) purge=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) fail "$(t "unknown option: $1 (see --help)" "option inconnue : $1 (voir --help)")" ;;
    esac
done

# The folder install.sh and termorcli (src/install.rs) use.
if [ -z "$home" ]; then
    [ -n "${HOME:-}" ] || fail "$(t "HOME is not set: give --home <folder>" "HOME n'est pas défini : donne --home <dossier>")"
    if [ "$(uname -s)" = Darwin ]; then
        home="$HOME/Library/Application Support/termorcli"
    else
        home="${XDG_DATA_HOME:-$HOME/.local/share}/termorcli"
    fi
fi
[ -d "$home" ] || fail "$(t "no installation in $home" "aucune installation dans $home")"

# The link install.sh made, only if it still points at this installation.
link="${HOME:-}/.local/bin/termorcli"
if [ -L "$link" ] && [ "$(readlink "$link")" = "$home/bin/termorcli" ]; then
    step "$(t "Removing the link $link" "Suppression du lien $link")"
    rm -f "$link"
fi

# The shared daemon outlives termorcli: stopped before its program goes.
if pkill -f "^$home/harness/[^/]*/bin/termorch-kerneld --data " 2>/dev/null; then
    step "$(t "Stopping the harness running in the background" "Arrêt du harness lancé en arrière-plan")"
fi

step "$(t "Removing termorcli and the harness from $home" "Suppression de termorcli et du harness dans $home")"
rm -rf "${home:?}/bin" "${home:?}/harness" "${home:?}/debug.log"

if [ "$purge" = 1 ]; then
    step "$(t "Removing the data in $home" "Suppression des données dans $home")"
    rm -rf "$home"
else
    # An empty folder goes; data stays where a later install finds it.
    rmdir "$home" 2>/dev/null || printf "$(t '    data kept in %s (--purge to delete it)' '    données conservées dans %s (--purge pour les supprimer)')\n" "$home"
fi
printf "\n\033[32m$(t 'termorcli uninstalled' 'termorcli désinstallé')\033[0m\n"
