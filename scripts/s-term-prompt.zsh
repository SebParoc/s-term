# S-term prompt & OSC 133 shell integration for zsh.
# Source this from ~/.zshrc:  source ~/.local/share/s-term/s-term-prompt.zsh
if [[ "$TERM_PROGRAM" == "s-term" && -o interactive ]]; then
    __s_term_precmd() {
        local s=$? pre='' cfg="${XDG_CONFIG_HOME:-$HOME/.config}/s-term"
        if [[ -n "${S_TERM_EXIT_FILE:-}" ]]; then
            printf '%d\n' "$s" >| "$S_TERM_EXIT_FILE" 2>/dev/null || true
        fi
        printf '\e]133;D;%d\a\e]133;A\a' "$s"
        if [[ -e "$cfg/prompt-user" ]]; then
            pre='%B%F{green}%n@%m%f%b'
            [[ -e "$cfg/prompt-dir" ]] && pre+=':' || pre+=' '
        fi
        if [[ -e "$cfg/prompt-dir" ]]; then
            pre+='%B%F{blue}%~%f%b '
        fi
        local col=$(( s ? 1 : 5 ))
        PROMPT="${pre}%B%F{${col}}❯%f%b %{$(printf '\e]133;B\a')%}"
        return $s
    }
    autoload -Uz add-zsh-hook
    add-zsh-hook precmd __s_term_precmd
fi
