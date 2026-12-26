#!/bin/sh
# Puts skyarch @VERSION@ next to macOS, on a Mac with an M1 or M2 chip. In macOS's Terminal:
#
#   sh install.sh           installs it
#   sh install.sh repair    starts the installer without skyarch's image, for a Mac that has skyarch already
#
# This script only looks at the Mac, downloads two files into /tmp and compares their checksums. What changes the Mac is
# the installer of Asahi Linux, which asks before it does (https://github.com/AsahiLinux/asahi-installer, MIT license).
# skyarch isn't made by Asahi Linux. What will be asked, and how to remove skyarch: @DOCS@
#
# macOS's sh is a bash of 2007, so this is plain sh. It is made by skyarch-release from release/mac/install.sh.
set -eu

export LC_ALL=C
export PATH="/usr/bin:/bin:/usr/sbin:/sbin"

files=@FILES@
image=skyarch-mac-@VERSION@.zip
image_size=@IMAGE_SIZE@
image_sum=@IMAGE_SUM@
installer=@INSTALLER@
installer_size=@INSTALLER_SIZE@
installer_sum=@INSTALLER_SUM@
# What the installer asks for at least, for a system of this size.
needed=@NEEDED@
# What it leaves free for macOS and its updates when it makes room.
left=38500000000

stop() {
  echo >&2
  echo "$1" >&2
  echo "Nothing on this Mac was changed." >&2
  exit 1
}

# In GB, as macOS counts them.
gb() { awk -v bytes="$1" 'BEGIN { printf "%.1f GB", bytes / 1000000000 }'; }

size_of() { if [ -f "$1" ]; then wc -c <"$1" | tr -d ' '; else echo 0; fi; }

# The Mac has to fit, before anything else.
look() {
  [ "$(uname -s)" = Darwin ] || stop "This has to be started in macOS, on the Mac that shall get skyarch."
  [ "$(id -u)" != 0 ] || stop "Start this from your own account in macOS, without sudo. It asks for your password when it needs it."
  # uname would say x86_64 in a Terminal that runs in Intel mode.
  [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ] || stop "This Mac has an Intel chip. skyarch needs an M1 or M2."
  [ "$(sysctl -n kern.hv_vmm_present 2>/dev/null || true)" != 1 ] || stop "This is a virtual computer. skyarch needs the Mac itself."
  chip=$(sysctl -n machdep.cpu.brand_string)
  case $chip in
    "Apple M1" | "Apple M1 "* | "Apple M2" | "Apple M2 "*) ;;
    *) stop "This Mac has the chip $chip. skyarch runs on M1 and M2 only, with Pro, Max and Ultra." ;;
  esac
  macos=$(sw_vers -productVersion)
  major=${macos%%.*}
  minor=${macos#"$major"}
  minor=${minor#.}
  minor=${minor%%.*}
  if [ "$major" -lt 13 ] || { [ "$major" -eq 13 ] && [ "${minor:-0}" -lt 5 ]; }; then
    stop "This Mac has macOS $macos. Update it to 13.5 or newer first: Apple menu, System Settings, General, Software Update."
  fi
  id -Gn | tr ' ' '\n' | grep -qx admin || stop "Your account can't administer this Mac. Start this from an account that can."
  # Also when this came through a pipe.
  (: </dev/tty) 2>/dev/null || stop "This asks questions, so it needs a Terminal window."
  echo "This Mac fits: $chip, macOS $macos."
}

# Room for skyarch: free space that belongs to nobody yet, or what macOS can give away.
room() {
  # In what macOS has, the download needs room too.
  loading=$((image_size - $(size_of "$work/$image") + 1000000000))
  free=$(($(df -Pk / | awk 'NR == 2 { print $4 }') * 1024))
  if [ "$free" -lt "$loading" ]; then
    stop "macOS has $(gb "$free") free. The download alone needs $(gb "$loading")."
  fi
  unused=$(diskutil list internal physical | awk '
    /\(free space\)/ {
      size = $(NF - 2)
      if ($(NF - 1) == "TB") size *= 1000
      if ($(NF - 1) == "MB") size /= 1000
      if ($(NF - 1) !~ /^[TGM]B$/) size = 0
      if (size > most) most = size
    }
    END { printf "%.0f", most * 1000000000 }')
  # It is rounded there. The installer looks again, exactly.
  if [ "$((unused + 50000000))" -ge "$needed" ]; then
    echo "There is unused space on the disk: $(gb "$unused")."
    return
  fi
  if [ "$free" -lt "$((needed + left + loading))" ]; then
    stop "There isn't enough free space. macOS has $(gb "$free") free, and $(gb $((needed + left + loading))) are needed:
  $(gb "$needed") for skyarch at least, $(gb "$left") that stay free for macOS, $(gb "$loading") for the download.
If skyarch is on this Mac already and you want to repair it: sh $0 repair"
  fi
  echo "There is enough free space: $(gb "$free")."
}

# fetch FILE NAME-THERE SIZE SUM: goes on where a broken download ended, and takes nothing with another checksum.
fetch() {
  if [ "$(size_of "$1")" -gt "$3" ]; then rm -f "$1"; fi
  if [ "$(size_of "$1")" -lt "$3" ]; then
    echo "Downloading $2 ($(gb "$3"))"
    caffeinate -i curl --fail --show-error --progress-bar --retry 5 --connect-timeout 30 --continue-at - \
      --output "$1" "$files/$2" ||
      stop "The download broke off. Start this again: it goes on from there."
  fi
  echo "Checking $2"
  if [ "$(shasum -a 256 <"$1" | cut -d ' ' -f 1)" != "$4" ]; then
    rm -f "$1"
    stop "$2 didn't arrive as it should: its checksum is another one. It was deleted. Start this again."
  fi
}

ask() {
  cat <<END

skyarch @VERSION@ will be put next to macOS. macOS and your files stay.

  Make a backup first, with Time Machine, and look that it is there.
  The disk is divided anew. If that goes wrong, everything on this Mac can be lost.
  Plug in the charger. Close your other programs.

The installer of Asahi Linux does it, and asks:
  1. what to do: r makes room. Give the size that macOS KEEPS, not that of skyarch.
  2. what to do again: f installs into the free space. Type 1 for skyarch, then press Enter twice.
  3. your macOS password.
Then the Mac shuts down. HOLD the power button until "Loading startup options" shows,
choose skyarch, and answer what it asks. Have this page on your phone:
  @DOCS@

skyarch sends no report about you or this Mac to anybody.

END
  printf 'Have you made a backup, and shall it start? Type yes: '
  read -r answer </dev/tty || answer=
  case $answer in
    yes | Yes | YES) ;;
    *) stop "Not started." ;;
  esac
}

main() {
  task=${1:-install}
  case $task in
    install | repair) ;;
    *) stop "It is: sh $0, or: sh $0 repair" ;;
  esac
  look

  # /tmp, as macOS empties it by itself: when the installation is done, this script isn't there any more to do it.
  work=/tmp/skyarch-install-$(id -u)
  mkdir -m 700 "$work" 2>/dev/null || true
  if [ -L "$work" ] || [ ! -d "$work" ] || [ ! -O "$work" ]; then
    stop "$work belongs to somebody else. Restart the Mac and start this again."
  fi
  if [ "$task" = install ]; then
    room
    ask
    fetch "$work/$image" "$image" "$image_size" "$image_sum"
  fi
  fetch "$work/$installer" "$installer" "$installer_size" "$installer_sum"

  # A new folder each time: what the installer writes belongs to root.
  run=$(mktemp -d "$work/run.XXXXXX")
  tar -xzf "$work/$installer" -C "$run"
  cat >"$run/installer_data.json" <<'END_OF_LIST'
@LIST@
END_OF_LIST
  cd "$run"
  if [ "$task" = install ]; then
    # Where the installer looks for an image that isn't on the web. So it takes the one that was checked above.
    mkdir os
    ln "$work/$image" "os/$image"
  fi

  echo
  echo "Now the installer starts. macOS asks for your password; nothing shows while you type it."
  # A clean environment: with REPORT and REPORT_TAG in it, the installer would offer to send a report to Asahi Linux.
  # shellcheck disable=SC2024
  caffeinate -dis sudo env -i PATH="$PATH" HOME=/var/root TERM="${TERM:-xterm-256color}" \
    DISTRO=skyarch DISTRO_DOCS="@DOCS@" REPO_BASE=. ./install.sh </dev/tty || true

  cd /
  # What is root's stays there until macOS empties /tmp.
  rm -rf "$run" 2>/dev/null || true
  echo
  echo "The installer has ended. The download stays in $work until the Mac restarts, should you start this again."
}

# At the end, so that a script that arrived in part does nothing.
main "$@"
