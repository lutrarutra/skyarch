#!/bin/bash
# Made-up drives for trials of the installer: files with partitions as another system lays them out, and sums that tell
# whether anything of it was written to. Needs no root, and touches nothing but the file it is given.
#
#   disks.sh windows FILE     48 GiB as Windows 11 has it, its C: made smaller by 28 GiB, which are free
#   disks.sh data FILE        the same, but another NTFS partition ("Data") has that room
#   disks.sh windows-elsewhere FILE
#                             48 GiB that Windows only starts from: ESP, an NTFS partition ("Games"), and 28 GiB free
#   disks.sh windows-only FILE
#                             32 GiB with Windows' own partition, and none to start from
#   disks.sh linux FILE       48 GiB with another Linux: ESP, ext4, a btrfs home, and 28 GiB free
#   disks.sh sums FILE        what is on it: a line for each partition, and for each file on an ESP
#   disks.sh same SUMS FILE [NUMBER…]
#                             whether all that `sums` said is still so, but for the partitions with these numbers.
#                             What was added isn't minded: new partitions, and new files on an ESP
#
# Needs sfdisk, mkfs.fat, mtools and mkntfs and ntfscp (ntfsprogs, on Ubuntu ntfs-3g); for `linux` mkfs.ext4 and mkfs.btrfs.
set -euo pipefail

esp=C12A7328-F81F-11D2-BA4B-00A0C93EC93B
reserved=E3C9E316-0B5C-4DB8-817D-F92DF00215AE
basic=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7
recovery=DE94BBA4-06D1-4D40-A16A-BFD50179D6AC
linux=0FC63DAF-8483-4772-8E79-3D69D8477DE4

work=$(mktemp -d "${TMPDIR:-/var/tmp}/disks.XXXXXX")
trap 'rm -rf "$work"' EXIT

# put IMAGE FILE START: a file system into its partition, START in MiB; its holes stay holes.
put() { dd if="$1" of="$2" bs=1M seek="$3" conv=notrunc,sparse status=none; }

# fat FILE START SIZE FOLDER…: an ESP with a made-up boot loader in each of these folders.
fat() {
  truncate -s "$3M" "$work/fat"
  mkfs.fat -F 32 "$work/fat" >/dev/null
  mmd -i "$work/fat" ::/EFI
  local folder
  for folder in "${@:4}"; do
    mmd -i "$work/fat" "::/EFI/$folder"
    head -c 100000 /dev/urandom | mcopy -i "$work/fat" - "::/EFI/$folder/loader.efi"
  done
  put "$work/fat" "$1" "$2"
  rm "$work/fat"
}

# ntfs FILE START SIZE LABEL: with a file in it.
ntfs() {
  truncate -s "$3M" "$work/ntfs"
  mkntfs --fast --force --quiet --sector-size 512 --label "$4" --partition-start $(($2 * 2048)) --heads 255 --sectors-per-track 63 \
    "$work/ntfs" &>/dev/null
  head -c 5000000 /dev/urandom >"$work/file"
  ntfscp --force --quiet "$work/ntfs" "$work/file" "letter from home.txt"
  # By this name in the top folder the installer knows Windows' own; here it is no folder.
  [[ $4 != Windows ]] || ntfscp --force --quiet "$work/ntfs" "$work/file" Windows
  put "$work/ntfs" "$1" "$2"
  rm "$work/ntfs"
}

# windows FILE [data]
windows() {
  rm -f "$1"
  truncate -s 48G "$1"
  {
    echo 'label: gpt'
    echo "start=1MiB, size=100MiB, type=$esp, name=\"EFI system partition\", attrs=\"GUID:63\""
    echo "start=101MiB, size=16MiB, type=$reserved, name=\"Microsoft reserved partition\", attrs=\"GUID:63\""
    echo "start=117MiB, size=19000MiB, type=$basic, name=\"Basic data partition\""
    [[ -z ${2:-} ]] || echo "start=19117MiB, size=29000MiB, type=$basic, name=\"Basic data partition\""
    echo "start=48117MiB, size=1000MiB, type=$recovery, name=\"Basic data partition\", attrs=\"RequiredPartition GUID:63\""
  } | sfdisk --quiet "$1"
  fat "$1" 1 100 Microsoft Boot
  ntfs "$1" 117 19000 Windows
  [[ -z ${2:-} ]] || ntfs "$1" 19117 29000 Data
  ntfs "$1" 48117 1000 "Windows RE tools"
}

windows-elsewhere() {
  rm -f "$1"
  truncate -s 48G "$1"
  sfdisk --quiet "$1" <<END
label: gpt
start=1MiB, size=512MiB, type=$esp, name="EFI system partition"
start=513MiB, size=19000MiB, type=$basic, name="Basic data partition"
END
  fat "$1" 1 512 Microsoft Boot
  ntfs "$1" 513 19000 Games
}

windows-only() {
  rm -f "$1"
  truncate -s 32G "$1"
  sfdisk --quiet "$1" <<END
label: gpt
start=1MiB, size=16MiB, type=$reserved, name="Microsoft reserved partition", attrs="GUID:63"
start=17MiB, size=32000MiB, type=$basic, name="Basic data partition"
END
  ntfs "$1" 17 32000 Windows
}

linux() {
  rm -f "$1"
  truncate -s 48G "$1"
  sfdisk --quiet "$1" <<END
label: gpt
start=1MiB, size=512MiB, type=$esp
start=513MiB, size=15000MiB, type=$linux, name="other"
start=15513MiB, size=4000MiB, type=$linux, name="other-home"
END
  fat "$1" 1 512 other BOOT
  mkdir "$work/files"
  head -c 5000000 /dev/urandom >"$work/files/letter from home.txt"
  truncate -s 15000M "$work/fs"
  mkfs.ext4 -q -L other -d "$work/files" "$work/fs"
  put "$work/fs" "$1" 513
  rm "$work/fs"
  truncate -s 4000M "$work/fs"
  mkfs.btrfs -q -L other-home --rootdir "$work/files" "$work/fs" >/dev/null
  put "$work/fs" "$1" 15513
  rm "$work/fs"
}

sums() {
  local start size type id name attributes number path
  sfdisk --json "$1" >"$work/table"
  echo "drive $(sed -n 's/.*"id": *"\(.*\)",/\1/p' "$work/table" | head -1)"
  while IFS=$'\t' read -r number start size type id name attributes; do
    echo "partition $number: start $start, size $size, type $type, id $id, name '$name', attributes '$attributes'"
    if [[ $type == "$esp" ]]; then
      # Another system may add its boot loader, so file by file.
      while read -r path; do
        echo "partition $number: $path $(mtype -i "$1@@$((start * 512))" "$path" | sha256sum | cut -d' ' -f1)"
      done < <(mdir -/ -b -i "$1@@$((start * 512))" :: | grep -v '/$')
    else
      path=$(dd if="$1" bs=1M iflag=skip_bytes,count_bytes skip=$((start * 512)) count=$((size * 512)) status=none | sha256sum)
      echo "partition $number: all of it ${path%% *}"
    fi
  done < <(python3 -I -c '
import json, re, sys
for part in json.load(open(sys.argv[1]))["partitiontable"]["partitions"]:
    number = re.search(r"(\d+)$", part["node"])[1]
    print(number, part["start"], part["size"], part["type"], part["uuid"], part.get("name", ""), part.get("attrs", ""), sep="\t")
' "$work/table")
}

# same SUMS FILE [NUMBER…]
same() {
  local number but='^$' lost
  for number in "${@:3}"; do but+="|^partition $number:"; done
  sums "$2" | sort >"$work/now"
  lost=$(grep -Ev "$but" "$1" | sort | comm -23 - "$work/now")
  [[ -z $lost ]] && return
  printf 'These were there before and are not any more, or are changed:\n%s\n' "$lost" >&2
  return 1
}

case ${1:-} in
  windows) windows "$2" ;;
  data) windows "$2" data ;;
  windows-elsewhere | windows-only) "$1" "$2" ;;
  linux) linux "$2" ;;
  sums) sums "$2" ;;
  same) same "${@:2}" ;;
  *)
    sed -n '/^#   /s/^#   //p' "$0" >&2
    exit 2
    ;;
esac
