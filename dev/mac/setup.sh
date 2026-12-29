#!/bin/bash
# Makes a MacBook with a fresh asahi-alarm *minimal* installation a skyarch development machine.
# docs/mac.md says what comes before (in macOS, and as root) and after.
#
#   dev/mac/setup.sh             everything but the last two: check, system, build, install, loop
#   dev/mac/setup.sh STEP…       only these:
#     check     looks whether this is a Mac it can work on; changes nothing
#     system    (root) updates the system and installs what skyarch needs and is built with
#     swap      (root) makes a swap file of 8 GB, so that a full memory slows things down and ends no program
#     build     builds skyarch's packages from the last commit of this clone, as you
#     install   (root) installs them, and has the login screen start from now on
#     loop      `cargo xtask deploy` builds and runs the working tree on this computer
#     models    (root) builds and installs llama.cpp, for models on this computer: later, if at all
#     ssh       (root) lets you in over SSH with the keys in ~/.ssh/authorized_keys, and with nothing else
#
# Run it again whenever something went wrong, or after `git pull`: what is done is not done twice. Run it
# as yourself, not as root: it says what it does as root before sudo asks for your password, and it does
# nothing else as root. It never touches partitions, macOS, the boot loader's settings or its security.
# Nothing here is a secret, and the log has none: ~/.cache/skyarch-mac/setup.log.

set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
WORK=$HOME/.cache/skyarch-mac
# Hyprland first: the others need one, and this is ours. In the order they are built.
RECIPES=(hyprland-skyarch skyarch-git skyarch-desktop skyarch-hw-asahi)
# skyarch-desktop needs it once there is a key.
[[ ! -e $ROOT/packaging/arch/skyarch-keyring/skyarch.gpg ]] || RECIPES+=(skyarch-keyring)
NEEDS_GB=25

say() { printf '\n\e[1m== %s\e[0m\n' "$*"; }
note() { printf '   %s\n' "$*"; }
stop() {
  printf '\n\e[1;31mStopped:\e[0m %s\n' "$*" >&2
  exit 1
}
yes_to() {
  local answer
  read -r -p "   $1 [y/N] " answer
  [[ $answer == [yY]* ]]
}
# as_root WHY COMMAND…: the only way this script does anything as root.
as_root() {
  printf '\n\e[1m-- As root:\e[0m %s\n   sudo %s\n' "$1" "${*:2}"
  sudo "${@:2}"
}

# ---------------------------------------------------------------------------------------------- check

check() {
  say "Checking this computer"
  [[ $EUID != 0 ]] || stop "run it as yourself, not as root (docs/mac.md, First start)"
  [[ $USER != alarm ]] || stop "'alarm' came with the image and everybody knows its password: make an account of your own (docs/mac.md, First start)"
  [[ $(uname -m) == aarch64 ]] || stop "this is $(uname -m), not a Mac with Apple silicon"
  local compatible model
  compatible=$(tr '\0' ' ' 2>/dev/null </proc/device-tree/compatible || true)
  [[ $compatible == *apple,* ]] || stop "this isn't an Apple computer"
  model=$(tr -d '\0' </proc/device-tree/model)
  note "$model, $(memory) GB of memory"
  case $compatible in
    *apple,t8103* | *apple,t600[0-2]* | *apple,t8112* | *apple,t602[0-2]*) ;;
    *) note "CAREFUL: neither an M1 nor an M2: the GPU has no driver yet, everything is drawn slowly" ;;
  esac

  # The kernel's own name says nothing of Asahi.
  if [[ $(getconf PAGESIZE) != 16384 ]] || ! pacman -Qq linux-asahi >/dev/null 2>&1; then
    stop "the kernel $(uname -r) isn't Asahi's, which has pages of 16 KB: start asahi-alarm's"
  fi
  # The tested list has Asahi's packages too (docs/arch-copy.md).
  grep -qxE 'asahi-alarm|tested' <<<"$(pacman-conf --repo-list)" || stop "/etc/pacman.conf has no [asahi-alarm]: is this asahi-alarm?"
  pacman-conf SigLevel | grep -qx PackageRequired || stop "/etc/pacman.conf doesn't ask for signed packages"

  # The microphones need it, and it was chosen when the system was installed.
  local firmware
  firmware=$(tr -d '\0' 2>/dev/null </proc/device-tree/chosen/asahi,os-fw-version || true)
  if [[ -z $firmware ]]; then
    note "CAREFUL: the firmware's version isn't given: the microphones may not work"
  elif [[ $(printf '%s\n' 13.5 "$firmware" | sort -V | head -1) == 13.5 ]]; then
    note "firmware of macOS $firmware"
  else
    note "CAREFUL: firmware of macOS $firmware: the microphones need 13.5 or later"
  fi

  local free
  free=$(df -BG --output=avail "$HOME" | tail -1 | tr -dc 0-9)
  ((free >= NEEDS_GB)) || stop "only $free GB are free, and building takes $NEEDS_GB"
  note "$free GB free, building on $(jobs_at_once) of $(nproc) cores"

  local site
  for site in https://github.com https://index.crates.io/config.json https://gitlab.archlinux.org; do
    curl -fsSL --max-time 20 -o /dev/null "$site" ||
      stop "no way to $site: is the Wi-Fi on (nmtui), and the clock right ($(date))?"
  done
  note "online"

  [[ $ROOT != "$HOME/src/skyarch" ]] ||
    stop "$ROOT is where a deploy from another computer puts its copy, and it replaces the folder: move this clone, to ~/dev/skyarch for example"
  git -C "$ROOT" diff --quiet HEAD -- || note "CAREFUL: the packages are built from the last commit, without what you changed since"
}

memory() { awk '/^MemTotal/ { printf "%d", ($2 + 524288) / 1048576 }' /proc/meminfo; }

# One for each 2 GB: a compiler that runs out of memory takes everything down with it.
jobs_at_once() {
  local jobs cores
  cores=$(nproc)
  jobs=$(($(memory) / 2))
  ((jobs >= 2)) || jobs=2
  ((jobs <= cores)) || jobs=$cores
  echo "$jobs"
}

# --------------------------------------------------------------------------------------------- system

# What the recipes need, of what the repositories have (open-vm-tools is for a VM). mesa is named below, as
# asahi-alarm also has a dummy of it, for its emulator.
needs() {
  local recipe all=
  for recipe in "$@"; do
    all+=$(cd "$ROOT/packaging/arch/$recipe" && makepkg --printsrcinfo)$'\n' || return 1
  done
  printf '%s' "$all" | sed -nE 's/^\s*(make|check)?depends(_aarch64)? = ([^<>=]+).*/\3/p' | sort -u |
    grep -vxE 'skyarch.*|hyprland|hyprland-skyarch|cargo|opengl-driver|ggml|ggml-vulkan|open-vm-tools'
}

system() {
  say "The system: updates, and what skyarch needs"
  note "About 1 GB to download the first time. pacman shows the list and asks."
  local packages
  packages=$(needs "${RECIPES[@]}") || stop "a recipe in packaging/arch can't be read"
  mapfile -t packages <<<"$packages"
  # On top: the compilers, and what dev/mac/check.sh looks with.
  packages+=(base-devel cmake git rustup mesa pipewire-audio pipewire-jack vulkan-tools mesa-utils jq)
  if ! as_root "update everything, and install ${#packages[@]} packages with what they need" \
    pacman -Syu --needed "${packages[@]}"; then
    pacman -Qq hyprland-skyarch >/dev/null 2>&1 || stop "pacman didn't install them; its reason is above"
    # Built for the libraries of its day, it holds newer ones back, and can only be built with them.
    note "Did pacman say that something 'breaks dependency … required by hyprland-skyarch'? Then a library"
    note "that it uses has a new version. Arch's own Hyprland takes its place until ours is built again."
    yes_to "Do that?" || stop "nothing was changed"
    as_root "take our Hyprland out (the one that runs goes on running)" pacman -Rdd hyprland-skyarch
    as_root "update, with Arch's Hyprland for now" pacman -Syu --needed hyprland "${packages[@]}"
  fi

  # Arch Linux ARM's image, and so Asahi's, has LANG=C there: nobody's choice, and without UTF-8.
  local language
  language=$(sed -n 's/^LANG=//p' /etc/locale.conf 2>/dev/null | tail -1 | tr -d "\"'") || true
  if [[ -z $language || $language == C || $language == POSIX ]]; then
    as_root "the language: English, with UTF-8" sed -i 's/^#en_US.UTF-8 UTF-8/en_US.UTF-8 UTF-8/' /etc/locale.gen
    as_root "make it" locale-gen
    as_root "and use it" localectl set-locale LANG=en_US.UTF-8
  fi
  [[ -e /etc/localtime ]] || note "To do yourself: sudo timedatectl set-timezone Europe/…"
  grep -qs '^XKBLAYOUT=' /etc/vconsole.conf || note "The keyboard is a US one. For another: sudo localectl set-x11-keymap de"

  say "Rust, for you alone (from static.rust-lang.org, checked by rustup)"
  rustup toolchain install stable --profile minimal --component rustfmt,clippy
}

# ----------------------------------------------------------------------------------------------- swap

SWAP_FILE=/swapfile
SWAP_GB=8
SWAP_UNIT=/etc/systemd/system/swapfile.swap

# asahi-alarm's image has none, and then the kernel ends programs when the memory is full. Before the build,
# which needs the most of it. A file, as partitions are left alone; a unit of its own, as /etc/fstab can keep
# the system from starting.
swap() {
  say "Swap, for when the memory is full"
  if [[ -n $(swapon --show=NAME --noheadings) ]]; then
    note "there already: $(swapon --show=NAME,SIZE --noheadings | xargs)"
    return
  fi
  local kind free
  kind=$(findmnt -no FSTYPE /)
  if [[ $kind != ext4 && $kind != xfs ]]; then
    note "CAREFUL: none was made, as this script knows how on ext4 and xfs, and the disk has $kind"
    return
  fi
  if [[ ! -e $SWAP_UNIT ]]; then
    if [[ -e $SWAP_FILE ]]; then
      note "CAREFUL: $SWAP_FILE is there and not in use, and not of this script: it was left alone"
      return
    fi
    free=$(df -BG --output=avail / | tail -1 | tr -dc 0-9)
    if ((free < NEEDS_GB + SWAP_GB)); then
      note "CAREFUL: none was made: only $free GB are free"
      return
    fi
    mkdir -p "$WORK"
    printf '%s\n' '[Unit]' 'Description=Swap file, for when the memory is full' '' '[Swap]' "What=$SWAP_FILE" '' \
      '[Install]' 'WantedBy=swap.target' >"$WORK/swapfile.swap"
    as_root "have it used at every start" install -Dm644 "$WORK/swapfile.swap" "$SWAP_UNIT"
  fi
  # From here on it is this script's own, also where an earlier run was broken off.
  as_root "a file that only root may read" install -m600 /dev/null "$SWAP_FILE"
  as_root "of $SWAP_GB GB" fallocate -l "${SWAP_GB}G" "$SWAP_FILE"
  as_root "make it swap" mkswap --quiet "$SWAP_FILE"
  as_root "read the new unit" systemctl daemon-reload
  as_root "and use it from now on" systemctl enable --now swapfile.swap
}

# ---------------------------------------------------------------------------------------------- build

# in_recipe FOLDER COMMAND…: makepkg's surroundings, for a copy of a recipe (it writes the version into it).
in_recipe() {
  mkdir -p "$WORK"/{build,packages,sources}
  local cores first
  cores=$(nproc)
  first=$((cores - $(jobs_at_once))) # the fast cores are the last ones
  (
    cd "$1"
    export BUILDDIR=$WORK/build PKGDEST=$WORK/packages SRCDEST=$WORK/sources PKGEXT=.pkg.tar.zst
    export SKYARCH_GIT=$ROOT SKYARCH_COMMIT=$COMMIT
    taskset -c "$first-$((cores - 1))" "${@:2}"
  )
}

# is_built RECIPE KEY: whether its packages are there, of this KEY and for the libraries of today.
is_built() {
  [[ -e $WORK/built/$1 && $(head -1 "$WORK/built/$1") == "$2" ]] || return 1
  local file libraries
  while read -r file; do
    [[ -e $file ]] || return 1
    mapfile -t libraries < <(bsdtar -xOqf "$file" .PKGINFO | sed -n 's/^depend = \(.*\.so.*\)/\1/p')
    ((${#libraries[@]} == 0)) || pacman -T "${libraries[@]}" >/dev/null || return 1
  done < <(tail -n +2 "$WORK/built/$1")
}

# build_recipe NAME FOLDER KEY [OPTION…]
build_recipe() {
  local name=$1 from=$2 key=$3 folder=$WORK/recipes/$1
  if is_built "$name" "$key"; then
    note "$name: there already"
    return
  fi
  say "Building $name ($(date +%H:%M))"
  mkdir -p "$folder" "$WORK/built"
  cp -r "$from"/* "$folder/"
  # Not its tests: `cargo xtask deploy` runs skyarch's. What it needs was installed by the step before.
  in_recipe "$folder" makepkg --nodeps --force --nocheck --noconfirm "${@:4}"
  local file files=()
  while read -r file; do
    # skyarch-desktop's recipe also makes the package for a VM, which can't be beside the Mac's.
    [[ ! -e $file || ${file##*/} == *-debug-* || ${file##*/} == skyarch-hw-vmware-* ]] || files+=("$file")
  done < <(in_recipe "$folder" makepkg --packagelist)
  ((${#files[@]})) || stop "$name was built, but no package came of it"
  printf '%s\n' "$key" "${files[@]}" >"$WORK/built/$name"
}

build() {
  say "Building skyarch's packages from ${COMMIT:0:7}"
  note "Nobody is needed for this. Leave the lid open and the charger in."
  local recipe key options
  for recipe in "${RECIPES[@]}"; do
    options=()
    key=$COMMIT
    if [[ $recipe == hyprland-skyarch ]]; then
      # From its own source, and that anew: the patches go on only once.
      key=$(cat "$ROOT/packaging/arch/$recipe"/* | sha256sum | cut -c1-64)
      options=(--cleanbuild)
    fi
    build_recipe "$recipe" "$ROOT/packaging/arch/$recipe" "$key" "${options[@]}"
  done
}

# -------------------------------------------------------------------------------------------- install

# put_in NAME…: installs their packages, in one go: files have moved between them.
put_in() {
  local name files=()
  for name in "$@"; do
    [[ -e $WORK/built/$name ]] || stop "$name isn't built yet: dev/mac/setup.sh build"
    mapfile -t -O "${#files[@]}" files < <(tail -n +2 "$WORK/built/$name")
  done
  # Without --needed: Hyprland built again for new libraries has the version it had.
  as_root "install what was built here" pacman -U "${files[@]}"
}

install_all() {
  say "Installing skyarch's packages"
  printf '\a'
  if [[ $(pacman -Qq hyprland 2>/dev/null) == hyprland ]]; then
    as_root "take Arch's Hyprland out, as ours comes in its place" pacman -Rdd hyprland
  fi
  put_in "${RECIPES[@]}"

  if id alarm >/dev/null 2>&1; then
    as_root "lock the account 'alarm': it came with the image, and everybody knows its password" passwd --lock alarm
  fi
  if systemctl is-enabled --quiet sshd.service && [[ ! -s $HOME/.ssh/authorized_keys ]]; then
    if [[ -n ${SSH_CONNECTION:-} ]]; then
      note "CAREFUL: SSH takes passwords. Put your key into ~/.ssh/authorized_keys, then: dev/mac/setup.sh ssh"
    else
      as_root "switch SSH off: it came switched on, and takes passwords" systemctl disable --now sshd.service
    fi
  fi
  if [[ -e $HOME/.config/systemd/user/skyarchd.service ]]; then
    note "Your development build stays in use, before the packages: cargo xtask deploy --undo ends that."
  fi
  note "Restart now (sudo reboot): the login screen comes, and skyarch after it."
}

# ----------------------------------------------------------------------------------------------- loop

loop() {
  say "The development loop"
  local config=$HOME/.cargo/config.toml
  mkdir -p "$HOME/.cargo"
  if grep -qs '^SKYARCH_VM' "$config"; then
    note "$config has SKYARCH_VM already"
  elif grep -qs '^\[env\]' "$config"; then
    note "To do yourself: SKYARCH_VM = \"here\" under [env] in $config"
  else
    printf '\n[env]\n# skyarch: cargo xtask deploy builds and runs on this computer (dev/mac/setup.sh).\nSKYARCH_VM = "here"\n' >>"$config"
    note "$config: SKYARCH_VM = \"here\""
  fi
  note "cargo xtask deploy           builds and tests the working tree, and runs it"
  note "cargo xtask deploy --undo    back to the packages"
}

# --------------------------------------------------------------------------------------------- models

models() {
  say "Models on this computer: llama.cpp, with the GPU"
  local packages recipe
  packages=$(needs ggml llama-cpp) || stop "packaging/arch/ggml or llama-cpp can't be read"
  mapfile -t packages <<<"$packages"
  as_root "install what it is built with" pacman -S --needed "${packages[@]}" vulkan-asahi
  # In this order: llama.cpp is built with the ggml that is installed.
  for recipe in ggml llama-cpp; do
    build_recipe "$recipe" "$ROOT/packaging/arch/$recipe" \
      "$(sha256sum <"$ROOT/packaging/arch/$recipe/PKGBUILD" | cut -c1-64)" --cleanbuild
    put_in "$recipe"
  done

  # The GPU may take three quarters of the memory (docs/reports/apple-silicon.md, Local models), and the
  # desktop, a browser and a compiler want the rest.
  local memory repo
  memory=$(memory)
  if ((memory >= 60)); then
    repo=ggml-org/Qwen4-35B-A3B-GGUF
    note "With $memory GB: Qwen4 35B, 33 GB to download, 21 of them in memory while it is used."
  elif ((memory >= 30)); then
    repo=Qwen/Qwen3-VL-8B-Instruct-GGUF
    note "With $memory GB: Qwen3-VL 8B, 6 GB. Qwen4 35B would fit with next to nothing else open."
  else
    repo=Qwen/Qwen3-VL-4B-Instruct-GGUF
    note "With $memory GB: Qwen3-VL 4B, 3 GB, for trying it. A hosted model is better for work."
  fi
  note "skyarch models pull $repo Q4_K_M"
  note "skyarch models list      then: skyarch models use local/…"
}

# ------------------------------------------------------------------------------------------------ ssh

ssh_in() {
  say "SSH, with keys only"
  [[ -s $HOME/.ssh/authorized_keys ]] ||
    stop "put the other computer's public key (its ~/.ssh/id_ed25519.pub) into ~/.ssh/authorized_keys first"
  chmod 700 "$HOME/.ssh"
  chmod 600 "$HOME/.ssh/authorized_keys"
  mkdir -p "$WORK"
  printf 'PasswordAuthentication no\nKbdInteractiveAuthentication no\nPermitRootLogin no\n' >"$WORK/10-skyarch.conf"
  as_root "no passwords and no root over SSH" install -Dm644 "$WORK/10-skyarch.conf" /etc/ssh/sshd_config.d/10-skyarch.conf
  as_root "switch it on" systemctl enable sshd.service
  as_root "with these settings" systemctl restart sshd.service
}

# ---------------------------------------------------------------------------------------------------

steps=("$@")
((${#steps[@]})) || steps=(check system swap build install loop)
for step in "${steps[@]}"; do
  case $step in
    check | system | swap | build | install | loop | models | ssh) ;;
    *)
      sed -n '2,/^$/s/^# \{0,1\}//p' "${BASH_SOURCE[0]}"
      exit 1
      ;;
  esac
done

# Everything on the screen goes to the log too; script(1) leaves pacman its terminal.
if [[ -z ${SKYARCH_MAC_LOGGED:-} ]]; then
  mkdir -p "$WORK"
  export SKYARCH_MAC_LOGGED=1
  exec script --quiet --append --return --command "$(printf '%q ' "${BASH_SOURCE[0]}" "${steps[@]}")" "$WORK/setup.log"
fi

COMMIT=$(git -C "$ROOT" rev-parse HEAD)
now=
trap '[[ $? == 0 ]] || printf "\n%s\n" "It ended in the step \"$now\". What was done stays; to go on from there: dev/mac/setup.sh, or its steps one by one. The log: $WORK/setup.log"' EXIT
[[ " ${steps[*]} " == *" check "* ]] || steps=(check "${steps[@]}")
for step in "${steps[@]}"; do
  now=$step
  case $step in
    install) install_all ;;
    ssh) ssh_in ;;
    *) "$step" ;;
  esac
done
now=
say "Done"
