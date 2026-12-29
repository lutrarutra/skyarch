#!/bin/bash
# Makes the folder of keys by which skyarch-release checks Arch's packages before they come into the copy
# (docs/arch-copy.md): whom pacman trusts on a computer of that kind, with the keys of today. As root in a container of
# Arch that is thrown away after, without any secret. It can be a PC for both kinds.
#
#   upstream-keys.sh x86_64|aarch64 FOLDER
set -euo pipefail

arch=$1 to=$2
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work"/{db,cache,unpacked,keys} "$to"
chmod 700 "$to"

# fetch PACKAGE REPOSITORY ADDRESS LEVEL: the package that the list there names now, into $work/cache, and says its file.
fetch() {
  printf '[options]\nArchitecture = %s\nDisableSandbox\nSigLevel = %s\n[%s]\nServer = %s\n' "$arch" "$4" "$2" "$3" >"$work/pacman.conf"
  pacman --config "$work/pacman.conf" --dbpath "$work/db" --cachedir "$work/cache" --noconfirm -Syddw "$1" >&2
  find "$work/cache" -name "$1-*.pkg.tar.*" ! -name '*.sig'
}

if [[ $arch == x86_64 ]]; then
  # A new packager of Arch's is known by a newer package than this image has, which one of those before has signed.
  [[ -s /etc/pacman.d/gnupg/trustdb.gpg ]] || { pacman-key --init && pacman-key --populate archlinux; } >/dev/null 2>&1
  # shellcheck disable=SC2016 # pacman's own
  file=$(fetch archlinux-keyring core 'https://geo.mirror.pkgbuild.com/$repo/os/$arch' 'PackageRequired DatabaseOptional')
  names=(archlinux)
else
  # All of Arch Linux ARM is signed by one key. It is named here, as in arch-image.sh, and not taken on trust.
  key=$(sed -n 's/^key=//p' "$here/arch-image.sh")
  address=https://fl.us.mirror.archlinuxarm.org/aarch64/core
  file=$(fetch archlinuxarm-keyring core "$address" Never)
  curl -fsSL --retry 4 -o "$work/signature" "$address/$(basename "$file").sig"
  names=(archlinuxarm asahi-alarm)
fi
bsdtar -xf "$file" -C "$work/unpacked"
cp "$work"/unpacked/usr/share/pacman/keyrings/* "$work/keys/"

if [[ $arch == aarch64 ]]; then
  gpg=(gpg --batch --no-tty --homedir "$work/check")
  mkdir -m 700 "$work/check"
  "${gpg[@]}" --quiet --import "$work/keys/archlinuxarm.gpg"
  said=$("${gpg[@]}" --status-fd 1 --verify "$work/signature" "$file" 2>/dev/null) || true
  gpgconf --homedir "$work/check" --kill all || true
  grep -qE "^\[GNUPG:\] VALIDSIG .*$key" <<<"$said" || {
    echo "archlinuxarm-keyring isn't signed by the key of Arch Linux ARM's build system" >&2
    exit 1
  }
  # Asahi's packagers, as for the Mac image.
  address=$(sed -n 's/^ASAHI_KEYS=//p' "$here/mac-image.sh") sum=$(sed -n 's/^ASAHI_KEYS_SUM=//p' "$here/mac-image.sh")
  curl -fsSL --retry 4 -o "$work/asahi.tar.gz" "$address"
  echo "$sum  $work/asahi.tar.gz" | sha256sum --check --quiet
  mkdir "$work/asahi"
  bsdtar -xf "$work/asahi.tar.gz" -C "$work/asahi" --strip-components 1
  cp "$work"/asahi/asahi-alarm{.gpg,-trusted,-revoked} "$work/keys/"
fi

{
  pacman-key --gpgdir "$to" --init
  pacman-key --gpgdir "$to" --populate-from "$work/keys" --populate "${names[@]}"
} >"$work/said" 2>&1 || {
  cat "$work/said" >&2
  exit 1
}
gpgconf --homedir "$to" --kill all || true
echo "$arch: keys of $(gpg --homedir "$to" --list-keys --with-colons 2>/dev/null | grep -c '^pub') people and build systems"
