# skyarch on your own MacBook

**To only use skyarch, take [download.md](download.md)**: one command, and nothing to build. This page is for
developing and testing on the Mac itself, beside macOS. Written for the 16-inch MacBook Pro of 2021 (M1 Pro
or M1 Max); the 14-inch is the same, and what differs on the 13-inch with M1 is at the end. Written on
2026-12-23, and since then gone through **on one Mac**, a 16-inch with M1 Pro: [reports/first-mac.md](reports/first-mac.md). What was a guess
before that is in [reports/apple-silicon.md](reports/apple-silicon.md).

You need about **half an hour at the Mac**, then it works alone for an hour or so (a guess), then ten minutes more.

## Know before you start

- **The disk is not encrypted** on the Linux side. Whoever has the Mac can read what is there. macOS keeps its own
  encryption. Don't put anything there that must not be read.
- **What doesn't work:** Touch ID, displays over USB-C or Thunderbolt (the HDMI port works), apps that exist only for
  PCs (Spotify, Slack, Steam), Antigravity.
- **What is known to go wrong** is under [When something is wrong](#when-something-is-wrong), mostly after sleep.
- macOS stays, and stays the way back: hold the power button at the start and choose it.

## 1. Before, in macOS

1. **Back up** with Time Machine, and look that the backup is there.
2. **Update macOS**, at least to 13.5. Newer is fine: the installer brings the firmware Linux needs itself.
3. **Free space:** 60 GB for Linux, and about 40 GB more that must stay free for macOS and its updates.
4. **Have another Mac within reach**, yours or a friend's. If the start of the Mac is ever damaged, only another
   computer can [restore it](https://support.apple.com/en-us/108900). It is rare. Without one, wait.
5. Plug in the charger. Have your Wi-Fi password and this page on your phone.

## 2. Install, in macOS

This is [asahi-alarm](https://asahi-alarm.org)'s installer. There is no checksum or signature for it, nor for what
it downloads: you trust them and HTTPS. Read it first. At the end it asks whether it may
report the installation to Asahi (model and sizes, no name); that is up to you. In Terminal:

```sh
curl -o asahi.sh https://asahi-alarm.org/installer-bootstrap.sh
less asahi.sh
sh asahi.sh
```

It asks; you answer:

1. **r**, to make macOS smaller. Give the size macOS shall *keep*, so that 60 GB or more become free.
2. **f**, to install into the free space.
3. **Asahi Alarm Minimal**, the first in the list.
4. A name, such as `skyarch`, and all of the free space.

It should say **"Using macOS 13.5 for OS firmware"**. The HDMI port and the microphones need that one. Say no to expert mode.

At the end it tells you to shut down and **hold the power button** until "Loading startup options" shows, then to
choose the new system and type your macOS password. Do that part to the letter: there is no second attempt
without going through macOS again.

## 3. First start

A black screen with text. Log in as `root`, password `root`. The keyboard is a US one; for another one type
`loadkeys de` (or `fr`, `es`, `uk` …) first, else your password will be another than you think.

`YOU` is the name you want for yourself, in small letters.

```sh
userdel -r alarm                 # an account that everybody knows the password of
passwd                           # a new password for root
nmtui                            # Wi-Fi: "Activate a connection"
rm -r /etc/pacman.d/gnupg        # the image's key for trusting packages is the same for everybody,
pacman-key --init                # so make your own
pacman-key --populate
pacman -Syu --needed sudo git
useradd -m -G wheel YOU
passwd YOU
echo '%wheel ALL=(ALL:ALL) ALL' > /etc/sudoers.d/wheel
exit
```

Log in as yourself.

```sh
git clone https://github.com/lutrarutra/skyarch.git ~/dev/skyarch
~/dev/skyarch/dev/mac/setup.sh
```

The script, [`dev/mac/setup.sh`](../dev/mac/setup.sh), is there to be read first (`less`). It checks the Mac, then:

| | How long (guesses) | You |
|---|---|---|
| updates, installs 124 packages and what they need | 5 to 20 min: 1 GB to download | your password, and yes |
| makes a swap file of 8 GB on Linux's own disk, `/swapfile`, if there is no swap | seconds | your password |
| builds Hyprland and skyarch | 30 to 60 min | nothing. Lid open |
| installs what it built | a minute | your password, and yes. It beeps |

The swap file keeps programs from being ended when the memory is full: the Mac gets slower instead. To take it out
again: `sudo systemctl disable --now swapfile.swap && sudo rm /swapfile /etc/systemd/system/swapfile.swap`.

It says what it does as root before it does it. If it stops, it says why; run it again, and what is done isn't done twice.

```sh
sudo timedatectl set-timezone Europe/Helsinki     # yours
sudo localectl set-x11-keymap de                  # yours, if not US
sudo reboot
```

Log in on the login screen, and the first-login windows come. For the agent, **choose Claude Code or a hosted
model**. Models on the Mac itself can come later.

## 4. Look whether it works

First, in a terminal (Command+Q opens one), let it look for itself:

```sh
~/dev/skyarch/dev/mac/check.sh
```

It writes `~/skyarch-mac-report.txt`, without names, networks or serial numbers. Lines with `LOOK` need a look. 
**Then the lock, before you leave the Mac alone or close the lid.** In the development VM the lock screen crashed on the
graphics. On a 16-inch M1 Pro it works ([first-mac.md](reports/first-mac.md)); other Macs haven't been tried. So first open a second way in, and leave it open: press
Ctrl+Option+fn+F3, sign in there, and go back with Ctrl+Option+fn+F1 (or F2). A connection over SSH from another computer does
as well. Then:

```sh
~/dev/skyarch/dev/mac/check.sh lock
```

It asks you to press Command+L and to unlock with your password, watches both, and puts what it saw into the report. If
it says `NOT LOCKED`, or a bar at the top of the screen does, the Mac stays open for whoever sits at it: don't leave it
like that. If it is locked and doesn't open, see [below](#when-something-is-wrong). Afterwards sign out of the
second way in, as it is open too.

Then by hand:

1. Text is sharp and neither tiny nor huge, and the strip beside the notch is black.
2. The keys for brightness, volume and the keyboard's light do what they show.
3. Play something: the speakers sound right.
4. A film in full screen shows a picture, not black.
5. Ask the agent in the chat: "open Firefox and look up the weather". Approve when it asks.
6. Open a program made for X11, such as `xeyes` (`sudo pacman -S xorg-xeyes`): none could be tried in the VM.
7. Press Command+Ctrl+Backspace while it works: it stops at once.
8. Close the lid for a minute, open it: the session is still there, and within half a minute so is Wi-Fi.
9. After that, the trackpad still clicks.
10. A display on the HDMI port, if you have one.
11. With two windows open: drag the gap between them, then hold Command and drag one to the other side. With Command
    and a press with two fingers, dragging resizes it.

Run `check.sh` once more, so that the lock is in the report. Send that, and the numbers that failed.

A developer agent can do this with you: start one in `~/dev/skyarch` and tell it to follow this page. Let it look first and change
nothing, keep it away from partitions, the boot loader and macOS, and type passwords yourself.

## 5. Develop

```sh
cd ~/dev/skyarch
cargo xtask deploy           # builds and tests your working tree, and runs it
cargo xtask deploy --undo    # back to the installed packages
```

A build that fails its tests changes nothing of what runs. It is the VM's loop, on this computer: `SKYARCH_VM = "here"` in `~/.cargo/config.toml` says so. No root, and nothing of the packages is
changed. After the first time, log out and in once, so that Hyprland lets the new build see the screen.

- **From another computer:** put its public key into `~/.ssh/authorized_keys` on the Mac, run
  `dev/mac/setup.sh ssh` there, and on the other computer use `SKYARCH_VM=YOU@the-macs-address cargo xtask deploy`.
- **Models on the Mac:** `dev/mac/setup.sh models` builds llama.cpp (about 11 minutes on an M1 Pro, with two jobs). On 16 GB the
  driver offered the GPU half of the memory. A hosted model is faster and better on a Mac with 16 GB either way.

  | Memory | Try | |
  |---|---|---|
  | 16 GB | Qwen3-VL 4B (3 GB) | to see it work |
  | 32 GB | Qwen3-VL 8B (6 GB) | Qwen4 35B fits only with next to nothing else open |
  | 64 GB | Qwen4 35B (33 GB to download, 21 in memory) | the one worth using |

  Which chip it has and how much memory: the first lines of the report, or the Apple menu, About This Mac.

## 6. Update

```sh
cd ~/dev/skyarch && git pull && dev/mac/setup.sh
```

This updates the whole system too. Use it instead of `sudo pacman -Syu`: our Hyprland has to be built again when its
libraries change, and the script does that. Restart after a new kernel. Updating macOS is fine.

## 7. Remove

From macOS, after [Asahi's own guide](https://github.com/AsahiLinux/docs/blob/main/docs/sw/deleting-an-install.md); read it
beside this. **Never with the window of Disk Utility.** Deleting the wrong one can leave a Mac that only another
computer can restore, so compare names and sizes twice.

1. Restart into macOS (hold the power button), and make it the default in System Settings → General → Startup Disk.
2. Save what you want to keep: nothing on the Linux side survives.
3. `sh asahi.sh`, and quit when it has listed the disk. Note the `disk` number in the line with the *name you gave it*
   (2.5 GB), and that "EFI" and "Linux Filesystem" follow it.
4. `diskutil apfs deleteContainer diskN`, with that number.
5. `diskutil list`, and note the `disk0sN` of "EFI" (0.5 GB) and "Linux Filesystem". Leave `Apple_APFS_ISC` and
   `Apple_APFS_Recovery` alone.
6. `diskutil eraseVolume free free disk0sN`, once for each of the two.
7. `diskutil list` again. The number of the disk marked "synthesized" that has Macintosh HD in it goes here, and macOS has
   its space back: `diskutil apfs resizeContainer diskN 0`

## When something is wrong

- **Nothing on the screen after login, or no login screen:** Ctrl+Option+fn+F2 gives a text login. `journalctl -b -p warning` says
  what failed. `cargo xtask deploy --undo` takes a development build out.
- **A text login that says "The graphical login didn't come up":** log in there as usual. `journalctl -b -t skyarch-login` says
  why, and [the login screen](login.md) when it is tried again.
- **The login screen draws its box from odd characters** (`â` and the like): the text consoles don't take UTF-8, because
  Asahi's image has the language `C`. Signing in works all the same. [Updating](#6-update) puts it right after a restart, or by
  hand, if `cat /etc/locale.conf` says `LANG=C`:

  ```sh
  sudo sed -i 's/^#en_US.UTF-8 UTF-8/en_US.UTF-8 UTF-8/' /etc/locale.gen
  sudo locale-gen && sudo localectl set-locale LANG=en_US.UTF-8 && sudo reboot
  ```

  "consolefont: no font found in configuration", from building the kernel's image or at the start, means nothing: no
  font is asked for, so the kernel's own stays.
- **A bar at the top says the Mac is NOT locked:** the lock screen doesn't start. Sign out (Command+Shift+M) or turn
  it off when you leave. Closing the lid doesn't lock it either. `journalctl --user -b -u skyarch-lock` says why; the bar goes
  once it locks.
- **Locked, and no lock screen comes** (black, or a page with "Oopsie daisy"), or it doesn't take the keys: wait
  half a minute, as it is started again and drawn in another way. Then Ctrl+Option+fn+F3, sign in with your name and password,
  and type `pkill -9 hyprlock`; go back with Ctrl+Option+fn+F1 (or F2), and the lock screen is there again within half a minute. If it never
  is, on the text console: `hyprctl --instance 0 eval 'hl.clear_crashed_lockscreen()'`. That opens the session as you left it.
  Then `exit` there. After three wrong passwords the right one doesn't work for 10 minutes either, on the console too.
- **It doesn't start at all:** hold the power button and choose macOS. Nothing there has changed.
- **Wi-Fi after sleep** says the password is wrong. It isn't: the driver has to be loaded anew
  ([Asahi #439](https://github.com/AsahiLinux/linux/issues/439)), which happens by itself. By hand:
  `sudo systemctl start skyarch-wifi-wake`
- **The trackpad moves but doesn't click after a long sleep**, reported for the 16-inch M1 Pro
  ([#686](https://github.com/AsahiLinux/linux/issues/686)). Restarting helps, or, as root:
  `echo spi1.0 > /sys/bus/spi/drivers/spi-hid-apple-of/unbind`, then the same with `bind`.
- **Bluetooth, or a display on HDMI, is gone after sleep**
  ([#692](https://github.com/AsahiLinux/linux/issues/692), [#303](https://github.com/AsahiLinux/linux/issues/303)): restart.
- **The whole session ends when the Mac wakes:** seen with an older Hyprland on Macs
  ([omarchy-mac #453](https://github.com/omacom/omarchy-mac/issues/453)). Save before you close the lid, until yours has woken a few times, and send
  the report if it happens.
- **Sleep uses more battery than in macOS.** Only the light sleep is used, on purpose: with the deep one that other
  kernels have, a 16-inch M1 Pro [restarts](https://github.com/aurora-silicon/linux/issues/5923).
- **The Mac isn't in the start menu after a macOS update:** run `sh asahi.sh`
  in macOS again and choose **7**, "Fix macOS 27 boot picker compatibility".

## On a 13-inch with M1

The same, except: the Touch Bar shows F1 to F12, and other keys while you hold fn; there is no notch and no HDMI port, the
screen has 60 Hz, and with 8 GB of memory building takes much longer and models on the Mac aren't worth trying.
