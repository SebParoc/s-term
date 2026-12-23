# Short prompt inside S-term: the pane header already shows user@host:path (from the window title),
# so the prompt is just an arrow, red when the last command failed. Other terminals keep the normal prompt.
# Settings → Terminal → "Before the ❯" adds the working folder (~/s-term ❯) or user@host and the folder (user@host:~/s-term ❯).
# S-term signals them with flag files, checked at every prompt, so the switches reach panes that are already open.
# Also marks each prompt, command and result (OSC 133), which S-term reads to show how a command ended and how long it
# took, to fold or copy its output and to name the pane, and records the last exit code for its notifications.
if [ "$TERM_PROGRAM" = "s-term" ] && [[ $- == *i* ]]; then
    __s_term_prompt() {
        local s=$? pre='' cfg="${XDG_CONFIG_HOME:-$HOME/.config}/s-term"
        if [ -n "${S_TERM_EXIT_FILE:-}" ]; then
            printf '%d\n' "$s" >| "$S_TERM_EXIT_FILE" 2>/dev/null || true
        fi
        printf '\e]133;D;%d;s=%d\a' "$s" "$$"
        # After output that didn't end its line, the prompt goes on the next one, as in zsh and fish: a line's width of
        # spaces wraps only then. (With a ❯ in colour, bash draws its prompt twice and would write over that output.)
        [ "${COLUMNS:-0}" -gt 0 ] && printf '%*s\r' "$COLUMNS" ''
        if [ -e "$cfg/prompt-user" ]; then
            pre='\[\e[1;32m\]\u@\h\[\e[0m\]'
            [ -e "$cfg/prompt-dir" ] && pre+=':' || pre+=' '
        fi
        if [ -e "$cfg/prompt-dir" ]; then
            pre+='\[\e[1;34m\]\w\[\e[0m\] '
        fi
        PS1="\[\e]133;A;s=$$\a\]$pre\[\e[1;$(( s ? 31 : 35 ))m\]❯\[\e[0m\] \[\e]133;B\a\]"
        return $s
    }
    # What bash prints before it runs a command, and before a command's next line.
    PS0="${PS0}\e]133;C;s=$$\a"
    [ "$PS2" = '> ' ] && PS2="\[\e]133;A;k=s;s=$$\a\]> \[\e]133;B\a\]"
    PROMPT_COMMAND="__s_term_prompt${PROMPT_COMMAND:+;$PROMPT_COMMAND}"
fi
