# S-term prompt & OSC 133 shell integration for zsh.
# S-term gives this to each zsh it starts, after the user's own startup files (src/shell.rs): nothing has to be installed.
# (For a zsh started inside another: source it from ~/.zshrc. Having both is fine.)
if [[ "$TERM_PROGRAM" == "s-term" && -o interactive ]]; then
    # The first thing before each prompt: how the command ended.
    __s_term_precmd() {
        local s=$?
        typeset -g __s_term_status=$s
        if [[ -n "${S_TERM_EXIT_FILE:-}" ]]; then
            printf '%d\n' "$s" >| "$S_TERM_EXIT_FILE" 2>/dev/null || true
        fi
        printf '\e]133;D;%d;s=%d\a' "$s" "$$"
        return $s
    }
    # The last: S-term's prompt in place of a distribution's, or the user's own as it is, with the marks round it. What
    # an environment (venv, conda) put before S-term's prompt stays before it.
    __s_term_last() {
        emulate -L zsh
        setopt extendedglob
        local s=${__s_term_status:-0} p=$PROMPT pre='' body='' bare mine='%{%}%{%}' cfg="${XDG_CONFIG_HOME:-$HOME/.config}/s-term"
        local a="%{"$'\e'"]133;A;s=$$"$'\a'"%}" b="%{"$'\e'"]133;B"$'\a'"%}"
        p=${p//"$a"/}
        p=${p//"$b"/}
        if [[ "$p" == *"$mine"* ]]; then
            pre=${p%%"$mine"*} p=''
        else
            pre=${(M)p##(\([^\(\)]#\) )#}
            bare=${p#"$pre"}
            bare=${bare#'%B%F{green}%n@%m%f%b'[: ]}
            bare=${bare#'%B%F{blue}%~%f%b '}
            case $bare in
                ('%m%# '|'[%n@%m]%~%# '|'%B%F{1}❯%f%b '|'%B%F{5}❯%f%b ') p='' ;;
            esac
        fi
        if [[ -z "$p" ]]; then
            if [[ -e "$cfg/prompt-user" ]]; then
                body='%B%F{green}%n@%m%f%b'
                [[ -e "$cfg/prompt-dir" ]] && body+=':' || body+=' '
            fi
            if [[ -e "$cfg/prompt-dir" ]]; then
                body+='%B%F{blue}%~%f%b '
            fi
            p="${pre}${mine}${body}%B%F{$(( s ? 1 : 5 ))}❯%f%b "
        fi
        PROMPT="${a}${p}${b}"
    }
    __s_term_preexec() { printf '\e]133;C;s=%d\a' "$$"; }
    [[ "$PROMPT2" == *']133;A;'* ]] || PROMPT2="%{"$'\e'"]133;A;k=s;s=$$"$'\a'"%}${PROMPT2}%{"$'\e'"]133;B"$'\a'"%}"
    autoload -Uz add-zsh-hook
    add-zsh-hook preexec __s_term_preexec
    add-zsh-hook precmd __s_term_precmd
    # (Read a second time, it goes to the end again.)
    add-zsh-hook -d precmd __s_term_last
    add-zsh-hook precmd __s_term_last
fi
