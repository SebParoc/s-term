# S-term prompt & OSC 133 shell integration for fish.
# S-term gives this to each fish it starts, after the user's own config (src/shell.rs): nothing has to be installed.
# (For a fish started inside another: source it from ~/.config/fish/config.fish. Having both is fine.)
if test "$TERM_PROGRAM" = "s-term"; and status is-interactive
    # fish marks its prompts and commands itself since version 4.
    if string match -qr '^[0-3]\.' -- $version
        function __s_term_marks
            printf $argv
        end
        function __s_term_preexec --on-event fish_preexec
            printf '\e]133;C;cmdline_url=%s\a' (string escape --style=url -- $argv[1])
        end
    else
        function __s_term_marks
        end
    end
    function __s_term_exit --on-event fish_postexec
        set -l s $status
        if set -q S_TERM_EXIT_FILE; and test -n "$S_TERM_EXIT_FILE"
            printf '%d\n' $s > "$S_TERM_EXIT_FILE" 2>/dev/null
        end
    end
    # A prompt of the user's own stays as it is: only fish's, or an older one of S-term's, gives way.
    set -l from (functions --details fish_prompt 2>/dev/null)
    if functions -q __s_term_own_prompt
    else if not string match -q -e -- s-term-prompt.fish "$from"; and not string match -q -- 'embedded:*' "$from"; and not string match -q -- "$__fish_data_dir/*" "$from"; and functions -q fish_prompt
        functions --copy fish_prompt __s_term_own_prompt
    end
    if functions -q __s_term_own_prompt
        if string match -qr '^[0-3]\.' -- $version
            function fish_prompt
                set -l s $status
                __s_term_marks '\e]133;D;%d\a\e]133;A\a' $s
                __s_term_status $s
                __s_term_own_prompt
                __s_term_marks '\e]133;B\a'
            end
        end
    else
        function fish_prompt
            set -l s $status
            __s_term_marks '\e]133;D;%d\a\e]133;A\a' $s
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
            __s_term_marks '\e]133;B\a'
        end
    end
    function __s_term_status
        return $argv[1]
    end
end
