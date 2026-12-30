#!/bin/bash
# Makes the system for Apple Silicon Macs, as the zip that Asahi's installer takes: docs/mac-image.md. As root in a
# container of Arch Linux ARM that is thrown away after (.github/workflows/mac-image.yml). Not on a computer in use.
#
#   mac-image.sh           all of it, in this order:
#     tools      what this script needs, into the container
#     keys       who may have signed the packages
#     system     installs the packages into a folder
#     settle     its settings, what it does once at its first start, and its boot files
#     clean      takes out what the build left behind
#     pack       root.img, esp/ and the zip
#   mac-image.sh STEP…     only these
#
#   SOURCE       this repository; only read (/source)
#   WORK         a folder for the build, on a disk with 15 GB free (/work)
#   OUT          gets skyarch-mac-VERSION.zip and .json (sizes and sum, for the installer's list) (/out)
#   PUBLISHED    the address of skyarch's own packages (without the kind of computer)
#   ARCH_LIST    the list of the copy of Arch to take the system from (container.sh); empty: the mirrors
#   BUILD        a number for an image that is built again from the same skyarch, else empty
#
# How the parts fit together was read in asahi-alarm's builder (https://github.com/asahi-alarm/asahi-alarm-builder).
# shellcheck disable=SC2016 # $arch and $repo are pacman's, $root and $uuid GRUB's
set -euo pipefail

SOURCE=${SOURCE:-/source} WORK=${WORK:-/work} OUT=${OUT:-/out}
PUBLISHED=${PUBLISHED:-https://r2.skyarch.ai} BUILD=${BUILD:-}
root=$WORK/root
image=$WORK/image

# For the first start only: asahi-scripts' first-boot gives both file systems new ones. Not asahi-alarm's, so that a Mac
# with both never finds the other's. The installer's list has the second one too (volume_id).
ROOT_UUID=6d8f8f0e-3c0b-4a55-9b1e-5c7a2c01a4c5
EFI_UUID=5C7A-2C01

# Who signs asahi-alarm's packages. A new packager of theirs needs a newer one here.
ASAHI_KEYS=https://github.com/asahi-alarm/asahi-alarm-keyring/archive/refs/tags/20241216.tar.gz
ASAHI_KEYS_SUM=b92b4200c5e2644e892a2cdf36a7e7643a325a7881ab378e17086cc28d131d68
ASAHI_PACKAGES='https://github.com/asahi-alarm/asahi-alarm/releases/download/$arch'

# What dev/mac/setup.sh ends with, without what is for developing. skyarch-hw-asahi brings kernel, m1n1, U-Boot, sound.
PACKAGES=(base sudo skyarch-desktop skyarch-hw-asahi archlinuxarm-keyring grub e2fsprogs dosfstools
  # Named, as others offer the same.
  mesa pipewire-audio pipewire-jack
  # Wi-Fi's rules for each country, and Wi-Fi sticks. The Mac's own firmware comes from macOS, by the installer.
  wireless-regdb linux-firmware-realtek linux-firmware-mediatek
  nano less)

say() { printf '\n== %s (%s)\n' "$*" "$(date +%T)"; }
stop() {
  echo "::error::Mac image: $*" >&2
  exit 1
}

# ------------------------------------------------------------------------------------------------ tools

tools() {
  say "Tools"
  # shellcheck source=dev/release/container.sh
  source "$SOURCE/dev/release/container.sh"
  up_to_date e2fsprogs unzip zip
  df -h "$WORK" "$OUT"
}

# ------------------------------------------------------------------------------------------------- keys

keys() {
  say "Keys"
  rm -rf "${WORK:?}/keys" "${WORK:?}/gnupg"
  mkdir -p "$WORK/keys" "$WORK/gnupg"
  curl -fsSL --retry 4 -o "$WORK/keys.tar.gz" "$ASAHI_KEYS" || stop "asahi-alarm's keys can't be had: $ASAHI_KEYS"
  echo "$ASAHI_KEYS_SUM  $WORK/keys.tar.gz" | sha256sum --check --quiet || stop "asahi-alarm's keys aren't the ones this script knows"
  tar -xzf "$WORK/keys.tar.gz" -C "$WORK/keys" --strip-components 1
  # From here and not from the packages, which would then say themselves whom to trust.
  cp "$SOURCE"/packaging/arch/skyarch-keyring/skyarch{.gpg,-trusted,-revoked} "$WORK/keys/"
  cp /usr/share/pacman/keyrings/archlinuxarm{.gpg,-trusted,-revoked} "$WORK/keys/"
  pacman-key --gpgdir "$WORK/gnupg" --init
  pacman-key --gpgdir "$WORK/gnupg" --populate-from "$WORK/keys" --populate archlinuxarm asahi-alarm skyarch
  gpgconf --homedir "$WORK/gnupg" --kill all || true
}

# ----------------------------------------------------------------------------------------------- system

# The system's surroundings while programs of it run: no device of this computer but the harmless ones.
enter() {
  [[ ! -e $WORK/entered ]] || return 0
  touch "$WORK/entered"
  mount --bind "$root" "$root"
  mount -t proc proc "$root/proc"
  mount --rbind /sys "$root/sys"
  mount --make-rslave "$root/sys"
  mount -t tmpfs -o mode=0755 dev "$root/dev"
  mount -t tmpfs -o mode=0755 run "$root/run"
  mount -t tmpfs -o mode=1777 tmp "$root/tmp"
  local node
  for node in null zero full random urandom tty; do
    touch "$root/dev/$node"
    mount --bind "/dev/$node" "$root/dev/$node"
  done
  ln -s /proc/self/fd "$root/dev/fd"
  ln -s /proc/self/fd/0 "$root/dev/stdin"
  ln -s /proc/self/fd/1 "$root/dev/stdout"
  ln -s /proc/self/fd/2 "$root/dev/stderr"
  mkdir -m 1777 "$root/dev/shm"
}
leave() {
  [[ -e $WORK/entered ]] || return 0
  umount --lazy "$root" # and all that is in it
  rm "${WORK:?}/entered"
}
inside() { chroot "$root" /usr/bin/env -i PATH=/usr/bin LANG=C.UTF-8 HOME=/root "$@"; }

system() {
  say "The system: ${#PACKAGES[@]} packages and what they need"
  rm -rf "${WORK:?}/root"
  mkdir -p "$WORK/cache" "$root"/{boot/efi/{m1n1,EFI/BOOT},dev,etc/{pacman.d,mkinitcpio.conf.d},run,var/{lib/pacman,log}}
  mkdir -m 1777 "$root/tmp"
  mkdir -m 0555 "$root"/{proc,sys}
  # asahi-scripts and asahi-fix27 look for it, and leave the disk of the computer they are installed on alone.
  touch "$root/boot/efi/.builder"

  # For the initramfs that pacman makes. The first line is Asahi's and stays, in /etc/mkinitcpio.conf (settle). The
  # second is only in this first initramfs: with it the same image starts in a virtual computer (try-mac-image.sh).
  # And the check of the disk: "autodetect" would look at this computer's.
  cat >"$root/etc/mkinitcpio.conf.d/build.conf" <<'CONF'
HOOKS=(base asahi udev autodetect microcode modconf kms keyboard keymap consolefont block filesystems fsck)
MODULES=(virtio_mmio)
BINARIES=(fsck fsck.ext4)
CONF
  printf 'KEYMAP=us\nXKBLAYOUT=us\n' >"$root/etc/vconsole.conf"

  local repository mirror
  # shellcheck source=dev/release/container.sh
  source "$SOURCE/dev/release/container.sh"
  {
    printf '[options]\nArchitecture = aarch64\nSigLevel = Required DatabaseOptional\nParallelDownloads = 5\nDisableSandbox\n'
    if [[ ${ARCH_LIST:-} ]]; then
      # skyarch's, Asahi's and Arch Linux ARM's in one.
      the_copy || stop "the packages beside the list can't be had"
    else
      printf '[skyarch]\nSigLevel = Required\nServer = %s/$arch\n' "$PUBLISHED"
      printf '[asahi-alarm]\nServer = %s\n' "$ASAHI_PACKAGES"
      for repository in core extra alarm aur; do
        echo "[$repository]"
        for mirror in mirror de.mirror fl.us.mirror; do printf 'Server = http://%s.archlinuxarm.org/$arch/$repo\n' "$mirror"; done
      done
    fi
  } >"$WORK/pacman.conf"
  # With surroundings of its own: update-m1n1, which it starts, takes a SOURCE from them, and has another in mind.
  local pacman=(env -i PATH=/usr/bin LANG=C.UTF-8 HOME=/root pacman --noprogressbar --root "$root" --config "$WORK/pacman.conf" --gpgdir "$WORK/gnupg" --cachedir "$WORK/cache" --noconfirm)

  # The mirrors now and then don't answer.
  local try
  for try in 1 2 3 4; do
    if "${pacman[@]}" -Syw "${PACKAGES[@]}" </dev/null; then break; fi
    ((try < 4)) || stop "the packages can't be had, or a signature is wrong: pacman's reason is above"
    sleep $((try * 15))
  done

  enter
  "${pacman[@]}" -S "${PACKAGES[@]}" </dev/null 2>&1 | tee "$WORK/pacman.log" || stop "pacman didn't install the system: its reason is above"
  # A hook or a package's own script that fails doesn't make pacman fail.
  if grep -E '^(error:|==> ERROR)|command failed to execute' "$WORK/pacman.log"; then
    stop "something in the packages' own scripts failed: the lines above, and where they stand in the log"
  fi
}

# ----------------------------------------------------------------------------------------------- settle

# file PATH [MODE]: writes what comes on stdin into the system.
file() { install -Dm"${2:-644}" /dev/stdin "$root$1"; }

settle() {
  say "Settings"
  enter

  # pacman: the one list that skyarch was tried with (docs/arch-copy.md), and nothing beside it, as pacman would take from there
  # what that hasn't yet. Without it: ours first, then Asahi's, then Arch Linux ARM's.
  if grep -qx '\[tested\]' "$root/etc/pacman.d/skyarch.conf"; then
    sed -i '/^\[core\]/,$d' "$root/etc/pacman.conf"
    printf '# All packages. How to take them from the mirrors instead, untried, is said there.\nInclude = /etc/pacman.d/skyarch*.conf\n' \
      >>"$root/etc/pacman.conf"
  else
    sed -i '0,/^\[core\]/s||Include = /etc/pacman.d/skyarch*.conf\n\n[asahi-alarm]\nInclude = /etc/pacman.d/mirrorlist.asahi-alarm\n\n[core]|' \
      "$root/etc/pacman.conf"
  fi
  printf '# asahi-alarm, the packages for Apple Silicon Macs: https://asahi-alarm.org\nServer = %s\n' "$ASAHI_PACKAGES" |
    file /etc/pacman.d/mirrorlist.asahi-alarm

  inside usermod --password '!*' root
  echo '%wheel ALL=(ALL:ALL) ALL' | file /etc/sudoers.d/10-wheel 440
  echo skyarch | file /etc/hostname
  sed -i 's/^#en_US.UTF-8 UTF-8/en_US.UTF-8 UTF-8/' "$root/etc/locale.gen"
  inside locale-gen
  echo LANG=en_US.UTF-8 | file /etc/locale.conf
  ln -sfn ../usr/share/zoneinfo/UTC "$root/etc/localtime"
  ln -sfn ../run/systemd/resolve/stub-resolv.conf "$root/etc/resolv.conf"

  # The same lines as first-boot writes with the new UUIDs, but for the 0 at the end of the second. The first makes the file
  # system as large as its partition.
  # 0: no check of the EFI partition at the first start. The check's unit hangs on the partition's old UUID, and the mount on
  # the check: when first-boot changes that UUID, systemd would unmount /boot/efi, while GRUB's files are made anew.
  file /etc/fstab <<FSTAB
UUID=$ROOT_UUID / ext4 rw,relatime,x-systemd.growfs 0 1
UUID=$EFI_UUID /boot/efi vfat rw,relatime,fmask=0022,dmask=0022,codepage=437,iocharset=iso8859-1,shortname=mixed,errors=remount-ro    0 0
FSTAB

  say "The first start"
  # systemd's own questions on a text console: skyarch asks in a window.
  inside systemctl mask systemd-firstboot.service systemd-homed-firstboot.service
  # At the first start systemd switches on what the presets say. NetworkManager has the network, and with nothing to do for
  # networkd its wait-online would fail after two minutes.
  echo 'disable systemd-networkd*' | file /etc/systemd/system-preset/10-skyarch-mac.preset
  file /etc/skyarch/first-start </dev/null
  if [[ -e $root/usr/lib/systemd/system/skyarch-first-start.service ]]; then
    inside systemctl enable skyarch-first-start.service
  else
    stop "the published skyarch has no skyarch-first-start.service: nobody could make an account on this image. Make a release first"
  fi

  # pacman's own key and whom it trusts. asahi-scripts' first-boot does it once, without skyarch's keys; this is after it,
  # and again at the next start if it was broken off.
  file /etc/skyarch/keys-to-make </dev/null
  file /etc/systemd/system/skyarch-pacman-keys.service <<'UNIT'
[Unit]
Description=pacman's own key, and the keys it trusts
ConditionPathExists=/etc/skyarch/keys-to-make
After=first-boot.service

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/bin/pacman-key --init
ExecStart=/usr/bin/pacman-key --populate
ExecStart=/usr/bin/rm /etc/skyarch/keys-to-make

[Install]
WantedBy=multi-user.target
UNIT
  # A new computer's clock may be behind. systemd sets it to this file's time at least; the keys would be "from the future".
  file /usr/lib/clock-epoch </dev/null

  # Swap, as dev/mac/setup.sh makes it: a file of 8 GB, where 33 GB are free. Made at the first start: here it would make
  # what the installer writes 8 GB larger. For taking it out: docs/mac.md.
  file /etc/systemd/system/swapfile.swap <<'UNIT'
[Unit]
Description=Swap file, for when the memory is full
ConditionPathExists=/swapfile

[Swap]
What=/swapfile

[Install]
WantedBy=swap.target
UNIT
  file /etc/systemd/system/skyarch-swapfile.service <<'UNIT'
[Unit]
Description=Make the swap file, once
ConditionPathExists=!/swapfile
ConditionPathExists=/etc/systemd/system/swapfile.swap
After=systemd-growfs-root.service

[Service]
Type=oneshot
RemainAfterExit=yes
ExecCondition=/bin/sh -c '[ "$(df --output=avail -BG / | tail -1 | tr -dc 0-9)" -ge 33 ]'
ExecStart=/bin/sh -ec 'umask 077; rm -f /swapfile.new; fallocate -l 8G /swapfile.new; mkswap --quiet /swapfile.new; sync /swapfile.new; mv /swapfile.new /swapfile'
ExecStart=/usr/bin/systemctl start swapfile.swap

[Install]
WantedBy=multi-user.target
UNIT
  inside systemctl enable skyarch-pacman-keys.service skyarch-swapfile.service swapfile.swap

  say "Boot files"
  rm "${root:?}/etc/mkinitcpio.conf.d/build.conf"
  sed -i 's/^HOOKS=(base.*/HOOKS=(base asahi udev autodetect microcode modconf kms keyboard keymap consolefont block filesystems fsck)/' \
    "$root/etc/mkinitcpio.conf"
  grep -q '^HOOKS=(base asahi ' "$root/etc/mkinitcpio.conf" || stop "/etc/mkinitcpio.conf has no HOOKS line to change"
  # As asahi-alarm's builder: neither works on a Mac.
  sed -i '/efi_uga/d' "$root/etc/grub.d/00_header"
  rm -f "${root:?}/etc/grub.d/30_uefi-firmware"

  # GRUB for the first start; first-boot puts update-grub's in its place. It finds the disk by its UUID, and if the start in
  # which that changes was broken off, by the file that only a system that isn't set up has.
  file /tmp/core.cfg <<CORE
search.file /etc/skyarch/first-start root
search.fs_uuid $ROOT_UUID root
set prefix=(\$root)/boot/grub
CORE
  inside grub-mkimage --directory /usr/lib/grub/arm64-efi --config /tmp/core.cfg --prefix /boot/grub --format arm64-efi \
    --output /boot/efi/EFI/BOOT/BOOTAA64.EFI ext2 fat part_gpt search normal probe linux boot echo
  file /boot/grub/grub.cfg 600 <<'GRUB'
# For the first start only. update-grub makes the real one then.
probe --set=uuid --fs-uuid $root
echo "Starting skyarch ..."
linux /boot/vmlinuz-linux-asahi root=UUID=$uuid rw loglevel=3 quiet
initrd /boot/initramfs-linux-asahi.img
boot
GRUB
  inside update-m1n1 /boot/efi/m1n1/boot.bin
  leave
}

# ------------------------------------------------------------------------------------------------ clean

clean() {
  say "Cleaning up"
  leave
  # Each computer makes its own at its first start.
  rm -rf "${root:?}"/etc/{machine-id,pacman.d/gnupg} "${root:?}"/etc/ssh/ssh_host_* "${root:?}"/var/lib/dbus/machine-id \
    "${root:?}"/var/lib/systemd/{random-seed,credential.secret}
  # Of the build.
  rm -rf "${root:?}"/var/lib/pacman/sync "${root:?}"/etc/{passwd,shadow,group,gshadow}-
  local folder
  for folder in var/cache/pacman/pkg var/cache/ldconfig var/cache/man root var/tmp run tmp dev; do
    [[ ! -d $root/$folder ]] || find "${root:?}/$folder" -mindepth 1 -delete
  done
  find "${root:?}/var/log" -type f -delete
}

# ------------------------------------------------------------------------------------------------- pack

pack() {
  say "Packing"
  leave
  local version name size blocks
  version=$(cd "$root/var/lib/pacman/local" && echo skyarch-git-[0-9]*)
  version=$(sed -nE 's/^skyarch-git-([0-9.]+)\.r([0-9]+)\.g.*/\1-r\2/p' <<<"$version")
  [[ $version ]] || stop "skyarch-git's version can't be read"
  [[ -z $BUILD || $BUILD =~ ^[1-9][0-9]*$ ]] || stop "the build's number has to be a number: $BUILD"
  version+=${BUILD:+-$BUILD}
  name=skyarch-mac-$version

  rm -rf "${WORK:?}/image"
  mkdir -p "$image/esp" "$OUT"
  # Without .builder: first-boot and update-m1n1 would take this for a build.
  cp -r "$root"/boot/efi/{EFI,m1n1} "$image/esp/"
  find "${root:?}/boot/efi" -mindepth 1 -delete
  [[ ! -e $SOURCE/branding/skyarch.icns ]] || cp "$SOURCE/branding/skyarch.icns" "$image/"

  # As large as needed and then as small as it goes, with some air for the moment before it grows. Without checksums of
  # its own data, as Asahi's: with them the UUID can't be changed while it is in use.
  size=$(du -s -BM "$root" | cut -dM -f1)
  truncate -s $((size + size / 4 + 512))M "$image/root.img"
  mkfs.ext4 -q -b 4096 -U "$ROOT_UUID" -L skyarch-root -m 1 -O '^metadata_csum,^metadata_csum_seed' -d "$root" "$image/root.img" ||
    stop "the root file system couldn't be made"
  [[ -n ${KEEP_ROOT:-} ]] || rm -rf "${WORK:?}/root"
  e2fsck -fy "$image/root.img" >"$WORK/e2fsck.log" || [[ $? == 1 ]] || stop "the root file system is broken: $(<"$WORK/e2fsck.log")"
  resize2fs -M "$image/root.img"
  blocks=$(dumpe2fs -h "$image/root.img" 2>/dev/null | sed -n 's/^Block count: *//p')
  size=$(((blocks * 4096 / 1048576 + 1 + 192) * 1048576))
  truncate -s "$size" "$image/root.img"
  resize2fs "$image/root.img"
  e2fsck -fn "$image/root.img"

  say "$name.zip"
  rm -f "${OUT:?}/${name:?}.zip" "${OUT:?}/${name:?}.json"
  (cd "$image" && zip -q -r "$OUT/$name.zip" -- *) || stop "the zip couldn't be made"
  rm -rf "${WORK:?}/image"
  printf '{ "version": "%s", "zip": "%s", "size": %s, "sha256": "%s", "root_size": %s, "efi_volume_id": "0x%s" }\n' \
    "$version" "$name.zip" "$(stat -c %s "$OUT/$name.zip")" "$(sha256sum "$OUT/$name.zip" | cut -d' ' -f1)" "$size" \
    "$(tr -d - <<<"${EFI_UUID,,}")" | tee "$OUT/$name.json"
  ls -lh "$OUT"
}

# ------------------------------------------------------------------------------------------------------

steps=("$@")
((${#steps[@]})) || steps=(tools keys system settle clean pack)
[[ $(uname -m) == aarch64 && $EUID == 0 ]] || stop "this needs root, in a container on an ARM computer"
mkdir -p "$WORK"
now=
rm -f "${WORK:?}/entered"
trap 'code=$?; leave || true; ((code == 0)) || echo "::error::Mac image: it ended in the step \"$now\" (the lines above say why)" >&2' EXIT
for now in "${steps[@]}"; do
  case $now in
    tools | keys | system | settle | clean | pack) "$now" ;;
    *) stop "there is no step $now" ;;
  esac
done
