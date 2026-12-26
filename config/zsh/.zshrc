# Read after .zshenv by a zsh that has no settings of yours. What you start in it, and what installs itself into
# "your .zshrc", isn't to find this folder.

if [[ -n $_skyarch_own ]]; then
  export ZDOTDIR=$_skyarch_own
else
  unset ZDOTDIR
fi
source "$_skyarch_zsh/skyarch.zsh"
unset _skyarch_own _skyarch_zsh
