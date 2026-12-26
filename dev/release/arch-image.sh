#!/bin/bash
# Makes the container image `arch-today` on a computer of GitHub's: Arch Linux, or Arch Linux ARM where that is the kind
# of computer. Not up to date yet: container.sh does that. Its packages are checked by pacman; the image itself by
# Docker Hub's https, and Arch Linux ARM's by its signature.
set -euo pipefail

if [[ $(uname -m) == x86_64 ]]; then
  # Arch's own (https://hub.docker.com/_/archlinux).
  docker pull --quiet archlinux:base-devel
  docker tag archlinux:base-devel arch-today
  exit
fi

# Its mirrors have no HTTPS: the signature is what counts, by the key of Arch Linux ARM's build system
# (https://archlinuxarm.org/about/package-signing).
key=68B3537F39A313B3E574D06777193F152BDBE6A6
file=ArchLinuxARM-aarch64-latest.tar.gz
cd "$(mktemp -d)"
curl -fsSLO --retry 4 "http://os.archlinuxarm.org/os/$file"
curl -fsSLO --retry 4 "http://os.archlinuxarm.org/os/$file.sig"
gpg --batch --keyserver hkps://keyserver.ubuntu.com --recv-keys "$key"
said=$(gpg --batch --status-fd 1 --verify "$file.sig" "$file")
grep -E "^\[GNUPG:\] VALIDSIG .*$key" <<<"$said"
docker import "$file" arch-today
rm "$file"
