#!/bin/bash
# Looks whether the finished image for Macs is what it has to be: docs/mac-image.md. As root in a container of Arch Linux
# ARM, after mac-image.sh. It only reads the zip, and says all that is wrong, not the first thing only.
#
#   check-mac-image.sh ZIP
#   check-mac-image.sh --folder ROOT     only what is in the system, before it is packed
#
#   SOURCE, WORK, PUBLISHED              as in mac-image.sh. WORK needs 12 GB free
set -euo pipefail

SOURCE=${SOURCE:-/source} WORK=${WORK:-/work} PUBLISHED=${PUBLISHED:-https://r2.skyarch.ai}
ROOT_UUID=$(sed -n 's/^ROOT_UUID=//p' "$SOURCE/dev/release/mac-image.sh")
EFI_UUID=$(sed -n 's/^EFI_UUID=//p' "$SOURCE/dev/release/mac-image.sh")
# asahi-alarm's: a Mac may have both, and nothing of ours may be found by these.
THEIRS='725346d2-f127-47bc-b464-9dd46155e8d6|2ABF-9F91|asahi-root'

wrong=0
say() { printf '\n== %s\n' "$*"; }
ok() { echo "ok: $*"; }
bad() {
  echo "::error::Mac image: $*"
  wrong=1
}
# none WHAT TEXT: fine if TEXT is empty.
none() {
  if [[ -z $2 ]]; then ok "no $1"; else bad "$1: $(head -20 <<<"$2" | paste -sd' ')"; fi
}
# try WHAT COMMAND…
try() { if "${@:2}"; then ok "$1"; else bad "not so: $1"; fi; }

# -------------------------------------------------------------------------------------------------- zip

check_zip() {
  local zip=$1 list names entry folder seen=$'\n' missing=
  say "The zip"
  try "it can be read to the end" unzip -tqq "$zip"
  # Rights, …, method, …, name.
  list=$(unzip -Z "$zip" | grep -E '^[-dl?]')
  names=$(unzip -Z1 "$zip")
  none "files beside root.img, esp/ and skyarch.icns" "$(grep -vxE 'root\.img|skyarch\.icns|esp/.*' <<<"$names" || true)"
  none "links" "$(grep '^l' <<<"$list" || true)"
  none "ways to pack that the installer doesn't know" "$(awk '$6 !~ /^(stor|def.)$/' <<<"$list")"
  none "locked files" "$(awk '$5 ~ /^[BT]/' <<<"$list")"
  none "firmware or other things of a Mac" "$(grep -iE '^esp/(vendorfw|asahi)|\.builder' <<<"$names" || true)"
  for entry in esp/m1n1/boot.bin esp/EFI/BOOT/BOOTAA64.EFI root.img; do
    try "$entry is there" grep -qxF "$entry" <<<"$names"
  done
  while read -r entry; do
    folder=${entry%/}
    [[ $folder == */* ]] && folder=${folder%/*}/ || folder=
    [[ -z $folder || $seen == *$'\n'"$folder"$'\n'* ]] || missing+="$entry "
    seen+=$entry$'\n'
  done <<<"$names"
  none "files before their folder" "$missing"
}

check_esp() {
  local esp=$1
  say "The boot files"
  try "GRUB is a program for UEFI" test "$(head -c2 "$esp/EFI/BOOT/BOOTAA64.EFI")" == MZ
  try "GRUB looks for our disk" grep -qaF "$ROOT_UUID" "$esp/EFI/BOOT/BOOTAA64.EFI"
  none "names of asahi-alarm's disks in them" "$(grep -rlaE "$THEIRS" "$esp" || true)"
  # m1n1, the device trees of all Macs, U-Boot: some 3 MB.
  try "m1n1/boot.bin is of a likely size" test "$(stat -c %s "$esp/m1n1/boot.bin")" -gt 1500000
  local mac
  for mac in j274 j313 j314s j316c j375d j413 j473 j493; do
    try "m1n1/boot.bin knows the Mac $mac" grep -qaF "apple,$mac" "$esp/m1n1/boot.bin"
  done
}

check_filesystem() {
  local file=$1 about
  say "The root file system"
  about=$(dumpe2fs -h "$file" 2>/dev/null)
  try "its size is a multiple of 4096" test $(($(stat -c %s "$file") % 4096)) == 0
  try "it has no errors" e2fsck -fn "$file"
  try "it has the UUID that GRUB looks for" grep -qE "^Filesystem UUID: +$ROOT_UUID$" <<<"$about"
  try "its UUID can be changed in use (no metadata_csum)" test -z "$(grep metadata_csum <<<"$about")"
  try "it can grow (resize_inode)" grep -q '^Filesystem features:.* resize_inode' <<<"$about"
  try "programs keep their rights (newuidmap)" \
    grep -q 'security.capability' <<<"$(debugfs -R 'ea_list /usr/bin/newuidmap' "$file" 2>/dev/null)"
}

# ----------------------------------------------------------------------------------------------- system

check_system() {
  local root=$1 found package file
  local db=$root/var/lib/pacman/local

  say "Nobody and nothing of anybody"
  none "users" "$(awk -F: '$3 >= 1000 && $3 != 65534 { print $1 }' "$root/etc/passwd")"
  none "passwords, or accounts without one" "$(awk -F: '$2 !~ /^[!*]/ { print $1 }' "$root/etc/shadow")"
  none "home folders" "$(ls -A "$root/home" "$root/root" | grep -v ':$' | grep . || true)"
  for file in etc/machine-id etc/pacman.d/gnupg var/lib/dbus/machine-id var/lib/systemd/random-seed \
    var/lib/systemd/credential.secret var/lib/pacman/sync; do
    try "no /$file" test ! -e "$root/$file"
  done
  none "keys, sign-ins and networks" "$(find "$root"/{etc,var,boot,home,root,opt,srv} \
    \( -name 'ssh_host_*' -o -name authorized_keys -o -name known_hosts -o -name '.env*' -o -name .git -o -name .ssh -o -name .gnupg \
    -o -name '.*_history' -o -name 'id_*' -o -name '*.key' -o -name '*.nmconnection' -o -name 'credentials*' \) \
    -not -path '*/pacman/local/*' -printf '/%P\n')"

  say "Nothing left of the build"
  none "files in caches, logs and temporary folders" "$(find "$root"/{tmp,run,dev,proc,sys,var/tmp,var/log,var/cache/pacman} -not -type d -printf '%p\n')"
  none "the build's own files" "$(find "$root/etc/mkinitcpio.conf.d" -mindepth 1 -printf '%p\n')"
  # Not an error: some are the settings and the caches that packages make. To be looked at in the log.
  echo "Files of no package:"
  (cd "$root" && find . -xdev -not -type d -printf '%P\n' | sort) >"$WORK/files"
  cat "$db"/*/files | grep -v '^%\|/$' | sort -u >"$WORK/owned"
  comm -23 "$WORK/files" "$WORK/owned" | sed -E 's:^((usr|var)/[^/]+/[^/]+/|etc/(ssl|ca-certificates|fonts)/|boot/grub/).*:\1...:' |
    uniq -c | sed 's/^/   /'

  say "The first start"
  try "/etc/skyarch/first-start is there and empty" test -f "$root/etc/skyarch/first-start" -a ! -s "$root/etc/skyarch/first-start"
  try "pacman's keys are made then" test -L "$root/etc/systemd/system/multi-user.target.wants/skyarch-pacman-keys.service"
  try "Asahi's first-boot changes the UUIDs then" test -L "$root/usr/lib/systemd/system/multi-user.target.wants/first-boot.service"
  for file in lib/systemd/system/skyarch-first-start.service lib/skyarch/skyarch-first-startd lib/skyarch/skyarch-first-start; do
    try "/usr/$file is there, for the account" test -s "$root/usr/$file"
  done
  try "it asks for the account then" test -L "$root/etc/systemd/system/multi-user.target.wants/skyarch-first-start.service"
  try "the clock is at UTC until then" test "$(readlink "$root/etc/localtime")" == ../usr/share/zoneinfo/UTC
  try "the swap file is made then" test -L "$root/etc/systemd/system/multi-user.target.wants/skyarch-swapfile.service" \
    -a -L "$root/etc/systemd/system/swap.target.wants/swapfile.swap" -a ! -e "$root/swapfile"
  try "the login screen is on" test -L "$root/etc/systemd/system/display-manager.service"
  none "SSH switched on" "$(find "$root/etc/systemd/system" -name 'sshd*')"

  say "The disk"
  try "fstab has our two UUIDs" test "$(grep -cE "^UUID=($ROOT_UUID / ext4 .*x-systemd.growfs|$EFI_UUID /boot/efi vfat )" "$root/etc/fstab")" == 2
  try "the EFI partition isn't checked at the first start, or it would be unmounted there" grep -qE '^UUID=[^ ]+ /boot/efi .* 0 0$' "$root/etc/fstab"
  none "names of asahi-alarm's disks" "$(grep -rlE "$THEIRS" "$root/etc" "$root/boot/grub" || true)"
  try "the kernel is there" test -s "$root/boot/vmlinuz-linux-asahi"
  found=$(chroot "$root" /usr/bin/env -i PATH=/usr/bin lsinitcpio /boot/initramfs-linux-asahi.img)
  rm -f "${root:?}/dev/null" # which that made
  for file in hooks/asahi usr/share/asahi-scripts/functions.sh virtio_mmio.ko fsck.ext4; do
    try "the initramfs has $file" grep -qF "$file" <<<"$found"
  done

  say "Packages"
  # Ours is the list with all of Arch (docs/arch-copy.md), or the one before that.
  try "pacman's sources are ours, Asahi's, Arch Linux ARM's" grep -qxE '(tested|skyarch) asahi-alarm core extra alarm aur' \
    <<<"$(pacman-conf --sysroot "$root" --repo-list | paste -sd' ')"
  try "pacman asks for signed packages" grep -qx PackageRequired <<<"$(pacman-conf --sysroot "$root" SigLevel)"
  none "packages whose signature wasn't checked" "$(for package in "$db"/*/desc; do
    sed -n '/^%VALIDATION%$/,/^$/p' "$package" | grep -qx pgp || basename "$(dirname "$package")"
  done)"
  check_ours "$root"

  say "Sizes"
  echo "$(find "$db" -name desc | wc -l) packages, $(du -sh --apparent-size "$root" | cut -f1). The largest:"
  for package in "$db"/*/desc; do
    echo "$(sed -n '/^%SIZE%$/{n;p}' "$package") $(sed -n '/^%NAME%$/{n;p}' "$package")"
  done | sort -rn | awk 'NR <= 15 { printf "   %5d MB  %s\n", $1 / 1048576, $2 }'
}

# Leaves out the time of links: debugfs unpacks them with today's. Where they point is still compared.
real_changes() {
  local line file
  while read -r line; do
    file=${line#warning: *: }
    file=${file% (Modification time mismatch)}
    [[ $line == *' (Modification time mismatch)' && -L $file ]] || printf '%s\n' "$line"
  done
}

# Fetches our packages again, checks their signatures with the key in this repository and nothing else, and compares: what
# each package says of its files (sums, rights) with what is written down in the system, and that with its files.
check_ours() {
  local root=$1 db=$1/var/lib/pacman/local folder name version file count=0 changed
  rm -rf "${WORK:?}/ours"
  mkdir -p "$WORK/ours"
  for folder in "$db"/*/; do
    name=$(sed -n '/^%NAME%$/{n;p}' "$folder/desc")
    [[ $name == *skyarch* || $name == ggml* || $name == llama-cpp ]] || continue
    count=$((count + 1))
    version=$(sed -n '/^%VERSION%$/{n;p}' "$folder/desc")
    file=$name-$version-$(sed -n '/^%ARCH%$/{n;p}' "$folder/desc").pkg.tar.zst
    if ! curl -fsSL --retry 4 -o "$WORK/ours/p" "$PUBLISHED/aarch64/$file" || ! curl -fsSL --retry 4 -o "$WORK/ours/p.sig" "$PUBLISHED/aarch64/$file.sig"; then
      bad "$file isn't at $PUBLISHED"
      continue
    fi
    if ! gpgv --keyring "$SOURCE/packaging/arch/skyarch-keyring/skyarch.gpg" "$WORK/ours/p.sig" "$WORK/ours/p" 2>"$WORK/ours/said"; then
      bad "$file isn't signed by skyarch's key: $(paste -sd' ' "$WORK/ours/said")"
      continue
    fi
    if ! bsdtar -xOqf "$WORK/ours/p" .MTREE | cmp -s - "$folder/mtree"; then
      bad "$name in the image isn't the published $file"
      continue
    fi
    changed=$(LC_ALL=C pacman --config <(echo '[options]') --root "$root" --dbpath "$root/var/lib/pacman" -Qkk "$name" 2>&1 | grep -E '^(warning|error)' | real_changes || true)
    if [[ $changed ]]; then bad "$name was changed in the image: $changed"; else ok "$name $version is ours, signed and as published"; fi
  done
  try "skyarch's packages were found ($count)" test "$count" -ge 6
}

# ------------------------------------------------------------------------------------------------------

mkdir -p "$WORK"
if [[ ${1:-} == --folder ]]; then
  check_system "$2"
else
  zip=$(realpath "$1")
  said=${zip%.zip}.json
  check_zip "$zip"
  rm -rf "${WORK:?}/look"
  mkdir -p "$WORK/look/root"
  unzip -q "$zip" -d "$WORK/look"
  try "the sum and the sizes in ${said##*/} are right" test \
    "$(sed -nE 's/.*"size": ([0-9]+), "sha256": "([0-9a-f]+)", "root_size": ([0-9]+),.*/\1 \2 \3/p' "$said")" == \
    "$(stat -c %s "$zip") $(sha256sum "$zip" | cut -d' ' -f1) $(stat -c %s "$WORK/look/root.img")"
  check_esp "$WORK/look/esp"
  check_filesystem "$WORK/look/root.img"
  # Read out without mounting it, so that this needs no device.
  debugfs -R "rdump / $WORK/look/root" "$WORK/look/root.img" 2>"$WORK/look/said" || true
  grep -v '^debugfs ' "$WORK/look/said" | head -5 || true
  check_system "$WORK/look/root"
  rm -rf "${WORK:?}/look"
fi
((wrong == 0)) || { printf '\nSomething is wrong with the image: the lines with "error" above.\n'; exit 1; }
printf '\nThe image is as it has to be.\n'
