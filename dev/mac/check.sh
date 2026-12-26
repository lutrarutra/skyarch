#!/bin/bash
# Looks at how a Mac runs skyarch and writes it all down in one file, ~/skyarch-mac-report.txt.
#
#   dev/mac/check.sh             logged in to skyarch, in a terminal
#   dev/mac/check.sh lock        the same place: you lock and unlock once, and it watches
#
# It changes nothing, needs no root and sends nothing. What it saw of the lock is kept in
# ~/skyarch-mac-lock.txt, for the report. The report has no names of people, computers,
# networks or devices, no serial numbers and no addresses; read it before you pass it on. "ok" is as it
# should be, "LOOK" isn't or couldn't be told, and a line without either is just information.

set -uo pipefail

REPORT=$HOME/skyarch-mac-report.txt
LOCK=$HOME/skyarch-mac-lock.txt
LOOKS=0

part() { printf '\n== %s\n' "$*"; }
info() { printf '     %s: %s\n' "$1" "${2:-?}"; }
ok() { printf 'ok   %s: %s\n' "$1" "${2:-yes}"; }
look() {
  LOOKS=$((LOOKS + 1))
  printf 'LOOK %s: %s\n' "$1" "${2:-no}"
}
# is NAME VALUE PATTERN: ok when the value is like the pattern (a glob).
is() {
  # shellcheck disable=SC2053 # a pattern it is
  if [[ -n $2 && $2 == $3 ]]; then ok "$1" "$2"; else look "$1" "${2:-nothing} (expected: $3)"; fi
}
have() { command -v "$1" >/dev/null 2>&1; }
tree() { tr -d '\0' 2>/dev/null <"/proc/device-tree/$1"; }
first() { cat "$@" 2>/dev/null | head -1; }

# Without one of these a line below would say less than it seems to.
commands() {
  part "What this needs"
  local name missing=()
  for name in awk coredumpctl eglinfo find getent hyprctl hyprlock nmcli pacman pgrep pw-dump systemctl \
    systemd-analyze timeout uptime vulkaninfo; do
    have "$name" || missing+=("$name")
  done
  if ((${#missing[@]})); then look "commands" "missing: ${missing[*]}"; else ok "commands" "all there"; fi
}

# crashes SINCE [PROGRAM]: "name (how often), …" or "none", of what this user may see. Fails when that can't
# be told: no crash and no answer both leave coredumpctl with 1.
crashes() {
  local list
  if ! list=$(LC_ALL=C coredumpctl list --since="$1" --json=short 2>&1); then
    [[ $list == "No coredumps found." ]] || return 1
    list="[]"
  fi
  jq -r --arg only "${2:-}" '.[] | .exe // "?" | split("/") | last | select($only == "" or . == $only)' <<<"$list" |
    sort | uniq -c | awk '{ printf "%s%s (%s)", sep, $2, $1; sep = ", " } END { if (!NR) printf "none" }'
}

# failed [--user]: the units that failed. One with @ or \x in it may have a person's or a device's name.
failed() {
  local list plain hidden
  list=$(systemctl "$@" --failed --plain --no-legend) || return 1
  plain=$(cut -d' ' -f1 <<<"$list" | grep -vE '@|\\x' | grep . | paste -sd' ' -)
  hidden=$(cut -d' ' -f1 <<<"$list" | grep -cE '@|\\x')
  if ((hidden)); then plain+="${plain:+ }and $hidden not named here"; fi
  printf '%s' "${plain:-none}"
}

computer() {
  part "Computer"
  info "model" "$(tree model)"
  info "chip" "$(tr '\0' '\n' 2>/dev/null </proc/device-tree/compatible | grep -oE 't(8|6)[0-9]{3}' | head -1 |
    sed 's/t8103/M1 (t8103)/; s/t6000/M1 Pro (t6000)/; s/t6001/M1 Max (t6001)/; s/t6002/M1 Ultra (t6002)/')"
  info "cores" "$(nproc)"
  info "memory" "$(awk '/^MemTotal/ { printf "%d GB", ($2 + 524288) / 1048576 }' /proc/meminfo)"
  is "swap" "$(swapon --show=SIZE --noheadings 2>/dev/null | xargs)" "?*"
  info "free on the disk" "$(df -h --output=avail "$HOME" | tail -1 | tr -d ' ')"
  is "machine" "$(uname -m)" aarch64
  info "kernel" "$(uname -r)"
  is "page size" "$(getconf PAGESIZE)" 16384
  local firmware
  firmware=$(tree chosen/asahi,os-fw-version)
  # HDMI on the 14 and 16-inch works with 13.5 only, the microphones with it and later.
  is "firmware (macOS)" "$firmware" "13.5*"
  is "security modules" "$(first /sys/kernel/security/lsm)" "*landlock*"
}

packages() {
  part "Packages"
  local name
  for name in linux-asahi hyprland-skyarch aquamarine mesa vulkan-asahi asahi-audio speakersafetyd triforce-lv2 \
    skyarch-git skyarch-config skyarch-desktop skyarch-hw-asahi; do
    if pacman -Q "$name" >/dev/null 2>&1; then ok "$name" "$(pacman -Q "$name" | cut -d' ' -f2)"; else look "$name" "not installed"; fi
  done
  for name in llama-cpp ggml-vulkan; do
    info "$name (local models only)" "$(pacman -Q "$name" 2>/dev/null | cut -d' ' -f2 | grep . || echo "not installed")"
  done
  if [[ -e $HOME/.config/systemd/user/skyarchd.service ]]; then
    info "skyarch that runs" "the development build (cargo xtask deploy)"
  else
    info "skyarch that runs" "the packages"
  fi
}

screen() {
  part "Screen and GPU"
  if [[ -z ${HYPRLAND_INSTANCE_SIGNATURE:-} ]] || ! hyprctl version >/dev/null 2>&1; then
    look "Hyprland" "not reached: run this in a terminal inside skyarch, not over SSH"
  else
    info "Hyprland" "$(hyprctl version -j | jq -r '.version // .tag')"
    local flag
    # What our patches add to its list, which skyarch asks for.
    for flag in "popup grabs need focus" "clicks in windows" "opens behind" "hand on request"; do
      if hyprctl version -j | grep -qF "$flag"; then ok "patch: $flag"; else look "patch: $flag" "missing: is this hyprland-skyarch, and was the session started anew?"; fi
    done
    hyprctl monitors -j | jq -r '.[] | "     screen \(.name): \(.width)x\(.height) at \(.refreshRate | round) Hz, scale \(.scale)"'
    is "built-in screen's rate (120 on 14 and 16-inch)" "$(hyprctl monitors -j | jq -r '.[] | select(.name | startswith("eDP")) | .refreshRate | round')" "120"
    is "direct scanout" "$(hyprctl getoption render:direct_scanout -j | jq -r '.int // .value // empty')" 0
    local errors
    if ! errors=$(hyprctl configerrors); then
      look "configuration" "couldn't be told"
    elif [[ -z $(grep -v '^no errors$' <<<"$errors" | tr -d '[:space:]') ]]; then
      ok "configuration" "no errors"
    else
      look "configuration" "has errors: hyprctl configerrors"
    fi
  fi
  local gl vulkan card
  gl=$(timeout 30 eglinfo -B 2>/dev/null | sed -n 's/^OpenGL core profile renderer: //p' | sort -u | head -1)
  is "OpenGL" "$gl" "*Apple*"
  vulkan=$(timeout 30 vulkaninfo --summary 2>/dev/null | sed -n 's/^[[:space:]]*deviceName[[:space:]]*= //p' | paste -sd, -)
  is "Vulkan" "$vulkan" "*Apple*"
  for card in /sys/class/drm/card[0-9] /sys/class/drm/card[0-9][0-9]; do
    [[ -e $card ]] && info "${card##*/}" "$(basename "$(readlink -f "$card/device/driver")")"
  done
  info "strip beside the notch in use" "$(first /sys/module/appledrm/parameters/show_notch)"
}

sound() {
  part "Sound"
  is "speakersafetyd" "$(systemctl is-active speakersafetyd.service)" active
  is "PipeWire" "$(systemctl --user is-active pipewire.service)" active
  is "WirePlumber" "$(systemctl --user is-active wireplumber.service)" active
  # Nodes of the computer itself: a headset's has a person's name.
  local nodes
  nodes=$(timeout 10 pw-dump 2>/dev/null | jq -r '.[] | select(.type == "PipeWire:Interface:Node") | .info.props
    | select((."media.class" // "") | test("^Audio/(Sink|Source)"))
    | select((."node.name" // "") | test("bluez|usb") | not)
    | "     \(."media.class"): \(."node.description" // ."node.name"), \(."audio.channels" // "?") channels"')
  [[ -n $nodes ]] && printf '%s\n' "$nodes"
  # Asahi's makes one good channel of the three microphones.
  if grep -qE 'Audio/Source.*, 1 channels' <<<"$nodes"; then
    ok "microphone" "one channel"
  else
    look "microphone" "no source with one channel: speech recognition would get the raw ones, or none"
  fi
}

lights() {
  part "Lights, battery, keys"
  local device
  for device in /sys/class/backlight/apple-panel-bl /sys/class/leds/kbd_backlight; do
    if [[ -e $device ]]; then
      ok "${device##*/}" "$(first "$device/brightness") of $(first "$device/max_brightness")"
    else
      look "${device##*/}" "missing"
    fi
  done
  local battery=/sys/class/power_supply/macsmc-battery
  is "battery" "$(first $battery/capacity) %" "[0-9]* %"
  is "charge limit" "$(first $battery/charge_control_end_threshold)" "[0-9]*"
  if tr '\0' ' ' 2>/dev/null </proc/device-tree/compatible | grep -qE 'j(293|493) '; then
    is "Touch Bar" "$(systemctl is-active tiny-dfr.service)" active
  fi
}

sleep_and_networks() {
  part "Sleep and networks"
  # Deep sleep restarts a 16-inch M1 Pro on kernels that have it.
  is "sleep the kernel would use" "$(first /sys/power/mem_sleep)" "*\[s2idle\]*"
  is "sleep asked for" "$(systemd-analyze cat-config systemd/sleep.conf 2>/dev/null | sed -n 's/^MemorySleepMode=//p' | tail -1)" s2idle
  info "times it slept since the start" "$(first /sys/power/suspend_stats/success), and failed to: $(first /sys/power/suspend_stats/fail)"
  is "Wi-Fi after waking" "$(systemctl show --property=LoadState --value skyarch-wifi-wake.service)" loaded
  info "its last result" "$(systemctl show --property=Result --value skyarch-wifi-wake.service)"
  is "Wi-Fi" "$(nmcli -t -f TYPE,STATE device 2>/dev/null | sed -n 's/^wifi://p' | head -1)" connected
  is "Bluetooth" "$(systemctl is-active bluetooth.service)" active
}

services() {
  part "Services"
  local name
  for name in greetd NetworkManager power-profiles-daemon; do
    is "$name" "$(systemctl is-active "$name.service")" active
  done
  for name in skyarchd skyarch-shell skyarch-idle; do
    is "$name" "$(systemctl --user is-active "$name.service")" active
  done
  is "failed, of the system" "$(failed || echo "couldn't be told")" none
  is "failed, of yours" "$(failed --user || echo "couldn't be told")" none
  # Without UTF-8 the login screen draws its box from odd characters.
  is "language" "$(sed -n 's/^LANG=//p' /etc/locale.conf | tail -1)" "*[Uu][Tt][Ff]*8*"
  is "text consoles take UTF-8" "$(first /sys/module/vt/parameters/default_utf8)" 1
  # Only which programs, never what they had open.
  is "crashed since the start" "$(crashes "$(uptime -s)" || echo "couldn't be told")" none
}

locked() { hyprctl -j locked | jq -r .locked; }

lock() {
  part "Lock screen"
  is "hyprlock" "$(pacman -Q hyprlock 2>/dev/null | cut -d' ' -f2)" "[0-9]*"
  is "its service" "$(systemctl --user show --property=LoadState --value skyarch-lock.service)" loaded
  # Both are gone after the next login.
  if [[ -e $XDG_RUNTIME_DIR/skyarch-lock.failed ]]; then look "since the login" "asked for, and it didn't lock"; fi
  if [[ -e $XDG_RUNTIME_DIR/skyarch-lock.env ]]; then look "since the login" "it crashed, and is drawn without the GPU now"; fi
  if [[ -s $LOCK ]]; then
    cat "$LOCK"
    LOOKS=$((LOOKS + $(grep -c '^LOOK ' "$LOCK")))
  else
    look "tried" "not yet: dev/mac/check.sh lock"
  fi
}

# Whether the person can get in should the lock screen not open: another session of theirs, over SSH or on a
# text console.
another_way_in() {
  local id desktop
  desktop=$(ps -o lsession= -p "$(pgrep -xo Hyprland)" | tr -d ' ')
  while read -r id; do
    [[ $id == "$desktop" || $(loginctl show-session "$id" --property=Type --value) != tty ]] || return 0
  done < <(loginctl list-sessions --json=short | jq -r --argjson uid "$EUID" '.[] | select(.uid == $uid and (.class // "user") == "user") | .session')
  return 1
}

# waits SECONDS COMMAND…: until the command is true; fails when it isn't by then.
waits() {
  local end=$((SECONDS + $1))
  shift
  until "$@"; do
    ((SECONDS < end)) || return 1
    sleep 0.2
  done
}
is_locked() { [[ $(locked) == true ]]; }
is_open() { [[ $(locked) == false ]]; }
starts() { is_locked || [[ $(systemctl --user is-active skyarch-lock.service) == activ* ]]; }

# ended_well SINCE: whether the last lock screen started since then ended by itself and well, which it only does
# with the password. One that crashed or was ended leaves a word in the journal.
ended_well() {
  journalctl --user --unit=skyarch-lock --since="$1" --output=cat --no-pager |
    awk '/^Started /{w = 1} /Failed with result|^Stopp(ed|ing) /{w = 0} END {exit !w}'
}

# Watches one lock and unlock, by the person's own hands.
watch_lock() {
  local begun start
  begun=$(date '+%F %T')
  info "tried on" "${begun% *}"
  if ! waits 60 starts; then
    look "Command+L" "nothing started within a minute"
    return
  fi
  start=$SECONDS
  if waits 40 is_locked; then
    ok "locks" "after $((SECONDS - start)) s"
    sleep 2
    is "the system knows" "$(loginctl show-session "$(ps -o lsession= -p "$(pgrep -xo Hyprland)" | tr -d ' ')" --property=LockedHint --value)" yes
    if waits 900 is_open; then
      # One that crashes at its end mustn't lock again.
      sleep 15
      if ended_well "$begun"; then ok "unlocks" "with the password"; else look "unlocks" "it was opened, but not by the lock screen with the password"; fi
      if is_open; then ok "stays open"; else look "stays open" "it locked again by itself"; fi
    else
      look "unlocks" "not within 15 minutes"
    fi
  else
    look "locks" "NOT LOCKED 40 s after the start. Don't leave the Mac alone with the session open"
  fi
  is "hyprlock crashed meanwhile" "$(crashes "$begun" hyprlock || echo "couldn't be told")" none
}

try_lock() {
  if ! hyprctl version >/dev/null 2>&1; then
    echo "Hyprland isn't reached: run this in a terminal inside skyarch, not over SSH." >&2
    return 1
  fi
  if is_locked; then
    echo "It is locked already." >&2
    return 1
  fi
  if ! another_way_in; then
    cat >&2 <<'END'
First open a second way in, for the case that the lock screen doesn't let you:
  Ctrl+Option+fn+F3, sign in there, and come back with Ctrl+Option+fn+F1 (or F2);
  or sign in from another computer over SSH.
Leave it open and run this again.
END
    return 1
  fi
  cat <<'END'
Save your work. Then press Command+L, and open the lock screen with your password.

If it is black, says "Oopsie daisy" for longer than half a minute, or doesn't take the right password (stop after
two tries: three close the account for 10 minutes), go to your second way in and type
  pkill -9 hyprlock
The lock screen is back within half a minute. If it isn't, this opens the session without it:
  hyprctl --instance 0 eval 'hl.clear_crashed_lockscreen()'

Waiting for Command+L …
END
  watch_lock 2>/dev/null >"$LOCK.new"
  mv "$LOCK.new" "$LOCK"
  echo
  cat "$LOCK"
  printf '\nKept in %s, for the report. Sign out of the second way in.\n' "$LOCK"
  ! grep -q '^LOOK ' "$LOCK"
}

# version NAME PROGRAM
version() {
  local said
  if said=$(timeout 60 "$2" --version 2>/dev/null </dev/null | head -1 | cut -c1-80) && [[ -n $said ]]; then
    ok "$1" "$said"
  else
    look "$1" "doesn't run: ${2/#$HOME/\~} --version"
  fi
}

agents() {
  part "The agents' programs"
  local name program
  version skyarch skyarch
  for name in claude codex pi opencode; do
    have "$name" && version "$name, your own" "$(command -v "$name")"
  done
  # skyarch's own copies, wherever this version keeps them.
  local own=0
  while IFS= read -r program; do
    own=$((own + 1))
    version "${program##*/}, skyarch's" "$program"
  done < <(find -L "$HOME/.local/share/skyarch" -maxdepth 7 -type f -perm -u+x \
    \( -name claude -o -name codex -o -name pi -o -name opencode \) 2>/dev/null | sort -u | head -8)
  ((own)) || info "skyarch's own copies" "none installed"
}

report() {
  printf 'skyarch on a Mac, %s\n' "$(date +%F)"
  commands
  computer
  packages
  screen
  sound
  lights
  sleep_and_networks
  services
  lock
  agents
  part "Result"
  if ((LOOKS)); then
    printf '     %s to look at\n' "$LOOKS"
  else
    printf '     all as it should be\n'
  fi
}

# Should a name have slipped into something above after all, it goes here.
without_names() {
  local names=() name
  for name in "$USER" "$(uname -n)" "$(getent passwd "$USER" | cut -d: -f5 | cut -d, -f1)"; do
    [[ ${#name} -gt 2 && $name != skyarch ]] &&
      names+=(-e "s/\\b$(printf '%s' "$name" | sed 's/[][\/.*^$]/\\&/g')\\b/…/g")
  done
  sed -e "s|$HOME|~|g" -e 's/\([0-9A-Fa-f]\{2\}:\)\{5\}[0-9A-Fa-f]\{2\}/…/g' "${names[@]}"
}

have jq || {
  echo "jq is missing: dev/mac/setup.sh system" >&2
  exit 1
}
[[ $EUID != 0 ]] || {
  echo "Run it as yourself, in a terminal inside skyarch." >&2
  exit 1
}
case ${1:-} in
  "") ;;
  lock)
    try_lock
    exit
    ;;
  *)
    echo "dev/mac/check.sh [lock]" >&2
    exit 2
    ;;
esac
report 2>/dev/null | without_names | tee "$REPORT"
printf '\nWritten to %s\n' "$REPORT"
