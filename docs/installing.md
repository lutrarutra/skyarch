# Packages, live image and installer

Status: 2026-12-27. What makes a machine a skyarch one, and how to build it. The image that
the workflow builds has only been tried in virtual computers; what that leaves open is under [Not checked yet](#not-checked-yet).
What the installer and the first login ask is in [onboarding.md](onboarding.md).

skyarch is *based on Arch Linux*. It is never called Arch Linux, and carries no Arch logo
([milestones.md](milestones.md), The name).

## Packages

Everything that `cargo xtask deploy`, [hello-world.md](hello-world.md) and `dev/install-vm.sh` do by
hand is in a package, or in the installer. All PKGBUILDs are in `packaging/arch/`.

| Package | From | What it is |
|---|---|---|
| `skyarch-git` | `skyarch-git/` | the programs: `skyarchd`, `skyarch`, `skyarch-shell`, their user units, `skyarch.lua` (permission rules, kill switch, look), skills, the shell's entry and icon, the desktop portal's backend for screenshots. Works on any Hyprland system |
| `hyprland-skyarch` | `hyprland-skyarch/` | Hyprland with our patches |
| `skyarch-config` | `skyarch-desktop/` | the defaults of a whole system, below. Any architecture |
| `skyarch-desktop` | `skyarch-desktop/` | the meta-package: installing it on a plain Arch system makes it a skyarch one |
| `skyarch-hw-vmware` | `skyarch-desktop/` | only for a VMware virtual machine |
| `skyarch-hw-asahi` | `skyarch-hw-asahi/` | only for an Apple Silicon Mac ([reports/apple-silicon.md](reports/apple-silicon.md)). |
| `skyarch-plymouth` | `skyarch-plymouth/` | the start-up picture ([start-picture.md](start-picture.md)). The installer adds it to new PCs; nothing depends on it, and there is none for Macs |
| `skyarch-nvidia` | `skyarch-nvidia/` | the way back from NVIDIA's driver ([nvidia.md](nvidia.md)). Only on PCs with such a card; Arch's packages of the driver come with it |
| `skyarch-keyring` | `skyarch-keyring/` | the key that published packages are signed with ([release.md](release.md)). |
| `skyarch-installer` | `skyarch-installer/` | only for the live medium: `skyarch-installd`, which installs on a disk, erased or next to what is on it. A PKGBUILD of its own, so building the desktop never brings it along |

The kitty, Firefox, dark-mode and default-app settings moved from `skyarch-git` to `skyarch-config`: they are
opinions about the whole system, and someone who tries the agent on their own Hyprland shouldn't get
them. All packages here build from one commit, so their versions match.

**Upgrade `skyarch-git` and `skyarch-config` together**, in one command: `sudo pacman -U skyarch-git-*.pkg.tar.zst
skyarch-config-*.pkg.tar.zst` (and `skyarch-desktop`, if it is installed). Files moved from the one to the other, and
pacman moves them only within one upgrade. `skyarch-config` asks for a `skyarch` of its own version, so alone it stops
with a message instead of a conflict.

**`skyarch-config`** has:

| What | Where | How it takes effect |
|---|---|---|
| Hyprland's configuration | `/etc/xdg/hypr/hyprland.lua` | Hyprland reads it when an account has no `~/.config/hypr/hyprland.lua`. The keyboard layout comes from `/etc/vconsole.conf` (systemd-localed) |
| Login screen | `/etc/greetd/skyarch.toml`, `/etc/pam.d/skyarch-login`, a drop-in for `greetd.service` | greetd with [skyarch's login screen](login.md), and tuigreet where that can't come up; the login password opens the keyring |
| Text consoles in UTF-8 | a drop-in for `systemd-vconsole-setup.service` | also when the language is `C`, for the login screen's box |
| Only critical messages of the kernel on the text consoles | `/usr/lib/sysctl.d/80-skyarch.conf` | the others were written over the login screen; the journal has them all |
| Services that run | `80-skyarch.preset` | greetd, [the first start](first-start.md) (does nothing on an installed computer), NetworkManager, bluetooth, power-profiles-daemon; applied once, when the package is first installed. PipeWire and the keyring switch themselves on |
| Terminal and its zsh, browser, default apps, dark, dead keys in GTK's apps | `/etc/xdg/kitty`, `/usr/share/skyarch/zsh`, `/etc/firefox/policies/policies.json`, `/usr/share` | each program's own system-wide settings; a user's come first |
| Chromium's and Electron's accessibility flag | `/usr/share/user-tmpfiles.d` | copied into the home folder at login, where there is no such file |
| The system's name | `/etc/os-release` → `/usr/share/skyarch/os-release` (tmpfiles, `10-skyarch-name.conf`: before systemd's `etc.conf`, or it doesn't count) | `ID=skyarch`, `ID_LIKE=arch` |
| Our repository | `/etc/pacman.d/skyarch.conf` | read once `/etc/pacman.conf` includes it ([updates.md](updates.md), 7) |

Files under `/etc` are in `backup`, so pacman never overwrites a change made to them.

**Hardware** specifics are packages of their own (architecture.md, Platforms). They all bring
`/usr/share/skyarch/hypr/hardware.lua`, which `hyprland.lua` loads if it is there, so there is one at a time.

### What the development VM has that no package gives

| In the VM | On an installed system |
|---|---|
| Logs in by itself on tty1, `~/.bash_profile` runs `start-hyprland` | the login screen (greetd). Installing `skyarch-desktop` in the VM switches greetd on, which takes tty1 |
| Its own `~/.config/hypr/hyprland.lua`: the example config, VMware workarounds, a fixed monitor mode | `/etc/xdg/hypr/hyprland.lua` and `skyarch-hw-vmware`. A monitor mode stays the user's own |
| User, password, locale, time zone, host name, disk layout, boot loader (`dev/install-vm.sh`) | the installer |
| `@snapshots` subvolume | not there: nothing makes snapshots yet |
| `sshd` with the developer's key, `rustup`, `base-devel`, `git`, `grim`, `curl`, `jq` | not there: development only |
| Development builds through user units and files under `~/.local/share` | the packages |
| `SKYARCH_MODEL_URL`, pointing at the Windows host | `llama-server` on the machine itself |
| gnome-text-editor | installed by the installer, optional for `skyarch-desktop` |
| Mirrors picked with `reflector` | the medium's list (HTTPS mirrors) |

### On another architecture

The desktop's packages are for x86_64 and aarch64 alike. What is x86-only today, each in one place:

- `skyarch-desktop`: `depends_x86_64` has the Vulkan drivers for AMD, Intel and nouveau; `vulkan-asahi` is optional.
- `iso/packages.x86_64`: mkarchiso reads one list per architecture; microcode and PC firmware are in this one.
  `cargo xtask iso` stops at the start on any other machine.
- `skyarch-installer` is packaged for x86_64 only, as it installs through UEFI and `archinstall`. Built by hand elsewhere,
  the service refuses with the list of disks, before it asks for or touches anything (`--pretend` works everywhere).
  Macs install through the Asahi installer, which gets an image of the whole system ([mac-image.md](mac-image.md)).

What runs local models (`llama-cpp`, `ggml-vulkan`) is optional everywhere: Settings, *Local model*, installs it. Arch Linux
ARM lacks both, so our repository has to hold `ggml`, `ggml-vulkan` and `llama-cpp` for aarch64. Until then
`dev/mac/setup.sh models` builds them on a Mac, from `packaging/arch/ggml` and `packaging/arch/llama-cpp`. The whole way on a Mac: [mac.md](mac.md).

## The live medium

`iso/` is a profile for `mkarchiso`, written for skyarch (archiso's own profiles are GPL). It boots into
the skyarch desktop as the user `live`; the installer is a window there.

- **UEFI only**, because `archinstall` puts systemd-boot on the disk.
- **The start:** the start-up picture. *Start in text* in the boot menu is the same without it.
- **The packages:** `skyarch-desktop` with everything it needs, `skyarch-plymouth`, `skyarch-installer`, firmware. skyarch's own
  packages are also carried as a pacman repository (`/usr/share/skyarch-medium/repo`), from which installs
  take them. Everything else comes from Arch's mirrors, so installing needs a network. With the
  [copy of Arch](arch-copy.md) all comes from there, skyarch's packages too, as those of an old medium may not fit it.
- **`/etc/pacman.conf`** is copied to the new system by `archinstall`. It includes `/etc/pacman.d/skyarch*.conf`:
  on the medium that is the carried repository, on an installed system only `skyarch-config`'s
  file. So nothing of the medium stays behind, and a public repository later needs no change on installed
  systems. Once `skyarch-config` takes all of Arch from the [tested copy](arch-copy.md), `[core]` and `[extra]` aren't in it.
- **The user `live`** has no password, isn't an administrator, and can't become root; root is locked. Nothing
  locks the screen there, since no password would open it again: `skyarch-idle` and `skyarch-lock` are masked. It
  may ask for an install (which then takes keys held on a real keyboard), set the keyboard, language and time zone, and add networks (polkit rule). No SSH server.
- **Nothing private:** the machine id is made at each start, and pacman's keyring by the installer, in memory, for each try (for `pacman` by hand:
  `systemctl restart pacman-init` as root). `cargo xtask iso` builds
  from the last commit, never from the working tree, and stops if it finds a file like `.env`, a private key or
  `authorized_keys`, or the builder's home folder inside a package.

### Building it

On an Arch Linux machine (a virtual machine will do) with about 25 GB free in `/var/tmp`. **Building
needs no root**: mkarchiso works in user namespaces since archiso 89. Root is needed once, to install
the tools:

```sh
sudo pacman -Syu --needed archiso base-devel git rust \
  hyprland kitty gtk4 gtk4-layer-shell inter-font libxkbcommon \
  cmake glaze hyprland-protocols hyprwayland-scanner meson ninja xorgproto
```

The second line is what `skyarch-git` needs to build, the third Hyprland's. `--packages <folder>` takes skyarch's packages that
are there as they are, whatever they were built from, and builds the others; with `hyprland-skyarch` there, leave out the
third line. Otherwise it is built once, and again when anything in its recipe has changed. When Arch has updated a library
that Hyprland uses, delete `/var/tmp/skyarch-iso/repo` to have it built again. With `rustup`, leave out `rust`.

```sh
cargo xtask iso                 # the medium: /var/tmp/skyarch-iso/out/skyarch-<date>-x86_64.iso
cargo xtask iso --profile-only  # only the packages and the profile, to look at first
```

`mkarchiso` needs a range of user ids for the builder in `/etc/subuid` and `/etc/subgid`; `useradd` gives
one to every new account.

**On GitHub**, the workflow *Medium for PCs* (`.github/workflows/iso.yml`) does it, started by hand:
`dev/iso/build.sh` in a container of today's Arch. It takes the published packages, checks their signatures with the key in
`packaging/arch/skyarch-keyring`, and builds only `skyarch-installer`; with *this commit's* chosen it first builds what has changed since. It keeps
`skyarch-pc-VERSION.iso` with its sha256 for 5 days. VERSION is that of `skyarch-git`, such as `0.0.1-r1506`; *number* adds one for
another medium of the same packages. Then it tries it: [Trials](#trials).

### Starting it

In QEMU (`sudo pacman -S --needed qemu-desktop edk2-ovmf`), with an empty 40 GB disk to install on. Without
root; the disk is a file:

```sh
cd /var/tmp/skyarch-iso
qemu-img create -f qcow2 test.qcow2 40G
cp /usr/share/edk2/x64/OVMF_VARS.4m.fd vars.fd
qemu-system-x86_64 -machine q35 -enable-kvm -cpu host -smp 4 -m 8G \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/edk2/x64/OVMF_CODE.4m.fd \
  -drive if=pflash,format=raw,file=vars.fd \
  -drive if=virtio,format=qcow2,file=test.qcow2 \
  -device virtio-vga-gl -display gtk,gl=on \
  -device virtio-tablet -nic user,model=virtio-net-pci \
  -cdrom out/skyarch-*-x86_64.iso
```

In VMware: a new virtual machine as in [hello-world.md](hello-world.md) (UEFI, no Secure Boot, 3D on, 8 GB
of memory, an empty 40 GB disk), with the ISO as its CD.

On a USB stick (needs root, and **erases the stick**: check the name twice):

```sh
lsblk -o NAME,SIZE,MODEL,TRAN
sudo dd if=/var/tmp/skyarch-iso/out/skyarch-<date>-x86_64.iso of=/dev/disk/by-id/usb-<the stick> \
  bs=4M conv=fsync oflag=direct status=progress
```

## Installing

The window, with the disclaimer that comes before the first question, and its answers are in [onboarding.md](onboarding.md); this is what the service behind it does
(`crates/skyarch-install`):

1. checks the answers: the disk is still the one shown, isn't in use, and its name was typed; UEFI; online. Then
   it waits for Super+Y to be held for 2 s on a real keyboard (`keys.rs`: `/dev/input/event*` read as root, without
   devices made by software; what that doesn't stop is in onboarding.md). After 30 s without it, it is back at the start and has touched nothing;
2. waits for the clock to be set from the network (90 s at most), and then makes pacman's keyring anew (`keyring.rs`). A computer that also has Windows mostly
   keeps local time in its clock, which Linux takes for UTC, so the medium may start hours ahead: a key made then lies in the future once the clock
   is right, and nothing it signed counts. Where the time can't be had, nothing sets the clock until the install has ended. An empty battery's clock
   begins at the time the medium was made (`/usr/lib/clock-epoch`);
3. makes sure of the disk (`device.rs`). It is opened and compared by the kernel's own number for it, and stays
   open to the end, since the kernel doesn't give the name of an open disk to another one. **Every other disk is
   covered** for this install, in mounts of its own, with systemd's node that can't be opened (as
   `InaccessiblePaths=` does it): `archinstall` mounts every btrfs partition it finds when it starts, for writing,
   which would damage a system hibernated on another disk. Then the chosen disk's old signatures are cleared;
4. has `archinstall` lay out the disk (1 GiB boot, the rest btrfs with `@`, `@home`, `@log`, `@pkg`, in LUKS
   if asked; next to another system the partitions are there already, below), install the base and `skyarch-desktop`, create the user, and set up systemd-boot, zram and the
   language. With an NVIDIA card and its switch on, the driver too ([nvidia.md](nvidia.md));
5. checks that the new system is there: package, user and password, `fstab`, boot entry, initramfs, start program;
6. copies the networks and the keyboard layout, names the boot entry, and unmounts and closes the disk. The last also
   after a failure, once `archinstall` and everything it started has ended. When the service itself is stopped or crashes,
   the mounts go with it, and `ExecStopPost=` has machined end `archinstall`'s container and closes the encryption, if the disk is still the same one.

7. has the firmware start skyarch first (`firmware.rs`): one line for its partition, before all others. Lines of an earlier try, and of
   partitions that this install erased, go. Then it reads the list again, and if the line isn't there, the install says so.

**Next to another system** (`space.rs`, `table.rs`, `others.rs`) it is the same but for steps 3 and 4: [below](#next-to-another-system).

It does all this only on the medium: what wipes, installs or unmounts needs proof of being there (`medium.rs`:
archiso's `/run/archiso`), so neither a test nor a service started by mistake can touch an installed system.

**What needs the new system runs in the install's own mounts.** systemd itself doesn't see them, so nothing for the new system may be
started through it. `archinstall` 4.5 does that with `arch-chroot -S`; a script on its PATH leaves out the `-S` (`chroot.rs`). Its other way,
`systemd-nspawn` for the keymap, starts from those mounts and works. Look at both when a new version of `archinstall` fails.

- `bootctl` takes the namespace of processes that `arch-chroot` makes for a container, and then writes lines for the firmware that lead nowhere
  (partition 0, no UUID; systemd 263). That is why step 7 is ours.
- `mount` without `-t` (util-linux 2.42) takes the kind of a file system from udev's list. Right after `mkfs` that list still has the partition
  without one, and `mount` fails with whatever kind it tried last. So `space.rs` always says the kind, and has udev look again before
  `archinstall` mounts the partitions.

`archinstall` is used as a program with two JSON files, not with a profile of ours: a profile is a Python
class, and all ours would do is install one package.

Without the window (it is being built), the service can be tried on a session bus with made-up
disks: `cargo run -p skyarch-install -- --pretend`.

Logs on the medium: `journalctl -u skyarch-installd`, and `/var/log/archinstall`, which is also copied to the
new system.

## Next to another system

The person chooses one of three on the page of the disk: the whole disk, its free space, or one partition, which is erased. **The
last two are one way underneath:** the place of the partition is a free stretch once its line is gone from the disk's table, and our
two partitions are made inside it. skyarch never shrinks, moves or formats anything else; the person makes the room before:

- **In Windows:** right-click Start, *Disk Management*, right-click C:, *Shrink Volume*, at least 24576 MB. Then restart with
  *Restart*, not *Shut down*, which with fast startup leaves Windows' file systems half open.
- **In a Linux:** its own partition program, such as GParted.

**What is offered.** The disk has to have a GPT that is sound (`sfdisk` has nothing against it, and the kernel sees the same partitions),
two free lines in it, and one free stretch of 24 GiB. Of the partitions, never: a start partition (ESP), Windows' reserved, repair and
own one, one locked with BitLocker, one of an LVM or RAID set, one of a kind we don't know, one that is too small. Windows' own is known by the folder
`Windows` in it (`ntfs.rs` reads the names in the top folder, and nothing is ever mounted for it); an NTFS that can't be read isn't offered either. The
page says why, in a sentence. A disk that is in use, also one with swap, LVM or RAID in use, isn't offered at all.

**What is made:** 1 GiB to start from (FAT, an ESP) and the rest as on a whole disk, with the same encryption. The start partition is our own
and not Windows':

- Windows' has 100 MB as a rule, and our kernel with its initramfs doesn't fit in it.
- Windows' stays as it is, to the byte, and so does the way it starts.
- To take skyarch away again, those two partitions are deleted, and nothing has to be picked out of Windows'. (Windows' Disk Management can't delete
  a start partition: `diskpart`, `select partition`, `delete partition override`.)

UEFI allows several on a disk. Firmware that only looks at the first, or forgets what it was told, starts Windows as before; then skyarch is
chosen in the computer's own start menu.

**How the table is written.** `sfdisk` makes the new table on a copy of the disk's first and last sectors, in a file. From it we
write the copy at the end first, and then the main one in a single write; each is on the disk before the next begins. So whenever it is cut off, the list
of partitions is the old or the new one. (`sfdisk` itself writes the entries before the header that has their sum: cut off in
between, Linux sees no partitions until it is repaired.) Before that the table is saved to `/run/skyarch-install/partitions-before.txt`, and to
`partitions-before.txt` on our start partition (`/boot`), and compared with what the person was shown; if it is another by now, nothing is written.

**A try that was cut off** leaves partitions named `skyarch start (not finished)` and `skyarch system (not finished)`. They count as free space
only if there is exactly one of each, side by side, of our kinds and sizes, and the UUID of one follows from the other's. The last step of an install
gives them their final names, and then they are a system like any other.

**`archinstall`** (4.5) is told of both with `"status": "existing"` and `"wipe": false`. Then it formats nothing
(`lib/disk/filesystem.py`), and opens and mounts them. But:

- It still has libparted write the table again (`lib/disk/device_handler.py`, `partition`: `disk.commit()`). That writes the same bytes, but for the
  old kind of table in the disk's first sector, which we put back.
- It mounts every btrfs that `lsblk` lists, for writing (`get_btrfs_info`). So a stand-in for `lsblk` leaves out the others' partitions (`shown.rs`),
  and they are covered like the other disks.
- It writes `PARTUUID=None` for a partition it didn't make (`lib/installer.py`, `_get_kernel_params_partition`). We put the right one there.

**The start menu.** systemd-boot (263) finds Windows only on the partition it is on itself, and its `efi-next-boot` entries can't point to
another one either. So the other systems that the firmware knows on this disk get an entry, and Windows also where the firmware has forgotten it: if its start program
(`EFI/Microsoft/Boot/bootmgfw.efi`) is on a start partition of this disk, wherever Windows itself is. `fat.rs` looks for it without mounting anything. An
entry has our own kernel and
`skyarch.start=…`. A hook in the initramfs (`config/installer/start/`) then has the firmware start that system next, once, and restarts:
two short starts instead of one, before any passphrase. Where the firmware has no line for that system, the hook adds one, and changes no other. Windows is started by the firmware as ever, so its BitLocker key, which is bound to
that, isn't asked for because of the menu.

- **A Windows update may put Windows first again.** Nothing is lost: choose skyarch in the computer's start menu, or put `Linux Boot Manager` first
  in its settings (`efibootmgr -o` does it from skyarch).
- **Secure Boot has to be off** for skyarch. Windows may ask for its BitLocker recovery key once because of that. The window says so before
  anything is changed, where Windows is there and stays.
- `systemd.gpt_auto=0` is on the kernel's line: systemd would otherwise use another Linux's swap partition, in which it may be asleep.

**Tests.** `cargo test -p skyarch-install` goes through all this on drives in files, laid out as Windows and as a Linux do it, with sectors of 512 and 4096 bytes.
It is cut off after each write and in the middle of one, and tried again; the sums of all that isn't ours, the lines of the table and the first
sector are compared each time. Taking skyarch away again gives the old table to the byte.

What only a computer shows is in `dev/iso/beside.py`, for a virtual one, with `trial.py` and `disks.sh` beside it. The workflow runs these four ([Trials](#trials)); all but `windows-elsewhere`, which is newer, passed on 2026-12-26:

```sh
dev/iso/beside.py ISO OUT windows --cut       # free space next to Windows; the power goes in the middle of a first try
dev/iso/beside.py ISO OUT data --encrypt      # in place of the partition "Data", encrypted
dev/iso/beside.py ISO OUT windows-elsewhere   # free space of a drive that Windows only starts from: its own is another
dev/iso/beside.py ISO OUT linux               # free space next to a Linux
```

It needs what `trial.py` needs, about 20 GB for the drive's file, and a `systemd-bootx64.efi` (Ubuntu: `systemd-boot-efi`; elsewhere `--loader FILE`). Its Windows isn't
one: whether a real one with BitLocker starts without asking for the key has to be tried on a real computer.

## Trials

`dev/iso/trial.py` starts the medium in a virtual PC (QEMU with KVM and UEFI, no root) and goes through it alone. The workflow runs
these side by side, each with its pictures of the screen, journals and `archinstall`'s log kept for 14 days:

| Trial | What it does |
|---|---|
| `start` | the start picture, the desktop, the installer's window, no failed units, online |
| `erase` | the same, then installs on an empty drive with *Erase the whole drive*, beside a drive laid out like Windows'; compares that one before and after; starts the new system: start picture, login screen, signing in, desktop, no failed units, encryption or none, nothing of the medium left, updates from our address; and once more with firmware that has forgotten everything |
| `erase --encrypt` | the same with encryption: a wrong passphrase at the start picture, then the right one |
| `erase --clock 60` (`clock-ahead`) | the same with a clock that is an hour ahead, as where it has local time, and a network that comes only after the medium has started |
| `beside.py … windows --cut` | next to Windows, in the free space: the power goes in the middle of a first try, then it installs. Compares all of the others' partitions after each step; the start menu's entry starts the other system, once |
| `beside.py … windows-elsewhere` | in the free space of a drive with Windows' start partition and files, while Windows itself is on a second drive and the firmware has forgotten it: the same without the cut, and the window warns of Secure Boot and BitLocker and names Windows on its last page |
| `beside.py … data --encrypt` | in place of the partition "Data", encrypted: the same without the cut, and the firmware still knows the other system |
| `beside.py … linux` | next to a Linux, in the free space: the same |

The new pages of the window and the service are only on a medium of packages that have them, so after a change of either, before it is
published, start the workflow with *this commit's* packages. The trial's look for updates works with them too: what is published is older
then, and pacman leaves what is newer alone.

**A shorter way when only a part has changed:** `trials` takes the names of those to run, such as `["erase", "beside-linux"]`. With the packages *of the
run below* and that run's number they aren't built again: enough when only the installer's service has changed, as that is always built from the commit. With *none* the medium
of that run is tried again: for a change of the trials themselves.

- **It goes through the window as a person does**, with keys on the virtual keyboard, and reads with `skyarch a11y` which control has the
  keyboard. If that fails, it says where, starts the install through the service's bus interface so that the rest is tried too, and
  ends as failed. Super+Y is held on the virtual keyboard either way.
- **Updates are looked for on the page in Settings**, by its button. The trial's own calls are refused by the service for packages, rightly: they don't
  come from the session of who sits at the computer.
- **The start menu** is in the pictures named `start-menu`, next to another system with both.
- **What a failure leaves:** a picture of that moment, and where nothing more can be tried also the journal, `archinstall`'s log and the
  list of packages, named after the start they are of (`first`, `medium`, `installed`, `again`). The other trials go on.
- **Its way into the system** is a small script that the virtual firmware hands to systemd (`dev/iso/guest.sh`); nothing
  of it is on the medium. The system's journal also goes to a serial port, `medium-serial.log` and `installed-serial.log`: there also when that way is silent.
- **Drives for more trials**: `dev/iso/disks.sh` makes files with partitions as Windows makes them (`windows`, with free room; `data`, with a second NTFS
  partition in its place; `windows-elsewhere` and `windows-only`, a drive to start from and Windows' own) or a Linux (`linux`), and compares them (`sums`, `same`): the boot partition file by file, as an install may add
  to it, all others byte by byte, but for those that are named. A new trial is a function in `trial.py`, or a kind in `beside.py`, and a line and a name in the workflow.

## Not checked yet

Written on a machine without pacman, so checked against Arch's package database and the sources of
archiso 92, archinstall 4.5, greetd, Hyprland 0.57 and pacman, not by running them. Since then the [trials](#trials) have
gone through the start, the login and an install with and without encryption, in virtual computers:

- the PKGBUILDs under real `makepkg`, and the whole of `cargo xtask iso` after its first check;
- that the image boots, `live` is logged in, and Hyprland takes `/etc/xdg/hypr/hyprland.lua`;
- the login screen, and that the login password opens the keyring;
- an install: that `archinstall` accepts the configuration, the stages are recognized in its output, the new
  system starts, with and without encryption;
- skyarch in a VMware machine with `skyarch-hw-vmware` instead of the hand-made setup;
- how large the image is (an estimate: 3 GB; Iosevka alone is 512 MB unpacked).

In the installer, what tests without root and without disks can't show:

- **that no other disk gets the name of the chosen one while it is open.** Read in the source of Linux 7.3: the last
  one to close a removed disk gives its name back (`disk_release` in `block/genhd.c` calls the driver's `free_disk`,
  which frees the number: `sd.c`, `virtio_blk.c`; `mmc/core/block.c` and `nvme/host/core.c` count their users the same way);
- **that a disk covered with `/run/systemd/inaccessible/blk` is left out by `archinstall`.** Read in libparted: a node that
  can't be opened isn't a disk to it. Tried here with files in place of disks;
- Super+Y on a real keyboard, and that nothing on the medium takes the keyboard for itself.

## Trying the installer in a throwaway VM

In QEMU, since disks can be pulled there from its prompt. **Nothing here needs root on the host, and every disk is a
file.**

### The disks

The images need `btrfs-progs`. The commands with QEMU and btrfs were written without either at hand.

```sh
mkdir /var/tmp/skyarch-try && cd /var/tmp/skyarch-try
qemu-img create -f qcow2 target.qcow2 40G           # installed on
qemu-img create -f qcow2 other.qcow2 40G            # plugged in after target was pulled

# A btrfs partition on another disk, which must not be touched
truncate -s 2G part.img && mkfs.btrfs -q -L OTHER part.img
truncate -s 2050M btrfs.img
printf 'label: gpt\nstart=2048, size=4194304\n' | sfdisk -q btrfs.img
dd if=part.img of=btrfs.img bs=1M seek=1 conv=notrunc status=none

# One that can't be mounted: half of a pair
truncate -s 1G half.img missing.img && mkfs.btrfs -q -d raid0 -m raid1 half.img missing.img

# One used whole, without partitions
truncate -s 30G whole.img && mkfs.ext4 -q -L Photos whole.img

sha256sum btrfs.img half.img whole.img other.qcow2 > before
```

`half.img` has its btrfs on the whole disk. For a partition with it, put it into an image the way `part.img` is.

```sh
cp /usr/share/edk2/x64/OVMF_VARS.4m.fd vars.fd
qemu-system-x86_64 -machine q35 -enable-kvm -cpu host -smp 4 -m 8G -monitor stdio \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/edk2/x64/OVMF_CODE.4m.fd \
  -drive if=pflash,format=raw,file=vars.fd \
  -device virtio-vga-gl -display gtk,gl=on -device virtio-tablet -device qemu-xhci \
  -netdev user,id=net -device virtio-net-pci,netdev=net,id=nic \
  -device virtio-scsi-pci,id=scsi \
  -drive if=none,id=target,format=qcow2,file=target.qcow2 -device scsi-hd,id=target-disk,drive=target,serial=TARGET \
  -drive if=none,id=btrfs,format=raw,file=btrfs.img -device scsi-hd,drive=btrfs,serial=BTRFS \
  -drive if=none,id=half,format=raw,file=half.img -device scsi-hd,drive=half,serial=HALF \
  -drive if=none,id=whole,format=raw,file=whole.img -device scsi-hd,drive=whole,serial=WHOLE \
  -drive if=none,id=other,format=qcow2,file=other.qcow2 \
  -cdrom /var/tmp/skyarch-iso/out/skyarch-*-x86_64.iso
```

At the boot menu press `e` and add `systemd.debug_shell`: a root shell on tty9, for looking and for the steps that need
one (`sendkey ctrl-alt-f9` at QEMU's prompt, back with `ctrl-alt-f1`). Only for the test: the medium has none otherwise.
**The keys** are held from QEMU's prompt with `sendkey meta_l-y 2500`, or by hand with the window in full screen.

### The steps

| # | Do | It should show |
|---|---|---|
| 1 | Open the disk page | `whole.img` with "Photos (ext4)", not as empty; the btrfs disks; `target` empty |
| 2 | Go to the review, type the name, start; press nothing | "Hold Super + Y" with disk, model and size. After 30 s the review again, with "nothing was touched"; the passwords are empty |
| 3 | Start; `sendkey meta_l-y 1000` | the ring starts and falls back; still waiting |
| 4 | Still waiting: let the agent press Super+Y | nothing: it isn't a real key |
| 5 | Still waiting: `device_add usb-kbd,id=late`, then `sendkey meta_l-y 2500` | the new keyboard counts: it goes on. (Watch that a waiting approval isn't answered too) |
| 6 | **Cancel** at once, while it is checking; with the clock set already that is over in a moment, so also once during the wait for the keys | back at the review, without a failure; `lsblk` on tty9 shows `target` untouched |
| 7 | **A disk pulled between the check and the wipe.** On tty9: `mv /usr/bin/wipefs /usr/bin/wipefs.real`, and a new `/usr/bin/wipefs` (`chmod +x`) with `#!/bin/sh`, `sleep 60`, `exec wipefs.real "$@"`. Start, hold the keys. When `pgrep wipefs` finds it: `device_del target-disk`, then `device_add scsi-hd,id=other-disk,drive=other,serial=OTHER` | `lsblk -o NAME,SERIAL` shows OTHER under **another name** than TARGET had. After the minute the install fails ("can't be written to"). OTHER has no partitions |
| 8 | Put `wipefs` back, `device_del other-disk`, `device_add scsi-hd,id=target-disk,drive=target,serial=TARGET`; choose it again | it may have its old name again, but asks to be chosen anew: the old choice is "another disk now" |
| 9 | **A failure.** Start on `target`, encrypted, hold the keys. At "Installing the desktop": `set_link net off` | once a minute "Nothing new from archinstall for … minutes" if it says nothing; then the failure in plain words, with `archinstall`'s lines under *Details*. On tty9: `lsblk` shows no open encryption, `findmnt -R /mnt` nothing |
| 10 | `set_link net on`, **Try again** | the review, passwords and name empty; the disk can be chosen; the install runs to the end |
| 11 | On tty9 before restarting: `lsblk`, `findmnt -R /mnt`, `ls /run/skyarch-install`, `journalctl -u skyarch-installd` | the disk closed, no `disk` file, no password in the journal; `archinstall` listed the target only |
| 12 | Restart without the CD | the boot menu says skyarch; the passphrase, then the login with the chosen password and keyboard layout; Wi-Fi and network as on the medium |
| 13 | Quit QEMU, `sha256sum -c before` | **every line OK**: no other disk was written to. `other.qcow2` was attached in step 7, so this is its proof too |
| 14 | Once more with a new `target.qcow2`, encrypted, and with a LUKS or LVM volume open on another disk; in the middle of "Installing the base", on tty9: `systemctl kill -s KILL skyarch-installd` | the window says that the service is gone; `lsblk` shows `target` closed **and the other volume still open**; `target` can be chosen and installed on again |
| 15 | The same with `systemctl stop skyarch-installd`, while `archinstall` runs its container ("Settings": `machinectl` lists `archinstall`) | the same, and `machinectl` is empty. Once with SIGKILL at that moment too: the container isn't in the service's group, so only machined can end it |

In steps 9 and 14, first mount something of your own at `/mnt` on tty9 (`mount -t tmpfs mine /mnt`): **it is still there
afterwards**. And after every failure: `systemd-cgls -u skyarch-installd.service` shows `skyarch-installd` alone, or nothing.

**Who can start it:**

| # | Do | It should show |
|---|---|---|
| 16 | Close the window. On tty9, `runuser -u live` a program that calls `Start` with valid answers (a pipe is needed, so not `busctl`; the test in `bus.rs` shows how) | the window opens by itself at "Hold Super + Y", with that disk, user and computer name, and says that it didn't ask for this; without the keys nothing happens |
| 17 | The same while an approval card of the agent is up, and Super+Y is already held for the card | the card goes away unanswered; the hold **doesn't** start the install; keys let go and held again do |
| 18 | The keyboard layout German, then with two layouts (German and English) | the key labelled Y counts (`sendkey meta_l-z` presses it in QEMU, which names keys as on a US keyboard); with two, the Y of either |
| 19 | `hyprctl plugin load` with any plugin, as `live`; then `hyprctl eval 'hl.config({ ecosystem = { enforce_permissions = false } })'` and the same again | refused at first. After the `eval` it is **expected to load**: a known limit (onboarding.md), read in the source and not tried. If it is refused, the docs can say so |

**Which disk:**

| # | Do | It should show |
|---|---|---|
| 20 | Take another disk out and put it back while `archinstall` starts (`device_del`, `device_add`, a few times) | the install goes on or fails with a message; the checksums stay. A known limit: a disk that appears within that second isn't covered |
| 21 | A `target` that was used before: with LUKS on a partition, with LVM, with btrfs, each | each is shown for what it is, and installed on without asking or failing |
| 22 | `target` as an NVMe disk (`-device nvme,drive=target,serial=TARGET`), steps 9, 10 and 12 | the same as with SCSI |
| 23 | On tty9, `skyarch-installd --release` without an install, with `RUNTIME_DIRECTORY` set to an empty folder | nothing, exit 0 |
| 24 | On an installed system, `sudo skyarch-installd` and `--release` (copy the program there) | both refuse: it isn't the medium |

**What stays behind:** choose passwords found nowhere else, and after steps 9 and 10 search for both, on the medium
(`grep -rF <password> /var/log /run`) and in the new system (`/var/log/archinstall` and all of `/etc`): nothing.

**The covering itself**, with real mounts: copy the test program that `cargo test -p skyarch-install --no-run` names into the VM
and run it there with `covered_nodes_open_for_nobody_inside_and_everybody_outside --nocapture`. It passes, and doesn't say "skipped".

Step 5 also has to work with a Bluetooth keyboard on a real computer, which QEMU can't show.
