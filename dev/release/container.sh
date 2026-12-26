# For the scripts that run as root in a container of today's Arch, or Arch Linux ARM, that is thrown away after
# (dev/release/arch-image.sh makes its image). Read with `source`.
# shellcheck shell=bash

arch=$(uname -m)

# up_to_date PACKAGE…: today's system, with these.
up_to_date() {
  # pacman's sandbox needs more than a container may do.
  sed -i 's/^#\?DisableSandbox$/DisableSandbox/; t; /^\[options\]/a DisableSandbox' /etc/pacman.conf
  pacman-key --init
  if [[ $arch == aarch64 ]]; then pacman-key --populate archlinuxarm; else pacman-key --populate archlinux; fi
  pacman -Syu --noconfirm --needed "$@"
}

# use_published ADDRESS KEYS: tells pacman of skyarch's own packages, by the key in the folder KEYS. False if nothing
# is published for this kind of computer yet.
use_published() {
  local answer
  answer=$(curl -sS --retry 4 --location --output /dev/null --write-out '%{http_code}' "$1/$arch/skyarch.db")
  case $answer in
    200) ;;
    404) return 1 ;;
    *)
      echo "$1/$arch/skyarch.db can't be had: $answer" >&2
      exit 1
      ;;
  esac
  pacman-key --populate-from "$2" --populate skyarch || exit 1
  # Above Arch's, as on every computer.
  sed -i "0,/^\[core\]/s||[skyarch]\nSigLevel = Required\nServer = $1/$arch\n\n[core]|" /etc/pacman.conf
  pacman -Sy || exit 1
}
