# Fenstr zsh integration (login shells). Fenstr writes this file on start.
__fenstr_ours="$ZDOTDIR"
if (( ${+FENSTR_ORIG_ZDOTDIR} )); then ZDOTDIR="$FENSTR_ORIG_ZDOTDIR"; else unset ZDOTDIR; fi
[[ -r "${ZDOTDIR:-$HOME}/.zprofile" ]] && source "${ZDOTDIR:-$HOME}/.zprofile"
if (( ${+ZDOTDIR} )); then FENSTR_ORIG_ZDOTDIR="$ZDOTDIR"; else unset FENSTR_ORIG_ZDOTDIR; fi
ZDOTDIR="$__fenstr_ours"
unset __fenstr_ours
