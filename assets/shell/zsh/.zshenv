# Fenstr zsh integration. Fenstr writes this file on start: edits are lost.
#
# Fenstr starts zsh with ZDOTDIR pointing here. Each file reads your own file
# of the same name (from your ZDOTDIR, or $HOME), and .zshrc then puts your
# ZDOTDIR back and adds Fenstr's hooks. Your dotfiles are never modified.

__fenstr_ours="$ZDOTDIR"
if (( ${+FENSTR_ORIG_ZDOTDIR} )); then ZDOTDIR="$FENSTR_ORIG_ZDOTDIR"; else unset ZDOTDIR; fi
[[ -r "${ZDOTDIR:-$HOME}/.zshenv" ]] && source "${ZDOTDIR:-$HOME}/.zshenv"
if [[ -o interactive ]]; then
    # Your .zshenv may have set ZDOTDIR: remember it, and keep ours for now.
    if (( ${+ZDOTDIR} )); then FENSTR_ORIG_ZDOTDIR="$ZDOTDIR"; else unset FENSTR_ORIG_ZDOTDIR; fi
    ZDOTDIR="$__fenstr_ours"
else
    unset FENSTR_ORIG_ZDOTDIR FENSTR_STARSHIP_CONFIG FENSTR_USE_STARSHIP
fi
unset __fenstr_ours
