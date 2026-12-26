# What somebody who used bash before keeps. Read by skyarch.zsh only when there is something to take over.

# Prints what your bash files export, as lines for zsh: PATH's folders and other variables. Where bash says nothing,
# the empty file $1 is made.
#
# zsh doesn't read those files itself: they are written for bash, where the same line can mean something else, and
# they set bash's prompt, keys and completion. bash reads them, as in any window of its own, and says what it
# exports after that. It has no terminal then, so nothing in them can ask or draw, and 3 seconds. A login file
# that starts a desktop isn't read: what it exports, the desktop has.
_skyarch_exports_of_bash() {
  emulate -L zsh
  setopt extended_glob
  local file=$1 said name value had
  local -a front back
  local -A before after

  # The end is told when a file ends bash, too, or would have another program take its place.
  local script='
    exec() { if (($#)); then exit; fi; }
    trap "command env -0 >&9" EXIT
    for login in ~/.bash_profile ~/.bash_login ~/.profile; do
      if [[ -r $login ]]; then
        command grep -qE "startx|uwsm|[Hh]yprland|sway|startplasma|gnome-session" "$login" || . "$login"
        break
      fi
    done
    [[ -r ~/.bashrc ]] && . ~/.bashrc'
  said=$(command env -u XDG_VTNR -u BASH_ENV -u KITTY_SHELL_INTEGRATION \
    setsid --wait timeout --kill-after=1 3 bash --norc --noprofile -i -c $script 9>&1 >/dev/null 2>&1 </dev/null)
  if [[ -z $said ]]; then
    # Not tried again until one of the files changes.
    command mkdir -p -m 700 ${file:h} 2>/dev/null && : >| $file
    return
  fi

  for value in ${(0)said}; do
    name=${value%%=*}
    [[ $name == [A-Za-z_][A-Za-z0-9_]# ]] && after[$name]=${value#*=}
  done

  # Folders that are new in PATH, before or behind those there were.
  had=":$PATH:"
  if [[ ":$after[PATH]:" == *$had* ]]; then
    front=(${(s.:.)${${:-:$after[PATH]:}%%$had*}})
    back=(${(s.:.)${${:-:$after[PATH]:}#*$had}})
  else
    for value in ${(s.:.)after[PATH]}; do
      (( $path[(Ie)$value] )) && had= && continue
      if [[ -n $had ]]; then front+=($value); else back+=($value); fi
    done
  fi

  print -r -- "path=(${(j: :)${(@qq)front}} \$path ${(j: :)${(@qq)back}})"
  for name in ${(ko)after}; do
    case $name in
      # The terminal's and the shell's own.
      PATH|_|SHLVL|PWD|OLDPWD|TERM|COLORTERM|COLUMNS|LINES|SHELL|SHELLOPTS|IFS|TTY|ZDOTDIR|FPATH) continue ;;
      PS[0-9]|PROMPT*|HIST*|SAVEHIST|BASH*|KITTY*|SKYARCH_*|WORDCHARS|KEYTIMEOUT) continue ;;
      # The terminal's name, which bash had none of.
      GPG_TTY) print -r -- 'export GPG_TTY=$TTY'; continue ;;
    esac
    # Names that mean something else to zsh, such as path or status.
    [[ ${(Pt)name} == *special* && $name != (LANG|LC_*|MANPATH|CDPATH) ]] && continue
    [[ ${(Pt)name} == *export* && ${(P)name} == "$after[$name]" ]] && continue
    print -r -- "export $name=${(qq)after[$name]}"
  done
}

# Puts what was run in bash into zsh's history.
_skyarch_history_of_bash() {
  emulate -L zsh
  setopt extended_glob
  local line
  # Without the times that bash may note between the lines.
  for line in ${(M)${${(f)"$(<~/.bash_history)"}:#\#[0-9]##}:#[^[:space:]]*}; do
    print -sr -- $line
  done
  (umask 077; : >> $HISTFILE) && fc -W
}
