#!/bin/bash
# Installs skyarch on today's Arch and looks whether it works, as far as that shows without a screen. As root in a
# container that is thrown away after: .github/workflows/daily.yml starts it. Never on a computer that is used.
#
#   /source      this repository; only read
#   /packages    packages to try instead of the published ones, if there are any
#   /last        what `pacman -Q` said on the last day that all was well (versions), if there is one
#   /out         gets `versions` of today, and if something is wrong `suspects`: what is new since then
#   PUBLISHED    the address of skyarch's own packages (without the kind of computer)
#   ARCH_LIST    the list of the copy of Arch to try, which has skyarch's packages too; empty: Arch's mirrors (container.sh)
set -euo pipefail

source=/source
# shellcheck source=dev/release/container.sh
source "$source/dev/release/container.sh"

wrong=0
say() { printf '\n== %s\n' "$*"; }
# try WHAT COMMAND…: all of them are tried, as one that fails may tell of another.
try() {
  if "${@:2}"; then
    echo "ok: $1"
  else
    echo "::error::$arch: $1"
    wrong=1
  fi
}

# What was installed when all was well and has another version in Arch now.
suspects() {
  [[ -s /last/versions ]] || return 0
  local all
  all=$(pacman -Sl | awk '!seen[$2]++ { print $2, $3 }')
  awk 'NR == FNR { now[$1] = $2; next } $1 in now && now[$1] != $2 && $1 !~ /skyarch/ { print $1 "=" now[$1] }' \
    <(echo "$all") /last/versions
}
end() {
  if ((wrong)); then
    suspects >/out/suspects
    exit 1
  fi
}

wanted=(skyarch-desktop)
[[ $arch != aarch64 ]] || wanted+=(llama-cpp ggml-vulkan)

say "Today's system"
up_to_date base
systemd-machine-id-setup >/dev/null 2>&1 || true
if compgen -G '/packages/*.pkg.tar.zst' >/dev/null; then
  # Just built, so not signed.
  mkdir /fresh
  cp /packages/*.pkg.tar.zst /fresh/
  repo-add --quiet /fresh/fresh.db.tar.zst /fresh/*.pkg.tar.zst
  sed -i '0,/^\[\(core\|tested\)\]/s||[fresh]\nSigLevel = Optional TrustAll\nServer = file:///fresh\n\n&|' /etc/pacman.conf
  pacman -Sy
elif [[ ${ARCH_LIST:-} ]]; then
  echo "skyarch's packages are those of $ARCH_LIST"
elif ! use_published "$PUBLISHED" "$source/packaging/arch/skyarch-keyring"; then
  echo "Nothing is published for $arch, and nothing was built: there is nothing to try." >&2
  exit 1
fi

say "Installing skyarch"
# A library with a new major version shows here: pacman doesn't install what was built for the old one.
try "skyarch can be installed" pacman -S --noconfirm "${wanted[@]}" dbus seatd
if [[ ${ARCH_LIST:-} && $arch == aarch64 ]]; then
  # A Mac's kernel, start and sound do nothing here. Only whether all that they need is there, in one list.
  try "what a Mac needs besides fits together" pacman -Sp --print-format '%n %v' skyarch-hw-asahi linux-asahi asahi-scripts
fi
end
pacman -Q >/out/versions

say "Libraries"
libraries() {
  local package file missing bad=0
  for package in $(pacman -Qq | grep -E 'skyarch|^ggml|^llama-cpp'); do
    while read -r file; do
      [[ -f $file && ! -L $file && $(head -c4 "$file" | tr -d '\0') == $'\x7fELF' ]] || continue
      missing=$(ldd "$file" 2>&1 | grep 'not found') || continue
      echo "$package: $file: $missing"
      bad=1
    done < <(pacman -Qlq "$package" | grep -v '/$')
  done
  return $bad
}
try "all libraries are there, with what is asked of them" libraries

say "Programs"
useradd -m tester
for program in Hyprland skyarchd skyarch skyarch-shell skyarch-settings skyarch-idle ${wanted[1]:+llama-server}; do
  try "$program starts" runuser -u tester -- env HOME=/home/tester timeout 60 "$program" --version
done

say "The desktop"
# Hyprland takes the made-up graphics device through seatd, which gives it to a user without a login.
if compgen -G '/dev/dri/card*' >/dev/null; then
  SEATD_VTBOUND=0 seatd -u tester &
  usermod -aG "$(stat -c %g /dev/dri/card* | head -1)" tester 2>/dev/null || true
  chmod a+rw /dev/dri/*[0-9]
  sleep 1
fi
said=0
LIBSEAT_BACKEND=seatd runuser -u tester -- "$source/dev/release/try-desktop.sh" || said=$?
if [[ $said == 77 ]]; then
  echo "::notice::$arch: the desktop couldn't be tried on this computer"
else
  try "the desktop comes up" test "$said" == 0
fi
end
