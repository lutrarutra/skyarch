# What the line editor tells kitty of itself, so that the system agent never takes a grey suggestion for something
# typed, and types a command of its own only at an empty prompt (skyarchd's `zle.rs` reads it). No text is told:
# kitty keeps it as the window's user variable `skyarch_zle`, of the words
#
#   PROCESS LENGTH AFTER GREY KEYMAP CONTEXT LOOKED
#
# how many characters are typed, how many of them are after the cursor and how many are suggested in grey, the
# editor's keymap, what it reads (start, or cont for the rest of a longer command), and how often it was asked.

typeset -gi _skyarch_looked=0
typeset -g _skyarch_seen= _skyarch_told=

_skyarch_tell() {
  emulate -L zsh
  local line="$$ $#BUFFER $(( $#BUFFER - CURSOR )) $#POSTDISPLAY $KEYMAP $CONTEXT $_skyarch_looked"
  [[ $line == "$_skyarch_told" ]] && return
  _skyarch_told=$line
  # In base64, as kitty wants it: here, as a program for that would take milliseconds for each key.
  local -a letters=({A..Z} {a..z} {0..9} + /)
  local out a b c
  integer n i
  while (( $#line % 3 )); do line+=' '; done
  for a b c in ${(s::)line}; do
    n=$(( #a << 16 | #b << 8 | #c ))
    for i in 18 12 6 0; do out+=$letters[$(( (n >> i & 63) + 1 ))]; done
  done
  print -rn -- $'\e]1337;SetUserVar=skyarch_zle='$out$'\a' >$TTY
}
add-zle-hook-widget line-init _skyarch_tell
add-zle-hook-widget line-pre-redraw _skyarch_tell
add-zle-hook-widget keymap-select _skyarch_tell

# Asked by the agent's daemon: takes the suggestion away, tells, and remembers the line.
skyarch-look() {
  POSTDISPLAY=
  _skyarch_seen=$BUFFER
  (( _skyarch_looked++ ))
  _skyarch_tell
}
# Runs the line if it is still the one that was looked at, and tells once more if it isn't.
skyarch-run() {
  POSTDISPLAY=
  if [[ -n $BUFFER && $BUFFER == "$_skyarch_seen" && $CONTEXT == start ]]; then
    zle .accept-line
  else
    (( _skyarch_looked++ ))
    _skyarch_tell
  fi
}
zle -N skyarch-look
zle -N skyarch-run
() {
  local keymap
  for keymap in emacs viins vicmd; do
    # No key sends these.
    bindkey -M $keymap '^[[7117~' skyarch-look
    bindkey -M $keymap '^[[7118~' skyarch-run
  done
}
