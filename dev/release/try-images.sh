# The part of try-publish.sh for the images that people install skyarch from: publishing them, what is refused, going
# back, and the Mac's script against stand-ins for macOS's commands, with Asahi's real installer looking at our list.
# Read with `source`, with that script's functions and store.
# shellcheck shell=bash disable=SC2154

images=$box/images
mkdir -p "$images"

# zip NAME MEGABYTES [CHANGE]: a made-up image for a Mac. CHANGE is Python, with `add(name, content)`.
zip_of() {
  python3 - "$images/$1" "$2" "${3:-}" <<'PY'
import os, sys, zipfile
name, size, change = sys.argv[1:]
with zipfile.ZipFile(name, "w", zipfile.ZIP_STORED) as to:
    def add(name, content=b""):
        if name.endswith("/"): to.mkdir(name)
        else: to.writestr(name, content)
    for folder in ("esp/", "esp/EFI/", "esp/EFI/BOOT/", "esp/m1n1/"): add(folder)
    add("esp/EFI/BOOT/BOOTAA64.EFI", b"grub")
    add("esp/m1n1/boot.bin", b"m1n1 and U-Boot")
    add("skyarch.icns", b"icon")
    add("root.img", os.urandom(int(size) << 20)) if not change else exec(change)
PY
}
iso_of() {
  head -c 32769 /dev/zero >"$images/$1"
  printf 'CD001%s' "$2" >>"$images/$1"
}
image() { "$program" image "$@"; }
shown() { "$program" image show | awk '{ printf "%s%s ", $1, $2 }'; }
from_web() { curl -fsS "$R2_BUCKET_URL/downloads/$1"; }

zip_of skyarch-mac-1.zip 70
zip_of skyarch-mac-2.zip 1
zip_of skyarch-mac-3.zip 1
zip_of skyarch-mac-odd.zip 0 'add("root.img", b"x" * 5000)'
zip_of skyarch-mac-none.zip 0 'pass'
head -c 900000 "$images/skyarch-mac-2.zip" >"$images/skyarch-mac-cut.zip"
cp "$images/skyarch-mac-2.zip" "$images/skyarch-mac-bad.zip"
printf x | dd of="$images/skyarch-mac-bad.zip" bs=1 seek=500000 conv=notrunc status=none
iso_of skyarch-pc-1.iso one
iso_of skyarch-pc-2.iso two
head -c 40000 /dev/zero >"$images/skyarch-pc-no.iso"

refused "an image whose size the installer doesn't take" "multiple of 4096" image publish "$images/skyarch-mac-odd.zip" New
refused "one without a system" "root.img isn't in it" image publish "$images/skyarch-mac-none.zip" New
refused "one that was cut off" "isn't a whole zip" image publish "$images/skyarch-mac-cut.zip" New
refused "one that is broken inside" "is broken" image publish "$images/skyarch-mac-bad.zip" New
refused "what isn't an ISO" "isn't an ISO" image publish "$images/skyarch-pc-no.iso" New
refused "a text that the website doesn't take" "may not have" image publish "$images/skyarch-pc-1.iso" "<b>New</b>"
is "nothing of these was uploaded" "$(find "$store/downloads" -type f 2>/dev/null | wc -l)" 0
refused "there is nothing to go back to" "no mac image before" image back mac

echo 1 >"$store.break"
refused "an upload broken off after the first part" "curl" image publish "$images/skyarch-mac-1.zip" "The first."
rm "$store.break"
is "leaves nothing" "$(find "$store/downloads" -type f 2>/dev/null | wc -l)" 0
works "the first image for Macs, in two parts" image publish "$images/skyarch-mac-1.zip" 'The "first".'
from_web mac/skyarch-mac-1.zip | cmp - "$images/skyarch-mac-1.zip" || fail "its content"
is "the website's list came last" "$(grep '^PUT' "$store.log" | tail -1 | cut -d' ' -f3)" downloads/versions.json
works "the first for PCs" image publish "$images/skyarch-pc-1.iso" "For PCs."
(cd "$images" && from_web pc/skyarch-pc-1.iso.sha256 | sha256sum --check --quiet) || fail "the ISO's sum"
from_web pc/skyarch-pc-1.iso.sig >"$box/iso.sig"
works "its signature is ours" rooted pacman-key --gpgdir "$box/pacman/gnupg" --config "$box/pacman/pacman.conf" \
  --verify "$box/iso.sig" "$images/skyarch-pc-1.iso"
works "the same again" image publish "$images/skyarch-mac-1.zip" 'The "first".'
is "is there once" "$(shown)" "mac1 pc1 "
works "a second for Macs" image publish "$images/skyarch-mac-2.zip" "The second."
works "a third for Macs" image publish "$images/skyarch-mac-3.zip" "The third."
is "the last two of each stay" "$(shown)" "mac3 mac2 pc1 "
is "and their files" "$(cd "$store/downloads" && echo mac/skyarch-* pc/*)" \
  "mac/skyarch-mac-2.sh mac/skyarch-mac-2.zip mac/skyarch-mac-3.sh mac/skyarch-mac-3.zip pc/skyarch-pc-1.iso pc/skyarch-pc-1.iso.sha256 pc/skyarch-pc-1.iso.sig"
from_web mac/install.sh | cmp - "$store/downloads/mac/skyarch-mac-3.sh" || fail "the newest script"
works "going back" image back mac
is "to the second" "$(shown)" "mac2 pc1 "
from_web mac/install.sh | cmp - "$store/downloads/mac/skyarch-mac-2.sh" || fail "the script of the one before"
from_web mac/installer_data.json | grep -q "$R2_BUCKET_URL/downloads/mac/skyarch-mac-2.zip" || fail "its list"
works "the third again" image publish "$images/skyarch-mac-3.zip" "The third."
is "is the newest" "$(shown)" "mac3 mac2 pc1 "
mv "$images/skyarch-mac-3.zip" "$box/third.zip"
cp "$images/skyarch-mac-2.zip" "$images/skyarch-mac-3.zip"
refused "another image under a published name" "give this one another version" image publish "$images/skyarch-mac-3.zip" New
mv "$box/third.zip" "$images/skyarch-mac-3.zip"
sed -i 's/"The second."/"By hand"  /' "$store/downloads/versions.json"
refused "a list that was changed by hand" "changed by hand" image publish "$images/skyarch-pc-2.iso" New
sed -i 's/"By hand"  /"The second."/' "$store/downloads/versions.json"
works "a second for PCs" image publish "$images/skyarch-pc-2.iso" "For PCs, too."
is "beside the Macs'" "$(shown)" "pc2 mac3 mac2 pc1 "

# ------------------------------------------------------------------------------------------------ on a Mac

# What macOS's commands say there; each can be told otherwise by a variable.
mac=$box/mac
mkdir -p "$mac" "$box/tmp"
command_of() { printf '#!/bin/bash\n%s\n' "$2" >"$mac/$1" && chmod +x "$mac/$1"; }
command_of uname 'echo "${SYSTEM:-Darwin}"'
command_of id 'if [[ $1 == -u ]]; then echo "${WHO:-501}"; else echo "${GROUPS_OF:-staff everyone admin}"; fi'
command_of sysctl 'case $2 in hw.optional.arm64) echo "${ARM:-1}" ;; kern.hv_vmm_present) echo "${VIRTUAL:-0}" ;; *) echo "${CHIP:-Apple M1 Pro}" ;; esac'
command_of sw_vers 'echo "${MACOS:-15.7.1}"'
command_of df 'printf "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/disk3s1s1 971350180 1 %s 1%% /\n" "${FREE:-200000000}"'
command_of diskutil 'printf "%s\n" "/dev/disk0 (internal, physical):" "   0:  GUID_partition_scheme  *1.0 TB  disk0" "${UNUSED:-}"'
command_of shasum 'sha256sum'
command_of caffeinate 'while [[ $1 == -* ]]; do shift; done; exec "$@"'
# In place of the start as root, Asahi's own code reads our list and image.
command_of sudo "[[ \$1 == env && \$2 == -i ]] || exit 1
[[ \${@: -1} == ./install.sh && -x install.sh ]] || exit 1
exec \"\${@:1:\$#-1}\" python3 '$root/dev/release/try-asahi.py' '$images' '$box/disk'"

from_web mac/skyarch-mac-3.sh | sed "s|^export PATH=.*|export PATH=\"$mac:$PATH\"|; s|work=/tmp/|work=$box/tmp/|" >"$box/install.sh"
grep -q "^export PATH=\"$mac:" "$box/install.sh" || fail "the script's PATH"
grep -q "work=$box/tmp/" "$box/install.sh" || fail "the script's folder"

try_mac() {
  local shell=$1 waiting=$box/tmp/skyarch-install-501
  # on_mac ANSWER [WORD]: runs it in a terminal of its own, as it asks there.
  on_mac() { echo "$1" | script --quiet --return --command "$shell '$box/install.sh' ${2:-}" /dev/null | tr -d '\r'; }
  rm -rf "$waiting"
  SYSTEM=Linux refused "$shell: not on Linux" "started in macOS" on_mac yes
  WHO=0 refused "not as root" "without sudo" on_mac yes
  ARM=0 refused "not on Intel" "Intel chip" on_mac yes
  VIRTUAL=1 refused "not in a virtual computer" "virtual computer" on_mac yes
  CHIP="Apple M3" refused "not on an M3" "the chip Apple M3" on_mac yes
  CHIP="Apple M10" refused "nor what only begins like an M1" "the chip Apple M10" on_mac yes
  MACOS=13.4.1 refused "not on macOS 13.4" "13.5 or newer" on_mac yes
  MACOS=12 refused "not on macOS 12" "13.5 or newer" on_mac yes
  GROUPS_OF="staff everyone" refused "not from an account that isn't an administrator's" "can't administer" on_mac yes
  FREE=20000000 refused "not with too little space" "isn't enough free space" on_mac yes
  FREE=500000 refused "nor without space for the download" "The download alone" on_mac yes
  refused "the word has to be one of two" "repair" on_mac yes remove
  [[ ! -e $waiting ]] || [[ -z $(ls "$waiting") ]] || fail "something was downloaded"
  refused "not without a yes" "Not started" on_mac no
  [[ -z $(ls "$waiting") ]] || fail "something was downloaded"

  # An image with other content, under the right name.
  cp "$store/downloads/mac/skyarch-mac-3.zip" "$box/right.zip"
  printf x | dd of="$store/downloads/mac/skyarch-mac-3.zip" bs=1 seek=500000 conv=notrunc status=none
  refused "an image with another checksum isn't taken" "its checksum is another one" on_mac yes
  [[ ! -e $waiting/skyarch-mac-3.zip ]] || fail "it is still there"
  cp "$box/right.zip" "$store/downloads/mac/skyarch-mac-3.zip"
  mv "$store/downloads/mac/skyarch-mac-3.zip" "$box/away.zip"
  refused "one that can't be had" "Start this again" on_mac yes
  mv "$box/away.zip" "$store/downloads/mac/skyarch-mac-3.zip"

  head -c 300000 "$images/skyarch-mac-3.zip" >"$waiting/skyarch-mac-3.zip"
  rm -rf "$box/disk"
  works "all right, and a broken download goes on" on_mac yes
  grep -q "Asahi's installer took it: skyarch 3" "$box/said" || fail "Asahi's code didn't get there"
  cmp "$box/disk/root" <(bsdtar -xOf "$images/skyarch-mac-3.zip" root.img) || fail "the root partition"
  is "the EFI partition" "$(cd "$box/disk/efi" && find . -type f | sort | tr '\n' ' ')" \
    "./EFI/BOOT/BOOTAA64.EFI ./m1n1/boot.bin ./vendorfw/firmware "
  is "what root wrote is gone" "$(ls "$waiting" | tr '\n' ' ')" "$(basename "$box"/tmp/*/asahi-installer-*) skyarch-mac-3.zip "
  FREE=5000000 UNUSED="      (free space)     60.2 GB    -" works "into space that is unused already" on_mac yes
  FREE=5000000 works "repairing needs no space" on_mac "" repair
  grep -q "without an image" "$box/said" || fail "it had an image"
}
try_mac "bash --posix"
if [[ ${OLD_BASH:-} ]]; then try_mac "$OLD_BASH --posix"; fi
