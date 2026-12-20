# Fenstr zsh integration. Fenstr writes this file on start: edits are lost.

# From here on zsh reads your files directly (.zlogin included).
if (( ${+FENSTR_ORIG_ZDOTDIR} )); then ZDOTDIR="$FENSTR_ORIG_ZDOTDIR"; else unset ZDOTDIR; fi
unset FENSTR_ORIG_ZDOTDIR
[[ -r "${ZDOTDIR:-$HOME}/.zshrc" ]] && source "${ZDOTDIR:-$HOME}/.zshrc"

if [[ -z "${__fenstr_installed-}" ]]; then
__fenstr_installed=1

# Fenstr's prompt config wins over one exported by your .zshrc.
if [[ -n "${FENSTR_STARSHIP_CONFIG-}" ]]; then
    export STARSHIP_CONFIG="$FENSTR_STARSHIP_CONFIG"
fi
if [[ "${FENSTR_USE_STARSHIP-}" == 1 && -z "${STARSHIP_SHELL-}" ]] && (( ${+commands[starship]} )); then
    eval "$(starship init zsh)"
fi
unset FENSTR_STARSHIP_CONFIG FENSTR_USE_STARSHIP

__fenstr_urlencode() {
    emulate -L zsh
    local LC_ALL=C s="$1" out="" c
    local -i i
    for (( i = 1; i <= ${#s}; i++ )); do
        c=${s[i]}
        if [[ "$c" == [a-zA-Z0-9/._~-] ]]; then
            out+=$c
        else
            out+=$(printf '%%%02X' "'$c")
        fi
    done
    print -rn -- "$out"
}

# zsh gives every precmd hook the last command's status, so order doesn't matter.
__fenstr_precmd() {
    local code=$?
    if [[ -n "${__fenstr_ran-}" ]]; then
        printf '\e]133;D;%s\a' "$code"
        __fenstr_ran=
    fi
    if [[ "$PWD" != "${__fenstr_pwd-}" ]]; then
        __fenstr_pwd=$PWD
        __fenstr_pwd_url=$(__fenstr_urlencode "$PWD")
    fi
    printf '\e]7;file://%s%s\a' "${HOST-}" "$__fenstr_pwd_url"
    printf '\e]133;A\a'
}

# $1 is the command line as typed (also when it isn't saved to history).
__fenstr_preexec() {
    __fenstr_ran=1
    printf '\e]133;C\a'
    # Like HIST_IGNORE_SPACE: a leading space hides the command from Fenstr too.
    local line="$1"
    [[ "$line" == ' '* ]] && line=""
    printf '\e]6973;cmd=%s\a' "$(print -rn -- "$line" | base64 -w0)"
}

autoload -Uz add-zsh-hook
add-zsh-hook precmd __fenstr_precmd
add-zsh-hook preexec __fenstr_preexec

fi
