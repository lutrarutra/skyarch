# Read first by a zsh that `zsh`, next to this file, started. Your own .zshenv comes in its place, and if that
# says where your settings are (ZDOTDIR), those are read and not skyarch's.

_skyarch_zsh=$ZDOTDIR
if [[ -n ${SKYARCH_ZDOTDIR-} ]]; then
  export ZDOTDIR=$SKYARCH_ZDOTDIR
else
  unset ZDOTDIR
fi
unset SKYARCH_ZDOTDIR

if [[ -r ${ZDOTDIR:-$HOME}/.zshenv ]]; then
  source "${ZDOTDIR:-$HOME}/.zshenv"
fi

# kitty's shell integration, as its manual says to load it.
if [[ -o interactive && -n ${KITTY_SHELL_INTEGRATION-} && -r ${KITTY_INSTALLATION_DIR-}/shell-integration/zsh/kitty-integration ]]; then
  autoload -Uz -- "$KITTY_INSTALLATION_DIR/shell-integration/zsh/kitty-integration"
  kitty-integration
  unfunction kitty-integration
fi

if [[ -o interactive && ! -e ${ZDOTDIR:-$HOME}/.zshrc ]]; then
  # zsh goes on to .zshrc next to this file.
  _skyarch_own=${ZDOTDIR-}
  ZDOTDIR=$_skyarch_zsh
fi
