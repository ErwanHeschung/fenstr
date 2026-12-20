# Fenstr fish integration. Fenstr writes this file on start: edits are lost.
#
# Fish is started with `fish -C 'source <this file>'`, which runs after your
# config.fish. Your dotfiles are never modified.

if not set -q __fenstr_installed
    set -g __fenstr_installed 1

    # Fenstr's prompt config wins over one exported by config.fish.
    if set -q FENSTR_STARSHIP_CONFIG
        set -gx STARSHIP_CONFIG $FENSTR_STARSHIP_CONFIG
    end
    if test "$FENSTR_USE_STARSHIP" = 1; and not set -q STARSHIP_SHELL; and type -q starship
        starship init fish | source
    end
    set -e FENSTR_STARSHIP_CONFIG FENSTR_USE_STARSHIP

    function __fenstr_preexec --on-event fish_preexec
        set -g __fenstr_ran 1
        printf '\e]133;C\a'
        # A leading space hides the command, as it does from fish's history.
        set -l line "$argv"
        string match -q ' *' -- $line; and set line ''
        printf '\e]6973;cmd=%s\a' (printf '%s' "$line" | base64 -w0)
    end

    function __fenstr_postexec --on-event fish_postexec
        set -l code $status
        if set -q __fenstr_ran
            printf '\e]133;D;%s\a' $code
            set -e __fenstr_ran
        end
    end

    function __fenstr_prompt --on-event fish_prompt
        printf '\e]7;file://%s%s\a' $hostname (string escape --style=url -- $PWD)
        printf '\e]133;A\a'
    end
end
