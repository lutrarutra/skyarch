# skyarch's zsh: a short prompt, colors by what a word is, and suggestions from what you ran before.
#
# It is read in kitty while you have no ~/.zshrc. To change something, make one that begins with
#
#   source /usr/share/skyarch/zsh/skyarch.zsh
#
# and put your lines after it. A ~/.zshrc without that line is plain zsh, as you wrote it.
#
# All colors are the terminal's own 16, by number: they follow light and dark, in open windows too.

_skyarch_zsh=${${(%):-%x}:A:h}
zmodload zsh/datetime zsh/complist

# --- What you set for bash -------------------------------------------------------------------------------------

# PATH and the other exports of ~/.bashrc and ~/.profile. bash itself reads those files, never zsh: see
# from-bash.zsh. It is asked by every terminal, which takes about 20 ms: kept in a file, whoever can write that file
# would have it run here. All that is kept is that bash didn't answer in its 3 seconds, until one of the files changes.
() {
  local silent=${XDG_RUNTIME_DIR:-/nowhere}/skyarch-zsh/silent file exports
  local -a files=(~/.bashrc ~/.bash_profile ~/.bash_login ~/.profile ~/.bash_aliases)
  for file in $files; do
    if [[ -e $file && ! $silent -nt $file ]]; then
      exports=$(source $_skyarch_zsh/from-bash.zsh; _skyarch_exports_of_bash $silent)
      eval $exports
      break
    fi
  done
}
typeset -U path

# --- History ---------------------------------------------------------------------------------------------------

HISTFILE=${ZDOTDIR:-$HOME}/.zsh_history
HISTSIZE=10000
SAVEHIST=10000
setopt share_history          # every window has what was run in the others
setopt hist_ignore_space      # a line that starts with a space isn't kept
setopt hist_ignore_all_dups   # the same line is kept once
if [[ ! -e $HISTFILE && -r ~/.bash_history ]]; then
  # Once: bash's file stays as it is.
  source $_skyarch_zsh/from-bash.zsh
  _skyarch_history_of_bash
  unfunction _skyarch_exports_of_bash _skyarch_history_of_bash
fi

# --- What bash does too ------------------------------------------------------------------------------------------

setopt interactive_comments   # the rest of a line after # is a comment
setopt no_bang_hist           # ! is an ordinary character
setopt no_nomatch             # a word with ? or * that fits no file, such as an address, stays as it is
PROMPT_EOL_MARK=              # no % after output without a line end

# --- Completion ------------------------------------------------------------------------------------------------

# Tab completes; again, and there is a menu to go through with the arrows. Small letters find capitals.
zstyle ':completion:*' menu select
zstyle ':completion:*' matcher-list '' 'm:{[:lower:][:upper:]}={[:upper:][:lower:]}'
zstyle ':completion:*' group-name ''
zstyle ':completion:*:descriptions' format '%F{8}%d%f'
zstyle ':completion:*:warnings' format '%F{8}nothing fits%f'
# zsh looks through what programs bring for it with the first Tab, which takes less than 0.1 s. It could keep that in a file,
# but would run what is in it. What asks for compdef before that is told to it then.
typeset -ga _skyarch_compdefs=()
compdef() { _skyarch_compdefs+=("${(j: :)${(@q)@}}") }
_skyarch_completion() {
  (( $+_comps )) && return    # your own compinit
  unfunction compdef
  autoload -Uz compinit
  compinit -i -D
  local one
  for one in $_skyarch_compdefs; do eval "compdef $one"; done
  _skyarch_compdefs=()
  # compinit put its own widgets in the place of those that the suggestions had wrapped.
  (( ! $+functions[_zsh_autosuggest_bind_widgets] )) || _zsh_autosuggest_bind_widgets
}
() {
  local widget
  for widget in complete-word delete-char-or-list expand-or-complete expand-or-complete-prefix list-choices \
    menu-complete menu-expand-or-complete reverse-menu-complete; do
    functions[_skyarch_first-$widget]="_skyarch_completion; zle $widget"
    zle -N $widget _skyarch_first-$widget
  done
}

# --- Keys --------------------------------------------------------------------------------------------------------

bindkey -e
WORDCHARS='*?_-.[]~=&;!#$%^(){}<>'    # a word ends at a /
autoload -Uz up-line-or-beginning-search down-line-or-beginning-search
zle -N up-line-or-beginning-search
zle -N down-line-or-beginning-search
() {
  local key widget
  for key widget in "$@"; do bindkey $key $widget; done
} \
  '^[[A' up-line-or-beginning-search    '^[OA' up-line-or-beginning-search \
  '^[[B' down-line-or-beginning-search  '^[OB' down-line-or-beginning-search \
  '^[[H' beginning-of-line  '^[OH' beginning-of-line \
  '^[[F' end-of-line        '^[OF' end-of-line \
  '^[[1;5C' forward-word    '^[[1;5D' backward-word \
  '^[[3~' delete-char       '^[[3;5~' kill-word \
  '^U' backward-kill-line   '^[[Z' reverse-menu-complete

# --- Colors of programs -------------------------------------------------------------------------------------------

# Folders bold and blue, programs green, links cyan. What ls has of its own puts text on colored grounds, which
# can't be read in both light and dark.
export LS_COLORS=${LS_COLORS:-'di=1;34:ln=36:or=1;31:mi=1;31:ex=32:pi=33:so=35:bd=1;33:cd=1;33:su=1;32:sg=1;32:tw=1;4;34:ow=1;4;34:st=1;34:ca=32'}
zstyle ':completion:*' list-colors ${(s.:.)LS_COLORS} 'ma=7'
alias ls='ls --color=auto'
alias grep='grep --color=auto'
alias diff='diff --color=auto'
alias ip='ip --color=auto'
alias less='less --RAW-CONTROL-CHARS --use-color -DS-~'
# Headings and options in manuals bold and blue, names cyan.
if [[ -z ${MANPAGER-}${PAGER-} ]]; then
  export MANPAGER='less --RAW-CONTROL-CHARS --use-color -Dd+b -Du+c -DS-~' MANROFFOPT='-P -c'
fi

# --- Prompt ------------------------------------------------------------------------------------------------------

# ~/Projects/weather main ❯     and before it who and where, only over ssh or as the administrator.
PROMPT='%B%F{blue}%60<…<%~%<<%f%b%(1V. %F{magenta}%1v%f.) %(?.%F{green}.%F{red})❯%f '
if (( EUID == 0 )); then
  PROMPT="%B%F{red}%S %n@%m %s%f%b $PROMPT"
elif [[ -n ${SSH_CONNECTION-}${SSH_TTY-} ]]; then
  PROMPT="%F{yellow}%n@%m%f $PROMPT"
fi

# The branch, read from git's files: git itself would take longer the larger the folder is.
_skyarch_branch() {
  local folder=$PWD git head
  psvar[1]=()
  while [[ ! -e $folder/.git ]]; do
    [[ $folder == / ]] && return
    folder=${folder:h}
  done
  git=$folder/.git
  if [[ -f $git ]]; then
    # A worktree or a submodule: the file says where git's folder is.
    IFS= read -r head < $git
    git=${head#gitdir: }
    [[ $git == /* ]] || git=$folder/$git
  fi 2>/dev/null
  [[ -f $git/HEAD ]] || return
  IFS= read -r head < $git/HEAD
  case $head in
    'ref: refs/heads/.invalid') head=$(git symbolic-ref --short HEAD) ;;    # kept in another form
    'ref: refs/heads/'*) head=${head#ref: refs/heads/} ;;
    *) head=${head[1,7]} ;;
  esac 2>/dev/null
  head=${(V)head}
  (( $#head > 40 )) && head=${head[1,39]}…
  psvar[1]=$head
}

# An empty line after a command, but not at the top of the window.
_skyarch_ran() {
  [[ $1 == (clear|reset|tput\ clear) ]] || _skyarch_ran_one=1
}
_skyarch_space() {
  # zsh left blanks in this row, which would wrap in a narrower window.
  [[ -n $_skyarch_ran_one ]] && print -n '\e[K\n'
  _skyarch_ran_one=
}
typeset -g _skyarch_ran_one=
autoload -Uz add-zsh-hook add-zle-hook-widget
add-zsh-hook preexec _skyarch_ran
add-zsh-hook precmd _skyarch_space
add-zsh-hook precmd _skyarch_branch

# --- Suggestions and colors while you type ------------------------------------------------------------------------

() {
  local plugins=/usr/share/zsh/plugins name
  [[ -d $plugins ]] || plugins=/usr/share

  # The grey rest of a line that you ran before: the right arrow or End takes it, Enter doesn't.
  if [[ -r $plugins/zsh-autosuggestions/zsh-autosuggestions.zsh ]]; then
    typeset -g ZSH_AUTOSUGGEST_HIGHLIGHT_STYLE='fg=8' ZSH_AUTOSUGGEST_BUFFER_MAX_SIZE=200
    typeset -g ZSH_AUTOSUGGEST_MANUAL_REBIND=1
    source $plugins/zsh-autosuggestions/zsh-autosuggestions.zsh
    # Looked up at once and not in a process of its own.
    unset ZSH_AUTOSUGGEST_USE_ASYNC
    ZSH_AUTOSUGGEST_IGNORE_WIDGETS+=(skyarch-look skyarch-run)
  fi

  if [[ -r $plugins/zsh-syntax-highlighting/zsh-syntax-highlighting.zsh ]]; then
    typeset -gA ZSH_HIGHLIGHT_STYLES=(
      # Programs, and what is none.
      command fg=green          builtin fg=green        alias fg=green      function fg=green
      hashed-command fg=green   precommand fg=green     arg0 fg=green       suffix-alias fg=green
      global-alias fg=green     autodirectory fg=blue   unknown-token fg=red,bold
      # What they are given.
      single-hyphen-option fg=cyan    double-hyphen-option fg=cyan
      path underline                  globbing fg=magenta
      single-quoted-argument fg=yellow    double-quoted-argument fg=yellow    dollar-quoted-argument fg=yellow
      dollar-double-quoted-argument fg=cyan    back-double-quoted-argument fg=cyan
      back-dollar-quoted-argument fg=cyan      rc-quote fg=cyan
      # What holds it together.
      reserved-word fg=magenta    commandseparator fg=8    redirection fg=8    comment fg=8
      command-substitution-delimiter fg=8    process-substitution-delimiter fg=8
      back-quoted-argument-delimiter fg=8
    )
    typeset -g ZSH_HIGHLIGHT_MAXLENGTH=2000
    source $plugins/zsh-syntax-highlighting/zsh-syntax-highlighting.zsh
  fi
}
zle_highlight=(region:standout special:standout suffix:bold isearch:underline paste:none)

# --- For skyarch's agent ------------------------------------------------------------------------------------------

[[ -n ${KITTY_WINDOW_ID-} && -z ${TMUX-} ]] && source $_skyarch_zsh/agent.zsh
unset _skyarch_zsh
