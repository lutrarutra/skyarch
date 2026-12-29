#!/bin/bash
# Builds the live medium as root in a container of today's Arch that may mount things and is thrown away after:
# .github/workflows/iso.yml starts it. Never on a computer that is used; there it is `cargo xtask iso`.
#
#   /source      this repository, with its history; only read
#   /packages    packages of skyarch's just built (packages.yml), to take before the published ones, if there are any
#   /out         gets skyarch-pc-VERSION.iso and its sum
#   PUBLISHED    the address of skyarch's own packages (without the kind of computer)
#   ARCH_LIST    the list of the copy of Arch to take the system from (dev/release/container.sh); empty: Arch's mirrors
#   NUMBER       which medium this is of the same packages, such as 2; empty for the first
#
# Only skyarch-installer is built here, as nobody but the medium needs it. The others are taken as they were published,
# their signatures checked by pacman with the key in the repository.
set -euo pipefail

source=/source
# shellcheck source=dev/release/container.sh
source "$source/dev/release/container.sh"
say() { printf '\n== %s (%s)\n' "$*" "$(date +%H:%M)"; }

[[ ${NUMBER:-} =~ ^([2-9]|[1-9][0-9]+)?$ ]] || {
  echo "NUMBER is 2 or more, or empty; not '$NUMBER'" >&2
  exit 1
}

say "Today's system"
up_to_date base-devel git rust libxkbcommon archiso >/work.log 2>&1 || {
  tail -n 40 /work.log
  exit 1
}
useradd -m build
mkdir -p /work/ready /work/iso
if compgen -G '/packages/*.pkg.tar.zst' >/dev/null; then cp /packages/*.pkg.tar.zst /work/ready/; fi

say "skyarch's packages"
use_published "$PUBLISHED" "$source/packaging/arch/skyarch-keyring" || {
  echo "Nothing is published for $arch at $PUBLISHED" >&2
  exit 1
}
for package in $(pacman -Slq skyarch); do
  if compgen -G "/work/ready/$package-[0-9]*" >/dev/null; then
    echo "$package: just built"
    continue
  fi
  mkdir -p /work/published
  # Without what it needs, which mkarchiso gets. pacman checks the signature.
  pacman -Sddw --noconfirm --cachedir /work/published "skyarch/$package" >/dev/null
done
cp /work/published/*.pkg.tar.zst /work/ready/ 2>/dev/null || true
ls /work/ready

# 0.0.1.r1506.g0123abc is 0.0.1-r1506, as in the names of the releases.
file=$(basename /work/ready/skyarch-git-[0-9]*.pkg.tar.zst)
[[ $file =~ ^skyarch-git-([0-9.]+)\.(r[0-9]+)\.g([0-9a-f]+)- ]] || {
  echo "What version is $file?" >&2
  exit 1
}
version=${BASH_REMATCH[1]}-${BASH_REMATCH[2]}${NUMBER:+-$NUMBER}
commit=$(git -c safe.directory='*' -C "$source" rev-parse HEAD)
if [[ $commit != "${BASH_REMATCH[3]}"* ]]; then
  echo "::notice::skyarch on the medium is of commit ${BASH_REMATCH[3]}, its installer and profile are of ${commit:0:7}"
fi

say "The installer and the profile"
chown -R build /work
chmod 700 /work/iso
runuser -u build -- env HOME=/home/build SKYARCH_ISO_DIR=/work/iso CARGO_TARGET_DIR=/work/target CARGO_TERM_COLOR=never \
  bash -euc '
    git config --global --add safe.directory /source
    git config --global --add safe.directory /source/.git
    # The tests are CI'"'"'s.
    echo "BUILDENV=(!distcc !color !ccache !check !sign)" >~/.makepkg.conf
    cd /source
    cargo run --quiet --locked -p xtask -- iso --packages /work/ready --profile-only'
rm -rf /work/target /work/iso/build
# As in container.sh, and only while the medium is made: this file isn't on it.
sed -i '/^\[options\]/a DisableSandbox' /work/iso/profile/pacman.conf
if [[ ${ARCH_LIST:-} ]]; then
  # In place of Arch's mirrors, below the packages just built.
  sed -i '/^\[core\]/,$d' /work/iso/profile/pacman.conf
  the_copy >>/work/iso/profile/pacman.conf
  if ! compgen -G '/packages/*.pkg.tar.zst' >/dev/null; then
    # The medium's packages are the published ones, so installs take those of the tested list, which fit the Arch in it also
    # when this medium is old. pacman reads the files by their names, and this one comes after skyarch.conf.
    (cd /work/iso/profile/airootfs/etc/pacman.d && mv skyarch-medium.conf skyarchz-medium.conf)
  fi
fi

say "The medium"
df -h /work /out
mkarchiso -v -w /work/iso/work -o /work/iso/out /work/iso/profile >/work/mkarchiso.log 2>&1 || {
  tail -n 80 /work/mkarchiso.log
  exit 1
}
# What goes wrong here without ending it: a hook of a package, or a missing part of the initramfs.
grep -iE '(^|[^a-z])(error|failed)' /work/mkarchiso.log | sort -u | head -n 30 || true
cp /work/mkarchiso.log /out/
name=skyarch-pc-$version.iso
mv /work/iso/out/*.iso "/out/$name"
cd /out
sha256sum "$name" | tee "$name.sha256"
ls -lh "$name"
