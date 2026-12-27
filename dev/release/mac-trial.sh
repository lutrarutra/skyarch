#!/bin/bash
# Runs inside the virtual computer that try-mac-image.sh starts, as root: looks whether the image came up, and tells it
# through a port of its own. The first start, a restart, and the second start, which is the one with the new UUIDs.
# Each line is "ok:", "bad:", "info:", "photo NAME" (it takes one then) or "end".
set -uo pipefail

exec 3>/dev/virtio-ports/skyarch.trial
tell() { echo "$*" >&3; }
try() { if "${@:2}" >/dev/null 2>&1; then tell "ok: start $start: $1"; else tell "bad: start $start: $1"; fi; }
# lines WHAT: each line of stdin as an info.
lines() { while IFS= read -r line; do tell "info: $1: $line"; done; }
photo() {
  tell "photo $start-$1"
  sleep 4
}
# within SECONDS COMMAND…: whether it comes true in that time.
within() {
  local end=$((SECONDS + $1))
  until "${@:2}" >/dev/null 2>&1; do
    ((SECONDS < end)) || return 1
    sleep 2
  done
}

here=/var/lib/skyarch-trial
mkdir -p $here
start=$(($(cat $here/starts 2>/dev/null || echo 0) + 1))
echo $start >$here/starts
# Without KVM all of it takes many times as long.
patience=${PATIENCE:-1}

tell "info: start $start: $(uname -r), pages of $(getconf PAGESIZE), $(date -u '+%F %T')"
timeout $((300 * patience)) systemctl is-system-running --wait >/dev/null
tell "info: start $start: the system is $(systemctl is-system-running), after $(cut -d. -f1 /proc/uptime) s"

# These need a Mac: its Bluetooth keys in the NVRAM, and its speakers.
failed=$(systemctl list-units --failed --plain --no-legend | awk '{ print $1 }' | grep -vxE 'asahi-(btsync|wifisync)\.service|speakersafetyd\.service')
try "no unit failed${failed:+ ($(paste -sd' ' <<<"$failed"))}" test -z "$failed"
for unit in $failed; do journalctl -b -u "$unit" --no-pager -o cat | tail -15 | lines "$unit"; done

told=$(tr -d '\0' </proc/device-tree/chosen/asahi,efi-system-partition)
try "it is told its EFI partition, as a Mac is" test "$told" == "$EFI_PARTITION" -a -e "/dev/disk/by-partuuid/$told"
# first-boot gives it a new UUID, which must not take it away (docs/mac-image.md, The first start).
try "the EFI partition is mounted" findmnt /boot/efi
root=$(findmnt -no UUID /) efi=$(findmnt -no UUID /boot/efi)
try "the root file system has a UUID of its own" test -n "$root" -a "$root" != "$ROOT_UUID"
try "the EFI partition has a UUID of its own" test -n "$efi" -a "$efi" != "$EFI_UUID"
try "fstab has both" test "$(grep -cE "^UUID=($root|$efi) " /etc/fstab)" == 2
try "GRUB's list has the first" grep -q "root=UUID=$root" /boot/grub/grub.cfg
try "GRUB itself has it" grep -qa "$root" /boot/efi/EFI/BOOT/BOOTAA64.EFI
disk=$(blockdev --getsize64 "$(findmnt -no SOURCE /)") size=$(df --output=size -B1 / | tail -1)
try "the file system is as large as its partition ($((size >> 20)) of $((disk >> 20)) MB)" test $((size * 100 / disk)) -ge 95
try "the swap file is in use" within 60 swapon --show=NAME --noheadings /swapfile
try "it has a machine id" grep -qE '^[0-9a-f]{32}$' /etc/machine-id
try "pacman's keys are made" within $((120 * patience)) test ! -e /etc/skyarch/keys-to-make
try "pacman knows skyarch's key" pacman-key --list-keys "$(sed 's/:.*//;q' /usr/share/pacman/keyrings/skyarch-trusted)"
if ((start == 2)); then
  try "the UUIDs and the machine id stayed" test "$(cat $here/ids)" == "$root $efi $(cat /etc/machine-id)"
fi
echo "$root $efi $(cat /etc/machine-id)" >$here/ids

try "it is online" within $((60 * patience)) curl -fsS --max-time 20 -o /dev/null https://r2.skyarch.ai/aarch64/skyarch.db
if ((start == 1)); then
  try "updates can be looked up" within $((60 * patience)) pacman -Sy
  tell "info: updates waiting: $(pacman -Qu | wc -l)"
  try "a package of ours can be fetched, and its signature is right" pacman -Sw --noconfirm --cachedir /tmp skyarch-keyring
fi

try "the first start's service runs" systemctl is-active skyarch-first-start.service
# Nobody makes an account here, so both starts ask for one. By its path: the service's name begins the same.
window='^/usr/lib/skyarch/skyarch-first-start( |$)'
# Whether Hyprland has it on the screen: a window is "mapped" with its first picture.
drawn() {
  local folder
  pgrep -f "$window" || return 1
  for folder in /run/user/*/hypr/*/; do
    XDG_RUNTIME_DIR=${folder%/hypr/*} HYPRLAND_INSTANCE_SIGNATURE=$(basename "$folder") timeout 20 hyprctl clients -j |
      grep '"mapped": true' && return
  done
  return 1
}
graphical=no
# Longer than skyarch-login waits, also where try-mac-image.sh gave it more time.
if within $((120 * patience)) drawn; then graphical=yes; fi
sleep $((5 * patience))
drawn >/dev/null 2>&1 || graphical=no
if [[ $graphical == yes ]]; then
  tell "ok: start $start: the window for the account is on the screen"
elif ((patience > 1)) && pgrep -f '^/usr/lib/skyarch/skyarch-first-startd text' >/dev/null; then
  tell "info: start $start: it asks for the account in text, not in the window: this computer is too slow to tell"
else
  tell "bad: start $start: the window for the account isn't up"
fi
if [[ $graphical == no ]]; then
  journalctl -b -t skyarch-login --no-pager -o cat | tail -20 | lines skyarch-login
  for log in hyprland greeter; do tail -25 /var/cache/skyarch-login/$log.log 2>/dev/null | cut -c1-300 | lines $log; done
fi
if grep -qi 'handlers=.*kbd' /proc/bus/input/devices; then tell "ok: start $start: it has a keyboard"; else tell "bad: start $start: it has no keyboard"; fi
photo screen
tell "type"
# It goes through the fields, about 10 s for each of four.
sleep 60
photo typed
journalctl -b -p err --no-pager -o short-monotonic | grep -v ' kernel: ' | tail -25 | lines journal

if ((start == 1)); then
  tell "info: restarting"
  systemctl reboot
else
  tell "end"
fi
