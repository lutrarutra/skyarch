# The developer agents that skyarch installed (Settings, Agents), for your own work too: claude, codex, pi, opencode and
# agy. Last in PATH, so that one you installed yourself goes first. skyarch-config installs this in /etc/profile.d.
_skyarch_agents=${XDG_DATA_HOME:-$HOME/.local/share}/skyarch/bin
case ":$PATH:" in
  *":$_skyarch_agents:"*) ;;
  *) export PATH="$PATH:$_skyarch_agents" ;;
esac
unset _skyarch_agents
