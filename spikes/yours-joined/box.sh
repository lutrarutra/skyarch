#!/bin/bash
# box.sh [prepare|warm|look|all|update]: from a wish in the chat to the person's own skyarch, and over a pretend update, with
# skyarch's own programs as the packages have them (docs/own-builds.md). A box without a network and without anything of
# the person's session or home: its display is a sway without a screen, in which Hyprland is a window, and the person is
# a keyboard on that sway. The model and the coding agent are stand-ins (model.py, claude); the system's agent is Pi.
#
#   prepare   the packages' files, the Git repository with the version after this one, and the home folder
#   warm      builds once in the box, so that the test has only the change to build
#   look      starts it, asks something, and takes pictures; all: the whole way
#   update    only from the update on, after `all` once
#
# BOX: its folder. SWAY: a folder with Arch's packages of sway, wlroots0.20, libliftoff and grim unpacked, and shim.c built as
# usr/lib/shim.so (gcc -shared -fPIC). The programs are those in target/release. PI: the folder with Pi's release.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd) source=$(cd "$(dirname "$0")/../.." && pwd)
: "${BOX:?}" "${SWAY:?}" "${PI:?}"
home=$BOX/home

prepare() {
  BOX=$BOX "$source/dev/own/box.sh" pack
  rm -rf "$BOX/repo" "$home/.local" "$home/.config" && mkdir -p "$home/.local/bin" "$home/.config/hypr" "$home/.config/skyarch" "$home/.config/glib-2.0/settings"
  git clone -q --no-local --single-branch --branch "$(git -C "$source" branch --show-current)" "$source" "$BOX/repo"
  git -C "$BOX/repo" config uploadpack.allowAnySHA1InWant true
  BOX=$BOX "$source/dev/own/box.sh" release "$BOX/repo" HEAD 1.0
  cp "$BOX/installed" "$BOX/installed-1"
  # The version after it changes something near the person's change.
  sed -i 's/^fn tick(clock: Label) {/\/\/\/ Keeps the clock right.\n&/' "$BOX/repo/crates/skyarch-shell/src/bar.rs"
  git -C "$BOX/repo" commit -qam "The version after"
  BOX=$BOX "$source/dev/own/box.sh" release "$BOX/repo" HEAD 2.0
  mv "$BOX/installed" "$BOX/installed-2" && cp "$BOX/installed-1" "$BOX/installed"
  printf '[ai/skyarch/Setup]\nfinished=1\n[org/gnome/desktop/interface]\ncolor-scheme='"'prefer-dark'"'\n' > "$home/.config/glib-2.0/settings/keyfile"
  cat > "$home/.config/hypr/hyprland.lua" <<END
require("$BOX/hyprland.lua")
hl.config({ ecosystem = { no_donation_nag = true, no_update_news = true }, animations = { enabled = false } })
hl.monitor({ output = "", mode = "1600x1000@60", position = "0x0", scale = 1 })
END
  cat > "$home/.config/skyarch/models.json" <<'END'
{ "servers": [{ "id": "box", "api": "openai", "url": "http://127.0.0.1:9001", "key": false }],
  "hosted": [{ "server": "box", "model": "m" }],
  "agent": "pi", "agent_defaults": { "pi": { "model": "skyarch/box/m" } },
  "developer": { "agent": "claude-code", "own": true } }
END
  printf '[user]\nname = Somebody\nemail = somebody@example.com\n' > "$home/.gitconfig"
  install -m755 "$here/claude" "$home/.local/bin/claude"
  local version
  version=$(sed -n '/^pub const PROGRAM/,/^}/s/.*version: "\(.*\)".*/\1/p' "$source/crates/skyarch-models/src/pi.rs")
  mkdir -p "$home/.local/share/skyarch/pi/program/$version" && cp -r "$PI/pi" "$home/.local/share/skyarch/pi/program/$version/"
}

box() {
  mkdir -p "$BOX/out" "$home/.cargo/registry" "$home/.rustup"
  bwrap --unshare-all --die-with-parent --new-session --clearenv --setenv PATH /usr/bin --setenv HOME "$home" --setenv USER somebody \
    --setenv LANG C.UTF-8 --setenv XDG_RUNTIME_DIR /run/u --setenv DBUS_SESSION_BUS_ADDRESS unix:path=/run/u/bus --setenv BOX "$BOX" \
    --setenv XDG_CURRENT_DESKTOP Hyprland --setenv XDG_SESSION_TYPE wayland --setenv GSETTINGS_BACKEND keyfile --setenv XDG_DATA_DIRS /usr/share \
    --setenv CARGO_NET_OFFLINE true --setenv CARGO_BUILD_JOBS 2 --setenv PYTHONDONTWRITEBYTECODE 1 --setenv TERM dumb \
    --ro-bind "$BOX/usr" /usr --ro-bind /usr /real-usr --symlink usr/lib /lib --symlink usr/lib /lib64 --symlink usr/bin /bin \
    --ro-bind /etc /etc --ro-bind /sys /sys --proc /proc --dev /dev --dev-bind /dev/dri/renderD128 /dev/dri/renderD128 \
    --tmpfs /tmp --tmpfs /run --dir /run/u --chmod 0700 /run/u --bind "$BOX" "$BOX" --ro-bind "$BOX/usr" "$BOX/usr" \
    --ro-bind "$HOME/.cargo/registry" "$home/.cargo/registry" --ro-bind "$HOME/.rustup" "$home/.rustup" \
    --ro-bind "$here" /box/src --bind "$BOX/out" /box/out --ro-bind "$SWAY" /t --chdir "$home" "$@"
}

case ${1:-all} in
  prepare) prepare ;;
  warm) box bash -c 'skyarch own source && cd ~/.local/share/skyarch/own/source && git commit -q --allow-empty -m "Nothing" -m "To have all compiled." && skyarch own build
    rm -rf ~/.local/share/skyarch/own' ;;
  *) rm -rf "$BOX/out" && box /usr/bin/python3 /box/src/inside.py "$1" ;;
esac
