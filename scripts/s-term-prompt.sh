# Short prompt inside S-term: the pane header already shows user@host:path (from the window title),
# so the prompt is just an arrow, red when the last command failed. Other terminals keep the normal prompt, and a prompt
# the user made (starship, a PS1 of their own) stays as it is here too.
# Settings → Terminal → "Before the ❯" adds the working folder (~/s-term ❯) or user@host and the folder (user@host:~/s-term ❯).
# S-term signals them with flag files, checked at every prompt, so the switches reach panes that are already open.
# Also marks each prompt, command and result (OSC 133), which S-term reads to show how a command ended and how long it
# took, to fold or copy its output and to name the pane, and records the last exit code for its notifications.
#
# S-term gives this to each bash it starts, after the user's own startup files (src/shell.rs): nothing has to be installed.
# A copy in ~/.bashrc.d, of this version or an older one, changes nothing there; it serves a bash started inside another.
if [ "${TERM_PROGRAM-}" = "s-term" ] && [[ $- == *i* ]]; then
    # The marks say which shell they are from. ($$ is read as they are printed, so a shell that was handed this one's
    # PS1 in its environment says its own.)
    if shopt -q promptvars; then __s_term_pid='$$'; else __s_term_pid=$$; fi

    # The first thing before each prompt: how the command ended.
    __s_term_first() {
        local s=$?
        [ -n "${__s_term_told-}" ] && return $s
        __s_term_told=1 __s_term_status=$s
        if [ -n "${S_TERM_EXIT_FILE:-}" ]; then
            printf '%d\n' "$s" >| "$S_TERM_EXIT_FILE" 2>/dev/null || true
        fi
        printf '\e]133;D;%d;s=%d\a' "$s" "$$"
        # After output that didn't end its line, the prompt goes on the next one, as in zsh and fish: a line's width of
        # spaces wraps only then. (With a ❯ in colour, bash draws its prompt twice and would write over that output.)
        [ "${COLUMNS:-0}" -gt 0 ] && printf '%*s\r' "$COLUMNS" ''
        return $s
    }

    # Whether nobody chose this prompt: bash's own, Fedora's, Debian's, or one an older version of this script made.
    __s_term_plain() {
        local p=$1 chroot='${debian_chroot:+($debian_chroot)}'
        p=${p#'\[\e]0;'"$chroot"'\u@\h: \w\a\]'}
        p=${p#"$chroot"}
        case $p in
            '\s-\v\$ ' | '[\u@\h \W]\$ ' | '${PROMPT_START@P}'* | '\u@\h:\w\$ ') return 0 ;;
            '\[\033[01;32m\]\u@\h\[\033[00m\]:\[\033[01;34m\]\w\[\033[00m\]\$ ') return 0 ;;
        esac
        p=${p#'\[\e[1;32m\]\u@\h\[\e[0m\]'[:\ ]}
        p=${p#'\[\e[1;34m\]\w\[\e[0m\] '}
        [[ $p == '\[\e[1;3'[15]'m\]❯\[\e[0m\] ' ]]
    }

    # The last thing before each prompt, when PS1 is what it is going to be: S-term's prompt goes in, or the user's stays,
    # with the marks round it. What an environment (venv, conda) put before S-term's prompt stays before it.
    __s_term_last() {
        local s=${__s_term_status:-0} p=${PS1-} pre='' body='' mine='\[\]\[\]' cfg="${XDG_CONFIG_HOME:-$HOME/.config}/s-term"
        local mark='\\\[\\e]133;[^\\]*\\a\\]' envs='^(\([^()]*\) )+'
        __s_term_told=
        while [[ $p =~ $mark ]]; do p=${p//"${BASH_REMATCH[0]}"/}; done
        if [[ $p == *"$mine"* ]]; then
            pre=${p%%"$mine"*} p=
        else
            [[ $p =~ $envs ]] && pre=${BASH_REMATCH[0]}
            if __s_term_plain "${p#"$pre"}"; then p=; fi
        fi
        if [ -z "$p" ]; then
            if [ -e "$cfg/prompt-user" ]; then
                body='\[\e[1;32m\]\u@\h\[\e[0m\]'
                [ -e "$cfg/prompt-dir" ] && body+=':' || body+=' '
            fi
            if [ -e "$cfg/prompt-dir" ]; then
                body+='\[\e[1;34m\]\w\[\e[0m\] '
            fi
            p="$pre$mine$body\[\e[1;$(( s ? 31 : 35 ))m\]❯\[\e[0m\] "
        fi
        PS1="\[\e]133;A;s=$__s_term_pid\a\]$p\[\e]133;B\a\]"
        __s_term_stay
        return $s
    }

    # Puts the two there, and keeps them when ~/.bashrc is read again: something else may take PROMPT_COMMAND over, and
    # an older script in ~/.bashrc.d would make the prompt too.
    __s_term_stay() {
        if declare -F __s_term_prompt >/dev/null; then __s_term_prompt() { return $?; }; fi
        [[ "${PROMPT_COMMAND[*]-}" == *__s_term_first* ]] || PROMPT_COMMAND=$'__s_term_first\n'${PROMPT_COMMAND-}
        [[ "${PROMPT_COMMAND[*]-}" == *__s_term_last* ]] && return
        if (( BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] >= 501 )) && [[ ${PROMPT_COMMAND@a} == *a* ]]; then
            PROMPT_COMMAND+=(__s_term_last)
        else
            PROMPT_COMMAND+=$'\n__s_term_last'
        fi
    }

    # Read a second time (from ~/.bashrc.d, then from S-term), it takes its two ends again and isn't there twice.
    PROMPT_COMMAND=${PROMPT_COMMAND-}
    PROMPT_COMMAND=${PROMPT_COMMAND//$'__s_term_first\n'/}
    PROMPT_COMMAND=${PROMPT_COMMAND//$'\n__s_term_last'/}
    for __s_term_i in "${!PROMPT_COMMAND[@]}"; do
        [[ ${PROMPT_COMMAND[__s_term_i]} == __s_term_last ]] && unset "PROMPT_COMMAND[__s_term_i]"
    done
    unset __s_term_i
    __s_term_stay
    # What bash prints before it runs a command, and before a command's next line.
    [[ ${PS0-} == *']133;C;'* ]] || PS0="${PS0-}\e]133;C;s=$__s_term_pid\a"
    [[ ${PS2-} == *']133;A;'* ]] || PS2="\[\e]133;A;k=s;s=$__s_term_pid\a\]${PS2-}\[\e]133;B\a\]"
fi
