#!/bin/bash
# A desktop of its own to try own builds in (docs/own-builds.md): a systemd, a session bus and a Hyprland that nothing
# of this computer's session hears of, with skyarch's packages as this source would make them in /usr.
#
# To look at an own build before it is used (`skyarch own build` says its name):
#
#   dev/own/box.sh show BUILD         a desktop with that build and an empty home folder, in a window that is behind
#   dev/own/box.sh run skyarch screenshot "$PWD/target/own-show/seen.png"
#   dev/own/box.sh run skyarch-settings about
#   dev/own/box.sh screen 2880x1800 2 gives it a screen of that size and scale instead of the window
#   dev/own/box.sh down               ends it: do that before the next one
#
# The person's session isn't touched and nothing is chosen in it. It has the network. Its agent has no
# model, so it does nothing. Where this is such a box itself, as when skyarch is tested,
# what skyarch confines (previews of attached pictures) can't read its libraries there.
#
# To try skyarch's own part in this, without the packages:
#
#   dev/own/box.sh pack               the packages' files, from target/release, into the box
#   dev/own/box.sh release REPO REF   says that the installed version was built from REF of the Git repository REPO
#   dev/own/box.sh up [WORKSPACE]     starts it in a window on that workspace of yours (default: 8), behind
#   dev/own/box.sh run COMMAND…       runs something in it
#   dev/own/box.sh down               ends it
#
# The person's home folder isn't in it, but for the source, the box and what cargo has already; nor is the network
# (but for `show`), the system's bus, its logs or the sound. BOX is its folder (default: target/own-box).
set -euo pipefail
source=$(cd "$(dirname "$0")/../.." && pwd)
shown=$source/target/own-show
# What was started last, unless it is said.
box=${BOX:-$(cat "$source/target/own-last" 2>/dev/null || echo "$source/target/own-box")}
runtime=/run/user/$(id -u)

# Whether it runs. A number alone could be another program's by now, if its desktop ended some other way.
runs() {
  [[ -e $box/pid ]] && tr '\0' '\n' 2>/dev/null < "/proc/$(cat "$box/pid")/cmdline" | grep -qxF "$box/inside.sh"
}

pack() {
  local root=$box/packages
  rm -rf "$root" && mkdir -p "$root" "$box/build"
  ln -sfn "$source" "$box/build/skyarch"
  # The recipe itself says what is installed where.
  (
    # What runs as root isn't used here, so it needn't be built.
    install() { [[ $* == *target/release/skyarch-pkgd* ]] || command install "$@"; }
    # shellcheck disable=SC2034
    srcdir=$box/build pkgdir=$root startdir=$source/packaging/arch/skyarch-git
    cd "$srcdir" && . "$startdir/PKGBUILD" && pkgver=box && cd "$srcdir" && package
  )
  rm "$root/usr/share/skyarch/source"
  ln -s "$box/installed" "$root/usr/share/skyarch/source"
  local schemas=$root/usr/share/glib-2.0/schemas
  cp -n /usr/share/glib-2.0/schemas/*.xml /usr/share/glib-2.0/schemas/*.override "$schemas/" 2>/dev/null || true
  glib-compile-schemas "$schemas"
  cp "$source/config/hypr/hyprland.lua" "$box/hyprland.lua"
  rm -rf "$box/usr" && merge ""
}

# A /usr of the packages' files and links to all the rest, which the box has at /real-usr. (Not every kernel lets an
# overlay be mounted without root.)
merge() {
  local there ours name
  mkdir -p "$box/usr/$1"
  for there in "/usr/$1"/* "$box/packages/usr/$1"/*; do
    name=${there##*/} ours=$box/packages/usr/$1/${there##*/}
    if [[ -d $ours && ! -L $ours ]]; then
      [[ -d $box/usr/$1/$name ]] || merge "$1$name/"
    elif [[ -e $ours || -L $ours ]]; then
      cp -Pf "$ours" "$box/usr/$1/"
    elif [[ -e $there || -L $there ]]; then
      ln -sfn "/real-usr/$1$name" "$box/usr/$1/$name"
    fi
  done
}

release() {
  local commit
  commit=$(git -C "$1" rev-parse "$2^{commit}")
  printf 'repository file://%s\ncommit %s\nversion %s\n' "$(realpath "$1")" "$commit" "${3:-$2}" > "$box/installed.new"
  mv "$box/installed.new" "$box/installed"
}

# With what is installed, and the build in a home folder of its own, where it is chosen.
show() {
  local own=${XDG_DATA_HOME:-$HOME/.local/share}/skyarch/own build=${1:?which build}
  [[ -f $own/builds/$build/build.json ]] || { echo "there is no build $build: skyarch own" >&2; exit 1; }
  box=$shown
  [[ ! -e $box/pid ]] || down
  rm -rf "$box" && mkdir -p "$box/home/.local/share/skyarch/own/builds"
  cp -r "$own/builds/$build" "$box/home/.local/share/skyarch/own/builds/"
  ln -s "builds/$build" "$box/home/.local/share/skyarch/own/on"
  cp "$source/config/hypr/hyprland.lua" "$box/hyprland.lua"
  mkdir -p "$box/home/.config/glib-2.0/settings"
  touch "$box/network"
  # Without the first start's questions.
  printf '[ai/skyarch/Setup]\nfinished=1\n' > "$box/home/.config/glib-2.0/settings/keyfile"
  up "${2:-8}"
  echo "$box" > "$source/target/own-last"
  for _ in {1..50}; do
    sleep 0.2
    run hyprctl layers 2>/dev/null | grep -q skyarch-bar && { run skyarch own | sed -n 1p; return; }
  done
  echo "its bar doesn't show: $box/systemd.log" >&2
  exit 1
}

up() {
  local home=$box/home
  ! runs || { echo "it is up already" >&2; exit 1; }
  mkdir -p "$home/.config/hypr" "$home/.cargo/registry" "$home/.rustup"
  # It needs the system's bus.
  mkdir -p "$home/.config/systemd/user" && ln -sfn /dev/null "$home/.config/systemd/user/skyarch-idle.service"
  cat > "$home/.config/hypr/hyprland.lua" <<END
require("$box/hyprland.lua")
hl.config({ ecosystem = { no_donation_nag = true, no_update_news = true }, animations = { enabled = false } })
hl.monitor({ output = "", mode = "1600x1000@60", position = "0x0", scale = 1 })
-- As Hyprland does itself where it isn't a window.
hl.on("hyprland.start", function()
  hl.exec_cmd("systemctl --user import-environment WAYLAND_DISPLAY HYPRLAND_INSTANCE_SIGNATURE XDG_CURRENT_DESKTOP; "
    .. "systemctl --user start hyprland-session.target")
end)
END
  cat > "$box/inside.sh" <<END
#!/bin/bash
# Its services never see the window's display, which is the person's own.
env -u WAYLAND_DISPLAY -u HL_EXEC_RULE_TOKEN /usr/lib/systemd/systemd --user --unit=basic.target --log-target=console > "$box/systemd.log" 2>&1 &
until [ -S "$runtime/bus" ]; do sleep 0.1; done
exec Hyprland > "$box/hyprland.log" 2>&1
END
  chmod +x "$box/inside.sh"
  rm -f "$box/info"
  # By the session's Hyprland, which puts its window on that workspace, behind: nobody's keys go into it.
  hyprctl dispatch "hl.dsp.exec_cmd(\"BOX='$box' '$source/dev/own/box.sh' start\", { workspace = '${1:-8} silent', render_unfocused = true })" \
    > /dev/null
  for _ in {1..100}; do
    sleep 0.2
    # The first process of the box, as this side numbers it.
    grep -o '"child-pid": [0-9]*' "$box/info" 2>/dev/null | grep -o '[0-9]*$' > "$box/pid" || continue
    run test -S "$runtime/wayland-1" 2>/dev/null && return
  done
  cat "$box/up.log" >&2
  exit 1
}

start() {
  # Where this runs in such a box itself, there is a /real-usr, and what says the version is a link.
  local home=$box/home net=(--unshare-net) usr=(--ro-bind /usr /usr --ro-bind-try /real-usr /real-usr) said
  said=$(realpath -m /usr/share/skyarch/source)
  # Where it is a file, it comes with /usr, or the box has a link of its own there.
  [[ $said == /usr/share/skyarch/source ]] && said=() || said=(--ro-bind-try "$said" "$said")
  [[ ! -e $box/network ]] || net=()
  [[ ! -d $box/usr ]] || usr=(--ro-bind /usr /real-usr --ro-bind "$box/usr" /usr)
  # Only a scope of its own has a control group that the systemd in it can use.
  # shellcheck disable=SC2016
  exec systemd-run --user --scope --quiet --collect -p Delegate=yes -p MemoryMax=4G bash -c '
    group=/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)
    exec bwrap --tmpfs / --ro-bind /etc /etc --ro-bind /var /var --tmpfs /var/log --ro-bind /run /run --tmpfs /run/log \
      --ro-bind /sys /sys --bind "$group" /sys/fs/cgroup "$@"' box \
    "${usr[@]}" --symlink usr/bin /bin --symlink usr/bin /sbin --symlink usr/lib /lib \
    --symlink usr/lib /lib64 \
    --dev /dev --dev-bind /dev/dri /dev/dri --proc /proc --tmpfs /tmp --tmpfs /run/dbus \
    --tmpfs "$runtime" --chmod 0700 "$runtime" \
    --tmpfs "$HOME" "${said[@]}" --ro-bind "$source" "$source" --bind "$box" "$box" \
    --ro-bind-try "$HOME/.cargo/registry" "$home/.cargo/registry" \
    --ro-bind-try "$HOME/.rustup" "$home/.rustup" \
    --unshare-pid "${net[@]}" --unshare-ipc --unshare-cgroup --chdir "$home" \
    --clearenv --setenv HOME "$home" --setenv USER "$USER" --setenv PATH /usr/bin --setenv LANG C.UTF-8 \
    --setenv XDG_RUNTIME_DIR "$runtime" --setenv DBUS_SESSION_BUS_ADDRESS "unix:path=$runtime/bus" \
    --setenv XDG_CURRENT_DESKTOP Hyprland --setenv XDG_SESSION_TYPE wayland --setenv GSETTINGS_BACKEND keyfile \
    --setenv CARGO_NET_OFFLINE true --setenv XDG_DATA_DIRS /usr/share \
    --bind "$runtime/$WAYLAND_DISPLAY" "$runtime/outside" --setenv WAYLAND_DISPLAY "$runtime/outside" \
    ${HL_EXEC_RULE_TOKEN:+--setenv HL_EXEC_RULE_TOKEN "$HL_EXEC_RULE_TOKEN"} \
    --info-fd 3 "$box/inside.sh" 3> "$box/info" > "$box/up.log" 2>&1 < /dev/null
}

# With what Hyprland gave its programs, once it runs.
run() {
  local net=(--net)
  # The computer's own is where this is already.
  [[ ! -e $box/network ]] || net=()
  # shellcheck disable=SC2016
  nsenter --target "$(cat "$box/pid")" --user --preserve-credentials --mount --pid "${net[@]}" --ipc --cgroup -- \
    env -i HOME="$box/home" USER="$USER" PATH=/usr/bin LANG=C.UTF-8 TERM=dumb XDG_RUNTIME_DIR="$runtime" \
    DBUS_SESSION_BUS_ADDRESS="unix:path=$runtime/bus" GSETTINGS_BACKEND=keyfile XDG_CURRENT_DESKTOP=Hyprland \
    CARGO_NET_OFFLINE=true ${CARGO_BUILD_JOBS:+CARGO_BUILD_JOBS=$CARGO_BUILD_JOBS} bash -c '
      cd; for d in "$XDG_RUNTIME_DIR"/hypr/*/; do [ -d "$d" ] && export HYPRLAND_INSTANCE_SIGNATURE=$(basename "$d"); done
      # The settings that the chosen build brings.
      for d in ~/.local/share/skyarch/own/on/schemas; do [ -d "$d" ] && export GSETTINGS_SCHEMA_DIR=$(realpath "$d"); done
      export WAYLAND_DISPLAY=wayland-1; exec "$@"' run "$@"
}

# A screen as large and sharp as the person's: the window is smaller, and faults in a drawing hide there.
screen() {
  local output
  for output in $(run hyprctl monitors | awk '/^Monitor/ { print $2 }'); do
    [[ $output != BOX ]] || continue
    run hyprctl output create headless BOX > /dev/null
    run hyprctl eval "hl.monitor({ output = \"$output\", disabled = true })" > /dev/null
  done
  run hyprctl eval "hl.monitor({ output = \"BOX\", mode = \"$1@60\", position = \"0x0\", scale = ${2:-1} })" > /dev/null
}

down() {
  # Its first process, with which all others end. It hears no other signal.
  ! runs || kill -KILL "$(cat "$box/pid")" 2>/dev/null || true
  rm -f "$box/pid" "$source/target/own-last"
}

mkdir -p "$box"
command=${1:-help}
shift || true
case $command in
  pack | release | show | screen | up | start | run | down) "$command" "$@" ;;
  *) sed -n '2,/^set/s/^# \?//p' "$0" ;;
esac
