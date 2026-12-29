#!/bin/bash
# Builds packages for a release, as root in a container of today's Arch (or Arch Linux ARM) that is thrown away after:
# .github/workflows/packages.yml starts it. Never on a computer that is used.
#
#   /source      this repository, with its history; only read
#   /out         where the packages go
#   RECIPES      which of packaging/arch, in the order they are built
#   PUBLISHED    the address of skyarch's own packages (without the kind of computer). What is published there, signed by
#                us, isn't built again if that would make the same: see is_current. Empty: everything is built
#   ARCH_LIST    the list of the copy of Arch to build for (container.sh); empty: Arch's mirrors
#   SKYARCH_REPOSITORY   where the source can be had by everybody, for the package to say; empty: it says nothing
set -euo pipefail

source=/source
published=/work/published
# shellcheck source=dev/release/container.sh
source "$source/dev/release/container.sh"

say() { printf '\n== %s\n' "$*"; }

# ------------------------------------------------------------------------------------------------- as root

as_root() {
  up_to_date base-devel git rust
  mkdir -p /work "$published"
  if [[ ${PUBLISHED:-} ]]; then
    if use_published "$PUBLISHED" "$source/packaging/arch/skyarch-keyring"; then
      touch /work/has-published
    else
      echo "Nothing is published for $arch yet: everything is built."
    fi
  fi
  useradd -m build
  echo 'build ALL=(ALL) NOPASSWD: /usr/bin/pacman' >/etc/sudoers.d/build
  chown build /work "$published" /out
  # Whoever starts containers is somebody else outside.
  exec runuser -u build -- env HOME=/home/build RECIPES="$RECIPES" \
    SKYARCH_REPOSITORY="${SKYARCH_REPOSITORY:-}" bash "$0"
}

# ------------------------------------------------------------------------------------------------- as build

# packages_of: the names of what the recipe here makes, for this kind of computer.
packages_of() {
  makepkg --printsrcinfo | sed -n 's/^pkgname = //p' |
    if [[ $arch == aarch64 ]]; then grep -vx skyarch-hw-vmware; else grep -vx skyarch-hw-asahi; fi
}

# needs: what the recipe here is built with. What only its programs need where they run is left out if nothing is
# compiled, as skyarch-desktop's are hundreds.
needs() {
  local kinds='(make)?'
  grep -q '^build()' PKGBUILD || kinds='make'
  makepkg --printsrcinfo | sed -nE "s/^\s*${kinds}depends(_$arch)? = ([^<>=]+).*/\\$([[ $kinds == make ]] && echo 2 || echo 3)/p" |
    sort -u | { grep -vxE 'skyarch.*|hyprland|cargo|open-vm-tools|ggml|ggml-vulkan|opengl-driver' || true; }
}

# says FILE WHICH KEY: what a package says of itself in .PKGINFO or .BUILDINFO.
says() { bsdtar -xOqf "$1" "$2" | sed -n "s/^$3 = //p" | head -1; }

# has_libraries FILE: whether every library that its programs name is here, by that very name: with a new major version
# (libhyprutils.so.13 after .12) a library has another one. That is what the loader goes by, and pacman too.
has_libraries() {
  local folder=/work/unpacked missing
  rm -rf "$folder" && mkdir "$folder"
  bsdtar -C "$folder" -xf "$1" --exclude '.*'
  missing=$(comm -23 \
    <(find "$folder" -type f \( -perm -u+x -o -name '*.so*' \) -exec readelf -d {} + 2>/dev/null |
      sed -n 's/.*(NEEDED).*\[\(.*\)\]$/\1/p' | sort -u) \
    <({ ldconfig -p | awk '{ print $1 }'; find "$folder" -name '*.so*' -printf '%f\n'; } | sort -u))
  [[ -z $missing ]] || echo "$(basename "$1") was built for libraries that are gone: ${missing//$'\n'/ }"
  [[ -z $missing ]]
}

# is_current: whether what is published of the recipe here is what building it would make: the same recipe, which names
# its sources and patches by their sums, or for skyarch's own the same commit; and libraries that are still there. If only
# the libraries are others, SKYARCH_REBUILD numbers the new build, so that computers take it for newer.
is_current() {
  unset SKYARCH_REBUILD
  [[ -e /work/has-published ]] || return 1
  local name file version base commit current=1
  base=$(bash -c 'source ./PKGBUILD && echo "$pkgver-$pkgrel"')
  # The version of those made from a commit is only known by building them, but ends with it.
  commit=
  ! grep -q '^pkgver()' PKGBUILD || commit=.g$(git -C "$source" rev-parse --short=7 HEAD)
  for name in $(packages_of); do
    pacman -Si "skyarch/$name" >/dev/null 2>&1 || return 1
    # pacman checks the signature. Without what it needs: that may be what is gone. A failure ends all of this, as
    # building instead would make another package of the same version.
    sudo pacman -Sddw --noconfirm --cachedir "$published" "skyarch/$name" >/dev/null || exit 1
    version=$(pacman -Si "skyarch/$name" | sed -n 's/^Version *: //p')
    file=$(find "$published" -name "$name-$version-*.pkg.tar.zst")
    [[ -f $file ]] || exit 1
    if [[ $commit ]]; then
      [[ ${version%-*} == *"$commit" ]] || return 1
      base=${version%-*}-${base##*-}
    elif [[ $(says "$file" .BUILDINFO pkgbuild_sha256sum) != "$(sha256sum PKGBUILD | cut -d' ' -f1)" ]]; then
      echo "$name: the recipe has changed"
      current=
    fi
    [[ -z $current ]] || has_libraries "$file" || current=
    case $version in
      "$base") export SKYARCH_REBUILD=1 ;;
      "$base".*) export SKYARCH_REBUILD=$((${version##*.} + 1)) ;;
    esac
  done
  [[ $current ]]
}

build() {
  git config --global --add safe.directory "$source"
  git config --global --add safe.directory "$source/.git"
  SKYARCH_COMMIT=$(git -C "$source" rev-parse HEAD)
  export SKYARCH_GIT=$source SKYARCH_COMMIT SKYARCH_REPOSITORY
  export PKGDEST=/out SRCDEST=/work/sources BUILDDIR=/work/build PKGEXT=.pkg.tar.zst
  # Goes into every package, for everybody to see.
  export PACKAGER='skyarch <https://skyarch.ai>'
  mkdir -p "$SRCDEST" "$BUILDDIR"
  local recipe name ggml_is_new=
  for recipe in $RECIPES; do
    cp -R "$source/packaging/arch/$recipe" "/work/$recipe"
    cd "/work/$recipe"
    say "$recipe ($(date +%H:%M))"
    needs | xargs -r sudo pacman -S --noconfirm --needed --asdeps mesa pipewire-jack
    # llama.cpp goes with the very ggml it was built with.
    if is_current && ! [[ $recipe == llama-cpp && $ggml_is_new ]]; then
      echo "What is published is of this recipe and fits this Arch: it stays."
      # llama.cpp is built with it, or looked at beside it.
      [[ $recipe != ggml ]] || sudo pacman -S --noconfirm skyarch/ggml
      continue
    fi
    [[ -z ${SKYARCH_REBUILD:-} ]] || echo "Built again, as number $SKYARCH_REBUILD of this version."
    makepkg --nodeps --nocheck --noconfirm
    if [[ $recipe == ggml ]]; then
      ggml_is_new=1
      sudo pacman -U --noconfirm /out/ggml-[0-9]*.pkg.tar.zst
    fi
    rm -rf "${BUILDDIR:?}/$recipe"
  done
  # What the recipes make beside: symbols, and the hardware of other computers.
  rm -f -- /out/*-debug-*
  if [[ $arch == aarch64 ]]; then rm -f /out/skyarch-hw-vmware-*; else rm -f /out/skyarch-hw-asahi-*; fi
  say "Built ($(date +%H:%M))"
  ls -l /out
}

if [[ $EUID == 0 ]]; then as_root; else build; fi
