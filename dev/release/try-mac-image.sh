#!/bin/bash
# Starts the finished image for Macs in a virtual computer and looks whether it comes up: docs/mac-image.md. As yourself,
# without root: it unpacks the zip into a disk of its own, and never writes to the zip.
#
#   try-mac-image.sh ZIP [FOLDER]            the whole trial, unattended. FOLDER (target/mac-trial) gets photos and logs
#   try-mac-image.sh --keep ZIP [FOLDER]     and leaves the computer running at the end, for looking and typing:
#   try-mac-image.sh photo FOLDER NAME       takes a photo of its screen: FOLDER/NAME.png
#   try-mac-image.sh type FOLDER TEXT        types small and capital letters, digits, spaces and - _ . / @
#   try-mac-image.sh key FOLDER KEY…         presses keys by QEMU's names, such as ret, tab, esc, ctrl-alt-f2
#   try-mac-image.sh off FOLDER              switches it off, and deletes its disk
#
# The kernel is the image's own. It has no drivers for the usual virtual devices on PCI and knows no ACPI, so this
# computer describes itself with a device tree, and all its devices are virtio-mmio.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
stop() {
  echo "::error::Mac image: $*" >&2
  exit 1
}

# ----------------------------------------------------------------------------------- the running computer

ask() { echo "$2" >"$1/monitor.in"; }
photo() {
  ask "$1" "screendump \"$1/$2.png\" -f png"
  sleep 2
  [[ -s $1/$2.png ]] || echo "No photo came of $2: $1/monitor.log" >&2
}
type_text() {
  local letter key i
  for ((i = 0; i < ${#2}; i++)); do
    letter=${2:i:1}
    case $letter in
      [a-z0-9]) key=$letter ;;
      [A-Z]) key=shift-${letter,} ;;
      ' ') key=spc ;;
      -) key=minus ;;
      _) key=shift-minus ;;
      .) key=dot ;;
      /) key=slash ;;
      @) key=shift-2 ;;
      *) stop "'$letter' can't be typed" ;;
    esac
    ask "$1" "sendkey $key"
    sleep 0.2
  done
}

keep=
case ${1:-} in
  photo | type | key | off)
    folder=$(realpath "$2")
    kill -0 "$(<"$folder/pid")" 2>/dev/null || stop "no computer is running in $folder"
    case $1 in
      photo) photo "$folder" "$3" ;;
      type) type_text "$folder" "$3" ;;
      key) for key in "${@:3}"; do
        ask "$folder" "sendkey $key"
        sleep 0.2
      done ;;
      off)
        ask "$folder" quit
        rm -f "${folder:?}/disk.img"
        ;;
    esac
    exit
    ;;
  --keep)
    keep=1
    shift
    ;;
esac

# --------------------------------------------------------------------------------------------- its parts

[[ -f ${1:-} ]] || { sed -n '2,/^$/s/^# \{0,1\}//p' "${BASH_SOURCE[0]}"; exit 1; }
zip=$(realpath "$1")
out=${2:-target/mac-trial}
mkdir -p "$out"
out=$(realpath "$out")

for tool in qemu-system-aarch64 mkfs.vfat mcopy sfdisk debugfs unzip dtc fdtput; do
  command -v "$tool" >/dev/null || stop "$tool isn't there. What is needed: docs/mac-image.md, Starting it"
done
code=${UEFI_CODE:-} vars=${UEFI_VARS:-} # else looked for here:
for pair in /usr/share/AAVMF/AAVMF_{CODE.no-secboot,VARS}.fd /usr/share/AAVMF/AAVMF_{CODE,VARS}.fd; do
  [[ -e $pair ]] || continue
  if [[ $pair == *VARS* ]]; then vars=${vars:-$pair}; else code=${code:-$pair}; fi
done
[[ $code && $vars ]] || stop "there is no UEFI for it: docs/mac-image.md, Starting it"
grep -q '"virtio-gpu-device"' <<<"$(qemu-system-aarch64 -machine virt -device help 2>&1)" ||
  stop "this QEMU has no virtio-gpu-device: docs/mac-image.md, Starting it"

rm -rf "${out:?}/esp"
rm -f "${out:?}"/{disk,root,esp}.img "${out:?}"/{plain,mac}.dtb "${out:?}"/monitor.{in,out,log} "${out:?}"/{report,console.log,firmware.log,qemu.log,pid} "${out:?}"/*.png
cd "$out"
echo "Unpacking ${zip##*/}"
unzip -q "$zip" 'esp/*' root.img -d "$out"
efi=$(sed -n 's/^EFI_UUID=//p' "$here/mac-image.sh")
root=$(sed -n 's/^ROOT_UUID=//p' "$here/mac-image.sh")

# What is added to the copy: the script that looks around in there, and the kernel's messages, for a start that fails early.
# Only for the first start: update-grub writes GRUB's list anew in it.
patience=1
accel=(-accel kvm -cpu host)
pin=()
if [[ -w /dev/kvm ]]; then
  # With KVM all its processors have to be of the kind it starts on: a Mac has two kinds. The last ones are the fast ones.
  cpus=() last=
  for cpu in $(ls -d /sys/devices/system/cpu/cpu[0-9]* | sort -rV); do
    kind=$(cat "$cpu/regs/identification/midr_el1" 2>/dev/null || true)
    [[ ${last:=$kind} != "$kind" ]] || cpus+=("${cpu##*/cpu}")
  done
  pin=(taskset -c "$(IFS=, && echo "${cpus[*]}")")
else
  echo "No KVM here (/dev/kvm): it is computed, which takes long. The window for the account gets more time than on a real computer."
  patience=10
  # Of the processors QEMU can compute, one that has pages of 16 KB.
  accel=(-accel "tcg,thread=multi" -cpu cortex-a76)
fi
partition=$(</proc/sys/kernel/random/uuid) # the EFI partition's own
cat >trial.service <<UNIT
[Unit]
Description=Look whether the image works

[Service]
Environment=ROOT_UUID=$root EFI_UUID=$efi EFI_PARTITION=$partition PATIENCE=$patience
ExecStart=/bin/bash /etc/skyarch-trial.sh
UNIT
debugfs -R 'cat /boot/grub/grub.cfg' root.img 2>/dev/null | sed 's/ loglevel=3 quiet$/ console=tty0 console=hvc0/' >grub.cfg
grep -q console=hvc0 grub.cfg || stop "GRUB's list in the image isn't the one this script knows"
debugfs -w -f /dev/stdin root.img >debugfs.log 2>&1 <<COMMANDS
rm /boot/grub/grub.cfg
write grub.cfg /boot/grub/grub.cfg
write $here/mac-trial.sh /etc/skyarch-trial.sh
write trial.service /etc/systemd/system/skyarch-trial.service
symlink /etc/systemd/system/multi-user.target.wants/skyarch-trial.service /etc/systemd/system/skyarch-trial.service
COMMANDS
if ((patience > 1)); then
  # The window has ten seconds to its first picture before the text comes. Here that says nothing about the image.
  debugfs -R 'cat /usr/lib/skyarch/login' root.img 2>/dev/null |
    sed "s|/skyarch-login\" --greeter |/skyarch-login\" --first-ms $((100 * patience))000 --silence-ms $((10 * patience))000 --greeter |" >login
  grep -q first-ms login || stop "/usr/lib/skyarch/login in the image isn't the one this script knows"
  debugfs -w -f /dev/stdin root.img >>debugfs.log 2>&1 <<COMMANDS
rm /usr/lib/skyarch/login
write login /usr/lib/skyarch/login
sif /usr/lib/skyarch/login mode 0100755
COMMANDS
  debugfs -R 'stat /usr/lib/skyarch/login' root.img 2>/dev/null | grep -q 'Mode: *0755' ||
    stop "the login script couldn't be put into the copy: $(<debugfs.log)"
fi
debugfs -R 'stat /etc/systemd/system/multi-user.target.wants/skyarch-trial.service' root.img 2>/dev/null | grep -q symlink ||
  stop "the trial's files couldn't be put into the copy: $(<debugfs.log)"

# The disk as Asahi's installer makes it, with 45 GB for Linux. The file only takes the room that is used.
size=$(stat -c %s root.img)
truncate -s $((1 + 500 + 45 * 1024 + 1))M disk.img
sfdisk -q disk.img <<TABLE
label: gpt
start=1MiB, size=500MiB, type=U, uuid=$partition, name="EFI - skyarch"
start=501MiB, size=45GiB, type=L, name="Root - skyarch"
TABLE
truncate -s 500M esp.img
mkfs.vfat -F 32 -i "${efi//-/}" -n SKYARCH esp.img >/dev/null
mcopy -s -i esp.img esp/* ::/
dd if=esp.img of=disk.img bs=1M seek=1 conv=notrunc,sparse status=none
dd if=root.img of=disk.img bs=1M seek=501 conv=notrunc,sparse status=none
rm -rf "${out:?}/esp"
rm -f "${out:?}"/{root,esp}.img
cp "$vars" vars.fd
chmod u+w vars.fd
mkfifo monitor.in monitor.out
echo "Its disk is ready ($((size >> 20)) MB of system)"

# ---------------------------------------------------------------------------------------------- the trial

cores=$(nproc)
((cores <= 4)) || cores=4
machine=virt,gic-version=3,acpi=off
computer=("${accel[@]}" -smp "$cores" -m 4G
  -drive "if=pflash,format=raw,readonly=on,file=$code" -drive if=pflash,format=raw,file=vars.fd)
# On a Mac, m1n1 says in the device tree which partition is its EFI partition. Asahi's scripts go by it.
# Without a network card: QEMU would add one of its own, whose file (ipxe-qemu) isn't installed.
"${pin[@]}" qemu-system-aarch64 -machine "$machine,dumpdtb=plain.dtb" "${computer[@]}" -nic none -display none >qemu.log 2>&1 || true
[[ -s plain.dtb ]] || rm -f "${out:?}/disk.img"
[[ -s plain.dtb ]] || stop "QEMU didn't write its device tree: $(<qemu.log)"
# Through dtc, as QEMU's file is a megabyte of mostly nothing.
dtc -q -I dtb -O dtb -o mac.dtb plain.dtb
fdtput -t s mac.dtb /chosen asahi,efi-system-partition "$partition"

cat monitor.out >monitor.log &
drain=$!
"${pin[@]}" qemu-system-aarch64 -machine "$machine" -dtb mac.dtb "${computer[@]}" \
  -global virtio-mmio.force-legacy=false \
  -drive if=none,id=disk,format=raw,file=disk.img -device virtio-blk-device,drive=disk,bootindex=1 \
  -netdev user,id=net -device virtio-net-device,netdev=net -device virtio-rng-device \
  -device virtio-gpu-device,xres=1440,yres=900 -device virtio-keyboard-device -device virtio-tablet-device \
  -device virtio-serial-device \
  -chardev file,id=console,path=console.log -device virtconsole,chardev=console \
  -chardev file,id=report,path=report -device virtserialport,chardev=report,name=skyarch.trial \
  -chardev pipe,id=monitor,path=monitor -mon chardev=monitor,mode=readline \
  -serial file:firmware.log -display none >qemu.log 2>&1 &
qemu=$!
echo $qemu >pid

off() {
  if kill -0 $qemu 2>/dev/null; then
    ask "$out" quit
    wait $qemu || true
  fi
  kill $drain 2>/dev/null || true
  rm -f "${out:?}/disk.img"
}
trap off EXIT

deadline=$((SECONDS + 900 + (patience - 1) * 600))
seen=0 turns=0 ended=
echo "Started. Its screen: $0 photo $out NAME"
while [[ ! $ended ]]; do
  if ! kill -0 $qemu 2>/dev/null; then
    cat qemu.log
    stop "QEMU ended by itself: the lines above"
  fi
  if ((SECONDS > deadline)); then
    photo "$out" too-late
    for log in firmware.log console.log; do
      echo "--- the end of $log"
      tail -c 6000 "$log" 2>/dev/null || true
    done
    stop "it took too long. too-late.png shows its screen; how far it came, above. Nothing in console.log: it didn't get to its disk"
  fi
  sleep 1
  [[ -s report ]] || continue
  while IFS= read -r line; do
    seen=$((seen + 1))
    case $line in
      photo\ *) photo "$out" "${line#photo }" ;;
      # Field by field, with a photo of each: whether what is typed arrives where it should.
      type) for turn in 1 2 3 4; do
        ask "$out" "sendkey tab"
        sleep 2
        type_text "$out" "sky$turn"
        sleep 4
        turns=$((turns + 1))
        photo "$out" "tab-$turns"
      done ;;
      end) ended=1 ;;
      bad:*) echo "::error::Mac image: ${line#bad: }" ;;
      *) echo "$line" ;;
    esac
  done < <(tail -n +$((seen + 1)) report)
done
if [[ $keep ]]; then
  trap - EXIT
  # The one that empties QEMU's answers has to stay as well.
  disown -a
  echo "It goes on running: $0 photo|type|key|off $out …"
fi
[[ $(grep -c '^ok:' report) -ge 20 ]] || stop "the trial said too little: $out/report"
if grep -q '^bad:' report; then stop "it doesn't work as it should: the lines above. Photos and logs are in $out"; fi
echo "It works, as far as a virtual computer shows. Photos of both starts are in $out"
