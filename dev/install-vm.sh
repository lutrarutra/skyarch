#!/bin/bash
# skyarch dev VM: Arch install from the archiso live system. Run as root on the installer.
set -euo pipefail
DISK=/dev/sda
# Said by whoever runs it: VM_USER=you VM_PASSWORD=… ./install-vm.sh
USERNAME=${VM_USER:?a name for the user}
PASSWORD=${VM_PASSWORD:?a password for the user}
HOST=skyarch-dev
TZ=${VM_ZONE:-UTC}

# Refuse anything but an empty VMware disk.
[[ -d /sys/firmware/efi ]] || { echo "not UEFI"; exit 1; }
lsblk -dno MODEL "$DISK" | grep -q VMware || { echo "$DISK is not a VMware disk"; exit 1; }
[[ -z "$(lsblk -nro NAME "$DISK" | tail -n +2)" ]] || { echo "$DISK has partitions"; exit 1; }

timedatectl set-ntp true

echo "== partition"
sfdisk --quiet "$DISK" <<EOF
label: gpt
size=1GiB, type=uefi, name=ESP
type=linux, name=root
EOF
udevadm settle
mkfs.fat -F32 -n ESP "${DISK}1" >/dev/null
mkfs.btrfs -q -f -L skyarch "${DISK}2"

echo "== btrfs subvolumes"
mount "${DISK}2" /mnt
for s in @ @home @log @pkg @snapshots; do btrfs -q subvolume create "/mnt/$s"; done
umount /mnt
o=noatime,compress=zstd
mount -o "$o,subvol=@" "${DISK}2" /mnt
mount --mkdir -o "$o,subvol=@home" "${DISK}2" /mnt/home
mount --mkdir -o "$o,subvol=@log" "${DISK}2" /mnt/var/log
mount --mkdir -o "$o,subvol=@pkg" "${DISK}2" /mnt/var/cache/pacman/pkg
mount --mkdir -o "$o,subvol=@snapshots" "${DISK}2" /mnt/.snapshots
mount --mkdir -o umask=0077 "${DISK}1" /mnt/boot

echo "== mirrors"
reflector --protocol https --latest 10 --sort rate --save /etc/pacman.d/mirrorlist

echo "== pacstrap"
pacstrap -K /mnt \
  base linux btrfs-progs sudo man-db nano vim \
  networkmanager openssh open-vm-tools \
  pipewire pipewire-pulse pipewire-alsa wireplumber \
  hyprland kitty firefox xdg-desktop-portal-hyprland mesa noto-fonts \
  git rustup base-devel cmake grim curl jq

genfstab -U /mnt >> /mnt/etc/fstab

ROOT_UUID=$(blkid -s UUID -o value "${DISK}2")

echo "== configure"
arch-chroot /mnt /bin/bash -euo pipefail <<EOF
ln -sf /usr/share/zoneinfo/$TZ /etc/localtime
hwclock --systohc
sed -i 's/^#en_US.UTF-8 UTF-8/en_US.UTF-8 UTF-8/' /etc/locale.gen
locale-gen >/dev/null
echo LANG=en_US.UTF-8 > /etc/locale.conf
echo KEYMAP=us > /etc/vconsole.conf
echo $HOST > /etc/hostname

useradd -m -G wheel $USERNAME
passwd -l root >/dev/null
echo '%wheel ALL=(ALL:ALL) ALL' > /etc/sudoers.d/10-wheel
chmod 440 /etc/sudoers.d/10-wheel

# SSH: keys only, no root.
printf 'PasswordAuthentication no\nKbdInteractiveAuthentication no\nPermitRootLogin no\n' > /etc/ssh/sshd_config.d/10-skyarch.conf

systemctl enable -q NetworkManager sshd vmtoolsd vmware-vmblock-fuse systemd-timesyncd

bootctl install --no-variables >/dev/null 2>&1 || bootctl install
printf 'default arch.conf\ntimeout 2\nconsole-mode max\neditor no\n' > /boot/loader/loader.conf
printf 'title   skyarch-dev (Arch Linux)\nlinux   /vmlinuz-linux\ninitrd  /initramfs-linux.img\noptions root=UUID=$ROOT_UUID rootflags=subvol=@ rw\n' > /boot/loader/entries/arch.conf
EOF

echo "== user files"
# Through a pipe, so that no character of it means anything to a shell.
printf '%s:%s\n' "$USERNAME" "$PASSWORD" | arch-chroot /mnt chpasswd

install -d -m 700 /mnt/home/$USERNAME/.ssh
install -m 600 /root/.ssh/authorized_keys /mnt/home/$USERNAME/.ssh/authorized_keys
arch-chroot /mnt chown -R $USERNAME:$USERNAME /home/$USERNAME/.ssh
arch-chroot /mnt runuser -u $USERNAME -- rustup -q default stable

echo "== hyprland example config"
arch-chroot /mnt pacman -Ql hyprland | awk '{print $2}' | grep -iE 'hypr.*\.lua$' | head -20 || true

echo "== done"
lsblk -f "$DISK"
