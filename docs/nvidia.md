# NVIDIA cards

On a PC with an NVIDIA card that Arch has a driver for, skyarch offers it: in the installer, on the page before the install (a switch,
off at first, so that the first start is one we have tried), and in *Set up skyarch*, on a page of its own, where the driver isn't there. Elsewhere nobody sees anything of it, and
never on a Mac.

**It hasn't been tried with a real card.** What is known comes from the sources below, and from tests with made-up computers. Who has a card can
help: [the list](#for-who-has-a-card).

## If the screen stays black

1. Hold the power button until the computer is off, and turn it on again.
2. Hold the space bar until the boot menu comes, and choose the line that ends in **"without NVIDIA's driver"**. The desktop comes up with the free driver,
   nouveau.
3. To stay without it, type `sudo pacman -Rc nvidia-utils` in a terminal. It takes the driver and skyarch's part of it away, and shows what
   goes before it does. Then restart as always.

The line is there with systemd-boot, which the installer puts on a PC. With another boot loader (GRUB): press E in its menu, add `module_blacklist=nvidia`
to the end of the line that starts with `linux`, and start with that (Ctrl+X or F10).

If the start goes well but the login screen can't draw, the [text login](login.md#when-it-fails) comes after 10 seconds.

## Which cards

| Card | Driver |
| --- | --- |
| Turing and later: GeForce GTX 16, RTX 20, 30, 40, 50, and what comes after | NVIDIA's, `nvidia-open` |
| Older: GeForce GTX 10, 900 and before | nouveau, which is part of the system. Arch has no driver of NVIDIA's for them any more, only the AUR, and skyarch installs nothing from there by itself |

- **How a card is told:** by its number on the PCI bus. From `1E00` on it is Turing or later. In appendix A of NVIDIA's README for 620.85.02 all 299
  numbers of cards it is for are from `1E02` on, and all 879 of older cards end at `1DF6`. There is no list to keep. The modules can't be asked: they say they take
  every NVIDIA card.
- **A card handed to a virtual machine** (`vfio-pci`) doesn't count, and who installed a driver themselves isn't asked.
- **The kernel** has to be Arch's `linux` or `linux-lts`, which have the driver ready made. For others the page says that it isn't offered.
- **Laptops with two chips** keep starting on the one that the firmware starts with, mostly Intel's or AMD's: skyarch sets nothing for Hyprland. Its wiki advises the
  same for laptops.

## What is installed

`nvidia-open` (or `nvidia-open-lts`, or both, by the kernels that are there) and `nvidia-utils` from Arch, about 360 MB to download, and `skyarch-nvidia`,
which is ours and small (`packaging/arch/skyarch-nvidia`, `config/nvidia`):

| File | What it does |
| --- | --- |
| `/usr/lib/skyarch/nvidia-start`, `skyarch-nvidia.service` | Before the login screen: loads NVIDIA's driver, and nouveau for a card it doesn't take. `nvidia-utils` keeps nouveau from loading by itself, so without this a card that a newer driver drops would have none |
| `/usr/lib/skyarch/nvidia-way-back` | Puts the line "without NVIDIA's driver" into systemd-boot's menu: a copy of each entry with `module_blacklist=nvidia`, and in text. It comes last and is never started by itself. Taken out again with the package |

**Nothing else is set,** as neither Arch nor Hyprland asks for it today: no variables for Hyprland, no option for the modules (`modeset` is on by itself), nothing
in the initramfs. Arch's wiki has loading it from the initramfs as an option, and says that it breaks hibernation.

- **Driver and kernel match:** the installer takes both from Arch's mirrors on the same day, and `skyarch-pkgd` always installs together with a full
  update.
- **`vulkan-nouveau`** comes with `skyarch-desktop` on every PC (3 MB). Without it nouveau draws without the card on Turing and later: on the live
  medium, and on the way back.
- **No start-up picture** on a PC installed with the driver: the start is in text. `archinstall` 4.5 warns that Plymouth can leave the
  screen black with it. To have the picture, add `splash` to the `options` line in `/boot/loader/entries/*.conf`.
- **The login screen counts its failures apart** when started without the driver, so the way back leads to the usual login.
- **It is removed in a terminal only:** `skyarch-pkgd` takes no graphics driver away.
- **The licence:** the kernel's part is free software (MIT and GPL 2). `nvidia-utils` has a licence of NVIDIA's, whose 1.d allows passing it on unchanged with a
  free kernel, together with its text. skyarch passes nothing of it on: it comes from Arch's mirrors, also while installing, which needs a network anyway.

Settings, *About*, leads back to the page on a computer with such a card.

## In the code

| Where | What |
| --- | --- |
| `crates/skyarch-nvidia` | Which card there is and how it stands, read from `/sys` and `/usr/lib/modules`. The tests have made-up computers |
| `crates/skyarch-install/src/nvidia.rs` | The packages for the new system, and the boot menu after it |
| `crates/skyarchd/src/nvidia.rs`, `bus/graphics.rs` | `ai.skyarch.Graphics1` on the session bus: `Driver`, `InstallDriver`, `StopDriver`, `DriverChanged`. The agent can't call the two that do something |
| `crates/skyarch-shell/src/onboarding/graphics.rs` | The page: `skyarch-shell --setup=graphics` |

The page comes once by itself for who has finished the setup already, when there is a card for the driver.

## For who has a card

In this order. A phone or a second computer to read this on helps. After each step write down what you saw, and for a failure
`journalctl -b | grep -iE "nvidia|nouveau|skyarch-login"` (`-b -1` for the start before).

1. **The live medium starts** and shows the desktop. That is nouveau. Which card: `lspci -nn | grep -i nvidia`.
2. **The installer's last page before the install** has *NVIDIA's driver*, switched off. Switch it on. With a card before Turing it has a sentence and no switch. Then install.
3. **The first start:** text, then the login screen, then the desktop. With an encrypted disk: does it ask for the passphrase where you can see it?
4. **The driver is used:** `nvidia-smi` shows the card, `cat /sys/module/nvidia_drm/parameters/modeset` says `Y`, and *Set up skyarch* has no page *Graphics*.
5. **The way back:** restart, hold the space bar, choose the line "without NVIDIA's driver". The usual login screen and the desktop come up, and
   `lspci -k` says `Kernel driver in use: nouveau`. Restart as always: `nvidia` again.
6. **Every day:** windows and films without flicker, a second screen, the text console (Ctrl+Alt+F3 and back), sleep and wake.
7. **A laptop with two chips:** the desktop runs on the other one (`hyprctl systeminfo`), a screen at the socket of the NVIDIA card works, and the
   battery lasts as before.
8. **The page in the setup:** `sudo pacman -Rc nvidia-utils`, restart: the desktop is there with nouveau, and the boot menu has no line "without" any more. Then
   `skyarch-shell --setup=graphics`: install, restart from the page, and step 4 again.
9. **An update** with a new kernel or driver: `sudo pacman -Syu`, restart, step 4, and step 5 once more.

## Sources

Read on 2026-12-26.

- [Arch's wiki, NVIDIA](https://wiki.archlinux.org/title/NVIDIA) (changed 2026-12-26): which driver for which card, `modeset` on by itself, nouveau kept from loading by
  `nvidia-utils`, loading it early. [Nouveau](https://wiki.archlinux.org/title/Nouveau) (changed 2026-12-26): newer cards need `vulkan-nouveau`.
- Arch's packages: `nvidia-open` 620.85.02-8 for `linux` 7.3.11, `nvidia-open-lts`, `nvidia-utils` 620.85.02-1, `vulkan-nouveau` 26.3.3.
- [Hyprland's wiki, Nvidia](https://wiki.hypr.land/Nvidia/) (changed 2026-12-19): the official driver with the open modules if the card is new enough, by the
  distribution's own instructions. Its page on several GPUs (same date): set a card only if the wrong one is taken.
- [Mesa, NVK](https://docs.mesa3d.org/drivers/nvk.html): since 25.1 OpenGL goes through NVK and Zink on Turing and later, and nouveau's own OpenGL isn't supported there
  any more. So these cards work without NVIDIA's driver, but slower.
- NVIDIA's README, appendix A, and `LICENSE` of 620.85.02; the README of
  [open-gpu-kernel-modules](https://github.com/NVIDIA/open-gpu-kernel-modules): "any Turing or later GPU".
