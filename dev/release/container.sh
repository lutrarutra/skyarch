# For the scripts that run as root in a container of today's Arch, or Arch Linux ARM, that is thrown away after
# (dev/release/arch-image.sh makes its image). Read with `source`.
# shellcheck shell=bash

arch=$(uname -m)

# Which Arch these scripts take. ARCH_LIST is the folder of a list of the copy of Arch, at the address PUBLISHED: such as
# arch/x86_64, which computers have, or arch/candidates/x86_64/20261229T041700Z, which is to be tried (docs/arch-copy.md).
# Empty: Arch's own mirrors.
own_keyring=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/packaging/arch/skyarch-keyring

# the_copy: the lines for pacman.conf. The packages of all lists are in one folder, and a candidate has only a few beside it.
the_copy() {
  printf '[tested]\nSigLevel = Required\n'
  [[ $ARCH_LIST != arch/candidates/* ]] || printf 'CacheServer = %s/arch/%s\n' "$PUBLISHED" "$arch"
  printf 'Server = %s/%s\n' "$PUBLISHED" "$ARCH_LIST"
}

# up_to_date PACKAGE…: today's system, or that of the list, with these.
up_to_date() {
  # pacman's sandbox needs more than a container may do.
  sed -i 's/^#\?DisableSandbox$/DisableSandbox/; t; /^\[options\]/a DisableSandbox' /etc/pacman.conf
  pacman-key --init
  if [[ $arch == aarch64 ]]; then pacman-key --populate archlinuxarm; else pacman-key --populate archlinux; fi
  if [[ ! ${ARCH_LIST:-} ]]; then
    pacman -Syu --noconfirm --needed "$@"
    return
  fi
  pacman-key --populate-from "$own_keyring" --populate skyarch
  # The copy in place of all that the image takes packages from.
  sed -i '/^\[options\]/b; /^\[/,$d' /etc/pacman.conf
  the_copy >>/etc/pacman.conf
  # Twice "u": the image may be newer than the list, and what is built here has to fit the list.
  pacman -Syuu --noconfirm --needed "$@"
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
  sed -i "0,/^\[\(core\|tested\)\]/s||[skyarch]\nSigLevel = Required\nServer = $1/$arch\n\n&|" /etc/pacman.conf
  pacman -Sy || exit 1
}
