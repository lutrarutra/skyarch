# Installing skyarch

For everybody who gets it from [skyarch.ai/install](https://skyarch.ai/install): [on a Mac](#on-a-mac), beside macOS, and [on a PC](#on-a-pc), from
a USB stick. How to [remove it from a Mac](#remove-it-from-a-mac) is here too.

skyarch is a development version. Please read the [known risks](../SECURITY.md#known-risks) first.

**What has been tried, 27 December 2026:** both installers only in virtual computers, neither on a real Mac or PC yet. On the Mac side the virtual
computer started the finished system; the steps in macOS below haven't been gone through on a Mac. You would be among the first, so take the
backup seriously.

## On a Mac

### Before you start

- **The Mac:** an M1 or M2, also Pro, Max or Ultra. skyarch itself runs on one MacBook Pro with M1 Pro, where it was set up by hand. No other Mac has been
  tried. Not Intel, and not M3 or newer.
- **macOS 13.5 or newer.** It stays, with all your files. You choose at the start which one runs.
- **Make a backup** with Time Machine, and look that it is there. The disk is divided anew. If that goes wrong, everything on the Mac can be lost.
- **Free space:** 100 GB is good: 60 for skyarch, and 40 that stay free for macOS and its updates. The command says if it is too little.
- **Another Mac within reach**, yours or a friend's. If the start of the Mac is ever damaged, only another computer can
  [restore it](https://support.apple.com/en-us/108900). That is rare.
- **The skyarch side isn't encrypted.** Whoever has the Mac can read what is there. macOS keeps its own encryption.
- Plug in the charger, have your Wi-Fi password at hand, and open this page on your phone: the Mac restarts on the way.

### 1. The command

Open *Terminal* in macOS (Command+Space, type "Terminal"). Paste the command from [skyarch.ai/install](https://skyarch.ai/install). It looks like this:

```sh
curl -fO https://r2.skyarch.ai/downloads/mac/install.sh && sh install.sh
```

It looks whether the Mac fits, and says what it is going to do. Then type `yes`. It downloads skyarch, some GB, and checks that it arrived whole. If the
download breaks off, start the same command again: it goes on from there. Up to here nothing on your Mac has changed.

### 2. What it asks

Then the installer of [Asahi Linux](https://asahilinux.org) starts, which can put another system beside macOS. (skyarch uses it, but isn't made by them. Please don't ask them for
help with skyarch.)

| It asks | You |
|---|---|
| `Password:` | your macOS password. Nothing shows while you type |
| Press enter to continue | Enter |
| Choose what to do | `r`, to make room. If it offers `f` and there is enough free space already, take that |
| Enter the new size for your existing partition | the size that **macOS keeps**, not the one for skyarch. On a Mac with 500 GB, `400GB` gives skyarch 100 |
| Continue? | `y`. The Mac may seem to hang for some minutes. Wait |
| Choose what to do, again | `f`, to install into the free space |
| Choose an OS to install | `1`, skyarch |
| New OS size | Enter, for all of the free space |
| OS name | Enter |
| Password for your account | your macOS password again |

It also fetches some files for the start from Apple. No report about you or the Mac is sent to anybody.

### 3. The restart

At the end it asks you to press Enter, and the Mac shuts down. **Do this part exactly so:**

1. Wait 25 seconds after the screen has gone dark.
2. Press the power button and **keep holding it**, until "Loading startup options" shows.
3. Choose **skyarch**, and *Continue*. If it asks for a volume to recover, choose Macintosh HD.
4. A window with text opens. Press Enter, and give the name and password of your macOS account when it asks, twice.
5. Press Enter. The Mac starts skyarch, which asks for language, keyboard, Wi-Fi, and your name and password.

From then on the Mac starts skyarch. **For macOS**, hold the power button at the start and choose Macintosh HD. To make macOS the usual one again: *System
Settings*, *General*, *Startup Disk*.

### If it stops on the way

- **Before step 3:** start the command again. It shows what is on the disk before it does anything.
- **The restart didn't work**, or the Mac says that macOS has to be installed again: turn it off, and do step 3 again, holding the button the
  whole time. If that doesn't help, start macOS, open Terminal and run the command below. Choose `p`, "Repair an incomplete installation".

  ```sh
  curl -fO https://r2.skyarch.ai/downloads/mac/install.sh && sh install.sh repair
  ```

- **skyarch isn't in the start menu after an update to macOS 27:** the same command, and `7`.
- **"Not enough available space to resize"**, though macOS says there is: Time Machine keeps old copies on the disk. The installer says how to
  delete them.

## Remove it from a Mac

macOS gets its space back, and your files there stay. **Everything on the skyarch side is deleted.** Save what you want to keep first, and make a backup of macOS.

**Don't use the window of Disk Utility.** Only delete the three parts named here. Never delete "Apple_APFS_ISC" or "Apple_APFS_Recovery": without them
the Mac may not start, and only another computer can restore it. Stop and ask if something looks different from what is written here.

1. Start macOS. In *System Settings*, *General*, *Startup Disk*, choose Macintosh HD.
2. In Terminal, let the installer show the disk, then leave it with `q`:

   ```sh
   curl -fO https://r2.skyarch.ai/downloads/mac/install.sh && sh install.sh repair
   ```

   ```text
   1: APFS [Macintosh HD] (380.00 GB, 6 volumes)
     OS: [B*] [Macintosh HD] macOS v15.7 [disk3s1, …]
   2: APFS [skyarch] (2.50 GB, 4 volumes)
     OS: [  ] [skyarch] … [disk4s2, …]
   3: EFI (524.29 MB)
   4: Linux Filesystem (109.57 GB)
   ```

   Note the number after `disk` in the line with **[skyarch]**. Here it is 4. Yours may be another.
3. Delete that part, with your number instead of `N`. It has to be the one of 2.5 GB:

   ```sh
   diskutil apfs deleteContainer diskN
   ```

4. Look at the disk again:

   ```sh
   diskutil list internal
   ```

   Under `disk0` there is an "EFI" of 524.3 MB, and a "Linux Filesystem". Note their names at the end of the line, such as `disk0s5` and `disk0s6`. If there
   are more than one of each, you have another Linux on this Mac: those of skyarch follow right after the free space of 2.5 GB.
5. Delete these two, each with its name:

   ```sh
   diskutil eraseVolume free free disk0sN
   ```

6. Give macOS the space back. In the list, the part with Macintosh HD in it is marked "synthesized". Its number goes here:

   ```sh
   diskutil apfs resizeContainer diskN 0
   ```

This follows [Asahi's guide](https://asahilinux.org/docs/sw/deleting-an-install/). If the last step says that verifying failed, [their notes](https://asahilinux.org/docs/sw/partitioning-cheatsheet/)
say how to repair it.

## On a PC

### Before you start

- **The PC:** a 64-bit Intel or AMD processor and UEFI, as nearly all since 2012 have. **Secure Boot has to be off,** also afterwards.
- **Room for skyarch,** 26 GB at least. More is better, for your apps and files. You choose one of three:

  | | What happens to the rest |
  |---|---|
  | The whole drive | everything on it is erased, Windows too |
  | The free space on a drive | nothing is erased. You make the room before, [as below](#beside-windows-or-another-linux) |
  | One partition | that one is erased, the others stay. Windows' own can't be chosen |

- **Tried only in virtual PCs,** all three ways. Beside a Linux, and beside a drive laid out as Windows does it, but **never beside a real Windows**.
- **Make a backup** on another drive, also if something is to stay. Unplug drives that hold what is important to you.
- **If the PC has Windows with BitLocker** (device encryption): save its [recovery key](https://support.microsoft.com/windows/find-your-bitlocker-recovery-key-6b71ad27-0b89-ea08-f143-056f5ab347d6)
  first. Windows may ask for it when Secure Boot is turned off.
- **Graphics:** Intel and AMD work without doing anything. For [NVIDIA](#nvidia-cards) see below.
- **A USB stick** of 8 GB or more. It is erased.
- **Internet:** the installer downloads the newest packages.

### Beside Windows or another Linux

skyarch never makes another system's partitions smaller. You do that first:

- **In Windows:** right-click Start, *Disk Management*, right-click C:, *Shrink Volume*. Enter 24576 MB or more, and leave the new space empty. Then
  choose *Restart*, not *Shut down*, which can leave Windows' files half open.
- **In a Linux:** with its own partition program, such as GParted.

The drive needs the newer kind of partition list (GPT). If something doesn't fit, the installer says why and changes nothing.

### 1. Make the USB stick

Download `skyarch-pc-VERSION.iso` from [skyarch.ai/install](https://skyarch.ai/install). To see that it arrived whole, compare its checksum with the one there. All of these **erase the
stick**, so look twice that it is the right one.

**On Windows**, with [Rufus](https://rufus.ie):

1. Checksum, in PowerShell in the folder of the download: `Get-FileHash skyarch-pc-VERSION.iso`
2. In Rufus choose the stick under *Device*, and the ISO with *Select*. Press *Start*.
3. If it asks how to write it, take **"Write in DD Image mode"**.

Windows may say afterwards that the stick has to be formatted. Don't: it is right as it is.

**On a Mac**, in Terminal:

```sh
shasum -a 256 skyarch-pc-VERSION.iso
diskutil list external physical              # which one is the stick? Look at the size
diskutil unmountDisk /dev/diskN              # its number instead of N
sudo dd if=skyarch-pc-VERSION.iso of=/dev/rdiskN bs=4m
diskutil eject /dev/diskN
```

`dd` says nothing until it has ended; Ctrl+T shows how far it is. "The disk you attached was not readable" is all right: press *Eject*.

**On Linux:**

```sh
sha256sum skyarch-pc-VERSION.iso
lsblk -o NAME,SIZE,MODEL,TRAN                # which one is the stick? "usb", and the size
sudo umount /dev/sdX?*                       # its name instead of sdX. "not mounted" is all right
sudo dd if=skyarch-pc-VERSION.iso of=/dev/sdX bs=4M oflag=direct conv=fsync status=progress
```

Who would rather have a window, on any of them: [balenaEtcher](https://etcher.balena.io).

### 2. Start from it

1. Leave the stick in, and restart. Press the key for the start menu again and again right after turning it on: often F12, F11, F9, F8 or Esc.
2. If the stick isn't there or doesn't start, open the PC's own settings (often F2 or Del), and turn **Secure Boot** off.
3. Choose the stick. The desktop starts, and the installer opens in a window. You can close it and try skyarch first; nothing is kept then.

### 3. Install

1. It asks for language and keyboard, Wi-Fi, where on which drive, your name and password, and the time zone. It can encrypt what it makes; on a
   laptop that is on at first.
2. The last page says what will be erased and what stays. Read it. To erase a drive or a partition, type its name.
3. Hold **Super + Y** for two seconds (Super is the Windows key). Until then nothing is changed.
4. It installs by itself. At the end restart, and take the stick out when the screen goes dark.

**With another system on the drive,** a menu at the start lets you choose. If the other one starts without asking, as may happen after a large Windows
update, choose skyarch in the PC's own start menu (often F12, F11 or Esc).

skyarch makes two partitions of its own there. To take it away again, delete those two: [more on that](installing.md#next-to-another-system).

### NVIDIA cards

**Not tried with a real card yet.**

- **GeForce GTX 16, RTX 20 and newer:** the last page before the install has a switch for NVIDIA's driver. It is off at first: skyarch then starts with the
  free driver, which is slower, and offers NVIDIA's again after the first start.
- **GTX 10 and older:** they stay with the free driver. Arch has none of NVIDIA's for them any more.
- **The screen stays black with NVIDIA's driver?** Turn the PC off and on, hold the space bar until a menu comes, and choose the line that ends in
  "without NVIDIA's driver". [More](nvidia.md#if-the-screen-stays-black)

### The signature

The checksum shows that the file arrived whole. That it is skyarch's shows `skyarch-pc-VERSION.iso.sig`, at the same address as the ISO. With
[skyarch's key](../packaging/arch/skyarch-keyring/skyarch.gpg):

```sh
gpg --no-default-keyring --keyring ./skyarch.gpg --verify skyarch-pc-VERSION.iso.sig skyarch-pc-VERSION.iso
```

It has to say "Good signature".
