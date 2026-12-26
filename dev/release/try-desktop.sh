#!/bin/bash
# Starts the installed desktop without a screen, as whoever runs this, in a runtime folder and a home folder of its own:
# Hyprland with skyarch's configuration, the daemon and the shell, and looks whether they come up. try-system.sh runs it
# in a container.
#
# Hyprland wants a graphics device of its own (/dev/dri/card…; the kernel's vkms makes one up), or PARENT, the path of
# another Wayland desktop's socket, to be a window there: that is how to try this script on a computer in use.
# Exit code 77: it has neither or can't draw with it, so nothing was tried.
set -euo pipefail

if [[ ${1:-} != inside ]]; then
  # Short, as Hyprland's sockets are in it.
  box=$(mktemp -d /tmp/XXXXXX)
  trap 'rm -rf "$box"' EXIT
  mkdir -m700 "$box/run" "$box/home"
  unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE XDG_CONFIG_HOME XDG_DATA_HOME XDG_STATE_HOME XDG_CACHE_HOME
  # Not `exec`, or nothing would be tidied up.
  HOME=$box/home XDG_RUNTIME_DIR=$box/run XDG_CURRENT_DESKTOP=Hyprland XDG_SESSION_TYPE=wayland \
    GSETTINGS_BACKEND=memory GSK_RENDERER=cairo LOG=$box \
    HYPRLAND_NO_SD_NOTIFY=1 HYPRLAND_NO_SD_VARS=1 HYPRLAND_NO_SD_TARGET=1 \
    timeout 180 dbus-run-session -- bash "$0" inside
  exit
fi

# until_true WHAT SECONDS COMMAND…
until_true() {
  local n
  for ((n = 0; n < $2 * 5; n++)); do
    if "${@:3}" >/dev/null 2>&1; then
      echo "ok: $1"
      return
    fi
    sleep 0.2
  done
  echo "NOT OK: $1" >&2
  tail -n 40 "$LOG"/*.log >&2
  exit 1
}
in_layers() { [[ $(hyprctl layers) == *"$1"* ]]; }
no_errors() { [[ -z $(hyprctl configerrors | tr -d '[:space:]' | sed 's/^noerrors$//') ]]; }

if [[ -z ${PARENT:-} ]] && ! ls /dev/dri/card* >/dev/null 2>&1; then
  echo "no graphics device: the desktop wasn't tried" >&2
  exit 77
fi
env ${PARENT:+WAYLAND_DISPLAY="$PARENT"} Hyprland >"$LOG/hyprland.log" 2>&1 &
hyprland=$!
for _ in {1..100}; do
  socket=$(find "$XDG_RUNTIME_DIR/hypr" -name .socket.sock 2>/dev/null | head -1) || true
  [[ -z $socket ]] || break
  kill -0 "$hyprland" 2>/dev/null || break
  sleep 0.2
done
if [[ -z $socket ]]; then
  tail -n 40 "$LOG/hyprland.log" >&2
  if grep -q 'CBackend::create() failed' "$LOG/hyprland.log"; then
    echo "Hyprland can't draw on this computer: the desktop wasn't tried" >&2
    exit 77
  fi
  exit 1
fi
HYPRLAND_INSTANCE_SIGNATURE=$(basename "$(dirname "$socket")")
export HYPRLAND_INSTANCE_SIGNATURE
until_true "Hyprland answers" 10 hyprctl version
hyprctl output create headless ONE
until_true "it has a screen" 10 sh -c 'hyprctl monitors | grep -q ONE'
until_true "skyarch's configuration has no errors" 5 no_errors
WAYLAND_DISPLAY=$(cd "$XDG_RUNTIME_DIR" && find . -name 'wayland-*' -type s -printf '%f\n' | head -1)
export WAYLAND_DISPLAY
skyarchd >"$LOG/skyarchd.log" 2>&1 &
until_true "the daemon answers" 30 skyarch status
skyarch status
skyarch-shell >"$LOG/skyarch-shell.log" 2>&1 &
until_true "the shell's bar is there" 30 in_layers skyarch-bar
sleep 3
for job in $(jobs -p); do
  kill -0 "$job" || { tail -n 40 "$LOG"/*.log >&2; exit 1; }
done
echo "ok: all of them still run"
hyprctl dispatch 'hl.dsp.exit()' >/dev/null || true
wait "$hyprland" || true
for job in $(jobs -p); do kill "$job" 2>/dev/null || true; done
