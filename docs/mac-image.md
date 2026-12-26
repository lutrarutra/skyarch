# The Mac image

A whole skyarch for Macs with Apple Silicon (M1, M2), as the one zip that Asahi's installer puts beside macOS. It is made from what
is published at `r2.skyarch.ai`, with Arch Linux ARM and [asahi-alarm](https://asahi-alarm.org), and has what
[`dev/mac/setup.sh`](../dev/mac/setup.sh) ends with, without what is for developing.

State, 2026-12-27: GitHub makes and checks the image, and it has started in a virtual computer there. **None has been installed on a Mac yet**:
[What was tried](#what-was-tried).

| File | What it does |
|---|---|
| `.github/workflows/mac-image.yml` | all of the below, by hand. No secrets, publishes nothing |
| `dev/release/mac-image.sh` | makes the zip, in a container |
| `dev/release/check-mac-image.sh` | looks whether the finished zip is what it has to be |
| `dev/release/try-mac-image.sh` | starts the zip in a virtual computer. `mac-trial.sh` is what looks around in there |

## Making it

*Actions*, *Mac image*, *Run workflow*. If there is an image of the same skyarch already, give a number, such as 2: published content
never changes under one name. The run keeps `skyarch-mac-image` for five days, with

- `skyarch-mac-0.0.1-r1506.zip` (or `…-r1506-2.zip`), some 1.5 GB, and
- `skyarch-mac-0.0.1-r1506.json`: version, size and sum of the zip, the size of `root.img` and the EFI partition's volume id, which the installer's list needs.

When it fails, the last lines with `error` say in which step and why. The usual ones: a mirror of Arch Linux ARM that doesn't answer (run it
again), a new packager at asahi-alarm (`ASAHI_KEYS` in `mac-image.sh`), or a library that is newer than the one our Hyprland was built with (make a
release first, [release.md](release.md)).

## What is in the zip

```
root.img                    the root file system: ext4, no larger than it has to be
esp/EFI/BOOT/BOOTAA64.EFI   GRUB
esp/m1n1/boot.bin           m1n1's second stage, the device trees of all Macs, U-Boot
skyarch.icns                the logo in Apple's start menu, if branding/ has it
```

The installer makes an EFI partition of 500 MB with the volume id `5C7A-2C01`, copies `esp/` and the firmware of the Mac's own macOS to it (`vendorfw/`,
for Wi-Fi, Bluetooth and the trackpad; none of it is in the image), and writes `root.img` to the other partition.

**How the Mac gets from one to the next.** The installer's m1n1 knows its EFI partition by the partition's own UUID, and says it to U-Boot
and Linux. U-Boot starts GRUB from that same partition. GRUB looks for the root file system by its UUID, and gives it to
the kernel. The initramfs takes the firmware from the partition m1n1 named. Nothing goes by a label, and our two UUIDs aren't
asahi-alarm's, so both can be on one Mac.

## The first start

1. The root file system grows to its partition (`x-systemd.growfs` in `/etc/fstab`).
2. systemd makes the machine id.
3. Asahi's `first-boot` gives both file systems new UUIDs, writes them into `/etc/fstab` and has GRUB's files made anew. If the Mac is switched off
   between the first and the last of that, a few seconds, GRUB finds the disk by the file `/etc/skyarch/first-start`.
   `/boot/efi` has to stay mounted meanwhile. That is why its line in the image's `/etc/fstab` ends in 0, no check: with a check, systemd's mount depends on
   the check, and the check on the partition's old UUID, so changing the UUID unmounted it. `first-boot` writes a 2 there, for all later starts.
4. `skyarch-pacman-keys.service`: pacman's own key, and trust in Arch Linux ARM's, asahi-alarm's and skyarch's. Again at the next start if it was cut off.
5. `skyarch-swapfile.service`: a swap file of 8 GB, if 33 GB are free. Not in the image, as `root.img` would be 8 GB larger, to write as well. Again at the
   next start if it was cut off; the account doesn't wait for it. To take it out: [mac.md](mac.md).
6. `skyarch-first-start.service`: [the window](first-start.md) for language, Wi-Fi, time zone and account. It goes by the empty file
   `/etc/skyarch/first-start`.

The image has no user, root is locked, SSH is off, and systemd's own questions on a text console are too.

## Checking it

The workflow does it after making it. It reads the finished zip and says all that is wrong: what the installer would stumble over; users, passwords, keys,
networks, a machine id; caches, logs and files of the build; asahi-alarm's UUIDs anywhere; and that every package's signature was checked. It
fetches skyarch's packages again, checks them with the key in this repository and nothing else, and compares them with what is
in the image. The log also lists the files that belong to no package, and the largest packages. Look through those now and then.

## Starting it

In QEMU, as yourself. The zip is unpacked into a disk of its own, which is deleted at the end.

```sh
dev/release/try-mac-image.sh skyarch-mac-0.0.1-r1506.zip            # 5 to 15 minutes with KVM (a guess); photos and logs in target/mac-trial
dev/release/try-mac-image.sh --keep skyarch-mac-0.0.1-r1506.zip     # and leaves it running, then:
dev/release/try-mac-image.sh photo target/mac-trial now             # target/mac-trial/now.png
dev/release/try-mac-image.sh type target/mac-trial "ada"
dev/release/try-mac-image.sh key target/mac-trial tab ret
dev/release/try-mac-image.sh off target/mac-trial
```

It needs, on a Mac with skyarch (Arch Linux ARM has no UEFI for QEMU, so that one is Arch's; pacman checks its signature):

```sh
sudo pacman -S --needed qemu-system-aarch64 qemu-hw-display-virtio-gpu dosfstools mtools unzip dtc
sudo pacman -U https://geo.mirror.pkgbuild.com/extra/os/x86_64/edk2-aarch64-202611-1-any.pkg.tar.zst
```

It looks at the first start, restarts, and looks at the second, which is the first with the new UUIDs: no failed units, the UUIDs, the size of the
file system, swap, machine id, pacman's keys, that updates can be looked up, and that Hyprland has the first-start window on the screen. It takes photos of
both; **look at them**, as it can't tell whether a picture is right.

**The image's own kernel starts there.** Asahi's has pages of 16 KB, no ACPI, no driver for PCI of a virtual computer and
none for its serial port, but it has virtio. So QEMU describes the computer with a device tree, and all devices are virtio-mmio. The one
module that is needed to find the disk, `virtio_mmio`, is in the image's first initramfs. The next kernel update makes one without.
Into the device tree the trial writes what m1n1 writes on a Mac: which partition is the EFI partition (`asahi,efi-system-partition`).
To the copy, the trial adds its own script and unit and, for the first start, the kernel's messages on a console. All else is as in the zip.

**On GitHub** its ARM computers have no KVM, so all is computed there, and slow. The window has ten seconds to its first picture before the questions
come as text. That was too short there, so without KVM the trial changes the copy's `/usr/lib/skyarch/login` to give it 1000 seconds. If it still
draws nothing, the trial accepts the text, says so, and shows Hyprland's and the window's logs.

**Only trying again:** *Run workflow* with the number of an earlier run in *run* starts that run's image with this commit's trial, and makes none.

**What such a trial can't show:** anything of a Mac. Asahi's installer, m1n1 and U-Boot, the firmware from macOS, the disk's sectors of 4096 bytes,
the GPU's driver (here the processor draws), the screen with its notch, keyboard, trackpad, Wi-Fi, Bluetooth, sound, sleep, battery, and a second system beside
it. That takes a real installation.

## What was tried

On an M1 Pro, 2026-12-26, without root, QEMU or containers:

- `mac-image.sh`, all but the step `tools`, in a user namespace, with the published r1506: 618 packages, 3.9 GB. Its check of the system in full:
  all as it has to be, but for the missing window, which that release doesn't have. In what was built: pacman's keys as at the first start, `pacman -Sy`, and a package of
  ours fetched with its signature.
- Packing, once with some 1 GB of fonts and programs taken out, and the check of the zip with a much smaller system. So the size of the zip above is an estimate.
- `try-mac-image.sh` with a stand-in for QEMU: the disk it makes, the files it adds, photos, typing, and that it fails when the trial says so.
- The workflow with actionlint. Not with shellcheck.

On GitHub:

- r1506, 2026-12-26: made, checked, and both starts were as they have to be. By luck: the service for the swap file had systemd read `/etc/fstab` again just
  after `first-boot` had written it, so the mount no longer depended on the old UUID. (From the order on the console and systemd's source; that run's
  journal wasn't kept.)
- r1531, 2026-12-26: made and checked. That service no longer did so, `/boot/efi` was unmounted at the first start, and `first-boot` failed.
  In both runs the window drew nothing in its ten seconds.

**Not yet run:** an image with the 0 in `/etc/fstab`, the device tree with the EFI partition, and the longer time for the window.
