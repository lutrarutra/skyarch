#!/bin/bash
# Compares the box that shows where a dragged window would go with where it goes, to the pixel, in a desktop of its own
# with two screens (crates/skyarch-wayland/examples/drops.rs). It runs in a window on a workspace that isn't shown, and
# has a home, a runtime folder and a bus of its own: nothing of the person's session is touched.
#   dev/drops/run.sh FOLDER/WITH/Hyprland [SEED [DROPS]]     Hyprland and hyprctl of hyprland-skyarch; /usr/bin if it's installed
#   dev/drops/run.sh FOLDER/WITH/Hyprland openings           which tile a new window takes half of, instead
#   SCALES="2 1.25"    of the two screens
#   SLIDES=true        with the animations, for THEN
#   THEN=script        run in that desktop instead of the comparison
set -e
W=$(cd "$(dirname "$0")/../.." && pwd)
H=$(cd "${1:?where Hyprland is}" && pwd); shift
[ "$1" = openings ] || set -- check "$@"
D=${OUT:-$W/target/drops}; mkdir -p "$D/home"
[ -n "$HYPRLAND_INSTANCE_SIGNATURE" ] || { echo "it needs a Hyprland to run in" >&2; exit 1; }
flock -o "$HOME/.cache/skyarch-build.lock" cargo build -q -j 2 --manifest-path "$W/Cargo.toml" -p skyarch-wayland --example drops
read -r A B <<< "${SCALES:-2 1.25}"
cat > "$D/desk.lua" <<LUA
skyarch_build = { module = "$W/config/hypr/skyarch.lua", shell = "/bin/true", daemon = "/bin/true" }
require("$W/config/hypr/hyprland.lua")
hl.config({ ecosystem = { enforce_permissions = false, no_donation_nag = true, no_update_news = true },
  animations = { enabled = ${SLIDES:-false} }, misc = { disable_autoreload = true, disable_watchdog_warning = true, disable_splash_rendering = true } })
hl.monitor({ output = "", mode = "1280x800@60", position = "8000x0", scale = 1 })
hl.monitor({ output = "ONE", mode = "1728x1080@120", position = "0x0", scale = $A, reserved = { top = 40, bottom = 60 } })
hl.monitor({ output = "TWO", mode = "1600x1000@60", position = "2000x30", scale = $B })
-- skyarch's own binding leaves out virtual pointers, which may be the agent's.
hl.bind("SUPER + mouse:272", hl.dsp.window.drag(), { mouse = true })
hl.exec_cmd("$D/in.sh")
LUA
cat > "$D/in.sh" <<SH
#!/bin/bash
# Only once, also where the configuration is read again.
mkdir "$D/started" 2>/dev/null || exit 0
export WAYLAND_DISPLAY=wayland-1; sleep 1
{ hyprctl output create headless ONE; hyprctl output create headless TWO; sleep 1
  hyprctl eval 'hl.monitor({ output = "WAYLAND-1", disabled = true })'; sleep 1
  ${THEN:-$W/target/debug/examples/drops $*}; echo "exit \$?"; } > "$D/result" 2>&1
hyprctl dispatch 'hl.dsp.exit()'
SH
cat > "$D/up.sh" <<SH
#!/bin/bash
export HOME=$D/home USER=nobody LANG=C.UTF-8 PATH=$H:/usr/bin D=$D W=$W XDG_CURRENT_DESKTOP=Hyprland XDG_SESSION_TYPE=wayland
export GSETTINGS_BACKEND=keyfile HYPRLAND_NO_SD_NOTIFY=1 HYPRLAND_NO_SD_VARS=1 HYPRLAND_NO_SD_TARGET=1
unset DISPLAY HYPRLAND_INSTANCE_SIGNATURE DBUS_SESSION_BUS_ADDRESS XDG_CONFIG_HOME XDG_STATE_HOME XDG_CACHE_HOME XDG_DATA_HOME
exec timeout ${MOST:-600} bwrap --dev-bind / / --tmpfs "$XDG_RUNTIME_DIR" --chmod 0700 "$XDG_RUNTIME_DIR" \\
  --bind "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" "$XDG_RUNTIME_DIR/outer" --unshare-pid --proc /proc --die-with-parent \\
  dbus-run-session -- sh -c 'WAYLAND_DISPLAY=$XDG_RUNTIME_DIR/outer Hyprland --config $D/desk.lua > $D/hyprland.log 2>&1'
SH
chmod +x "$D/in.sh" "$D/up.sh"; rm -f "$D/result"; [ ! -d "$D/started" ] || rmdir "$D/started"
hyprctl dispatch "hl.dsp.exec_cmd(\"$D/up.sh\", { workspace = \"8 silent\", render_unfocused = true, no_initial_focus = true })" > /dev/null
for _ in $(seq "${MOST:-600}"); do grep -q '^exit ' "$D/result" 2>/dev/null && break; sleep 1; done
cat "$D/result"; grep -q '^exit 0$' "$D/result"
