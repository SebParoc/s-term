# S-term prompt & OSC 133 shell integration for fish.
# Source this from ~/.config/fish/config.fish:  source ~/.local/share/s-term/s-term-prompt.fish
if test "$TERM_PROGRAM" = "s-term"; and status is-interactive
    function fish_prompt
        set -l s $status
        if set -q S_TERM_EXIT_FILE; and test -n "$S_TERM_EXIT_FILE"
            printf '%d\n' $s > "$S_TERM_EXIT_FILE" 2>/dev/null
        end
        printf '\e]133;D;%d\a\e]133;A\a' $s
        set -l cfg "$HOME/.config/s-term"
        if set -q XDG_CONFIG_HOME; and test -n "$XDG_CONFIG_HOME"
            set cfg "$XDG_CONFIG_HOME/s-term"
        end
        if test -e "$cfg/prompt-user"
            set_color --bold green
            printf '%s@%s' (whoami) (prompt_hostname)
            set_color normal
            if test -e "$cfg/prompt-dir"
                printf ':'
            else
                printf ' '
            end
        end
        if test -e "$cfg/prompt-dir"
            set_color --bold blue
            printf '%s ' (prompt_pwd)
            set_color normal
        end
        if test $s -ne 0
            set_color --bold red
        else
            set_color --bold magenta
        end
        printf '❯ '
        set_color normal
        printf '\e]133;B\a'
    end
end
